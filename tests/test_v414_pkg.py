"""AIL v4.14.0 End-to-End Package Manager (`ailc-pkg`: init, ail.toml, ail.lock, --locked) Tests."""
from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

from ailc.api import LANGUAGE_VERSION

REPO_ROOT = Path(__file__).resolve().parent.parent
AILC_RS = REPO_ROOT / "ailc-rs" / "target" / ("ailc-rs.exe" if os.name == "nt" else "ailc-rs")


class TestV414PkgManager(unittest.TestCase):
    def setUp(self) -> None:
        self.assertTrue(AILC_RS.is_file(), f"Missing native binary: {AILC_RS}")

    def test_01_init_cli_and_lib_templates_and_refuse_nonempty(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)

            # CLI template
            cli_dir = root / "demo_cli"
            res = subprocess.run(
                [str(AILC_RS), "init", str(cli_dir), "--template", "cli"],
                capture_output=True, text=True, check=True,
            )
            data = json.loads(res.stdout)
            self.assertTrue(data["ok"])
            self.assertEqual(data["template"], "cli")
            self.assertTrue((cli_dir / "ail.toml").is_file())
            self.assertTrue((cli_dir / "src" / "main.ail").is_file())
            self.assertTrue((cli_dir / "tests" / "basic.ail").is_file())
            self.assertTrue((cli_dir / ".gitignore").is_file())

            # Refusal on existing non-empty directory (exit 1)
            refuse = subprocess.run(
                [str(AILC_RS), "init", str(cli_dir), "--template", "cli"],
                capture_output=True, text=True,
            )
            self.assertEqual(refuse.returncode, 1)
            ref_data = json.loads(refuse.stdout)
            self.assertFalse(ref_data["ok"])
            self.assertEqual(ref_data["e"][0]["c"], "E0501")

            # Workspace-aware run with zero file args from inside cli_dir
            run_cli = subprocess.run(
                [str(AILC_RS), "run"],
                cwd=str(cli_dir),
                capture_output=True, text=True, check=True,
            )
            self.assertIn("Hello from demo_cli! count=42", run_cli.stdout)

            # Lib template
            lib_dir = root / "demo_lib"
            res_lib = subprocess.run(
                [str(AILC_RS), "init", str(lib_dir), "--template", "lib"],
                capture_output=True, text=True, check=True,
            )
            self.assertTrue(json.loads(res_lib.stdout)["ok"])
            self.assertTrue((lib_dir / "src" / "lib.ail").is_file())
            chk_lib = subprocess.run(
                [str(AILC_RS), "check"],
                cwd=str(lib_dir),
                capture_output=True, text=True, check=True,
            )
            self.assertTrue(json.loads(chk_lib.stdout)["ok"])

    def test_02_malformed_ail_toml_rejected_cleanly(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            bad_dir = Path(td) / "bad_proj"
            bad_dir.mkdir()
            (bad_dir / "ail.toml").write_text("[unknown_section]\nfoo = 123\n")
            res = subprocess.run(
                [str(AILC_RS), "check"],
                cwd=str(bad_dir),
                capture_output=True, text=True,
            )
            self.assertEqual(res.returncode, 1)
            data = json.loads(res.stdout)
            self.assertFalse(data["ok"])
            self.assertEqual(data["e"][0]["c"], "E0501")

    def test_03_local_path_deps_check_build_run_asan_and_locked(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            dep_dir = root / "math_dep"
            app_dir = root / "calc_app"

            # Create local path dependency
            subprocess.run(
                [str(AILC_RS), "init", str(dep_dir), "--template", "lib"],
                check=True, capture_output=True, text=True,
            )
            (dep_dir / "src" / "math_dep.ail").write_text(
                "pub fn mul_add(a: i64, b: i64, c: i64) -> i64 = a * b + c;\n"
            )

            # Create app depending on ../math_dep
            subprocess.run(
                [str(AILC_RS), "init", str(app_dir), "--template", "cli"],
                check=True, capture_output=True, text=True,
            )
            (app_dir / "ail.toml").write_text(
                '[package]\nname = "calc_app"\nversion = "0.1.0"\nedition = "2024"\n\n'
                '[dependencies]\nmath_dep = { path = "../math_dep", version = "0.1.0" }\n\n'
                '[build]\nentry = "src/main.ail"\nrelease = false\n'
            )
            (app_dir / "src" / "main.ail").write_text(
                'use math_dep;\n\n'
                'fn main() {\n'
                '    let mut v = vec_i64_new();\n'
                '    v.push(mul_add(6, 7, 0));\n'
                '    println(f"ans={v.get(0)}");\n'
                '}\n'
            )

            # 1. Workspace check with no file args
            chk = subprocess.run(
                [str(AILC_RS), "check"],
                cwd=str(app_dir), capture_output=True, text=True, check=True,
            )
            self.assertTrue(json.loads(chk.stdout)["ok"])

            # 2. Deterministic ail.lock generation (byte-for-byte identical across 2 runs)
            subprocess.run([str(AILC_RS), "lock"], cwd=str(app_dir), check=True, capture_output=True)
            lock1 = (app_dir / "ail.lock").read_bytes()
            subprocess.run([str(AILC_RS), "lock"], cwd=str(app_dir), check=True, capture_output=True)
            lock2 = (app_dir / "ail.lock").read_bytes()
            self.assertEqual(lock1, lock2)
            lock_text = lock1.decode("utf-8")
            self.assertIn('name = "calc_app"', lock_text)
            self.assertIn('name = "math_dep"', lock_text)

            # 3. --locked passes on check, build (with ASan/UBSan), and run
            subprocess.run(
                [str(AILC_RS), "check", "--locked"],
                cwd=str(app_dir), check=True, capture_output=True,
            )
            run_out = subprocess.run(
                [str(AILC_RS), "run", "--locked"],
                cwd=str(app_dir), check=True, capture_output=True, text=True,
            )
            self.assertEqual(run_out.stdout.strip(), "ans=42")

            # Build with strict C11 + ASan/LSan/UBSan
            out_bin = app_dir / "calc_asan"
            env = os.environ.copy()
            env["AIL_CC_FLAGS"] = "-fsanitize=address,undefined -fno-omit-frame-pointer"
            subprocess.run(
                [str(AILC_RS), "build", "--locked", "-o", str(out_bin)],
                cwd=str(app_dir), env=env, check=True, capture_output=True, text=True,
            )
            asan_run = subprocess.run(
                [str(out_bin)], capture_output=True, text=True, check=True,
            )
            self.assertEqual(asan_run.stdout.strip(), "ans=42")

            # 4. Tamper with dependency file -> --locked MUST fail loudly with exit 1
            (dep_dir / "src" / "math_dep.ail").write_text(
                "pub fn mul_add(a: i64, b: i64, c: i64) -> i64 = a * b + c + 1;\n"
            )
            tampered = subprocess.run(
                [str(AILC_RS), "check", "--locked"],
                cwd=str(app_dir), capture_output=True, text=True,
            )
            self.assertEqual(tampered.returncode, 1)
            t_data = json.loads(tampered.stdout)
            self.assertFalse(t_data["ok"])
            self.assertIn("ail.lock", t_data["e"][0]["m"])

            # 5. MCP ail_check works directly on project root directory
            mcp_req = (
                '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}\n'
                + json.dumps({
                    "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                    "params": {"name": "ail_check", "arguments": {"path": str(app_dir)}},
                }) + "\n"
            )
            mcp_res = subprocess.run(
                [str(AILC_RS), "mcp"],
                input=mcp_req, capture_output=True, text=True, check=True,
            )
            lines = [json.loads(ln) for ln in mcp_res.stdout.strip().splitlines()]
            self.assertTrue(json.loads(lines[1]["result"]["content"][0]["text"])["ok"])

    def test_04_version_and_docs(self) -> None:
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        docs = (REPO_ROOT / "docs" / "PROJECTS.md").read_text()
        self.assertIn("ail.toml", docs)
        self.assertIn("ail.lock", docs)
        self.assertIn("--locked", docs)


if __name__ == "__main__":
    unittest.main()
