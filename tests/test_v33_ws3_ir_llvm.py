"""Workstream 3 tests for AIL v3.3.0:
- True Basic-Block CFG MIR (blocks, terminators, verification, dead-block detection)
- Target ABI parameterization in LIR (x86_64 Linux/Windows, aarch64, wasm32, i686)
- Modern LLVM Backend: opaque-pointer mode (LLVM 15+ `ptr`) AND native LLVM 14
  verification + compilation + execution (`opt -passes=verify` + `llc` + link + run)
  for structs, tagged enums, match, strings, and closures.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import tempfile
import unittest

from ailc.lexer import tokenize
from ailc.parser import parse
from ailc.hir import lower_to_hir
from ailc.mir import lower_to_mir, Terminator
from ailc.lir import lower_to_lir, get_target_abi
from ailc.codegen.llvm_backend import LLVMBackend
from ailc.pipeline import CompilerPipeline


REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RUNTIME_DIR = os.path.join(REPO_ROOT, "runtime")


def _compile_to_mir(src: str):
    tokens = tokenize(src, "test.ail")
    ast = parse(tokens, "test.ail")
    hir = lower_to_hir(ast)
    mir = lower_to_mir(hir)
    return hir, mir


class TestWS3IRAndLLVM(unittest.TestCase):
    def test_cfg_basic_blocks_and_terminators(self):
        src = """
fn classify(x: i64) -> i64 {
    if x < 0 {
        return -1;
    } else {
        if x == 0 {
            return 0;
        }
    }
    return 1;
}

fn sum_to(n: i64) -> i64 {
    let mut s: i64 = 0;
    let mut i: i64 = 0;
    while i < n {
        s = s + i;
        i = i + 1;
    }
    return s;
}

fn main() -> i64 {
    return classify(5) + sum_to(4);
}
"""
        _, mir = _compile_to_mir(src)
        by_name = {f.name: f for f in mir.functions}
        for name in ("classify", "sum_to", "main"):
            fn = by_name[name]
            self.assertIsNotNone(fn.cfg, f"{name} missing CFG")
            errs = fn.cfg.verify()
            self.assertEqual(errs, [], f"{name} CFG verification errors: {errs}")
            self.assertGreaterEqual(len(fn.cfg.blocks), 1)
            self.assertEqual(fn.cfg.dead_blocks(), set(), f"{name} unexpected dead blocks")

        # classify has branches and returns
        classify_terms = [b.terminator.kind for b in by_name["classify"].cfg.blocks.values() if b.terminator]
        self.assertIn("branch", classify_terms)
        self.assertIn("return", classify_terms)

        # sum_to has loop header (branch) and back-edge (goto)
        sum_terms = [b.terminator.kind for b in by_name["sum_to"].cfg.blocks.values() if b.terminator]
        self.assertIn("branch", sum_terms)
        self.assertIn("goto", sum_terms)
        self.assertIn("return", sum_terms)

        # Pass stats recorded
        self.assertGreater(mir.pass_stats.get("cfg_blocks", 0), 5)

    def test_cfg_detects_dead_code_after_return(self):
        src = """
fn dead_demo(x: i64) -> i64 {
    if x > 0 {
        return 1;
        let y: i64 = 99;
    }
    return 0;
}
fn main() -> i64 { return dead_demo(1); }
"""
        _, mir = _compile_to_mir(src)
        fn = [f for f in mir.functions if f.name == "dead_demo"][0]
        self.assertIsNotNone(fn.cfg)
        self.assertEqual(fn.cfg.verify(), [])
        # Unreachable block created after early return inside if-then
        self.assertGreaterEqual(len(fn.cfg.dead_blocks()), 1)

    def test_target_abi_parameterization(self):
        src = """
struct Node {
    ptr_val: i64,
    flag: bool,
    tag: i32,
}

enum Msg {
    Empty,
    Num(i64),
    Pair(i32, i32),
}

fn main() -> i64 {
    let n: Node = Node { ptr_val: 1, flag: true, tag: 2 };
    return n.ptr_val;
}
"""
        _, mir = _compile_to_mir(src)

        abi_linux64 = get_target_abi("x86_64-unknown-linux-gnu")
        abi_win64 = get_target_abi("x86_64-pc-windows-msvc")
        abi_arm64 = get_target_abi("aarch64-unknown-linux-gnu")
        abi_wasm32 = get_target_abi("wasm32-unknown-unknown")
        abi_i686 = get_target_abi("i686-unknown-linux-gnu")

        self.assertEqual(abi_linux64.ptr_size, 8)
        self.assertEqual(abi_win64.ptr_size, 8)
        self.assertEqual(abi_arm64.ptr_size, 8)
        self.assertEqual(abi_wasm32.ptr_size, 4)
        self.assertEqual(abi_i686.ptr_size, 4)

        lir64 = lower_to_lir(mir, target_triple="x86_64-unknown-linux-gnu")
        lir32 = lower_to_lir(mir, target_triple="wasm32-unknown-unknown")
        self.assertEqual(lir64.abi.ptr_size, 8)
        self.assertEqual(lir32.abi.ptr_size, 4)
        self.assertIn("Node", lir64.layouts)
        self.assertIn("Msg", lir64.enum_layouts)
        self.assertEqual(lir64.enum_layouts["Msg"][0], 16)  # 4B tag + 4B pad + 8B i64

    def test_llvm_opaque_pointer_mode(self):
        src = """
