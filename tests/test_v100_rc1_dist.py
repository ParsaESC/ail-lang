"""
AIL v1.0.0-rc1 (Phase 6 — Prompt 19) Distribution, Installers, Public Docs & Version Sync Tests.
"""
from __future__ import annotations

import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
AILC_RS = ROOT / "ailc-rs" / "target" / ("ailc-rs.exe" if os.name == "nt" else "ailc-rs")
GEN_CHECKSUMS = ROOT / "scripts" / "gen_checksums.py"


class TestV100Rc1Distribution(unittest.TestCase):
    def test_ws1_installers_and_homebrew_formula(self):
        """WS1: Verify scripts/install.sh, scripts/install.ps1, and packaging/homebrew/ail.rb."""
        install_sh = ROOT / "scripts" / "install.sh"
        install_ps1 = ROOT / "scripts" / "install.ps1"
        brew_rb = ROOT / "packaging" / "homebrew" / "ail.rb"

        self.assertTrue(install_sh.is_file(), "Missing scripts/install.sh")
        self.assertTrue(install_ps1.is_file(), "Missing scripts/install.ps1")
        self.assertTrue(brew_rb.is_file(), "Missing packaging/homebrew/ail.rb")

        # POSIX syntax check on scripts/install.sh
        syn = subprocess.run(["sh", "-n", str(install_sh)], capture_output=True, text=True)
        self.assertEqual(syn.returncode, 0, f"install.sh syntax error: {syn.stderr}")

        sh_txt = install_sh.read_text(encoding="utf-8")
        for needle in ("AIL_INSTALL_DIR", "--verify-sha256", "--from-source", "AIL_SPEC_MINI.md", "runtime", "stdlib"):
            self.assertIn(needle, sh_txt, f"install.sh missing '{needle}'")

        ps_txt = install_ps1.read_text(encoding="utf-8")
        for needle in ("build.ps1", "LOCALAPPDATA", "-VerifySha256", "-FromSource", "AIL_SPEC_MINI.md", "runtime", "stdlib"):
            self.assertIn(needle, ps_txt, f"install.ps1 missing '{needle}'")

        rb_txt = brew_rb.read_text(encoding="utf-8")
        for needle in ("class Ail < Formula", "ailc-rs/build.sh", "AIL_SPEC_MINI.md", '"runtime"', '"stdlib"'):
            self.assertIn(needle, rb_txt, f"ail.rb missing '{needle}'")
        rb_code = "\n".join(l for l in rb_txt.splitlines() if not l.lstrip().startswith("#"))
        self.assertNotIn("cargo", rb_code.lower(), "Homebrew formula must not invoke cargo")

        # End-to-end install smoke into a temporary prefix (when ailc-rs is already built)
        if AILC_RS.is_file():
            with tempfile.TemporaryDirectory(prefix="ail_inst_smoke_") as td:
                r = subprocess.run(
                    ["sh", str(install_sh), "--prefix", td],
                    cwd=ROOT,
                    capture_output=True,
                    text=True,
                    timeout=30,
                )
                self.assertEqual(r.returncode, 0, f"install.sh failed:\n{r.stdout}\n{r.stderr}")
                self.assertTrue((Path(td) / "bin" / "ailc-rs").is_file())
                self.assertTrue((Path(td) / "share" / "ail" / "runtime" / "src" / "ail_runtime.c").is_file())
                self.assertTrue((Path(td) / "share" / "ail" / "stdlib").is_dir())
                self.assertTrue((Path(td) / "share" / "ail" / "AIL_SPEC_MINI.md").is_file())

    def test_ws2_readme_links_and_public_docs_exist(self):
        """WS2: All markdown doc links referenced from README.md resolve to existing repo files."""
        readme = (ROOT / "README.md").read_text(encoding="utf-8")
        for required in ("AIL_SPEC_MINI.md", "docs/SPEC_1_0.md", "docs/MCP_SETUP.md", "docs/PROJECTS.md", "docs/INTEROP.md", "SECURITY.md", "GAPS.md", "CHANGELOG.md"):
            self.assertIn(required, readme, f"README.md missing reference to {required}")

        links = re.findall(r"\[[^\]]+\]\(([^)]+)\)", readme)
        self.assertGreaterEqual(len(links), 8, "README.md should link all core docs")
        for target in links:
            if target.startswith(("http://", "https://", "mailto:", "#")):
                continue
            rel = target.split("#", 1)[0]
            self.assertTrue((ROOT / rel).exists(), f"Broken README.md link: {target}")

        interop = (ROOT / "docs" / "INTEROP.md").read_text(encoding="utf-8")
        for needle in ('extern "C"', "__ail_fn_", "ctypes", "CDLL"):
            self.assertIn(needle, interop, f"docs/INTEROP.md missing '{needle}'")

        changelog = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
        self.assertIn("1.0.0", changelog)
        self.assertIn("3.1.0", changelog)

    def test_ws3_checksums_deterministic_and_verifiable(self):
        """WS3: scripts/gen_checksums.py produces deterministic sorted SHA256SUMS and verifies cleanly."""
        with tempfile.TemporaryDirectory(prefix="ail_rc1_sums_") as td:
            d = Path(td)
            (d / "z.bin").write_bytes(b"zzz")
            (d / "a.bin").write_bytes(b"aaa")
            s1 = d / "SHA256SUMS.1"
            s2 = d / "SHA256SUMS.2"
            r1 = subprocess.run([sys.executable, "-B", str(GEN_CHECKSUMS), str(d / "z.bin"), str(d / "a.bin"), "-o", str(s1)], capture_output=True, text=True)
            r2 = subprocess.run([sys.executable, "-B", str(GEN_CHECKSUMS), str(d / "a.bin"), str(d / "z.bin"), "-o", str(s2)], capture_output=True, text=True)
            self.assertEqual(r1.returncode, 0, r1.stderr)
            self.assertEqual(r2.returncode, 0, r2.stderr)
            self.assertEqual(s1.read_text(encoding="utf-8"), s2.read_text(encoding="utf-8"))
            rv = subprocess.run([sys.executable, "-B", str(GEN_CHECKSUMS), "--verify", str(s1), "--base-dir", str(d)], capture_output=True, text=True)
            self.assertEqual(rv.returncode, 0, rv.stderr)

    def test_ws3_version_consistency_across_all_surfaces(self):
        """WS3: Version 1.0.0-rc1 matches across Python CLI, AIL_SPEC_MINI.md, GAPS.md, and ailc-rs."""
        from ailc.api import LANGUAGE_VERSION

        self.assertEqual(LANGUAGE_VERSION, "1.0.0")
        mini_first = (ROOT / "AIL_SPEC_MINI.md").read_text(encoding="utf-8").splitlines()[0]
        gaps_first = (ROOT / "GAPS.md").read_text(encoding="utf-8").splitlines()[0]
        self.assertIn(LANGUAGE_VERSION, mini_first)
        self.assertIn(f"v{LANGUAGE_VERSION}", gaps_first)

        env = dict(os.environ)
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        cli = subprocess.run([sys.executable, "-B", "-m", "ailc.cli", "info"], cwd=ROOT, capture_output=True, text=True, env=env)
        self.assertEqual(cli.returncode, 0, cli.stderr)
        self.assertIn(LANGUAGE_VERSION, cli.stdout)

        if AILC_RS.is_file():
            rs = subprocess.run([str(AILC_RS), "--version"], cwd=ROOT, capture_output=True, text=True)
            self.assertEqual(rs.returncode, 0, rs.stderr)
            self.assertIn(LANGUAGE_VERSION, rs.stdout)


if __name__ == "__main__":
    unittest.main()
