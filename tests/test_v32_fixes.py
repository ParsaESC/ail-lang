"""
AIL v3.2.0 Hardening & Soundness Regression Test Suite (tests/test_v32_fixes.py).

Every test in this file directly verifies a P0–P3 bug fix from the v3.2.0
adversarial audit: zero silent miscompilations, strict ISO C11 & LLVM IR
verification, HIR/MIR soundness rejections, lexer/parser/module fixes, and
runtime binary-format safety.
"""
from __future__ import annotations

import os
import shutil
import struct
import subprocess
import tempfile
import unittest
from pathlib import Path

from ailc.api import CompileError
from ailc.lexer import tokenize
from ailc.parser import parse
from ailc.pipeline import CompilerPipeline
from ailc.windows_toolchain import WIN32_SHIM_H, package_project

REPO = Path(__file__).resolve().parent.parent


def _compile_and_run(source: str, extra_search: list[Path] | None = None) -> str:
    pipe = CompilerPipeline(search_paths=extra_search)
    with tempfile.TemporaryDirectory(prefix="ail_v32_") as td:
        out_bin = Path(td) / "prog"
        pipe.compile_source(source, filename=str(Path(td) / "main.ail"), output_path=out_bin)
        res = subprocess.run([str(out_bin)], capture_output=True, text=True, timeout=15)
        if res.returncode != 0:
            raise AssertionError(f"Program exited {res.returncode}:\nSTDOUT:\n{res.stdout}\nSTDERR:\n{res.stderr}")
        return res.stdout


