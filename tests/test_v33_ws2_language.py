"""
AIL v3.3.0 Workstream 2 Regression Tests:
  - Tagged Enums (ADTs) with payloads + RAII payload drop
  - Exhaustive `match` (positive + negative E0204)
  - First-class `if`/`else` & `match` expressions
  - `?` propagation for Result<T, E> and Option<T>
  - Real monomorphized generics (pair__i64, pair__f64, Box<T>, impl<T> Box<T>)
  - Traits & static dispatch + trait bounds (positive + negative E0205) + impl Drop
  - Tuples, destructuring, `loop`, inclusive `0..=n`, closures
"""
from __future__ import annotations

import subprocess
import tempfile
import unittest
from pathlib import Path

from ailc.api import CompileError
from ailc.pipeline import CompilerPipeline


def _compile_and_run(source: str) -> tuple[str, str]:
    with tempfile.TemporaryDirectory() as td:
        out_bin = Path(td) / "prog"
        res = CompilerPipeline().compile_source(source, filename="ws2.ail", output_path=out_bin)
        c_code = res.artifact.content.decode("utf-8")
        r = subprocess.run([str(out_bin)], capture_output=True, text=True, timeout=20)
        if r.returncode != 0:
            raise AssertionError(f"Runtime failed (rc={r.returncode}):\n{r.stderr}\nstdout:\n{r.stdout}\nC:\n{c_code}")
        return r.stdout.strip(), c_code


