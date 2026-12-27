"""Integration tests compiling and running all 11 end-to-end examples."""
import subprocess
import sys
import time
import unittest
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
AIL_CMD = [sys.executable, "-m", "ailc.cli"]


class TestAllExamples(unittest.TestCase):
    def _run(self, cmd, cwd=ROOT):
        res = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=30)
        self.assertEqual(res.returncode, 0, f"Command {cmd} failed:\nSTDOUT:\n{res.stdout}\nSTDERR:\n{res.stderr}")
        return res.stdout

    def test_01_hello_world(self):
        out = self._run([*AIL_CMD, "run", "examples/01_hello_world/main.ail"])
        self.assertIn("Hello, AIL!", out)

    def test_02_cli_tool(self):
        out = self._run([*AIL_CMD, "run", "examples/02_cli_tool/main.ail", "--", "examples/01_hello_world/main.ail"])
        self.assertIn("lines:", out)
        self.assertIn("words:", out)

    def test_03_async_web_server(self):
        exe = ROOT / "examples/03_async_web_server/target/server"
        self._run([*AIL_CMD, "build", "examples/03_async_web_server/main.ail", "-o", str(exe)])
        proc = subprocess.Popen([str(exe)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            time.sleep(0.25)
            bodies = []
            for path in ["/", "/health", "/version", "/health", "/"]:
                with urllib.request.urlopen(f"http://127.0.0.1:18080{path}", timeout=3) as r:
                    bodies.append(r.read().decode())
            self.assertEqual(bodies[1].upper(), "OK")
            self.assertEqual(bodies[2], "AIL-HTTP/1.0.0")
        finally:
            proc.wait(timeout=5)
            self.assertEqual(proc.returncode, 0)

    def test_04_systems_program(self):
        out = self._run([*AIL_CMD, "run", "examples/04_systems_program/main.ail"])
        self.assertIn("mutex_total: 2000", out)

    def test_05_generic_library(self):
        out = self._run([*AIL_CMD, "run", "examples/05_generic_library/main.ail"])
        self.assertIn("Vec2 { x: 3.000000, y: 4.000000 }", out)

    def test_06_mlp_autodiff(self):
        out = self._run([*AIL_CMD, "run", "--release", "examples/06_mlp_autodiff/main.ail"])
        self.assertIn("final loss:", out)

    def test_07_gpu_kernel(self):
        out = self._run([*AIL_CMD, "run", "examples/07_gpu_kernel/main.ail"])
        self.assertIn("3328.000000", out)
        cu = ROOT / "examples/07_gpu_kernel/target/saxpy.cu"
        self._run([*AIL_CMD, "build", "--target", "cuda", "examples/07_gpu_kernel/main.ail", "-o", str(cu)])
        self.assertIn("__global__ void saxpy_kernel", cu.read_text(encoding="utf-8"))

    def test_08_python_numpy_interop(self):
        so = ROOT / "examples/08_python_numpy_interop/target/ail_dot.so"
        self._run([*AIL_CMD, "build", "--shared", "--release", "examples/08_python_numpy_interop/ail_dot.ail", "-o", str(so)])
        out = self._run(["python3", "examples/08_python_numpy_interop/run_from_python.py"])
        self.assertIn("AIL dot:", out)
        out2 = self._run([*AIL_CMD, "run", "examples/08_python_numpy_interop/call_python.ail"])
        self.assertIn("10.000000", out2)

    def test_09_c_libc_interop(self):
        exe = ROOT / "examples/09_c_libc_interop/target/c_interop"
        self._run([*AIL_CMD, "build", "examples/09_c_libc_interop/main.ail", "--link-c", "examples/09_c_libc_interop/helper.c", "-o", str(exe)])
        out = self._run([str(exe)])
        self.assertIn("gcd(1071, 462) = 21", out)

    def test_10_wasm_target(self):
        wasm = ROOT / "examples/10_wasm_target/target/math.wasm"
        self._run([*AIL_CMD, "build", "--target", "wasm", "examples/10_wasm_target/math.ail", "-o", str(wasm)])
        out = self._run(["node", "examples/10_wasm_target/run_wasm.js"])
        self.assertIn("WASM fib(20) = 6765", out)

    def test_11_onnx_interop(self):
        so = ROOT / "examples/11_onnx_interop/target/linear_model.so"
        self._run([*AIL_CMD, "build", "--shared", "--release", "examples/11_onnx_interop/linear_model.ail", "-o", str(so)])
        out = self._run(["python3", "examples/11_onnx_interop/verify_onnx.py"])
        self.assertIn("ONNX Runtime sum:", out)


if __name__ == "__main__":
    unittest.main()