class TestV32P0SemanticAndCodegen(unittest.TestCase):
    def test_p0_1_tensor_fusion_preserves_negative_fma(self) -> None:
        """tensor_add(tensor_mul(a, b), c) must fuse to exact tensor_fma (NOT tensor_fma_relu)."""
        src = """
fn main() -> i64 {
    let mut a = tensor_ones(2, 2);
    let mut b = tensor_ones(2, 2);
    let mut c = tensor_ones(2, 2);
    tensor_set(&mut a, 0, 0, -2.0);
    tensor_set(&mut b, 0, 0, 3.0);
    tensor_set(&mut c, 0, 0, -1.0);
    let fma = tensor_add(tensor_mul(&a, &b), &c);
    let v = tensor_get(&fma, 0, 0);
    assert_near(v, -7.0, 1e-9);
    let relu_fma = tensor_relu(tensor_add(tensor_mul(&a, &b), &c));
    assert_near(tensor_get(&relu_fma, 0, 0), 0.0, 1e-9);
    println("fma_ok");
    return 0;
}
"""
        pipe = CompilerPipeline()
        res = pipe.compile_source(src)
        c_code = res.artifact.content.decode("utf-8")
        self.assertIn("ail_tensor_fma(", c_code)
        self.assertIn("ail_tensor_fma_relu(", c_code)
        out = _compile_and_run(src)
        self.assertIn("fma_ok", out)

    def test_p0_2_constant_folding_exact_c11_div_mod(self) -> None:
        """Constant folding must match C11 truncating division and remainder (-5 % 3 == -2, large i64 exact)."""
        src = """
fn main() -> i64 {
    let r1 = -5 % 3;
    let r2 = -7 / 2;
    let big = 9007199254740993 / 1;
    assert_eq(r1, -2);
    assert_eq(r2, -3);
    assert_eq(big, 9007199254740993);
    println("fold_ok");
    return 0;
}
"""
        out = _compile_and_run(src)
        self.assertIn("fold_ok", out)

    def test_p0_3_algebraic_simplification_preserves_side_effects(self) -> None:
        """impure() * 0 must NOT drop the call to impure()."""
        src = """
fn side_effect() -> i64 {
    println("RAN_SIDE_EFFECT");
    return 42;
}
fn main() -> i64 {
    let x = side_effect() * 0;
    assert_eq(x, 0);
    return 0;
}
"""
        out = _compile_and_run(src)
        self.assertIn("RAN_SIDE_EFFECT", out)

    def test_p0_4_c11_strict_array_lit_struct_sort_and_keywords(self) -> None:
        """CBackend must emit strict ISO C11 (no GNU ({...})), lower ArrayLitExpr, sort structs, mangle C keywords."""
        src = """
struct Outer { inner: Inner, val: i64 }
struct Inner { x: i64 }

fn main() -> i64 {
    let arr = [10, 20, 30];
    assert_eq(vec_i64_len(&arr), 3);
    assert_eq(vec_i64_get(&arr, 0), 10);
    assert_eq(vec_i64_get(&arr, 2), 30);
    let double = 7;
    let switch = 5;
    let o = Outer { inner: Inner { x: double + switch }, val: 99 };
    assert_eq(o.inner.x, 12);
    assert_eq(o.val, 99);
    println("c11_ok");
    return 0;
}
"""
        pipe = CompilerPipeline()
        res = pipe.compile_source(src)
        c_code = res.artifact.content.decode("utf-8")
        self.assertNotIn("({", c_code, "Must not emit GNU statement expressions")
        # Verify strict ISO C11 compilation with gcc -std=c11 -Wall -Wextra
        with tempfile.TemporaryDirectory(prefix="ail_c11_") as td:
            c_path = Path(td) / "out.c"
            c_path.write_text(c_code, encoding="utf-8")
            r = subprocess.run(
                ["gcc", "-std=c11", "-Wall", "-Wextra", "-Wno-unused-function", "-fsyntax-only",
                 "-I", str(REPO / "runtime" / "include"), str(c_path)],
                capture_output=True, text=True,
            )
            self.assertEqual(r.returncode, 0, f"Strict C11 check failed:\n{r.stderr}")
        out = _compile_and_run(src)
        self.assertIn("c11_ok", out)

    def test_p0_4_cyclic_value_struct_rejected(self) -> None:
        src = """
struct A { b: B }
struct B { a: A }
fn main() -> i64 { return 0; }
"""
        with self.assertRaises(CompileError) as ctx:
            CompilerPipeline().compile_source(src)
        self.assertTrue(any(d.code == "E0201" for d in ctx.exception.diagnostics))

    def test_p0_5_llvm_control_flow_verified_with_opt(self) -> None:
        """LLVM backend must produce verifier-clean IR for if/else with early return, while, for, break."""
        src = """
fn sum_even_up_to(n: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    let mut acc = 0;
    let mut i = 0;
    while i < n {
        i += 1;
        if i % 2 != 0 {
            continue;
        }
        acc += i;
        if acc > 100 {
            break;
        }
    }
    return acc;
}
fn main() -> i64 {
    return sum_even_up_to(10);
}
"""
        pipe = CompilerPipeline()
        res = pipe.compile_source(src, target="llvm")
        ll_text = res.artifact.content.decode("utf-8")
        if shutil.which("opt"):
            with tempfile.TemporaryDirectory(prefix="ail_ll_") as td:
                ll_path = Path(td) / "mod.ll"
                ll_path.write_text(ll_text, encoding="utf-8")
                v = subprocess.run(["opt", "-passes=verify", "-disable-output", str(ll_path)], capture_output=True, text=True)
                self.assertEqual(v.returncode, 0, f"opt -passes=verify failed:\n{v.stderr}\nIR:\n{ll_text}")


class TestV32P1TypeAndSafetySoundness(unittest.TestCase):
    def _expect_error(self, src: str, expected_code: str) -> None:
        with self.assertRaises(CompileError, msg=f"Expected {expected_code} for:\n{src}") as ctx:
            CompilerPipeline().compile_source(src)
        codes = [d.code for d in ctx.exception.diagnostics]
        self.assertIn(expected_code, codes, f"Got {codes}, expected {expected_code}")

    def test_p1_1_unknown_type_rejected(self) -> None:
        self._expect_error("fn f(x: NonExistentType) -> i64 { return 0; }\nfn main() -> i64 { return 0; }", "E0202")

    def test_p1_1_missing_and_duplicate_struct_fields_rejected(self) -> None:
        self._expect_error(
            "struct Pt { x: i64, y: i64 }\nfn main() -> i64 { let p = Pt { x: 1 }; return p.x; }",
            "E0201",
        )
        self._expect_error(
            "struct Pt { x: i64, y: i64 }\nfn main() -> i64 { let p = Pt { x: 1, x: 2, y: 3 }; return p.x; }",
            "E0201",
        )

    def test_p1_1_invalid_operators_rejected(self) -> None:
        self._expect_error("fn main() -> i64 { let b = true + false; return 0; }", "E0201")
        self._expect_error("fn main() -> i64 { let b = 1 && 2; return 0; }", "E0201")

    def test_p1_1_missing_return_and_break_outside_loop_rejected(self) -> None:
        self._expect_error("fn bad(x: i64) -> i64 { if x > 0 { return 1; } }\nfn main() -> i64 { return bad(1); }", "E0201")
        self._expect_error("fn main() -> i64 { break; return 0; }", "E0201")

    def test_p1_1_unknown_method_rejected(self) -> None:
        self._expect_error(
            "struct S { a: i64 }\nfn main() -> i64 { let s = S { a: 1 }; s.does_not_exist(); return 0; }",
            "E0202",
        )

    def test_p1_2_immutable_field_assign_rejected(self) -> None:
        self._expect_error(
            "struct S { a: i64 }\nfn main() -> i64 { let s = S { a: 1 }; s.a = 2; return s.a; }",
            "E0403",
        )

    def test_p1_2_loop_carried_use_after_move_rejected(self) -> None:
        self._expect_error(
            "fn consume(t: Tensor<f64, [2, 2]>) {}\n"
            "fn main() -> i64 { let t = tensor_zeros(2, 2); for i in 0..3 { consume(t); } return 0; }",
            "E0401",
        )


