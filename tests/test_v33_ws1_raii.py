"""
AIL v3.3.0 Workstream 1 Regression Tests:
  - Deterministic RAII / Drop Elaboration (0 leaks, 0 double-frees)
  - Custom Drop hook + recursive droppable struct fields
  - AddressSanitizer + UBSan (-fsanitize=address,undefined) verification
  - Non-Lexical Lifetimes (NLL) borrow expiry
  - Send/Sync thread-safety enforcement in `spawn`
"""
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from ailc.api import CompileError
from ailc.pipeline import CompilerPipeline

REPO_ROOT = Path(__file__).resolve().parent.parent


def _run_ail(source: str) -> subprocess.CompletedProcess:
    with tempfile.TemporaryDirectory() as td:
        bin_path = Path(td) / "prog"
        CompilerPipeline().compile_source(source, filename="test.ail", output_path=bin_path)
        return subprocess.run([str(bin_path)], capture_output=True, text=True, timeout=30)


def _run_ail_asan(source: str) -> subprocess.CompletedProcess:
    """Compile AIL to C and build with -fsanitize=address,undefined to verify 0 leaks / 0 double-frees / 0 UB."""
    res = CompilerPipeline().compile_source(source, filename="asan_test.ail", target="native")
    with tempfile.TemporaryDirectory() as td:
        c_file = os.path.join(td, "out.c")
        bin_file = os.path.join(td, "out_asan")
        Path(c_file).write_bytes(res.artifact.content)
        inc = str(REPO_ROOT / "runtime" / "include")
        rt_c = str(REPO_ROOT / "runtime" / "src" / "ail_runtime.c")
        ai_c = str(REPO_ROOT / "runtime" / "src" / "ail_ai.c")
        cmd = [
            "gcc", "-std=c11", "-O1", "-g",
            "-fsanitize=address,undefined", "-fno-omit-frame-pointer",
            f"-I{inc}", c_file, rt_c, ai_c,
            "-lpthread", "-lm", "-o", bin_file,
        ]
        build = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
        if build.returncode != 0:
            raise AssertionError(f"ASan build failed:\n{build.stderr}")
        env = dict(os.environ)
        env["ASAN_OPTIONS"] = "detect_leaks=1:halt_on_error=1"
        env["UBSAN_OPTIONS"] = "halt_on_error=1:print_stacktrace=1"
        return subprocess.run([bin_file], capture_output=True, text=True, env=env, timeout=30)


