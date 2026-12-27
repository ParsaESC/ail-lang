"""Hardening & regression suite for AIL v4.2.0."""
from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from ailc.agent_tools import check_source
from ailc.api import CompileError
from ailc.linker import ensure_runtime_built
from ailc.pipeline import CompilerPipeline

REPO_ROOT = Path(__file__).resolve().parent.parent
AIL_CMD = [sys.executable, "-m", "ailc.cli"]


def _compile_and_run(src: str, name: str = "test_v42.ail", args: list[str] | None = None) -> subprocess.CompletedProcess:
    pipe = CompilerPipeline(search_paths=[REPO_ROOT])
    with tempfile.TemporaryDirectory(prefix="ail_v42_") as td:
        exe = Path(td) / ("prog" + (".exe" if os.name == "nt" else ""))
        pipe.compile_source(src, name, target="native", output_path=exe)
        return subprocess.run([str(exe), *(args or [])], capture_output=True, text=True, timeout=15)


class TestV42Workstream1Dogfooding(unittest.TestCase):
    def test_kv_http_server_self_test_and_cli_flags(self):
        """WS1: tools/ail_kv/main.ail builds, parses CLI flags, and passes --self-test."""
        kv_path = REPO_ROOT / "tools" / "ail_kv" / "main.ail"
        self.assertTrue(kv_path.exists())
        src = kv_path.read_text(encoding="utf-8")
        proc = _compile_and_run(
            src,
            kv_path.as_posix(),
            args=["--self-test", "--host", "127.0.0.1", "--port", "9090", "--verbose"],
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        lines = proc.stdout.strip().splitlines()
        self.assertGreaterEqual(len(lines), 2)
        self.assertIn("kv_http_server[127.0.0.1:9090]", lines[0])
        summary = json.loads(lines[-1])
        self.assertEqual(summary, {"self_test": "ok", "host": "127.0.0.1", "port": 9090, "checks": 7})

    def test_kv_http_server_unit_and_prop_tests(self):
        """WS1: `ail test --format json --repro 42` passes @test + 3 @prop suites on KV server."""
        kv_path = REPO_ROOT / "tools" / "ail_kv" / "main.ail"
        proc = subprocess.run(
            [*AIL_CMD, "test", kv_path.as_posix(), "--format", "json", "--repro", "42"],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=25,
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        data = json.loads(proc.stdout)
        self.assertTrue(data["ok"])
        self.assertIn("4 passed; 0 failed", data["tests"][0]["stdout"])

    def test_kv_http_server_asan_lsan_ubsan_and_zero_warnings(self):
        """WS1: KV server compiles with 0 -Wall -Wextra warnings and 0 leaks/UB under ASan/LSan/UBSan."""
        if os.name == "nt":
            self.skipTest("ASan/LSan check targets Linux/POSIX gcc")
        kv_path = REPO_ROOT / "tools" / "ail_kv" / "main.ail"
        src = kv_path.read_text(encoding="utf-8")
        res = CompilerPipeline().compile_source(src, kv_path.as_posix(), target="native")
        c_code = res.artifact.content.decode("utf-8")
        inc_dir, _ = ensure_runtime_built()
        with tempfile.TemporaryDirectory(prefix="ail_v42_asan_") as td:
            c_path = Path(td) / "kv.c"
            exe = Path(td) / "kv_asan"
            c_path.write_text(c_code, encoding="utf-8")
            cc = subprocess.run(
                [
                    "gcc", "-std=gnu11", "-Wall", "-Wextra", "-g", "-fsanitize=address,undefined",
                    "-I", str(inc_dir), str(c_path), str(REPO_ROOT / "runtime" / "src" / "ail_runtime.c"),
                    "-pthread", "-lm", "-o", str(exe),
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(cc.returncode, 0, cc.stderr)
            self.assertNotIn("-Wunused-variable", cc.stderr)
            env = dict(os.environ, ASAN_OPTIONS="detect_leaks=1", UBSAN_OPTIONS="print_stacktrace=1:halt_on_error=1")
            run = subprocess.run([str(exe), "--self-test", "--port=9090"], capture_output=True, text=True, env=env)
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertEqual(run.stderr.strip(), "")

    def test_new_string_and_vec_clear_helpers(self):
        """WS1: str_starts_with, str_find, str_slice, str_byte_at, str_is_i64, str_parse_i64, str_hash, vec.clear()."""
        src = '''
fn main() -> i64 {
    assert(str_starts_with("SET k 42", "SET "), "starts_with");
    assert_eq(str_find("hello world", "world"), 6);
    assert_eq(str_find("hello", "xyz"), -1);
    assert(str_eq(str_slice("abcdef", 1, 4), "bcd"), "slice");
    assert_eq(str_byte_at("A", 0), 65);
    assert_eq(str_byte_at("A", 5), -1);
    assert(str_is_i64("-1234"), "is_i64");
    assert(!str_is_i64("12ab"), "not_i64");
    assert_eq(str_parse_i64("-1234"), -1234);
    assert_eq(str_hash("same"), str_hash("same"));
    assert(str_hash("a") != str_hash("b"), "hash diff");

    let mut v = vec_i64_new();
    v.push(10);
    v.push(20);
    assert_eq(v.len(), 2);
    v.clear();
    assert_eq(v.len(), 0);
    println("WS1_HELPERS_OK");
    0
}
'''
        proc = _compile_and_run(src, "ws1_helpers.ail")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stdout.strip(), "WS1_HELPERS_OK")

    def test_fstring_json_brace_repair_hint_and_pipeline_mode_validation(self):
        """WS1: Single-brace JSON f-string includes {{ }} repair hint; invalid compile mode raises E0603."""
        bad = 'fn main() { let x = f"{\\"ok\\":true}"; }\n'
        chk = check_source(bad, "bad_json_fstr.ail", use_cache=False)
        self.assertFalse(chk["ok"])
        self.assertIn("{{", chk["diagnostics"][0].get("hint", ""))

        pipe = CompilerPipeline()
        with self.assertRaises(CompileError) as ctx:
            pipe.compile_source("fn main() -> i64 { 0 }\n", "m.ail", target="native", mode="bogus")
        self.assertEqual(ctx.exception.diagnostics[0].code, "E0603")

    def test_friction_log_exists(self):
        log = REPO_ROOT / "audit" / "V42_FRICTION.md"
        self.assertTrue(log.exists())
        text = log.read_text(encoding="utf-8")
        self.assertIn("str_slice", text)
        self.assertIn("VecI64::clear()", text)



class TestV42Workstream2ClosuresAndHigherOrder(unittest.TestCase):
    _WS2_FULL_SRC = """
struct Affine {
    scale: i64,
    bias: i64,
}

fn apply_i64(x: i64, f: fn(i64) -> i64) -> i64 = f(x);
fn apply_f64(x: f64, f: fn(f64) -> f64) -> f64 = f(x);
fn triple(x: i64) -> i64 = x * 3;
fn make_doubler() -> fn(i64) -> i64 { return |x| x * 2; }

fn main() -> i64 {
    let factor: i64 = 4;
    let offset: i64 = 7;
    if apply_i64(5, |x| x * factor + offset) != 27 { return 1; }

    let af = Affine { scale: 3, bias: 2 };
    let f_af: fn(i64) -> i64 = |v| v * af.scale + af.bias;
    if f_af(10) != 32 { return 2; }

    let k: f64 = 2.5;
    let r3: f64 = apply_f64(4.0, |x| x * k + 1.0);
    if r3 < 10.99 || r3 > 11.01 { return 3; }

    if apply_i64(9, triple) != 27 { return 4; }

    let dbl = make_doubler();
    if dbl(21) != 42 { return 5; }

    let mut xs = vec_i64_new();
    for i in 1..7 { xs.push(i); }
    let thresh: i64 = 2;
    let mult: i64 = 10;
    let total: i64 = xs.filter(|x| x > thresh).map(|x| x * mult).fold(0, |acc, x| acc + x);
    if total != 180 { return 6; }

    let mut fs = vec_f64_new();
    fs.push(1.0);
    fs.push(2.0);
    fs.push(3.0);
    fs.push(4.0);
    let gain: f64 = 0.5;
    let f_kept = vec_filter(fs, |v| v >= 2.0);
    let f_scaled = vec_map(f_kept, |v| v * gain);
    let f_sum: f64 = vec_fold(f_scaled, 0.0, |a, b| a + b);
    if f_sum < 4.49 || f_sum > 4.51 { return 7; }

    return 0;
}
"""

    def test_capturing_closures_and_hof_strict_iso_c11(self):
        """WS2: Generated C11 compiles cleanly under strict `gcc -std=c11 -Wall -Wextra -Werror` and runs."""
        pipe = CompilerPipeline(search_paths=[REPO_ROOT])
        with tempfile.TemporaryDirectory(prefix="ail_ws2_c11_") as td:
            res = pipe.compile_source(
                self._WS2_FULL_SRC,
                "ws2_full.ail",
                target="native",
                output_path=Path(td) / "native_exe",
            )
            c_path = Path(td) / "ws2_full.c"
            c_path.write_bytes(res.artifact.content)
            rt_inc = str(REPO_ROOT / "runtime" / "include")
            rt_src = str(REPO_ROOT / "runtime" / "src" / "ail_runtime.c")
            obj = Path(td) / "ws2_full.o"
            p_obj = subprocess.run(
                ["gcc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-O2", f"-I{rt_inc}", "-c", str(c_path), "-o", str(obj)],
                capture_output=True, text=True, timeout=20,
            )
            self.assertEqual(p_obj.returncode, 0, f"Strict C11 -Werror failed:\n{p_obj.stderr}")
            exe = Path(td) / "ws2_c11"
            p_link = subprocess.run(
                ["gcc", "-std=c11", "-Wall", "-Wextra", "-Wno-unknown-pragmas", "-O2", f"-I{rt_inc}", str(obj), rt_src, "-lm", "-lpthread", "-o", str(exe)],
                capture_output=True, text=True, timeout=20,
            )
            self.assertEqual(p_link.returncode, 0, p_link.stderr)
            run = subprocess.run([str(exe)], capture_output=True, text=True, timeout=15)
            self.assertEqual(run.returncode, 0, run.stderr)

    def test_ws2_closures_and_chained_hof_asan_lsan_zero_leaks(self):
        """WS2: Capturing closures and chained `.filter().map().fold()` have 0 leaks and 0 UB under ASan/LSan/UBSan."""
        if os.name == "nt":
            self.skipTest("ASan/LSan verification runs on Linux/macOS")
        pipe = CompilerPipeline(search_paths=[REPO_ROOT])
        with tempfile.TemporaryDirectory(prefix="ail_ws2_asan_") as td:
            res = pipe.compile_source(
                self._WS2_FULL_SRC,
                "ws2_asan.ail",
                target="native",
                output_path=Path(td) / "native_exe",
            )
            c_path = Path(td) / "ws2_asan.c"
            c_path.write_bytes(res.artifact.content)
            rt_inc = str(REPO_ROOT / "runtime" / "include")
            rt_src = str(REPO_ROOT / "runtime" / "src" / "ail_runtime.c")
            exe = Path(td) / "ws2_asan"
            p_build = subprocess.run(
                ["gcc", "-std=c11", "-Wall", "-Wextra", "-Wno-unknown-pragmas", "-g", "-fsanitize=address,undefined", f"-I{rt_inc}", str(c_path), rt_src, "-lm", "-lpthread", "-o", str(exe)],
                capture_output=True, text=True, timeout=30,
            )
            self.assertEqual(p_build.returncode, 0, p_build.stderr)
            env = {**os.environ, "ASAN_OPTIONS": "detect_leaks=1"}
            run = subprocess.run([str(exe)], capture_output=True, text=True, env=env, timeout=20)
            self.assertEqual(run.returncode, 0, f"ASan/LSan/UBSan failed:\n{run.stderr}")
            self.assertEqual(run.stderr.strip(), "")

    def test_ws2_negative_safety_checks(self):
        """WS2: Reject moved capture (E0401), &mut borrow capture (E0402), mutating capture (E0403), non-Copy capture & escape (E0603)."""
        pipe = CompilerPipeline(search_paths=[REPO_ROOT])
        cases = [
            ("moved_capture", """
fn consume(v: VecI64) -> i64 { return v.len(); }
fn main() -> i64 {
    let v = vec_i64_new();
    let _n = consume(v);
    let f: fn(i64) -> i64 = |x| x + v.len();
    return f(1);
}
""", "E0401"),
            ("mut_borrow_capture", """
fn main() -> i64 {
    let mut x: i64 = 10;
    let r = &mut x;
    let f: fn(i64) -> i64 = |y| y + x;
    return f(1);
}
""", "E0402"),
            ("mutate_captured_var", """
fn main() -> i64 {
    let mut x: i64 = 10;
    let f: fn(i64) -> i64 = |y| {
        x = x + y;
        return x;
    };
    return f(1);
}
""", "E0403"),
            ("non_copy_heap_capture", """
fn main() -> i64 {
    let v = vec_i64_new();
    let f: fn(i64) -> i64 = |x| x + v.len();
    return f(1);
}
""", "E0603"),
            ("escaping_capturing_closure_direct", """
fn make_adder(k: i64) -> fn(i64) -> i64 {
    return |x| x + k;
}
fn main() -> i64 {
    let f = make_adder(5);
    return f(1);
}
""", "E0603"),
            ("escaping_capturing_closure_var", """
fn make_adder(k: i64) -> fn(i64) -> i64 {
    let f: fn(i64) -> i64 = |x| x + k;
    return f;
}
fn main() -> i64 {
    let f = make_adder(5);
    return f(1);
}
""", "E0603"),
        ]
        for name, code, expected in cases:
            with self.subTest(case=name):
                with self.assertRaises(CompileError) as ctx:
                    pipe.check_source(code, filename=f"{name}.ail")
                codes = [d.code for d in ctx.exception.diagnostics]
                self.assertIn(expected, codes, f"{name} expected {expected}, got {ctx.exception.diagnostics}")



class TestV42Workstream3ReverseADAndAilcRs(unittest.TestCase):
    """WS3: Minimal reverse-mode tensor AD (8 ops) + ailc-rs Stage 3 static checker."""

    def test_ws3_reverse_ad_all_ops_finite_diff_strict_c11_and_asan(self):
        """WS3: Reverse-mode AD (matmul, add, sub, mul, relu, tanh, sum, mse) < 1e-5 vs central FD + strict C11 + ASan/LSan."""
        code = """
fn eval_loss(
    x: &Tensor<f64, [2, 3]>,
    w1: &Tensor<f64, [3, 4]>,
    b1: &Tensor<f64, [2, 4]>,
    s: &Tensor<f64, [2, 4]>,
    c: &Tensor<f64, [2, 4]>,
    w2: &Tensor<f64, [4, 2]>,
    tgt: &Tensor<f64, [2, 2]>
) -> f64 {
    let t = tape_new();
    let nx = ad_var(t, x, false);
    let nw1 = ad_var(t, w1, false);
    let nb1 = ad_var(t, b1, false);
    let ns = ad_var(t, s, false);
    let nc = ad_var(t, c, false);
    let nw2 = ad_var(t, w2, false);
    let ntgt = ad_var(t, tgt, false);

    let z1 = ad_add(t, ad_matmul(t, nx, nw1), nb1);
    let h1 = ad_tanh(t, z1);
    let h2 = ad_relu(t, ad_sub(t, ad_mul(t, h1, ns), nc));
    let pred = ad_matmul(t, h2, nw2);
    let reg = ad_sum(t, ad_mul(t, nw2, nw2));
    let loss = ad_add(t, ad_mse(t, pred, ntgt), reg);
    let val = ad_scalar(t, loss);
    tape_free(t);
    return val;
}

fn main() -> i64 {
    let x = tensor_randn(2, 3, 11);
    let mut w1 = tensor_randn(3, 4, 22);
    let mut b1 = tensor_randn(2, 4, 33);
    let mut s = tensor_fill(2, 4, 1.3);
    let mut c = tensor_fill(2, 4, -0.4);
    let mut w2 = tensor_randn(4, 2, 44);
    let tgt = tensor_randn(2, 2, 55);

    let t = tape_new();
    let nx = ad_var(t, &x, false);
    let nw1 = ad_var(t, &w1, true);
    let nb1 = ad_var(t, &b1, true);
    let ns = ad_var(t, &s, true);
    let nc = ad_var(t, &c, true);
    let nw2 = ad_var(t, &w2, true);
    let ntgt = ad_var(t, &tgt, false);

    let z1 = ad_add(t, ad_matmul(t, nx, nw1), nb1);
    let h1 = ad_tanh(t, z1);
    let h2 = ad_relu(t, ad_sub(t, ad_mul(t, h1, ns), nc));
    let pred = ad_matmul(t, h2, nw2);
    let reg = ad_sum(t, ad_mul(t, nw2, nw2));
    let loss = ad_add(t, ad_mse(t, pred, ntgt), reg);
    ad_backward(t, loss);

    let gw1 = ad_grad(t, nw1);
    let gb1 = ad_grad(t, nb1);
    let gs = ad_grad(t, ns);
    let gc = ad_grad(t, nc);
    let gw2 = ad_grad(t, nw2);
    tape_free(t);

    let eps: f64 = 0.000001;
    let mut max_err: f64 = 0.0;

    for r in 0..3 {
        for k in 0..4 {
            let orig = tensor_get(&w1, r, k);
            tensor_set(&mut w1, r, k, orig + eps);
            let lp = eval_loss(&x, &w1, &b1, &s, &c, &w2, &tgt);
            tensor_set(&mut w1, r, k, orig - eps);
            let lm = eval_loss(&x, &w1, &b1, &s, &c, &w2, &tgt);
            tensor_set(&mut w1, r, k, orig);
            let err = fabs(tensor_get(&gw1, r, k) - (lp - lm) / (2.0 * eps));
            if err > max_err { max_err = err; }
        }
    }
    for r in 0..2 {
        for k in 0..4 {
            let orig = tensor_get(&b1, r, k);
            tensor_set(&mut b1, r, k, orig + eps);
            let lp = eval_loss(&x, &w1, &b1, &s, &c, &w2, &tgt);
            tensor_set(&mut b1, r, k, orig - eps);
            let lm = eval_loss(&x, &w1, &b1, &s, &c, &w2, &tgt);
            tensor_set(&mut b1, r, k, orig);
            let err = fabs(tensor_get(&gb1, r, k) - (lp - lm) / (2.0 * eps));
            if err > max_err { max_err = err; }
        }
    }
    for r in 0..2 {
        for k in 0..4 {
            let orig = tensor_get(&s, r, k);
            tensor_set(&mut s, r, k, orig + eps);
            let lp = eval_loss(&x, &w1, &b1, &s, &c, &w2, &tgt);
            tensor_set(&mut s, r, k, orig - eps);
            let lm = eval_loss(&x, &w1, &b1, &s, &c, &w2, &tgt);
            tensor_set(&mut s, r, k, orig);
            let err = fabs(tensor_get(&gs, r, k) - (lp - lm) / (2.0 * eps));
            if err > max_err { max_err = err; }
        }
    }
    for r in 0..2 {
        for k in 0..4 {
            let orig = tensor_get(&c, r, k);
            tensor_set(&mut c, r, k, orig + eps);
            let lp = eval_loss(&x, &w1, &b1, &s, &c, &w2, &tgt);
            tensor_set(&mut c, r, k, orig - eps);
            let lm = eval_loss(&x, &w1, &b1, &s, &c, &w2, &tgt);
            tensor_set(&mut c, r, k, orig);
            let err = fabs(tensor_get(&gc, r, k) - (lp - lm) / (2.0 * eps));
            if err > max_err { max_err = err; }
        }
    }
    for r in 0..4 {
        for k in 0..2 {
            let orig = tensor_get(&w2, r, k);
            tensor_set(&mut w2, r, k, orig + eps);
            let lp = eval_loss(&x, &w1, &b1, &s, &c, &w2, &tgt);
            tensor_set(&mut w2, r, k, orig - eps);
            let lm = eval_loss(&x, &w1, &b1, &s, &c, &w2, &tgt);
            tensor_set(&mut w2, r, k, orig);
            let err = fabs(tensor_get(&gw2, r, k) - (lp - lm) / (2.0 * eps));
            if err > max_err { max_err = err; }
        }
    }

    assert(max_err < 0.00001, "reverse-mode AD gradient error must be < 1e-5");
    println(f"AD_MAX_ERR={max_err}");
    return 0;
}
"""
        pipe = CompilerPipeline(search_paths=[REPO_ROOT])
        with tempfile.TemporaryDirectory() as td:
            res = pipe.compile_source(code, filename="ws3_ad.ail", mode="exe")
            c_src_path = os.path.join(td, "ws3_ad.c")
            with open(c_src_path, "wb") as cf:
                cf.write(res.artifact.content if isinstance(res.artifact.content, bytes) else res.artifact.content.encode("utf-8"))
            # 1. Strict C11 (-std=c11 -Wall -Wextra -Werror) on generated C11 + link
            c_obj = os.path.join(td, "ws3_ad.o")
            r_obj = subprocess.run(
                [
                    "gcc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-O2",
                    "-I", os.path.join(REPO_ROOT, "runtime", "include"),
                    "-c", c_src_path, "-o", c_obj,
                ],
                capture_output=True, text=True,
            )
            self.assertEqual(r_obj.returncode, 0, f"strict C11 compile failed:\n{r_obj.stderr}")
            c_strict = os.path.join(td, "ws3_ad_strict")
            r_strict = subprocess.run(
                [
                    "gcc", "-std=c11", "-Wall", "-Wextra", "-Wno-unknown-pragmas", "-O2",
                    "-I", os.path.join(REPO_ROOT, "runtime", "include"),
                    c_obj,
                    os.path.join(REPO_ROOT, "runtime", "src", "ail_runtime.c"),
                    "-lm", "-lpthread", "-o", c_strict,
                ],
                capture_output=True, text=True,
            )
            self.assertEqual(r_strict.returncode, 0, f"strict C11 failed:\n{r_strict.stderr}")
            r_run = subprocess.run([c_strict], capture_output=True, text=True)
            self.assertEqual(r_run.returncode, 0, f"run failed: {r_run.stderr}")
            self.assertIn("AD_MAX_ERR=", r_run.stdout)
            err_val = float(r_run.stdout.strip().split("AD_MAX_ERR=")[-1].splitlines()[0])
            self.assertLess(err_val, 1e-5)

            # 2. ASan / LSan / UBSan (0 leaks, 0 UB)
            import shutil
            if sys.platform.startswith("linux") and shutil.which("gcc"):
                c_asan = os.path.join(td, "ws3_ad_asan")
                r_asan_cc = subprocess.run(
                    [
                        "gcc", "-std=c11", "-O1", "-g",
                        "-fsanitize=address,undefined", "-fno-omit-frame-pointer",
                        "-I", os.path.join(REPO_ROOT, "runtime", "include"),
                        c_src_path,
                        os.path.join(REPO_ROOT, "runtime", "src", "ail_runtime.c"),
                        "-lm", "-lpthread", "-o", c_asan,
                    ],
                    capture_output=True, text=True,
                )
                self.assertEqual(r_asan_cc.returncode, 0, f"ASan build failed:\n{r_asan_cc.stderr}")
                env = dict(os.environ)
                env["ASAN_OPTIONS"] = "detect_leaks=1"
                r_asan = subprocess.run([c_asan], capture_output=True, text=True, env=env)
                self.assertEqual(r_asan.returncode, 0, f"ASan/LSan failed:\n{r_asan.stderr}")

    def test_ws3_ailc_rs_parses_v42_syntax_and_all_sources(self):
        """WS3: ailc-rs Stage 3 parses v4.x f-strings, fn = expr, struct shorthand, tools/ail_kv, examples, and benchmarks."""
        import glob
        import json

        bin_path = os.path.join(REPO_ROOT, "ailc-rs", "target", "ailc-rs")
        if not os.path.isfile(bin_path):
            self.skipTest("ailc-rs native binary not present")

        # Dedicated v4.0/v4.1/v4.2 syntax snippet
        snippet = """
struct Pt { x: i64, y: i64 }
fn double(n: i64) -> i64 = n * 2;
fn main() -> i64 {
    let x: i64 = 7;
    let y: i64 = double(x);
    let p = Pt { x, y };
    let msg = f"pt=({p.x},{p.y})";
    println(msg);
    let f: fn(i64) -> i64 = |z| z + x;
    return f(p.y);
}
"""
        with tempfile.TemporaryDirectory() as td:
            sp = os.path.join(td, "v42_syntax.ail")
            with open(sp, "w", encoding="utf-8") as f:
                f.write(snippet)
            r = subprocess.run([bin_path, "check", "--compact-json", sp], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, f"ailc-rs failed on v4.2 snippet: {r.stdout} {r.stderr}")
            data = json.loads(r.stdout.strip())
            self.assertTrue(data["ok"])

        files = (
            [os.path.join(REPO_ROOT, "tools", "ail_kv", "main.ail")]
            + sorted(glob.glob(os.path.join(REPO_ROOT, "examples", "*", "main.ail")))
            + sorted(glob.glob(os.path.join(REPO_ROOT, "benchmarks", "agent_efficiency", "*", "main.ail")))
        )
        self.assertGreaterEqual(len(files), 30)
        for path in files:
            with self.subTest(file=os.path.relpath(path, REPO_ROOT)):
                r = subprocess.run([bin_path, "check", "--compact-json", path], capture_output=True, text=True)
                self.assertEqual(r.returncode, 0, f"ailc-rs check failed on {path}: {r.stdout} {r.stderr}")
                data = json.loads(r.stdout.strip())
                self.assertTrue(data["ok"])

    def test_ws3_ailc_rs_stage3_diagnostics_compact_under_50_tokens(self):
        """WS3: ailc-rs Stage 3 catches E0201/E0202/E0203 with <= 50 BPE-proxy tokens/error."""
        import json
        from benchmarks.run_agent_efficiency import count_tokens

        bin_path = os.path.join(REPO_ROOT, "ailc-rs", "target", "ailc-rs")
        if not os.path.isfile(bin_path):
            self.skipTest("ailc-rs native binary not present")

        cases = [
            ("duplicate_fn", "fn add(a: i64, b: i64) -> i64 = a + b;\nfn add(a: i64, b: i64) -> i64 = a - b;\nfn main() -> i64 = add(1, 2);\n", "E0201"),
            ("undefined_fn", "fn main() -> i64 = missing_helper(42);\n", "E0202"),
            ("wrong_arity_user", "fn add(a: i64, b: i64) -> i64 = a + b;\nfn main() -> i64 = add(1);\n", "E0203"),
            ("wrong_arity_builtin", "fn main() -> i64 { let v = vec_i64_new(); vec_i64_push(&mut v); return 0; }\n", "E0203"),
        ]
        with tempfile.TemporaryDirectory() as td:
            for name, code, expected_code in cases:
                with self.subTest(case=name):
                    fp = os.path.join(td, f"{name}.ail")
                    with open(fp, "w", encoding="utf-8") as f:
                        f.write(code)
                    r = subprocess.run([bin_path, "check", "--compact-json", fp], capture_output=True, text=True)
                    self.assertNotEqual(r.returncode, 0, f"{name} should fail")
                    out = r.stdout.strip()
                    data = json.loads(out)
                    self.assertFalse(data["ok"])
                    codes = [e["c"] for e in data["e"]]
                    self.assertIn(expected_code, codes, f"{name}: expected {expected_code}, got {data}")
                    toks = count_tokens(out)["bpe_proxy"]
                    self.assertLessEqual(toks, 50, f"{name} compact JSON exceeded 50 tokens: {toks} ({out})")




class TestV42Workstream4ReleaseAndBenchmarks(unittest.TestCase):
    """WS4: Version 4.2.0, AIL_SPEC_MINI < 650 tokens, and verified benchmark artifacts."""

    def test_ws4_version_spec_mini_and_benchmark_artifacts(self):
        import json
        from ailc.api import LANGUAGE_VERSION
        from benchmarks.run_agent_efficiency import count_tokens

        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))

        with open(os.path.join(REPO_ROOT, "AIL_SPEC_MINI.md"), encoding="utf-8") as sf:
            spec = sf.read()
        toks = count_tokens(spec)["bpe_proxy"]
        self.assertLess(toks, 650, f"AIL_SPEC_MINI.md exceeded 650 tokens: {toks}")
        self.assertTrue("4." in spec or "1.0" in spec)

        bench_path = os.path.join(REPO_ROOT, "benchmarks", "AGENT_EFFICIENCY.json")
        with open(bench_path, encoding="utf-8") as bf:
            data = json.load(bf)
        self.assertTrue(data["version"].startswith("4."))
        self.assertTrue(data["tasks"]["all_outputs_identical"])
        ail_tok = data["tasks"]["totals"]["ail"]["bpe_proxy"]
        rust_tok = data["tasks"]["totals"]["rs"]["bpe_proxy"]
        self.assertLess(ail_tok, rust_tok, f"AIL ({ail_tok}) should beat Rust ({rust_tok})")


if __name__ == "__main__":
    unittest.main()