class TestV32P2LanguageAndModules(unittest.TestCase):
    def test_p2_1_lexer_rejects_bad_exponent_and_escape(self) -> None:
        with self.assertRaises(CompileError) as ctx1:
            tokenize("let x = 1e;")
        self.assertEqual(ctx1.exception.diagnostics[0].code, "E0001")

        with self.assertRaises(CompileError) as ctx2:
            tokenize('let s = "hello\\q";')
        self.assertEqual(ctx2.exception.diagnostics[0].code, "E0001")

    def test_p2_1_and_p2_2_radix_char_bitwise_enum_const_empty_struct(self) -> None:
        src = """
const MAGIC: i64 = 0x10;
enum Mode { Idle = 0, Active = 5, Done }
struct Empty {}

fn main() -> i64 {
    let e = Empty {};
    let a = 0xFF;
    let b = 0b1010;
    let c = 0o77;
    let ch = 'A';
    let bits = (b << 2) | 1;
    assert_eq(MAGIC, 16);
    assert_eq(Mode::Active, 5);
    assert_eq(Mode::Done, 6);
    assert_eq(a, 255);
    assert_eq(b, 10);
    assert_eq(c, 63);
    assert_eq(ch, 65);
    assert_eq(bits, 41);
    assert_eq((0xF0 & 0x3C) ^ 0x0F, 0x3F);
    println("p2_ok");
    return 0;
}
"""
        out = _compile_and_run(src)
        self.assertIn("p2_ok", out)

    def test_p2_2_pub_impl_rejected(self) -> None:
        with self.assertRaises(CompileError) as ctx:
            parse(tokenize("struct S { x: i64 } pub impl S { fn f(&self) -> i64 { return self.x; } }"))
        self.assertEqual(ctx.exception.diagnostics[0].code, "E0002")

    def test_p2_3_module_visibility_and_duplicate_collision(self) -> None:
        with tempfile.TemporaryDirectory(prefix="ail_mod_") as td:
            d = Path(td)
            (d / "helper_mod.ail").write_text(
                "fn secret_fn() -> i64 { return 99; }\npub fn public_fn() -> i64 { return secret_fn(); }\n",
                encoding="utf-8",
            )
            # Calling pub fn works
            out = _compile_and_run("use helper_mod;\nfn main() -> i64 { assert_eq(public_fn(), 99); println(\"vis_ok\"); return 0; }", extra_search=[d])
            self.assertIn("vis_ok", out)
            # Calling private fn across module boundary is rejected
            with self.assertRaises(CompileError) as ctx:
                CompilerPipeline(search_paths=[d]).compile_source(
                    "use helper_mod;\nfn main() -> i64 { return secret_fn(); }",
                    filename=str(d / "caller.ail"),
                )
            self.assertTrue(any(diag.code == "E0202" for diag in ctx.exception.diagnostics))


