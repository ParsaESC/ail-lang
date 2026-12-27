"""
AIL v3.2.1 Regression Test Suite (tests/test_v321_fixes.py).

Verifies the 3 C-backend edge-case fixes:
  1. WhileStmt condition `pre` statements re-evaluated on every iteration (including across `continue`).
  2. Short-circuit `&&` / `||` guards RHS `pre` statements conditionally.
  3. SpawnStmt captures immutable non-Copy value structs cleanly and rejects non-Copy heap resources with E0603.
"""
from __future__ import annotations

import subprocess
import tempfile
import unittest
from pathlib import Path

from ailc.api import CompileError
from ailc.pipeline import CompilerPipeline

REPO = Path(__file__).resolve().parent.parent


def _check_strict_c11(c_code: str) -> None:
    with tempfile.TemporaryDirectory(prefix="ail_v321_c11_") as td:
        c_path = Path(td) / "out.c"
        c_path.write_text(c_code, encoding="utf-8")
        r = subprocess.run(
            [
                "gcc", "-std=c11", "-Wall", "-Wextra", "-Wno-unused-function",
                "-fsyntax-only", "-I", str(REPO / "runtime" / "include"), str(c_path),
            ],
            capture_output=True, text=True,
        )
        if r.returncode != 0:
            raise AssertionError(f"Strict ISO C11 check failed:\n{r.stderr}\nCode:\n{c_code}")


def _compile_and_run(source: str) -> tuple[str, str]:
    pipe = CompilerPipeline()
    with tempfile.TemporaryDirectory(prefix="ail_v321_") as td:
        out_bin = Path(td) / "prog"
        res = pipe.compile_source(source, filename=str(Path(td) / "main.ail"), output_path=out_bin)
        c_code = res.artifact.content.decode("utf-8")
        _check_strict_c11(c_code)
        run = subprocess.run([str(out_bin)], capture_output=True, text=True, timeout=15)
        if run.returncode != 0:
            raise AssertionError(f"Program exited {run.returncode}:\nSTDOUT:\n{run.stdout}\nSTDERR:\n{run.stderr}")
        return c_code, run.stdout


class TestV321CBackendEdgeCases(unittest.TestCase):
    def test_1_while_condition_pre_reevaluated_each_iteration(self) -> None:
        """`while (a @ b).sum() > 0.0` must emit `while (1) { <pre>; if (!(...)) break; ... }` and terminate."""
        src = """
fn main() -> i64 {
    let mut a: Tensor<f64, [2, 2]> = tensor_ones(2, 2);
    let b: Tensor<f64, [2, 2]> = tensor_ones(2, 2);
    // Initial a @ b has entries = 2.0, sum = 8.0.
    // Decrement a[0,0] each iteration until sum <= 0.0 (after 4 iterations: 8 -> 6 -> 4 -> 2 -> 0).
    let mut iters = 0;
    let mut skipped = 0;
    while (a @ b).sum() > 0.0 {
        iters += 1;
        let cur = tensor_get(&a, 0, 0);
        tensor_set(&mut a, 0, 0, cur - 1.0);
        if iters == 2 {
            skipped += 1;
            continue;
        }
    }
    assert_eq(iters, 4);
    assert_eq(skipped, 1);
    println("while_pre_ok");
    return 0;
}
"""
        c_code, out = _compile_and_run(src)
        self.assertIn("while (1) {", c_code)
        # Ensure ail_tensor_matmul is emitted INSIDE `while (1) {`, not before it
        while_pos = c_code.index("while (1) {")
        matmul_pos = c_code.index("ail_tensor_matmul(")
        self.assertGreater(matmul_pos, while_pos, "Tensor matmul pre-statement must be inside while (1) loop")
        self.assertIn("while_pre_ok", out)

    def test_2_short_circuit_and_or_with_rhs_pre_statements(self) -> None:
        """Short-circuit && and || must NOT execute RHS `pre` statements when LHS determines the result."""
        src = """
fn make_tensor_with_side_effect(tag: str) -> Tensor<f64, [2, 2]> {
    println(tag);
    return tensor_ones(2, 2);
}

fn check_and(lhs: bool, tag: str) -> bool {
    let b: Tensor<f64, [2, 2]> = tensor_ones(2, 2);
    return lhs && ((make_tensor_with_side_effect(tag) @ b).sum() > 0.0);
}

fn check_or(lhs: bool, tag: str) -> bool {
    let b: Tensor<f64, [2, 2]> = tensor_ones(2, 2);
    return lhs || ((make_tensor_with_side_effect(tag) @ b).sum() > 0.0);
}

fn main() -> i64 {
    let r1 = check_and(false, "MUST_NOT_RUN_AND");
    assert(!r1, "false && rhs must be false");

    let r2 = check_and(true, "SHOULD_RUN_AND");
    assert(r2, "true && rhs must be true");

    let r3 = check_or(true, "MUST_NOT_RUN_OR");
    assert(r3, "true || rhs must be true");

    let r4 = check_or(false, "SHOULD_RUN_OR");
    assert(r4, "false || rhs must be true");

    println("short_circuit_ok");
    return 0;
}
"""
        c_code, out = _compile_and_run(src)
        self.assertNotIn("MUST_NOT_RUN_AND", out)
        self.assertNotIn("MUST_NOT_RUN_OR", out)
        self.assertIn("SHOULD_RUN_AND", out)
        self.assertIn("SHOULD_RUN_OR", out)
        self.assertIn("short_circuit_ok", out)
        # Verify conditional `if (` guard wraps the RHS pre-statements
        self.assertIn("if (__ail_tmp_", c_code)
        self.assertIn("if (!__ail_tmp_", c_code)

    def test_3_spawn_immutable_struct_capture_and_noncopy_heap_rejection(self) -> None:
        """SpawnStmt captures immutable value structs cleanly and rejects non-Copy heap resources with E0603."""
        # Part A: immutable value struct works end-to-end
        ok_src = """
struct Config {
    x: i64,
    y: i64,
}

fn main() -> i64 {
    let cfg = Config { x: 40, y: 2 };
    let counter = mutex_i64_new(0);
    spawn {
        mutex_i64_add(counter, cfg.x + cfg.y);
    }
    let total = mutex_i64_get(counter);
    assert_eq(total, 42);
    mutex_i64_free(counter);
    println("spawn_struct_ok");
    return 0;
}
"""
        c_code, out = _compile_and_run(ok_src)
        self.assertIn("struct Config cfg;", c_code)
        self.assertIn("spawn_struct_ok", out)

        # Part B: non-Copy heap resource (Tensor) referenced inside spawn emits E0603
        bad_src = """
fn main() -> i64 {
    let t: Tensor<f64, [2, 2]> = tensor_ones(2, 2);
    spawn {
        let s = tensor_sum(&t);
        println(s);
    }
    return 0;
}
"""
        with self.assertRaises(CompileError) as ctx:
            CompilerPipeline().compile_source(bad_src)
        codes = [d.code for d in ctx.exception.diagnostics]
        self.assertIn("E0603", codes, f"Expected E0603 for non-Copy Tensor capture in spawn, got {codes}")


if __name__ == "__main__":
    unittest.main()
