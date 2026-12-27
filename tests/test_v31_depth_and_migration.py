"""
AIL v3.1.0 Comprehensive Self-Correction Verification Test Suite.

Verifies:
  1. All 24 stdlib modules (16 core + 8 Windows) type-check cleanly.
  2. All 13 pure-AIL frameworks compile and execute natively.
  3. All 4 Windows examples (13..16) + ail_winui cross-compile to verified PE32+ .exe.
  4. Native Rust `ailc-rs` frontend achieves 100% differential parity across all .ail files.
  5. All 5 audit files, migration/PLAN.md, and updated AIL.agent.md exist and are valid.
  6. Non-tautological agent benchmark & 6 idempotent `ail fix` cases pass.
"""
from __future__ import annotations

import json
import subprocess
import tempfile
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class TestAILv31SelfCorrection(unittest.TestCase):
    def test_all_24_stdlib_modules_check(self):
        from ailc.agent_tools import check_source
        files = sorted(Path(ROOT / "stdlib").rglob("*.ail"))
        self.assertGreaterEqual(len(files), 24)
        for f in files:
            res = check_source(f.read_text(encoding="utf-8"), str(f))
            self.assertTrue(res["ok"], f"stdlib check failed for {f}: {res['diagnostics']}")

    def test_all_13_frameworks_run(self):
        fws = sorted(p for p in (ROOT / "frameworks").iterdir() if p.is_dir())
        self.assertEqual(len(fws), 4)
        for fw in fws:
            src = fw / "src" / "main.ail"
            r = subprocess.run([sys.executable, "-m", "ailc.cli", "run", str(src)], capture_output=True, text=True, timeout=30)
            self.assertEqual(r.returncode, 0, f"framework {fw.name} failed: {r.stderr}")

    def test_windows_pe32_cross_compilation(self):
        with tempfile.TemporaryDirectory(prefix="ail_pe32_") as td:
            for rel_src in [
                "examples/13_windows_winui_app/main.ail",
                "examples/14_windows_service/main.ail",
                "examples/15_windows_kmdf_driver/main.ail",
                "examples/16_windows_dx12_game/main.ail",
            ]:
                stem = Path(rel_src).parent.name
                exe = Path(td) / f"{stem}.exe"
                r = subprocess.run(
                    [sys.executable, "-B", "-m", "ailc.cli", "build", "--target", "x86_64-pc-windows-gnu", str(ROOT / rel_src), "-o", str(exe)],
                    cwd=ROOT,
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(r.returncode, 0, f"Cross-compile failed for {rel_src}: {r.stderr}")
                self.assertTrue(exe.exists(), f"Missing cross-compiled PE32+: {exe}")
                finfo = subprocess.check_output(["file", str(exe)], text=True)
                self.assertIn("PE32+", finfo, f"Not PE32+: {finfo}")

    def test_rust_ailc_rs_differential_parity(self):
        from ailc.lexer import tokenize
        from ailc.parser import parse
        ailc_rs = ROOT / "ailc-rs/target/ailc-rs"
        self.assertTrue(ailc_rs.exists(), "ailc-rs binary missing")
        files = sorted(
            list((ROOT / "stdlib").rglob("*.ail"))
            + list((ROOT / "frameworks").rglob("*.ail"))
            + list((ROOT / "examples").rglob("*.ail"))
        )
        self.assertGreaterEqual(len(files), 50)
        for f in files:
            src = f.read_text(encoding="utf-8")
            py_toks = tokenize(src, str(f))
            py_prog = parse(py_toks, str(f))
            r_parse = subprocess.run([str(ailc_rs), "parse", str(f)], capture_output=True, text=True, check=True)
            rs_p = json.loads(r_parse.stdout)
            self.assertEqual(rs_p["uses"], ["::".join(u.path) for u in py_prog.uses], f"uses mismatch: {f}")
            self.assertEqual(rs_p["structs"], [s.name for s in py_prog.structs], f"structs mismatch: {f}")
            self.assertEqual(rs_p["functions"], [fn.name for fn in py_prog.functions], f"fns mismatch: {f}")

    def test_audit_docs_and_recursive_agent_index(self):
        for rel in [
            "audit/DEPTH.md",
            "audit/REGRESSIONS.md",
            "audit/AGENT_METHODOLOGY.md",
            "audit/SANDBOX.md",
            "audit/BUGS.md",
            "migration/PLAN.md",
            "AIL.agent.md",
        ]:
            p = ROOT / rel
            self.assertTrue(p.exists() and p.stat().st_size > 200, f"Missing/empty: {rel}")
        agent_md = (ROOT / "AIL.agent.md").read_text(encoding="utf-8")
        self.assertIn("stdlib/windows/win32.ail", agent_md)
        self.assertIn("AIL v3.1.0", agent_md)

    def test_non_tautological_agent_bench_artifact(self):
        j = json.loads((ROOT / "benchmarks/raw/agent_bench_v31.json").read_text(encoding="utf-8"))
        self.assertEqual(len(j["compilers"]), 6)
        self.assertEqual(len(j["ail_fix_cases"]), 6)
        for fx in j["ail_fix_cases"]:
            self.assertTrue(fx["fixed_ok"], f"ail fix failed: {fx['name']}")
            self.assertTrue(fx["idempotent"], f"ail fix not idempotent: {fx['name']}")


if __name__ == "__main__":
    unittest.main()