class TestWorkstream2Language(unittest.TestCase):
    def test_tagged_enum_adt_and_exhaustive_match(self):
        src = """
        enum Shape {
            Circle(f64),
            Rect(f64, f64),
            Point,
        }

        fn area(s: Shape) -> f64 {
            return match s {
                Shape::Circle(r) => 3.0 * r * r,
                Shape::Rect(w, h) => w * h,
                Shape::Point => 0.0,
            };
        }

        fn main() -> i64 {
            let a1 = area(Shape::Circle(2.0));
            let a2 = area(Shape::Rect(3.0, 4.0));
            let a3 = area(Shape::Point);
            assert_near(a1, 12.0, 1e-6);
            assert_near(a2, 12.0, 1e-6);
            assert_near(a3, 0.0, 1e-6);
            println(a1 + a2 + a3);
            return 0;
        }
        """
        out, _ = _compile_and_run(src)
        self.assertTrue(out.startswith("24.0"))

    def test_adt_payload_raii_drop_zero_leaks(self):
        src = """
        enum MaybeTensor {
            Some(Tensor<f64, [2, 2]>),
            None,
        }

        fn make_and_drop() {
            let m = MaybeTensor::Some(tensor_ones(2, 2));
            let _v = match m {
                MaybeTensor::Some(t) => t.sum(),
                MaybeTensor::None => 0.0,
            };
        }

        fn main() -> i64 {
            alloc_live_reset();
            make_and_drop();
            let live = alloc_live_count();
            assert_eq(live, 0);
            println(live);
            return 0;
        }
        """
        out, _ = _compile_and_run(src)
        self.assertEqual(out, "0")

    def test_non_exhaustive_match_rejected_with_e0204(self):
        src = """
        enum Color { Red, Green, Blue }
        fn f(c: Color) -> i64 {
            return match c {
                Color::Red => 1,
                Color::Green => 2,
            };
        }
        fn main() -> i64 { return f(Color::Red); }
        """
        with self.assertRaises(CompileError) as ctx:
            CompilerPipeline().compile_source(src, filename="non_exhaustive.ail")
        codes = [d.code for d in ctx.exception.diagnostics]
        self.assertIn("E0204", codes)

    def test_try_operator_result_and_option(self):
        src = """
        enum Result<T, E> {
            Ok(T),
            Err(E),
        }

        enum Option<T> {
            Some(T),
            None,
        }

        fn safe_div(a: i64, b: i64) -> Result<i64, i64> {
            if b == 0 {
                return Result::Err(-1);
            }
            return Result::Ok(a / b);
        }

        fn compute(a: i64, b: i64) -> Result<i64, i64> {
            let q = safe_div(a, b)?;
            return Result::Ok(q + 10);
        }

        fn find_pos(x: i64) -> Option<i64> {
            if x > 0 {
                return Option::Some(x * 2);
            }
            return Option::None;
        }

        fn chain_opt(x: i64) -> Option<i64> {
            let v = find_pos(x)?;
            return Option::Some(v + 1);
        }

        fn main() -> i64 {
            let r1 = compute(20, 4);
            let r2 = compute(20, 0);
            let v1 = match r1 { Result::Ok(v) => v, Result::Err(e) => e };
            let v2 = match r2 { Result::Ok(v) => v, Result::Err(e) => e };
            assert_eq(v1, 15);
            assert_eq(v2, -1);

            let o1 = chain_opt(5);
            let o2 = chain_opt(-3);
            let ov1 = match o1 { Option::Some(v) => v, Option::None => 0 };
            let ov2 = match o2 { Option::Some(v) => v, Option::None => 0 };
            assert_eq(ov1, 11);
            assert_eq(ov2, 0);
            println(v1 + ov1);
            return 0;
        }
        """
        out, _ = _compile_and_run(src)
        self.assertEqual(out, "26")

    def test_monomorphized_generics_functions_and_structs(self):
        src = """
        struct Box<T> {
            val: T,
        }

        impl<T> Box<T> {
            fn get(&self) -> T {
                return self.val;
            }
        }

        fn pair<T>(a: T, b: T) -> (T, T) {
            return (a, b);
        }

        fn main() -> i64 {
            let pi = pair(10, 20);
            let pf = pair(1.5, 2.5);
            let bi = Box { val: 42 };
            let bf = Box { val: 3.5 };
            assert_eq(pi.0 + pi.1, 30);
            assert_near(pf.0 + pf.1, 4.0, 1e-6);
            assert_eq(bi.get(), 42);
            assert_near(bf.get(), 3.5, 1e-6);
            println(bi.get());
            return 0;
        }
        """
        out, c_code = _compile_and_run(src)
        self.assertEqual(out, "42")
        # Verify real monomorphized functions & structs exist in C output (not erased to int64_t!)
        self.assertIn("pair__i64", c_code)
        self.assertIn("pair__f64", c_code)
        self.assertIn("struct Box__i64", c_code)
        self.assertIn("struct Box__f64", c_code)

    def test_traits_static_dispatch_and_bounds(self):
        src = """
        trait Measurable {
            fn measure(&self) -> i64;
        }

        struct Line { len: i64 }
        struct Square { side: i64 }

        impl Measurable for Line {
            fn measure(&self) -> i64 { return self.len; }
        }

        impl Measurable for Square {
            fn measure(&self) -> i64 { return self.side * self.side; }
        }

        fn double_measure<T: Measurable>(x: T) -> i64 {
            return x.measure() * 2;
        }

        fn main() -> i64 {
            let a = double_measure(Line { len: 7 });
            let b = double_measure(Square { side: 4 });
            assert_eq(a, 14);
            assert_eq(b, 32);
            println(a + b);
            return 0;
        }
        """
        out, c_code = _compile_and_run(src)
        self.assertEqual(out, "46")
        self.assertIn("double_measure__Line", c_code)
        self.assertIn("double_measure__Square", c_code)

    def test_unsatisfied_trait_bound_rejected_with_e0205(self):
        src = """
        trait Measurable {
            fn measure(&self) -> i64;
        }
        struct Plain { x: i64 }
        fn call_m<T: Measurable>(p: T) -> i64 { return p.measure(); }
        fn main() -> i64 { return call_m(Plain { x: 1 }); }
        """
        with self.assertRaises(CompileError) as ctx:
            CompilerPipeline().compile_source(src, filename="bad_bound.ail")
        codes = [d.code for d in ctx.exception.diagnostics]
        self.assertIn("E0205", codes)

    def test_ergonomics_if_expr_tuples_loop_inclusive_range_closures(self):
        src = """
        fn apply(f: fn(i64) -> i64, x: i64) -> i64 {
            return f(x);
        }

        fn main() -> i64 {
            let x = if 3 > 2 { 10 } else { 20 };
            let tup = (x, 5.5);
            let (a, b) = tup;
            assert_eq(a, 10);
            assert_near(b, 5.5, 1e-6);

            let mut sum = 0;
            for i in 1..=5 {
                sum = sum + i;
            }
            assert_eq(sum, 15);

            let mut cnt = 0;
            loop {
                cnt = cnt + 1;
                if cnt == 4 { break; }
            }
            assert_eq(cnt, 4);

            let dbl = |v: i64| -> i64 { v * 2 };
            let r = apply(dbl, 21);
            assert_eq(r, 42);
            println(r);
            return 0;
        }
        """
        out, _ = _compile_and_run(src)
        self.assertEqual(out, "42")


if __name__ == "__main__":
    unittest.main()
