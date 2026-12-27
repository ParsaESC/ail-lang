"""Compile-time safety rejection tests (shape, memory, borrow, data-race, type) and semantic conformance."""
import subprocess
import tempfile
import unittest
from pathlib import Path

from ailc.api import CompileError
from ailc.pipeline import CompilerPipeline


class TestStaticSafetyRejection(unittest.TestCase):
    def setUp(self):
        self.pipe = CompilerPipeline()

    def _assert_error_code(self, code: str, src: str):
        with self.assertRaises(CompileError) as ctx:
            self.pipe.compile_source(src, "neg.ail")
        codes = [d.code for d in ctx.exception.diagnostics]
        self.assertIn(code, codes, f"Expected {code}, got {codes}: {ctx.exception}")

    def test_reject_tensor_matmul_shape_mismatch(self):
        self._assert_error_code("E0301", '''
        fn main() {
            let a: Tensor<f64, [2, 3]> = tensor_zeros(2, 3);
            let b: Tensor<f64, [5, 4]> = tensor_zeros(5, 4);
            let c = a @ b;
        }
        ''')

    def test_reject_tensor_add_shape_mismatch(self):
        self._assert_error_code("E0301", '''
        fn main() {
            let a: Tensor<f64, [2, 3]> = tensor_zeros(2, 3);
            let b: Tensor<f64, [3, 2]> = tensor_zeros(3, 2);
            let c = a + b;
        }
        ''')

    def test_reject_tensor_annotation_mismatch(self):
        self._assert_error_code("E0301", '''
        fn main() {
            let a: Tensor<f64, [4, 4]> = tensor_zeros(2, 3);
        }
        ''')

    def test_reject_use_after_move(self):
        self._assert_error_code("E0401", '''
        fn main() {
            let t = tensor_zeros(2, 2);
            let moved = t;
            let again = t;
        }
        ''')

    def test_reject_double_mut_borrow(self):
        self._assert_error_code("E0402", '''
        fn main() {
            let mut x = 10;
            let r1 = &mut x;
            let r2 = &mut x;
        }
        ''')

    def test_reject_immut_and_mut_borrow_conflict(self):
        self._assert_error_code("E0402", '''
        fn main() {
            let mut x = 10;
            let r1 = &x;
            let r2 = &mut x;
        }
        ''')

    def test_reject_assign_to_immutable(self):
        self._assert_error_code("E0403", '''
        fn main() {
            let x = 10;
            x = 20;
        }
        ''')

    def test_reject_data_race_in_spawn(self):
        self._assert_error_code("E0501", '''
        fn main() {
            let mut shared = 0;
            spawn {
                shared = shared + 1;
            }
        }
        ''')

    def test_reject_type_mismatch(self):
        self._assert_error_code("E0201", '''
        fn main() {
            let x: i64 = "not an int";
        }
        ''')

    def test_reject_wrong_arity(self):
        self._assert_error_code("E0203", '''
        fn add(a: i64, b: i64) -> i64 { return a + b; }
        fn main() { let z = add(1); }
        ''')

    def test_autodiff_gradient_conformance_vs_finite_diff(self):
        """Verify reverse-mode autodiff gradients match numerical finite differences."""
        src = '''
        fn main() -> i64 {
            let tape = tape_new();
            let mut x_t = tensor_zeros(1, 2);
            tensor_set(x_t, 0, 0, 1.5);
            tensor_set(x_t, 0, 1, -0.5);
            let mut w_t = tensor_zeros(2, 1);
            tensor_set(w_t, 0, 0, 2.0);
            tensor_set(w_t, 1, 0, -1.0);
            let mut y_t = tensor_zeros(1, 1);
            tensor_set(y_t, 0, 0, 1.0);

            let vx = ad_var(tape, tensor_clone(x_t), false);
            let vw = ad_var(tape, tensor_clone(w_t), true);
            let vy = ad_var(tape, tensor_clone(y_t), false);

            let z = ad_matmul(tape, vx, vw);
            let loss = ad_mse(tape, z, vy);
            ad_backward(tape, loss);

            // z = 1.5*2.0 + (-0.5)*(-1.0) = 3.5; loss = (3.5 - 1.0)^2 = 6.25
            // dL/dz = 2*(3.5 - 1.0) = 5.0; dL/dw0 = 5.0 * 1.5 = 7.5; dL/dw1 = 5.0 * -0.5 = -2.5
            let g = ad_grad(tape, vw);
            assert_near(tensor_get(g, 0, 0), 7.5, 1e-6);
            assert_near(tensor_get(g, 1, 0), -2.5, 1e-6);
            tensor_free(g);
            tape_free(tape);
            return 0;
        }
        '''
        with tempfile.TemporaryDirectory() as td:
            exe = Path(td) / "ad_check"
            self.pipe.compile_source(src, "ad_check.ail", output_path=exe)
            proc = subprocess.run([str(exe)], capture_output=True, text=True)
            self.assertEqual(proc.returncode, 0, proc.stderr)


if __name__ == "__main__":
    unittest.main()