struct Point {
    x: i64,
    y: i64,
}

enum MaybeI64 {
    None,
    Some(i64),
}

fn add_pt(p: Point) -> i64 {
    return p.x + p.y;
}

fn main() -> i64 {
    let p: Point = Point { x: 10, y: 32 };
    let m: MaybeI64 = MaybeI64::Some(add_pt(p));
    let v: i64 = match m {
        MaybeI64::Some(n) => n,
        MaybeI64::None => 0,
    };
    println("hello opaque");
    return v;
}
"""
        _, mir = _compile_to_mir(src)
        lir = lower_to_lir(mir)
        backend = LLVMBackend()
        ir = backend.emit(lir, options={"opaque_pointers": True}).content.decode("utf-8")
        self.assertIn("%struct.Point = type { i64, i64 }", ir)
        self.assertIn("%enum.MaybeI64 = type", ir)
        self.assertIn("declare void @ail_println_str(ptr)", ir)
        self.assertNotIn("i8*", ir)
        self.assertNotIn("i64*", ir)
        self.assertIn("@.str.0 =", ir)

    @unittest.skipUnless(
        shutil.which("opt") and shutil.which("llc") and shutil.which("gcc"),
        "opt/llc/gcc required for native LLVM IR verification & execution",
    )
    def test_llvm_native_verify_compile_and_execute(self):
        src = """
struct Vec2 {
    x: i64,
    y: i64,
}

enum OptVal {
    None,
    Some(i64),
}

fn dot(a: Vec2, b: Vec2) -> i64 {
    return a.x * b.x + a.y * b.y;
}

fn apply(f: fn(i64) -> i64, x: i64) -> i64 {
    return f(x);
}

fn main() -> i64 {
    let a: Vec2 = Vec2 { x: 3, y: 4 };
    let b: Vec2 = Vec2 { x: 5, y: 6 };
    let d: i64 = dot(a, b);  // 15 + 24 = 39
    let o: OptVal = OptVal::Some(d);
    let unwrapped: i64 = match o {
        OptVal::Some(v) => v,
        OptVal::None => 0,
    };
    let inc = |n: i64| -> i64 { return n + 3; };
    let res: i64 = apply(inc, unwrapped);  // 42
    println("llvm ok");
    assert_eq(res, 42);
    return 0;
}
"""
        _, mir = _compile_to_mir(src)
        lir = lower_to_lir(mir)
        backend = LLVMBackend()
        # Default auto-detects LLVM 14 on host and uses typed pointers
        ir = backend.emit(lir).content.decode("utf-8")

        with tempfile.TemporaryDirectory() as td:
            ll_path = os.path.join(td, "prog.ll")
            bc_path = os.path.join(td, "prog.bc")
            obj_path = os.path.join(td, "prog.o")
            rt_obj = os.path.join(td, "ail_runtime.o")
            bin_path = os.path.join(td, "prog")

            with open(ll_path, "w") as f:
                f.write(ir)

            # 1. Verify IR with opt
            v = subprocess.run(
                ["opt", "-passes=verify", ll_path, "-o", bc_path],
                capture_output=True, text=True,
            )
            self.assertEqual(v.returncode, 0, f"opt verify failed:\n{v.stderr}\nIR:\n{ir}")

            # 2. Compile to object file with llc
            c = subprocess.run(
                ["llc", "-filetype=obj", "-relocation-model=pic", bc_path, "-o", obj_path],
                capture_output=True, text=True,
            )
            self.assertEqual(c.returncode, 0, f"llc failed:\n{c.stderr}")

            # 3. Compile runtime and link
            rt_c = os.path.join(RUNTIME_DIR, "src", "ail_runtime.c")
            rt_inc = os.path.join(RUNTIME_DIR, "include")
            r1 = subprocess.run(
                ["gcc", "-std=c11", "-O2", "-fPIC", f"-I{rt_inc}", "-c", rt_c, "-o", rt_obj],
                capture_output=True, text=True,
            )
            self.assertEqual(r1.returncode, 0, f"runtime compile failed:\n{r1.stderr}")

            r2 = subprocess.run(
                ["gcc", obj_path, rt_obj, "-o", bin_path, "-lm", "-lpthread"],
                capture_output=True, text=True,
            )
            self.assertEqual(r2.returncode, 0, f"link failed:\n{r2.stderr}")

            # 4. Execute!
            run = subprocess.run([bin_path], capture_output=True, text=True)
            self.assertEqual(run.returncode, 0, f"run failed:\nstdout={run.stdout}\nstderr={run.stderr}")
            self.assertIn("llvm ok", run.stdout)


if __name__ == "__main__":
    unittest.main()
