"""AIL v4.15.0 End-to-End Dogfood Apps Verification Suite (`apps/kv_server`, `apps/log_analyzer`, `apps/mlp_trainer`)."""
from __future__ import annotations

import json
import os
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from ailc.api import LANGUAGE_VERSION

REPO_ROOT = Path(__file__).resolve().parent.parent
AILC_RS = REPO_ROOT / "ailc-rs" / "target" / ("ailc-rs.exe" if os.name == "nt" else "ailc-rs")
APPS_DIR = REPO_ROOT / "apps"


def _build_and_run_asan(app_dir: Path, tmp_dir: Path, name: str) -> tuple[dict, float]:
    out_bin = tmp_dir / f"{name}_asan"
    env = os.environ.copy()
    env["AIL_CC_FLAGS"] = "-fsanitize=address,undefined -fno-omit-frame-pointer"
    subprocess.run(
        [str(AILC_RS), "build", "--locked", str(app_dir), "-o", str(out_bin)],
        env=env,
        capture_output=True,
        text=True,
        check=True,
    )
    run_env = os.environ.copy()
    run_env["ASAN_OPTIONS"] = "detect_leaks=1"
    t0 = time.perf_counter()
    res = subprocess.run(
        [str(out_bin), "--self-test"],
        env=run_env,
        capture_output=True,
        text=True,
        check=True,
    )
    dt_ms = (time.perf_counter() - t0) * 1000.0
    return json.loads(res.stdout.strip()), dt_ms


class TestV415DogfoodApps(unittest.TestCase):
    def setUp(self) -> None:
        self.assertTrue(AILC_RS.is_file(), f"Missing native binary: {AILC_RS}")

    def test_01_kv_server_locked_asan_selftest(self) -> None:
        app_dir = APPS_DIR / "kv_server"
        self.assertTrue((app_dir / "ail.toml").is_file())
        self.assertTrue((app_dir / "ail.lock").is_file())
        with tempfile.TemporaryDirectory() as td:
            data, _ = _build_and_run_asan(app_dir, Path(td), "kv_server")
            self.assertTrue(data["ok"])
            self.assertEqual(data["app"], "kv_server")
            self.assertTrue(data["port_ephemeral"])
            self.assertEqual(data["alpha"], 100)
            self.assertEqual(data["beta"], 250)
            self.assertEqual(data["ops"], 9)

    def test_02_log_analyzer_locked_asan_selftest(self) -> None:
        app_dir = APPS_DIR / "log_analyzer"
        self.assertTrue((app_dir / "ail.toml").is_file())
        self.assertTrue((app_dir / "ail.lock").is_file())
        with tempfile.TemporaryDirectory() as td:
            data, _ = _build_and_run_asan(app_dir, Path(td), "log_analyzer")
            self.assertTrue(data["ok"])
            self.assertEqual(data["app"], "log_analyzer")
            self.assertEqual(data["total"], 10)
            self.assertEqual(data["valid"], 8)
            self.assertEqual(data["malformed"], 2)
            self.assertEqual(data["info"], 4)
            self.assertEqual(data["warn"], 2)
            self.assertEqual(data["error"], 2)
            self.assertEqual(data["mean_ms"], 112)
            self.assertEqual(data["slow_count"], 4)
            self.assertEqual(data["slow_sum"], 790)

    def test_03_mlp_trainer_locked_asan_selftest(self) -> None:
        app_dir = APPS_DIR / "mlp_trainer"
        self.assertTrue((app_dir / "ail.toml").is_file())
        self.assertTrue((app_dir / "ail.lock").is_file())
        with tempfile.TemporaryDirectory() as td:
            data, _ = _build_and_run_asan(app_dir, Path(td), "mlp_trainer")
            self.assertTrue(data["ok"])
            self.assertEqual(data["app"], "mlp_trainer")
            self.assertEqual(data["steps"], 40)
            self.assertLess(data["loss_final"], data["loss_init"] * 0.5)
            self.assertLess(data["fd_max_err"], 1e-5)

    def test_04_str_split_lines_regression_asan(self) -> None:
        src = (
            'fn main() {\n'
            '    let a = str_split_lines("one\\ntwo\\r\\nthree\\n");\n'
            '    assert_eq(a.len(), 3);\n'
            '    assert(str_eq(a.get(0), "one"));\n'
            '    assert(str_eq(a.get(1), "two"));\n'
            '    assert(str_eq(a.get(2), "three"));\n'
            '    let e = str_split_lines("");\n'
            '    assert_eq(e.len(), 0);\n'
            '    println("split_ok");\n'
            '}\n'
        )
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "split_test.ail"
            p.write_text(src)
            out_bin = Path(td) / "split_test"
            env = os.environ.copy()
            env["AIL_CC_FLAGS"] = "-fsanitize=address,undefined -fno-omit-frame-pointer"
            subprocess.run([str(AILC_RS), "build", str(p), "-o", str(out_bin)], env=env, check=True, capture_output=True)
            run_env = os.environ.copy()
            run_env["ASAN_OPTIONS"] = "detect_leaks=1"
            res = subprocess.run([str(out_bin)], env=run_env, check=True, capture_output=True, text=True)
            self.assertEqual(res.stdout.strip(), "split_ok")

    def test_05_version_spec_and_friction_log(self) -> None:
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        spec = (REPO_ROOT / "AIL_SPEC_MINI.md").read_text()
        self.assertLess(len(spec) // 4, 650)
        friction = (REPO_ROOT / "audit" / "V415_FRICTION.md").read_text()
        self.assertIn("str_split_lines", friction)


if __name__ == "__main__":
    unittest.main()
