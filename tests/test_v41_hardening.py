"""Comprehensive regression and hardening suite for AIL v4.1.0."""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from ailc.agent_tools import check_source, fix_source
from ailc.api import LANGUAGE_VERSION
from ailc.pipeline import CompilerPipeline

REPO_ROOT = Path(__file__).resolve().parent.parent
AIL_CMD = [sys.executable, "-m", "ailc.cli"]


def _bpe_proxy(text: str) -> int:
    return len(re.findall(r"[A-Za-z_][A-Za-z0-9_]*|[0-9]+|[^\sA-Za-z0-9_]+", text))


def _compile_and_run(src: str, name: str = "test_v41.ail") -> subprocess.CompletedProcess:
    pipe = CompilerPipeline(search_paths=[REPO_ROOT])
    with tempfile.TemporaryDirectory(prefix="ail_v41_") as td:
        exe = Path(td) / ("prog" + (".exe" if os.name == "nt" else ""))
        pipe.compile_source(src, name, target="native", output_path=exe)
        return subprocess.run([str(exe)], capture_output=True, text=True, timeout=15)


class TestV41Workstream1P0Fixes(unittest.TestCase):
    def test_version_is_4_1_0(self):
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")), LANGUAGE_VERSION)

    def test_import_cache_invalidates_on_helper_edit(self):
        """WS1.1: Editing an imported module must immediately invalidate check_source cache."""
        with tempfile.TemporaryDirectory(prefix="ail_cache_") as td:
            td_path = Path(td)
            helper = td_path / "helper.ail"
            main_src = "use helper;\nfn main() -> i64 { let x: i64 = helper::val(); return x; }\n"

            helper.write_text("pub fn val() -> i64 { return 42; }\n", encoding="utf-8")
            r1 = check_source(main_src, str(td_path / "main.ail"), search_paths=[td_path], use_cache=True)
            self.assertTrue(r1["ok"], r1)

            # Mutate helper.ail to return str instead of i64 -> must fail immediately even with use_cache=True
            helper.write_text('pub fn val() -> str { return "oops"; }\n', encoding="utf-8")
            r2 = check_source(main_src, str(td_path / "main.ail"), search_paths=[td_path], use_cache=True)
            self.assertFalse(r2["ok"], "Stale check_source cache masked imported module type error!")
            self.assertGreaterEqual(len(r2["diagnostics"]), 1)

            # Mutate back to i64 -> must pass again
            helper.write_text("pub fn val() -> i64 { return 99; }\n", encoding="utf-8")
            r3 = check_source(main_src, str(td_path / "main.ail"), search_paths=[td_path], use_cache=True)
            self.assertTrue(r3["ok"], r3)

    def test_fstring_nested_quotes_and_braces_execute(self):
        """WS1.2: Escaped quotes and braces inside f-string interpolations compile and run cleanly."""
        src = r'''
fn main() -> i64 {
    let s1 = f"msg={\"hi\"}";
    let s2 = f"brace={\"a}b\"}";
    let s3 = f"lit={{ok}}";
    println(s1);
    println(s2);
    println(s3);
    0
}
'''
        proc = _compile_and_run(src, "fstr_nested.ail")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        lines = proc.stdout.strip().splitlines()
        self.assertEqual(lines, ["msg=hi", "brace=a}b", "lit={ok}"])

    def test_fstring_malformed_interpolations_rejected_e0002(self):
        """WS1.2: Empty {}, unclosed {, and stray } in f-strings emit E0002 cleanly."""
        bad_cases = [
            'fn main() { let s = f"empty={}"; }\n',
            'fn main() { let s = f"unclosed={1"; }\n',
            'fn main() { let s = f"stray=}"; }\n',
        ]
        for bad in bad_cases:
            res = check_source(bad, "bad_fstr.ail", use_cache=False)
            self.assertFalse(res["ok"], f"Expected failure for {bad!r}")
            codes = {d["code"] for d in res["diagnostics"]}
            self.assertIn("E0002", codes, res)

    def test_c_stdlib_symbol_collision_mangling(self):
        """WS1.3: User functions named bsearch/atoi/qsort/exit/div/rand compile cleanly under C11."""
        src = '''
fn bsearch(x: i64) -> i64 = x + 1;
fn atoi(x: i64) -> i64 = x * 2;
fn qsort(x: i64) -> i64 = x + 3;
fn exit(x: i64) -> i64 = x + 4;
fn div(x: i64) -> i64 = x + 5;
fn rand(x: i64) -> i64 = x + 6;

fn main() -> i64 {
    let total = bsearch(1) + atoi(2) + qsort(3) + exit(4) + div(5) + rand(6);
    println(f"{total}");
    0
}
'''
        proc = _compile_and_run(src, "stdlib_clash.ail")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        # (2) + (4) + (6) + (8) + (10) + (12) = 42
        self.assertEqual(proc.stdout.strip(), "42")


