"""
AIL v4.19.0 (Phase 5 — Prompt 18) Security Audit, Runtime Overflow Hardening & Checksums Tests.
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
RUNTIME_C = ROOT / "runtime" / "src" / "ail_runtime.c"
RUNTIME_INC = ROOT / "runtime" / "include"
GEN_CHECKSUMS = ROOT / "scripts" / "gen_checksums.py"
TOKEN_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*|[0-9]+|[^\sA-Za-z0-9_]+")


def _bpe_proxy(s: str) -> int:
    return len(TOKEN_RE.findall(s))


class TestV419SecurityAndChecksums(unittest.TestCase):
    def test_ws1_overflow_literal_truncated_under_45_tokens(self):
        """WS1: 200-digit overflowed integer literal must be truncated (<=24 chars) and stay <= 45 tokens."""
        src = "fn main() -> i64 { let x = " + ("9" * 200) + "; return 0; }\n"
        compilers = [
            ("py-ailc", lambda p: [sys.executable, "-B", "-m", "ailc.cli", "check", str(p), "--json", "--compact"]),
        ]
        if AILC_RS.is_file():
            compilers.append(("ailc-rs", lambda p: [str(AILC_RS), "check", "--compact-json", str(p)]))

        with tempfile.TemporaryDirectory(prefix="ail_v419_trunc_") as td:
            p = Path(td) / "huge.ail"
            p.write_text(src, encoding="utf-8")
            for label, cmd_fn in compilers:
                r = subprocess.run(cmd_fn(p), cwd=ROOT, capture_output=True, text=True, timeout=15)
                self.assertEqual(r.returncode, 1, f"{label} expected rc=1: {r.stdout}")
                raw = r.stdout.strip()
                self.assertLessEqual(
                    _bpe_proxy(raw),
                    45,
                    f"{label} huge-literal compact diag exceeded 45 tokens ({_bpe_proxy(raw)}): {raw}",
                )
                payload = json.loads(raw)
                msg = payload["e"][0]["m"]
                self.assertIn("...", msg, f"{label} did not truncate huge literal: {msg}")
                self.assertNotIn("9" * 30, msg, f"{label} echoed un-truncated literal: {msg}")

    def test_ws2_c11_runtime_overflow_guards_under_asan_ubsan(self):
        """WS2: Tensor negative/overflow dims and AilString huge capacity abort cleanly with 0 UB."""
        harness_c = r'''
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <limits.h>
#include <string.h>
#include "ail_runtime.h"

int main(int argc, char **argv) {
    if (argc < 2) return 99;
    const char *mode = argv[1];
    if (strcmp(mode, "tensor_neg") == 0) {
        AilTensor t = ail_tensor_zeros(-1, 4);
        ail_tensor_free(&t);
    } else if (strcmp(mode, "tensor_ovf") == 0) {
        AilTensor t = ail_tensor_zeros(INT64_MAX, 2);
        ail_tensor_free(&t);
    } else if (strcmp(mode, "tensor_fill_ovf") == 0) {
        AilTensor t = ail_tensor_fill(1LL << 32, 1LL << 32, 1.0);
        ail_tensor_free(&t);
    } else if (strcmp(mode, "str_cap_ovf") == 0) {
        AilString s = ail_string_with_capacity(INT64_MAX);
        ail_string_free(&s);
    } else if (strcmp(mode, "str_cap_neg") == 0) {
        AilString s = ail_string_with_capacity(-10);
        ail_string_free(&s);
    } else if (strcmp(mode, "ok_path") == 0) {
        AilTensor t = ail_tensor_zeros(2, 3);
        AilString s = ail_string_with_capacity(64);
        (void)s;
        ail_string_free(&s);
        ail_tensor_free(&t);
        printf("OK\n");
    }
    return 0;
}
'''
        with tempfile.TemporaryDirectory(prefix="ail_v419_rt_") as td:
            c_path = Path(td) / "sec_harness.c"
            bin_path = Path(td) / "sec_harness"
            c_path.write_text(harness_c, encoding="utf-8")
            cc = subprocess.run(
                [
                    "gcc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-Wno-unknown-pragmas",
                    "-O1", "-g", "-fsanitize=address,undefined",
                    f"-I{RUNTIME_INC}", str(c_path), str(RUNTIME_C),
                    "-o", str(bin_path), "-lm", "-lpthread",
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(cc.returncode, 0, f"gcc failed:\n{cc.stderr}")

            env = dict(os.environ)
            env["ASAN_OPTIONS"] = "detect_leaks=1:halt_on_error=1"
            env["UBSAN_OPTIONS"] = "halt_on_error=1:print_stacktrace=1"

            # Valid path passes with 0 leaks / 0 UB
            r_ok = subprocess.run([str(bin_path), "ok_path"], capture_output=True, text=True, env=env)
            self.assertEqual(r_ok.returncode, 0, r_ok.stderr)
            self.assertEqual(r_ok.stdout.strip(), "OK")

            # All 5 hostile overflow/negative cases must abort cleanly via ail_panic (NOT UBSan/ASan)
            for mode, expected_msg in [
                ("tensor_neg", "tensor negative dimension"),
                ("tensor_ovf", "tensor size overflow"),
                ("tensor_fill_ovf", "tensor size overflow"),
                ("str_cap_ovf", "AilString capacity overflow"),
                ("str_cap_neg", "AilString capacity overflow"),
            ]:
                r = subprocess.run([str(bin_path), mode], capture_output=True, text=True, env=env)
                self.assertNotEqual(r.returncode, 0, f"{mode} did not abort!")
                self.assertIn(expected_msg, r.stderr, f"{mode} stderr={r.stderr}")
                self.assertNotIn("runtime error:", r.stderr, f"{mode} triggered UBSan: {r.stderr}")
                self.assertNotIn("AddressSanitizer", r.stderr, f"{mode} triggered ASan: {r.stderr}")

    def test_ws2_ailc_pkg_path_traversal_and_name_rejection(self):
        """WS2: ailc-pkg rejects invalid package.name, build.entry '..' escapes, and '../../' dep escapes."""
        if not AILC_RS.is_file():
            self.skipTest("ailc-rs binary not built")
        bad_manifests = [
            ("bad_name", '[package]\nname = "../evil"\nversion = "0.1.0"\n\n[build]\nentry = "src/main.ail"\n'),
            ("entry_escape", '[package]\nname = "okapp"\nversion = "0.1.0"\n\n[build]\nentry = "../escape.ail"\n'),
            ("dep_multi_escape", '[package]\nname = "okapp"\nversion = "0.1.0"\n\n[dependencies]\ne = { path = "../../etc" }\n\n[build]\nentry = "src/main.ail"\n'),
            ("dep_abs", '[package]\nname = "okapp"\nversion = "0.1.0"\n\n[dependencies]\ne = { path = "/etc" }\n\n[build]\nentry = "src/main.ail"\n'),
        ]
        with tempfile.TemporaryDirectory(prefix="ail_v419_pkg_") as td:
            for name, toml in bad_manifests:
                d = Path(td) / name
                (d / "src").mkdir(parents=True)
                (d / "src" / "main.ail").write_text("fn main() -> i64 { return 0; }\n", encoding="utf-8")
                (d / "ail.toml").write_text(toml, encoding="utf-8")
                r = subprocess.run([str(AILC_RS), "lock", str(d)], capture_output=True, text=True, timeout=10)
                self.assertEqual(r.returncode, 1, f"{name} was not rejected: {r.stdout} {r.stderr}")
                payload = json.loads(r.stdout)
                self.assertFalse(payload["ok"], payload)

    def test_ws3_security_md_and_deterministic_checksums(self):
        """WS3: SECURITY.md documents threat model & proc_run warning; gen_checksums.py is deterministic."""
        sec = (ROOT / "SECURITY.md").read_text(encoding="utf-8")
        for needle in ("Supported Versions", "Reporting a Vulnerability", "proc_run", "std::json", "std::net", "sandboxing"):
            self.assertIn(needle.lower(), sec.lower(), f"SECURITY.md missing '{needle}'")

        with tempfile.TemporaryDirectory(prefix="ail_v419_sums_") as td:
            d = Path(td)
            (d / "b.txt").write_text("beta\n", encoding="utf-8")
            (d / "a.txt").write_text("alpha\n", encoding="utf-8")
            sums = d / "SHA256SUMS"
            r1 = subprocess.run(
                [sys.executable, "-B", str(GEN_CHECKSUMS), str(d / "b.txt"), str(d / "a.txt"), "-o", str(sums)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(r1.returncode, 0, r1.stderr)
            lines = sums.read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(lines), 2)
            # Sorted deterministically: a.txt before b.txt
            self.assertTrue(lines[0].endswith("  a.txt"), lines)
            self.assertTrue(lines[1].endswith("  b.txt"), lines)
            # Verify round-trip passes
            rv = subprocess.run(
                [sys.executable, "-B", str(GEN_CHECKSUMS), "--verify", str(sums), "--base-dir", str(d)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(rv.returncode, 0, rv.stderr)
            self.assertIn("OK (2 verified)", rv.stdout)


if __name__ == "__main__":
    unittest.main()
