"""Regression tests for AIL v3.3.1 fixes:
1. @diff with plain reassignment (`=`) including self-referential (`x = x * x`)
2. @diff with compound assignments (`+=`, `-=`, `*=`, `/=`) applying exact chain rule
3. @diff with IfExpr (both branches)
4. @diff with ForStmt (loop accumulation)
5. @diff with both `abs(x)` and `fabs(x)` (positive and negative inputs)
"""

from __future__ import annotations

import subprocess
import tempfile
import unittest
from pathlib import Path

from ailc.pipeline import CompilerPipeline


def _compile_and_run(source: str):
    with tempfile.TemporaryDirectory() as td:
        bin_path = Path(td) / "prog"
        res = CompilerPipeline().compile_source(
            source, filename="v331_test.ail", target="native", output_path=bin_path
        )
        assert res.artifact is not None
        return subprocess.run([str(bin_path)], capture_output=True, text=True, timeout=30)


class TestV331AutodiffFixes(unittest.TestCase):
    def test_diff_plain_and_self_referential_reassignment(self):
        src = """
@diff
fn square_twice(x: f64) -> f64 {
    let mut y: f64 = x;
    y = y * y;
    y = y * y;
    return y;
}

fn main() -> i64 {
    // f(x) = x^4, f'(x) = 4*x^3
    assert_near(square_twice_grad(2.0), 32.0, 1e-12);
    assert_near(square_twice_grad(-1.5), 4.0 * (-1.5) * (-1.5) * (-1.5), 1e-12);
    return 0;
}
"""
        p = _compile_and_run(src)
        self.assertEqual(p.returncode, 0, f"stdout={p.stdout}\nstderr={p.stderr}")

    def test_diff_compound_assignments(self):
        src = """
@diff
fn compound_ops(x: f64) -> f64 {
    let mut acc: f64 = x;
    acc += x * x;         // x + x^2
    acc -= 3.0 * x;       // x^2 - 2x
    acc *= x + 1.0;       // (x^2 - 2x)(x + 1) = x^3 - x^2 - 2x
    acc /= 2.0;           // 0.5*(x^3 - x^2 - 2x)
    return acc;
}

fn main() -> i64 {
    // f'(x) = 0.5 * (3x^2 - 2x - 2)
    let x1: f64 = 2.5;
    let exp1: f64 = 0.5 * (3.0 * x1 * x1 - 2.0 * x1 - 2.0);
    assert_near(compound_ops_grad(x1), exp1, 1e-12);

    let x2: f64 = -1.25;
    let exp2: f64 = 0.5 * (3.0 * x2 * x2 - 2.0 * x2 - 2.0);
    assert_near(compound_ops_grad(x2), exp2, 1e-12);
    return 0;
}
"""
        p = _compile_and_run(src)
        self.assertEqual(p.returncode, 0, f"stdout={p.stdout}\nstderr={p.stderr}")

    def test_diff_if_expr(self):
        src = """
@diff
fn relu_quad(x: f64) -> f64 {
    let y: f64 = if x > 0.0 { x * x + 2.0 * x } else { 0.5 * x };
    return y;
}

fn main() -> i64 {
    // x > 0: f'(x) = 2x + 2 -> at x=3.0 => 8.0
    assert_near(relu_quad_grad(3.0), 8.0, 1e-12);
    // x <= 0: f'(x) = 0.5 -> at x=-4.0 => 0.5
    assert_near(relu_quad_grad(-4.0), 0.5, 1e-12);
    return 0;
}
"""
        p = _compile_and_run(src)
        self.assertEqual(p.returncode, 0, f"stdout={p.stdout}\nstderr={p.stderr}")

    def test_diff_for_stmt_loop_accumulation(self):
        src = """
@diff
fn geom_series(x: f64) -> f64 {
    // Computes 1 + x + x^2 + x^3 + x^4
    let mut sum: f64 = 1.0;
    let mut term: f64 = 1.0;
    for i in 0..4 {
        term *= x;
        sum += term;
    }
    return sum;
}

fn main() -> i64 {
    // f'(x) = 1 + 2x + 3x^2 + 4x^3
    let x: f64 = 1.5;
    let expected: f64 = 1.0 + 2.0 * x + 3.0 * x * x + 4.0 * x * x * x;
    assert_near(geom_series_grad(x), expected, 1e-12);
    return 0;
}
"""
        p = _compile_and_run(src)
        self.assertEqual(p.returncode, 0, f"stdout={p.stdout}\nstderr={p.stderr}")

    def test_diff_abs_and_fabs(self):
        src = """
@diff
fn with_abs(x: f64) -> f64 {
    return abs(x * x - 4.0);
}

@diff
fn with_fabs(x: f64) -> f64 {
    return fabs(3.0 * x + 1.0);
}

fn main() -> i64 {
    // |x^2 - 4|: for x=3.0 (u=5>0) -> +2x = 6.0; for x=1.0 (u=-3<0) -> -2x = -2.0
    assert_near(with_abs_grad(3.0), 6.0, 1e-12);
    assert_near(with_abs_grad(1.0), -2.0, 1e-12);

    // |3x + 1|: for x=2.0 (u=7>0) -> +3.0; for x=-2.0 (u=-5<0) -> -3.0
    assert_near(with_fabs_grad(2.0), 3.0, 1e-12);
    assert_near(with_fabs_grad(-2.0), -3.0, 1e-12);
    return 0;
}
"""
        p = _compile_and_run(src)
        self.assertEqual(p.returncode, 0, f"stdout={p.stdout}\nstderr={p.stderr}")


if __name__ == "__main__":
    unittest.main()
