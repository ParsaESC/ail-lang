"""AIL v4.16.0 Dual-Compiler Parity & 20-Task Benchmark Regression Suite."""
from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from ailc.api import LANGUAGE_VERSION

REPO_ROOT = Path(__file__).resolve().parent.parent
AILC_RS = REPO_ROOT / "ailc-rs" / "target" / ("ailc-rs.exe" if os.name == "nt" else "ailc-rs")
APPS_DIR = REPO_ROOT / "apps"


class TestV416DualCompilerParityAndBench(unittest.TestCase):
    def setUp(self) -> None:
        self.assertTrue(AILC_RS.is_file(), f"Missing native binary: {AILC_RS}")

    def test_01_all_3_dogfood_apps_dual_compiler_parity(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            td_p = Path(td)
            for app in ("kv_server", "log_analyzer", "mlp_trainer"):
                app_dir = APPS_DIR / app
                src_file = app_dir / "src" / "main.ail"
                py_bin = td_p / f"py_{app}"
                rs_bin = td_p / f"rs_{app}"

                subprocess.run(
                    [sys.executable, "-m", "ailc.cli", "build", str(src_file), "-o", str(py_bin), "--release"],
                    cwd=str(REPO_ROOT),
                    capture_output=True,
                    text=True,
                    check=True,
                )
                subprocess.run(
                    [str(AILC_RS), "build", "--locked", "--release", str(app_dir), "-o", str(rs_bin)],
                    cwd=str(REPO_ROOT),
                    capture_output=True,
                    text=True,
                    check=True,
                )
                out_py = subprocess.run([str(py_bin), "--self-test"], capture_output=True, text=True, check=True).stdout.strip()
                out_rs = subprocess.run([str(rs_bin), "--self-test"], capture_output=True, text=True, check=True).stdout.strip()
                self.assertEqual(out_py, out_rs, f"Output mismatch for {app}: py={out_py!r} vs rs={out_rs!r}")

    def test_02_three_divergence_fixes_unit_parity(self) -> None:
        # Tests: (1) &mut MapI64 reborrowed via &m into &MapI64, (2) 1-arg & 2-arg assert, (3) bare Tensor + shaped Tensor
        src = (
            "fn read_len(m: &MapI64) -> i64 = m.len();\n"
            "fn touch(m: &mut MapI64) -> i64 {\n"
            "    m.set(\"k\", 7);\n"
            "    return read_len(&m);\n"
            "}\n"
            "fn t_val(t: &Tensor) -> f64 = tensor_get(t, 0, 0);\n"
            "fn main() {\n"
            "    let mut m = map_i64_new();\n"
            "    let n = touch(&mut m);\n"
            "    assert(n == 1);\n"
            "    assert(n == 1, \"expected 1\");\n"
            "    let mut t = tensor_zeros(1, 1);\n"
            "    tensor_set(&mut t, 0, 0, 3.5);\n"
            "    assert(t_val(&t) > 3.0);\n"
            "    println(f\"ok n={n}\");\n"
            "}\n"
        )
        with tempfile.TemporaryDirectory() as td:
            td_p = Path(td)
            f = td_p / "div_test.ail"
            f.write_text(src)
            py_bin = td_p / "py_div"
            rs_bin = td_p / "rs_div"
            subprocess.run([sys.executable, "-m", "ailc.cli", "build", str(f), "-o", str(py_bin)], check=True, capture_output=True)
            subprocess.run([str(AILC_RS), "build", str(f), "-o", str(rs_bin)], check=True, capture_output=True)
            out_py = subprocess.run([str(py_bin)], capture_output=True, text=True, check=True).stdout.strip()
            out_rs = subprocess.run([str(rs_bin)], capture_output=True, text=True, check=True).stdout.strip()
            self.assertEqual(out_py, "ok n=1")
            self.assertEqual(out_rs, "ok n=1")

    def test_03_20_task_benchmark_json_and_eval_doc(self) -> None:
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        bench = json.loads((REPO_ROOT / "benchmarks" / "AGENT_EFFICIENCY.json").read_text())
        self.assertEqual(bench["tasks"]["task_count"], 20)
        self.assertTrue(bench["tasks"]["all_outputs_identical"])
        self.assertLess(len((REPO_ROOT / "AIL_SPEC_MINI.md").read_text()) // 4, 650)
        eval_md = (REPO_ROOT / "audit" / "V416_AGENT_EVAL.md").read_text()
        self.assertIn("20 Tasks", eval_md)
        self.assertIn("Where Python, Rust & C11 Still Win", eval_md)


if __name__ == "__main__":
    unittest.main()