class TestWorkstream1RAII(unittest.TestCase):
    def test_raii_zero_leaks_across_scopes_loops_and_early_return(self):
        src = """
        fn make_tensor(n: i64) -> Tensor<f64, [2, 2]> {
            let tmp = tensor_ones(2, 2);
            if n < 0 {
                let early = tensor_zeros(2, 2);
                return early;
            }
            let out = tmp + tensor_ones(2, 2);
            return out;
        }

        fn work() -> i64 {
            let mut total: f64 = 0.0;
            for i in 0..10 {
                let a = tensor_ones(4, 4);
                let b = tensor_ones(4, 4);
                total = total + (a @ b).sum();
                if i == 5 {
                    let v = vec_i64_new();
                    continue;
                }
                if i == 8 {
                    let ar = arena_new(256);
                    break;
                }
            }
            let t = make_tensor(1);
            let t2 = make_tensor(-1);
            let mut m = vec_i64_new();
            vec_i64_push(&mut m, 42);
            let mu = mutex_i64_new(7);
            mutex_i64_add(mu, 3);
            let tp = tape_new();
            let _id = ad_var(tp, t, false);
            return mutex_i64_get(mu) + vec_i64_get(&m, 0) + (t2.sum() as i64);
        }

        fn main() -> i64 {
            alloc_live_reset();
            let res = work();
            let live = alloc_live_count();
            println(res);
            println(live);
            assert_eq(res, 52);
            assert_eq(live, 0);
            return 0;
        }
        """
        r = _run_ail(src)
        self.assertEqual(r.returncode, 0, f"stderr: {r.stderr}\nstdout: {r.stdout}")
        lines = r.stdout.strip().splitlines()
        self.assertEqual(lines, ["52", "0"])

    def test_raii_struct_recursive_fields_and_custom_drop_hook(self):
        src = """
        struct BufferHolder {
            id: i64,
            data: Tensor<f64, [2, 2]>,
            items: VecI64,
        }

        impl BufferHolder {
            fn drop(&mut self) {
                println(self.id);
            }
        }

        fn run_holder() {
            let mut v = vec_i64_new();
            vec_i64_push(&mut v, 99);
            let h = BufferHolder {
                id: 777,
                data: tensor_ones(2, 2),
                items: v,
            };
            let _s = h.data.sum();
        }

        fn main() -> i64 {
            alloc_live_reset();
            run_holder();
            let live = alloc_live_count();
            println(live);
            assert_eq(live, 0);
            return 0;
        }
        """
        r = _run_ail(src)
        self.assertEqual(r.returncode, 0, f"stderr: {r.stderr}\nstdout: {r.stdout}")
        lines = r.stdout.strip().splitlines()
        self.assertEqual(lines, ["777", "0"])

    def test_raii_reassignment_and_explicit_free_no_double_free(self):
        src = """
        fn work() {
            let mut t = tensor_ones(3, 3);
            t = tensor_zeros(3, 3);
            t = t.clone();
            let a = tensor_ones(2, 2);
            tensor_free(&a);
            let mut ar = arena_new(128);
            arena_free(&mut ar);
        }

        fn main() -> i64 {
            alloc_live_reset();
            work();
            let live = alloc_live_count();
            assert_eq(live, 0);
            return 0;
        }
        """
        r = _run_ail(src)
        self.assertEqual(r.returncode, 0, f"stderr: {r.stderr}")

    @unittest.skipUnless(shutil.which("gcc"), "gcc required for ASan/UBSan test")
    def test_asan_ubsan_zero_leaks_and_zero_double_frees(self):
        src = """
        struct Layer {
            w: Tensor<f64, [4, 4]>,
            b: Tensor<f64, [4, 4]>,
        }

        fn run_iters() -> f64 {
            let mut acc: f64 = 0.0;
            let mut i = 0;
            while i < 5 {
                let x = tensor_ones(4, 4);
                let l = Layer {
                    w: tensor_ones(4, 4),
                    b: tensor_zeros(4, 4),
                };
                acc = acc + (x @ l.w).sum();
                i = i + 1;
            }
            return acc;
        }

        fn main() -> i64 {
            let s = run_iters();
            assert_near(s, 320.0, 1e-6);
            return 0;
        }
        """
        r = _run_ail_asan(src)
        self.assertEqual(r.returncode, 0, f"ASan/UBSan failed:\n{r.stderr}")
        self.assertNotIn("AddressSanitizer", r.stderr)
        self.assertNotIn("LeakSanitizer", r.stderr)

    def test_nll_borrow_expires_after_last_use(self):
        src = """
        fn main() -> i64 {
            let mut x = 10;
            let r = &x;
            let y = *r;
            x = 25;
            assert_eq(y, 10);
            assert_eq(x, 25);
            return 0;
        }
        """
        r = _run_ail(src)
        self.assertEqual(r.returncode, 0, f"stderr: {r.stderr}")

    def test_nll_still_rejects_live_borrow_mutation(self):
        src = """
        fn main() -> i64 {
            let mut x = 10;
            let r = &x;
            x = 25;
            let y = *r;
            return y;
        }
        """
        with self.assertRaises(CompileError) as ctx:
            CompilerPipeline().compile_source(src, filename="nll_fail.ail")
        codes = [d.code for d in ctx.exception.diagnostics]
        self.assertIn("E0402", codes)

    def test_send_sync_rejects_non_send_capture_in_spawn(self):
        src = """
        fn main() -> i64 {
            let tp = tape_new();
            spawn {
                let _v = ad_scalar(tp, 0);
            }
            return 0;
        }
        """
        with self.assertRaises(CompileError) as ctx:
            CompilerPipeline().compile_source(src, filename="send_fail.ail")
        codes = [d.code for d in ctx.exception.diagnostics]
        self.assertIn("E0501", codes)


if __name__ == "__main__":
    unittest.main()