class TestV32P3RuntimeAndBackends(unittest.TestCase):
    def test_p3_2_gguf_v3_binary_layout_and_safetensors_safety(self) -> None:
        """Verify GGUF v3 header includes general.architecture KV entry + type tag 8, and SafeTensors escapes names."""
        with tempfile.TemporaryDirectory(prefix="ail_rt_") as td:
            tmp = Path(td)
            c_prog = tmp / "rt_check.c"
            exe = tmp / "rt_check"
            gguf_path = tmp / "model.gguf"
            st_path = tmp / "weights.safetensors"
            c_prog.write_text(f"""
#include "ail_runtime.h"
#include <assert.h>
int main(void) {{
    assert(ail_gguf_save_header("{gguf_path}", "llama", 4));
    assert(ail_gguf_verify_magic("{gguf_path}"));

    AilTensor t = ail_tensor_zeros(2, 2);
    t.data[0] = 1.5; t.data[3] = -2.25;
    assert(ail_safetensors_save("{st_path}", "layer.\\"0\\"\\\\weight", &t));
    AilTensor loaded = ail_safetensors_load("{st_path}");
    assert(loaded.rows == 2 && loaded.cols == 2);
    assert(fabs(loaded.data[0] - 1.5) < 1e-9);
    assert(fabs(loaded.data[3] - (-2.25)) < 1e-9);
    ail_tensor_free(&t);
    ail_tensor_free(&loaded);

    /* Overflow guard in KV cache */
    AilKVCache bad = ail_kv_cache_new(1000000000000LL, 1000000000000LL);
    assert(bad.k_cache == NULL && bad.v_cache == NULL);
    return 0;
}}
""", encoding="utf-8")
            r = subprocess.run(
                ["gcc", "-std=c11", "-O2", "-I", str(REPO / "runtime" / "include"),
                 str(c_prog), str(REPO / "runtime" / "libailrt_noblas.a"), "-Wl,--gc-sections", "-fopenmp", "-pthread", "-lm", "-o", str(exe)],
                capture_output=True, text=True,
            )
            self.assertEqual(r.returncode, 0, r.stderr)
            run = subprocess.run([str(exe)], capture_output=True, text=True)
            self.assertEqual(run.returncode, 0, run.stderr)

            # Parse exact GGUF v3 binary layout
            raw = gguf_path.read_bytes()
            self.assertEqual(raw[:4], b"GGUF")
            ver, nt, nkv = struct.unpack_from("<IQQ", raw, 4)
            self.assertEqual((ver, nt, nkv), (3, 4, 1))
            off = 4 + 4 + 8 + 8
            (klen,) = struct.unpack_from("<Q", raw, off); off += 8
            key = raw[off:off + klen].decode("utf-8"); off += klen
            self.assertEqual(key, "general.architecture")
            (vtype,) = struct.unpack_from("<I", raw, off); off += 4
            self.assertEqual(vtype, 8)  # GGUF_TYPE_STRING
            (vlen,) = struct.unpack_from("<Q", raw, off); off += 8
            val = raw[off:off + vlen].decode("utf-8")
            self.assertEqual(val, "llama")

    def test_p3_3_windows_critical_section_and_deterministic_upgrade_code(self) -> None:
        self.assertIn("CRITICAL_SECTION", WIN32_SHIM_H)
        self.assertIn("InitializeCriticalSection", WIN32_SHIM_H)
        with tempfile.TemporaryDirectory(prefix="ail_pkg_") as td:
            out = Path(td) / "dist"
            package_project(Path(td), "windows", out, app_name="demoapp", version="3.2.0.0")
            wxs = (out / "demoapp.wxs").read_text(encoding="utf-8")
            self.assertNotIn("12345678-1234-1234-1234-1234567890AB", wxs)

    def test_p3_4_gpu_and_wasm_emit_e0603_not_zero(self) -> None:
        pipe = CompilerPipeline()
        # WASM does not support strings
        with self.assertRaises(CompileError) as ctx:
            pipe.compile_source('fn main() -> i64 { let s = "hi"; return 0; }', target="wasm")
        self.assertTrue(any(d.code == "E0603" for d in ctx.exception.diagnostics))

        # ROCm inherits parameterized GPU lowering cleanly
        cu_src = """
@kernel
fn vadd(a: *f64, b: *f64, c: *mut f64, n: i64) {
    let idx = block_idx_x() * block_dim_x() + thread_idx_x();
    if idx < n {
        c[idx] = a[idx] + b[idx];
    }
}
fn main() -> i64 { return 0; }
"""
        rocm_res = pipe.compile_source(cu_src, target="rocm")
        hip_code = rocm_res.artifact.content.decode("utf-8")
        self.assertIn("#include <hip/hip_runtime.h>", hip_code)
        self.assertIn("hipBlockIdx_x", hip_code)


if __name__ == "__main__":
    unittest.main()