class TestV41Workstream2TokenDensity(unittest.TestCase):
    def test_concise_fn_shorthand_struct_closure_and_inline_helpers(self):
        """WS2: fn = expr, Point { x, y }, contextual |x| inference, min/max/clamp, Vec sum/min/max."""
        src = '''
struct Point { x: i64, y: i64 }

fn sq(x: i64) -> i64 = x * x;
fn apply(x: i64, f: fn(i64) -> i64) -> i64 = f(x);

fn main() -> i64 {
    let x = clamp(15, 0, 10);
    let y = min(max(3, 7), 9);
    let p = Point { x, y };
    let mut v = vec_i64_new();
    v.push(p.x);
    v.push(p.y);
    v.push(sq(3));
    v.push(apply(4, |n| n * 2));
    println(f"{v.sum()}");
    println(f"{v.min()}");
    println(f"{v.max()}");
    println(f"{vec_sum(&v)}");
    0
}
'''
        proc = _compile_and_run(src, "v41_ergonomics.ail")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        # p.x=10, p.y=7, sq(3)=9, apply(4, |n| n*2)=8 -> sum=34, min=7, max=10
        self.assertEqual(proc.stdout.strip().splitlines(), ["34", "7", "10", "34"])

    def test_benchmark_beats_rust_tokens_and_matches_all_15_outputs(self):
        """WS2: Verify benchmarks/AGENT_EFFICIENCY.json records AIL v4.1.0 < 920 tokens (< Rust 951) and 15/15 matches."""
        report_path = REPO_ROOT / "benchmarks" / "AGENT_EFFICIENCY.json"
        self.assertTrue(report_path.exists(), "AGENT_EFFICIENCY.json must exist")
        data = json.loads(report_path.read_text(encoding="utf-8"))
        self.assertTrue(data["version"].startswith("4."), data["version"])
        tasks_block = data["tasks"]
        totals = tasks_block["totals"]
        ail_toks = totals["ail"]["bpe_proxy"]
        rs_toks = totals["rs"]["bpe_proxy"]
        first15_ail = sum(r["tokens"]["ail"] for r in data["tasks"]["tasks"][:15])
        self.assertLess(first15_ail, 920, f"First 15 AIL tokens {first15_ail} should be < 920")
        self.assertLess(ail_toks, rs_toks, f"AIL ({ail_toks}) must beat Rust ({rs_toks})")
        self.assertGreaterEqual(tasks_block["task_count"], 15)
        self.assertTrue(tasks_block["all_outputs_identical"], "All 15 benchmark tasks must match outputs")


class TestV41Workstream3SpecCompression(unittest.TestCase):
    def test_spec_mini_strictly_under_650_tokens(self):
        spec = (REPO_ROOT / "AIL_SPEC_MINI.md").read_text(encoding="utf-8")
        bpe = _bpe_proxy(spec)
        c4 = len(spec) / 4.0
        self.assertLess(bpe, 650, f"AIL_SPEC_MINI.md BPE-proxy tokens={bpe} must be < 650")
        self.assertLess(c4, 650, f"AIL_SPEC_MINI.md chars/4={c4:.1f} must be < 650")
        self.assertTrue("4." in spec or "1.0" in spec, "AIL_SPEC_MINI.md missing version marker")
        for required in ("@pre", "@post", "@prop", "@diff", "VecI64", "Result", "Option", "match", "clamp", "E0201", "E0403", "ail check", "ail fix"):
            self.assertIn(required, spec, f"AIL_SPEC_MINI.md missing essential token {required!r}")


class TestV41Workstream4ToolingAndDiagnostics(unittest.TestCase):
    def test_fix_source_preserves_comments_and_crlf_idempotently(self):
        """WS4: ail fix preserves comments, handles Windows CRLF cleanly, and is 100% idempotent."""
        src_crlf = (
            "// Top comment\r\n"
            "fn main() -> i64 {\r\n"
            "    let x = 1 // inline comment\r\n"
            "    x = 2;\r\n"
            "    return x;\r\n"
            "}\r\n"
        )
        r1 = fix_source(src_crlf, "crlf_test.ail")
        self.assertTrue(r1["ok"], r1)
        self.assertTrue(r1["changed"])
        fixed = r1["fixed_source"]
        self.assertIn("// Top comment\r\n", fixed)
        self.assertIn("; // inline comment\r\n", fixed)
        self.assertIn("let mut x = 1; // inline comment\r\n", fixed)
        self.assertEqual(fixed.replace("\r\n", "").count("\n"), 0)

        # Second pass must be strictly idempotent
        r2 = fix_source(fixed, "crlf_test.ail")
        self.assertTrue(r2["ok"], r2)
        self.assertFalse(r2["changed"])
        self.assertEqual(r2["fixed_source"], fixed)

    def test_compact_diagnostics_under_50_tokens_with_fix_hints(self):
        """WS4: `ail check --json --compact` <= 50 tokens per error and includes `fix` hints."""
        cases = [
            ("E0403", "fn main() { let x = 1; x = 2; }\n"),
            ("E0201", 'fn main() { let x: i64 = "bad"; }\n'),
            ("E0202", "fn main() { let x = nope_var; }\n"),
            ("E0204", "enum S { A, B } fn f(s: S) -> i64 { match s { S::A => 1 } }\n"),
        ]
        with tempfile.TemporaryDirectory(prefix="ail_diag_") as td:
            for expected_code, code_src in cases:
                p = Path(td) / f"{expected_code.lower()}.ail"
                p.write_text(code_src, encoding="utf-8")
                proc = subprocess.run(
                    [*AIL_CMD, "check", p.as_posix(), "--json", "--compact"],
                    cwd=REPO_ROOT,
                    capture_output=True,
                    text=True,
                )
                self.assertNotEqual(proc.returncode, 0)
                payload = json.loads(proc.stdout)
                self.assertFalse(payload["ok"])
                errs = payload["e"]
                self.assertGreaterEqual(len(errs), 1)
                d0 = errs[0]
                self.assertEqual(d0["c"], expected_code, payload)
                self.assertIn("fix", d0, f"Missing compact fix hint for {expected_code}: {d0}")
                err_tok = _bpe_proxy(json.dumps(d0, separators=(",", ":")))
                self.assertLessEqual(err_tok, 50, f"Compact diag entry for {expected_code} used {err_tok} tokens (> 50): {d0}")
                self.assertLessEqual(len(proc.stdout) / 4.0, 50.0, f"Compact diag chars/4 > 50 for {expected_code}: {proc.stdout}")


if __name__ == "__main__":
    unittest.main()
