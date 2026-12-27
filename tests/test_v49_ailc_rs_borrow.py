"""AIL v4.9.0 Tests: ailc-rs Ownership, Move, NLL Borrow, Send/Sync & Native Auto-Fixer Differential Parity."""
from __future__ import annotations

import glob
import json
import os
import statistics
import subprocess
import sys
import tempfile
import time
import unittest

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if REPO_ROOT not in sys.path:
    sys.path.insert(0, REPO_ROOT)

from ailc.api import LANGUAGE_VERSION
from benchmarks.run_agent_efficiency import count_tokens

AILC_RS = os.path.join(REPO_ROOT, "ailc-rs", "target", "ailc-rs")


def _run_ailc_rs(args: list[str]) -> subprocess.CompletedProcess:
    return subprocess.run([AILC_RS] + args, capture_output=True, text=True, cwd=REPO_ROOT)


def _run_py_ailc(path: str) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "-m", "ailc.cli", "check", path, "--json", "--compact"],
        capture_output=True,
        text=True,
        cwd=REPO_ROOT,
    )


class TestV49AilcRsBorrowAndFix(unittest.TestCase):
    """WS1-WS4: Ownership/move/NLL/Send/Sync checking, native ailc-rs fix, and differential parity."""

    @classmethod
    def setUpClass(cls):
        if not os.path.exists(AILC_RS):
            build_sh = os.path.join(REPO_ROOT, "ailc-rs", "build.sh")
            r = subprocess.run(["sh", build_sh], capture_output=True, text=True, cwd=REPO_ROOT)
            if r.returncode != 0:
                raise RuntimeError(f"ailc-rs build failed:\n{r.stderr}")

    def test_ws1_all_55_valid_repo_files_zero_false_positives(self):
        ail_files = sorted(
            f for d in ("examples", "tools", "frameworks", "stdlib")
            for f in glob.glob(os.path.join(REPO_ROOT, d, "**", "*.ail"), recursive=True)
        )
        self.assertGreaterEqual(len(ail_files), 55)
        lats = []
        for af in ail_files:
            t0 = time.perf_counter()
            r = _run_ailc_rs(["check", "--compact-json", af])
            lats.append((time.perf_counter() - t0) * 1000.0)
            self.assertEqual(r.returncode, 0, f"False positive on {af}: {r.stdout}")
            self.assertTrue(json.loads(r.stdout)["ok"])
        self.assertLess(statistics.median(lats), 50.0)

    def test_ws1_and_ws3_differential_parity_ownership_borrow_mut_send(self):
        """Compare ailc-rs vs Python ailc across E0401 (incl. FString & loop), E0402/NLL, E0403, E0603."""
        # Cases where BOTH Python ailc and ailc-rs reject with identical error code
        shared_neg_cases = [
            ("e0401_move_let", "E0401", 'fn main() -> i64 { let v = vec_i64_new(); let w = v; v.len() }'),
            ("e0401_move_fstring", "E0401", 'fn main() -> i64 { let v = vec_i64_new(); let w = v; let _s = f"{v.len()}"; 0 }'),
            ("e0401_move_call", "E0401", 'fn take(v: VecI64) -> i64 = v.len();\nfn main() -> i64 { let v = vec_i64_new(); let _n = take(v); v.len() }'),
            ("e0401_move_string", "E0401", 'fn main() -> i64 { let s = string_new("hi"); let s2 = s; s.len() }'),
            ("e0401_move_tuple", "E0401", 'fn main() -> i64 { let v = vec_i64_new(); let w = v; let _t = (v.len(), 1); 0 }'),
            ("e0401_loop_move", "E0401", 'fn take(v: VecI64) -> i64 = v.len();\nfn main() -> i64 { let v = vec_i64_new(); for i in 0..3 { let _n = take(v); } 0 }'),
            ("e0402_double_mut", "E0402", 'fn main() -> i64 { let mut x = 1; let r1 = &mut x; let r2 = &mut x; *r1 + *r2 }'),
            ("e0402_mut_and_immut", "E0402", 'fn main() -> i64 { let mut x = 1; let r1 = &x; let r2 = &mut x; *r1 + *r2 }'),
            ("e0403_immut_assign", "E0403", 'fn main() -> i64 { let x = 1; x = 2; x }'),
            ("e0403_immut_field", "E0403", 'struct P { x: i64 }\nfn main() -> i64 { let p = P { x: 1 }; p.x = 2; p.x }'),
            ("e0603_closure_noncopy", "E0603", 'fn main() -> i64 { let v = vec_i64_new(); let f = |a: i64| v.len() + a; f(1) }'),
            ("e0603_closure_escape", "E0603", 'fn make() -> fn(i64) -> i64 { let k = 5; |x: i64| x + k }\nfn main() -> i64 = 0;'),
        ]
        # Stricter ailc-rs checks explicitly required by WS1.4 (mutating method on immutable var, non-Send in spawn)
        rs_strict_cases = [
            ("e0403_immut_push", "E0403", 'fn main() -> i64 { let v = vec_i64_new(); v.push(1); v.len() }'),
            ("e0403_immut_push_str", "E0403", 'fn main() -> i64 { let s = string_new("a"); s.push_str("b"); s.len() }'),
            ("e0603_spawn_non_send", "E0603", 'fn main() -> i64 { let v = vec_i64_new(); spawn { let _n = v.len(); } 0 }'),
        ]

        with tempfile.TemporaryDirectory() as td:
            # Valid NLL reuse must pass BOTH compilers
            nll_path = os.path.join(td, "ok_nll.ail")
            with open(nll_path, "w", encoding="utf-8") as f:
                f.write("fn main() -> i64 { let mut x = 1; let r1 = &x; let a = *r1; let r2 = &mut x; a + *r2 }\n")
            self.assertEqual(_run_ailc_rs(["check", "--compact-json", nll_path]).returncode, 0)
            self.assertEqual(_run_py_ailc(nll_path).returncode, 0)

            for name, exp_code, src in shared_neg_cases:
                with self.subTest(case=name):
                    p = os.path.join(td, f"{name}.ail")
                    with open(p, "w", encoding="utf-8") as f:
                        f.write(src)
                    r_rs = _run_ailc_rs(["check", "--compact-json", p])
                    r_py = _run_py_ailc(p)
                    self.assertEqual(r_rs.returncode, 1, f"ailc-rs should exit 1 on {name}: {r_rs.stdout}")
                    self.assertEqual(r_py.returncode, 1, f"Python ailc should exit 1 on {name}: {r_py.stdout}")
                    d_rs = json.loads(r_rs.stdout)
                    d_py = json.loads(r_py.stdout)
                    self.assertIn(exp_code, {e["c"] for e in d_rs["e"]}, f"ailc-rs missing {exp_code}: {d_rs}")
                    self.assertIn(exp_code, {e["c"] for e in d_py["e"]}, f"Python missing {exp_code}: {d_py}")
                    for err in d_rs["e"]:
                        toks = count_tokens(json.dumps(err))["bpe_proxy"]
                        self.assertLessEqual(toks, 50, f"Diagnostic > 50 tokens on {name}: {toks} ({err})")

            for name, exp_code, src in rs_strict_cases:
                with self.subTest(case=name):
                    p = os.path.join(td, f"{name}.ail")
                    with open(p, "w", encoding="utf-8") as f:
                        f.write(src)
                    r_rs = _run_ailc_rs(["check", "--compact-json", p])
                    self.assertEqual(r_rs.returncode, 1, f"ailc-rs should exit 1 on {name}: {r_rs.stdout}")
                    d_rs = json.loads(r_rs.stdout)
                    self.assertIn(exp_code, {e["c"] for e in d_rs["e"]}, f"ailc-rs missing {exp_code}: {d_rs}")
                    for err in d_rs["e"]:
                        toks = count_tokens(json.dumps(err))["bpe_proxy"]
                        self.assertLessEqual(toks, 50, f"Diagnostic > 50 tokens on {name}: {toks} ({err})")

    def test_ws2_native_fix_idempotency_comments_and_crlf(self):
        with tempfile.TemporaryDirectory() as td:
            fp = os.path.join(td, "fix_target.ail")
            orig = (
                "// top file comment\r\n"
                "/* block comment preserved */\r\n"
                "fn main() -> i64 {\r\n"
                "    let x = 1; // keep inline\r\n"
                "    let mut extra = 10;\r\n"
                "    x = 2;\r\n"
                "    x + extra\r\n"
                "}\r\n"
            )
            with open(fp, "wb") as f:
                f.write(orig.encode("utf-8"))

            r1 = _run_ailc_rs(["fix", fp, "--all", "--json"])
            self.assertEqual(r1.returncode, 0, r1.stdout)
            d1 = json.loads(r1.stdout)
            self.assertTrue(d1["ok"])
            self.assertTrue(d1["changed"])
            self.assertGreaterEqual(len(d1["fixes_applied"]), 2)
            self.assertEqual(d1["remaining_diagnostics"], [])

            # Second run must be 100% idempotent (0 fixes, changed=false)
            r2 = _run_ailc_rs(["fix", fp, "--all", "--json"])
            self.assertEqual(r2.returncode, 0, r2.stdout)
            d2 = json.loads(r2.stdout)
            self.assertTrue(d2["ok"])
            self.assertFalse(d2["changed"])
            self.assertEqual(d2["fixes_applied"], [])

            # Comments and CRLF line endings preserved verbatim
            with open(fp, "rb") as _rf:
                fixed = _rf.read().decode("utf-8")
            self.assertIn("\r\n", fixed)
            self.assertNotIn("\n", fixed.replace("\r\n", ""))
            self.assertIn("// top file comment", fixed)
            self.assertIn("/* block comment preserved */", fixed)
            self.assertIn("// keep inline", fixed)
            self.assertIn("let mut x = 1;", fixed)
            self.assertIn("let extra = 10;", fixed)

    def test_ws4_version_and_spec_token_budget(self):
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        with open(os.path.join(REPO_ROOT, "AIL_SPEC_MINI.md"), "r", encoding="utf-8") as f:
            spec = f.read()
        toks = count_tokens(spec)["bpe_proxy"]
        self.assertLess(toks, 650, f"AIL_SPEC_MINI.md exceeded 650 tokens: {toks}")


if __name__ == "__main__":
    unittest.main()
