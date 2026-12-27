"""
AIL v4.18.0 (Phase 5 — Prompt 17) Integer-Literal Overflow, Multi-OS CI Matrix & Release Gate Tests.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
AILC_RS = ROOT / "ailc-rs" / "target" / ("ailc-rs.exe" if os.name == "nt" else "ailc-rs")
VERIFY_SCRIPT = ROOT / "scripts" / "verify_release.py"


class TestV418CiAndOverflow(unittest.TestCase):
    def test_ws1_i64_literal_overflow_both_compilers(self):
        """WS1: i64 max/min boundaries valid; i64::MAX+1, i64::MIN-1, and 200-digit literal rejected cleanly."""
        cases = [
            ("i64_max_valid", "fn main() -> i64 { let x: i64 = 9223372036854775807; return 0; }\n", 0),
            ("i64_min_valid", "fn main() -> i64 { let x: i64 = -9223372036854775808; return 0; }\n", 0),
            ("i64_max_plus_1", "fn main() -> i64 { let x: i64 = 9223372036854775808; return 0; }\n", 1),
            ("i64_min_minus_1", "fn main() -> i64 { let x: i64 = -9223372036854775809; return 0; }\n", 1),
            ("huge_200_digits", "fn main() -> i64 { let x = " + ("9" * 200) + "; return 0; }\n", 1),
            ("huge_hex_overflow", "fn main() -> i64 { let x = 0x8000000000000000; return 0; }\n", 1),
        ]
        compilers = [
            ("py-ailc", lambda p: [sys.executable, "-m", "ailc.cli", "check", str(p), "--json", "--compact"]),
        ]
        if AILC_RS.is_file():
            compilers.append(("ailc-rs", lambda p: [str(AILC_RS), "check", "--compact-json", str(p)]))

        with tempfile.TemporaryDirectory(prefix="ail_v418_ovf_") as td:
            for name, src, expected_rc in cases:
                p = Path(td) / f"{name}.ail"
                p.write_text(src, encoding="utf-8")
                for label, cmd_fn in compilers:
                    r = subprocess.run(cmd_fn(p), cwd=ROOT, capture_output=True, text=True, timeout=15)
                    self.assertEqual(
                        r.returncode,
                        expected_rc,
                        f"{label} {name}: expected rc={expected_rc}, got {r.returncode}\nstdout={r.stdout}\nstderr={r.stderr}",
                    )
                    payload = json.loads(r.stdout)
                    if expected_rc == 0:
                        self.assertTrue(payload["ok"], f"{label} {name}: {payload}")
                    else:
                        self.assertFalse(payload["ok"], f"{label} {name}: {payload}")
                        self.assertIn(payload["e"][0]["c"], ("E0002", "E0201"), payload)
                        self.assertIn("overflow", payload["e"][0]["m"].lower(), payload)

    def test_ws2_multi_os_ci_matrix_and_build_ps1(self):
        """WS2: Verify .github/workflows/ci.yml covers Ubuntu/Windows/macOS and build.ps1 mirrors build.sh."""
        ci_txt = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        for needle in (
            "ubuntu-latest",
            "windows-latest",
            "macos-latest",
            "./ailc-rs/build.sh",
            "ailc-rs/build.ps1",
            "-fsanitize=address,undefined",
            "-std=c11 -Wall -Wextra -Werror",
            "kv_server",
            "log_analyzer",
            "mlp_trainer",
            "net_tcp_listen",
            "scripts/verify_release.py",
        ):
            self.assertIn(needle, ci_txt, f"ci.yml missing '{needle}'")

        sh_txt = (ROOT / "ailc-rs" / "build.sh").read_text(encoding="utf-8")
        ps_txt = (ROOT / "ailc-rs" / "build.ps1").read_text(encoding="utf-8")
        self.assertNotIn("cargo", sh_txt.lower())
        ps_code = "\n".join(l for l in ps_txt.splitlines() if not l.lstrip().startswith("#"))
        self.assertNotIn("cargo", ps_code.lower())
        self.assertIn("target/ailc-rs.exe", ps_txt)

        sh_crates = re.findall(r"--crate-name=(\w+)", sh_txt)
        ps_crates = re.findall(r"--crate-name=(\w+)", ps_txt)
        self.assertEqual(sh_crates, ps_crates, "build.ps1 crate list must mirror build.sh 1:1")

    def test_ws3_verify_release_script_checks(self):
        """WS3: scripts/verify_release.py reports valid spec_mini, version_sync, apps_compile, and test count."""
        env = dict(os.environ)
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        r = subprocess.run(
            [sys.executable, str(VERIFY_SCRIPT), "--allow-ailc-rs-target", "--skip-tests", "--json"],
            cwd=ROOT,
            capture_output=True,
            text=True,
            env=env,
            timeout=60,
        )
        rep = json.loads(r.stdout)
        self.assertTrue(rep["spec_mini"]["ok"], rep["spec_mini"])
        self.assertLess(rep["spec_mini"]["chars_div_4"], 650.0, rep["spec_mini"])
        self.assertTrue(rep["versions"]["ok"], rep["versions"])
        self.assertTrue(rep["apps"]["ok"], rep["apps"])
        self.assertGreaterEqual(rep["tests"]["discovered"], 250, rep["tests"])


if __name__ == "__main__":
    unittest.main()
