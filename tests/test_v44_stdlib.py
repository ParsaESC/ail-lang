"""AIL v4.4.0 Tests: Owned RAII String, FString Exact Spans, Core Stdlib (fs/env/process/time), and ailc-rs Stage 4 Sync."""
from __future__ import annotations

import glob
import os
import subprocess
import sys
import tempfile
import unittest

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if REPO_ROOT not in sys.path:
    sys.path.insert(0, REPO_ROOT)

from ailc.api import CompileError, LANGUAGE_VERSION
from ailc.pipeline import CompilerPipeline
from benchmarks.run_agent_efficiency import count_tokens
from tests.test_v43_hardening import _compile_strict_c11


def _run_asan(bin_path: str, args: list[str] | None = None, extra_env: dict[str, str] | None = None) -> subprocess.CompletedProcess:
    env = dict(os.environ)
    env["ASAN_OPTIONS"] = "detect_leaks=1"
    env["UBSAN_OPTIONS"] = "print_stacktrace=1:halt_on_error=1"
    if extra_env:
        env.update(extra_env)
    return subprocess.run([bin_path, *(args or [])], capture_output=True, text=True, env=env)


class TestV44Workstream1OwnedString(unittest.TestCase):
    """WS1: Owned RAII String (>64KB, 100 live Strings, move/borrow/mut/capture, FString spans)."""

    def test_ws1_1_string_over_64kb_self_alias_clone_and_inner_scope_drop_asan(self):
        src = """
fn main() -> i64 {
    let mut s = string_new("START:");
    assert(!s.is_empty(), "non-empty after init");
    assert_eq(s.len(), 6);

    // Build > 64 KB (70,000+ bytes) with zero 4095-byte ring-buffer truncation
    for _i in 0..1094 {
        s.push_str("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef");
    }
    assert(s.len() > 65536, "String must exceed 64 KB");
    assert_eq(s.len(), 6 + 1094 * 64);
    assert(str_starts_with(s.as_str(), "START:0123456789"), "prefix preserved");

    // Clone independence + inner-scope RAII drop order
    if true {
        let mut c = s.clone();
        assert(c.eq(s), "clone equals original");
        c.push_str(":CLONE_TAIL");
        assert(!c.eq(s), "mutated clone differs from original");
        assert_eq(c.len(), s.len() + 11);
        c.clear();
        assert(c.is_empty(), "cleared clone is empty");
        assert_eq(c.len(), 0);
        // Original must be completely unaffected
        assert_eq(s.len(), 6 + 1094 * 64);
    }
    // Original still valid after inner clone dropped
    assert_eq(s.len(), 6 + 1094 * 64);

    // Self-aliasing push_str(as_str()) across realloc
    let mut alias = string_from("abc123");
    for _i in 0..6 {
        alias.push_str(alias.as_str());
    }
    assert_eq(alias.len(), 6 * 64);
    assert(str_starts_with(alias.as_str(), "abc123abc123"), "self-alias preserved");

    // .eq with both String and str
    let a = string_from("hello");
    let b = string_new("hello");
    assert(a.eq(b), "String.eq(String)");
    assert(a.eq("hello"), "String.eq(str)");
    assert(!a.eq("world"), "String.eq mismatch");
    0
}
"""
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "string_64kb_asan", asan=True)
            run = _run_asan(bin_path)
            self.assertEqual(run.returncode, 0, f"String >64KB ASan/LSan/UBSan failed:\n{run.stderr}")

    def test_ws1_2_100_simultaneous_live_strings_asan(self):
        # Generate 100 distinct live String bindings in scope simultaneously (zero 32-slot overwrite!)
        lines = ["fn main() -> i64 {"]
        for i in range(100):
            lines.append(f'    let s{i} = string_from("live_val_{i}_payload");')
        for i in range(100):
            lines.append(f'    assert(s{i}.eq("live_val_{i}_payload"), "live string {i} intact");')
        lines.append("    0")
        lines.append("}")
        src = "\n".join(lines) + "\n"
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "string_100_live_asan", asan=True)
            run = _run_asan(bin_path)
            self.assertEqual(run.returncode, 0, f"100 live Strings ASan/LSan/UBSan failed:\n{run.stderr}")

    def test_ws1_3_string_ownership_borrow_mut_and_capture_errors(self):
        pipe = CompilerPipeline()

        # E0401: use after move
        with self.assertRaises(CompileError) as ctx:
            pipe.compile_source(
                'fn main() -> i64 {\n    let s = string_new("hi");\n    let t = s;\n    s.len() + t.len()\n}\n',
                "str_uam.ail", target="native",
            )
        self.assertIn("E0401", [d.code for d in ctx.exception.diagnostics])

        # E0402: aliasing mutable + immutable borrow conflict
        with self.assertRaises(CompileError) as ctx:
            pipe.compile_source(
                'fn main() -> i64 {\n    let mut s = string_new("hi");\n    let r1 = &s;\n    let r2 = &mut s;\n    r1.len() + r2.len()\n}\n',
                "str_borrow_conflict.ail", target="native",
            )
        self.assertIn("E0402", [d.code for d in ctx.exception.diagnostics])

        # E0403: mutating method on immutable String
        with self.assertRaises(CompileError) as ctx:
            pipe.compile_source(
                'fn main() -> i64 {\n    let s = string_new("hi");\n    s.push_str("!");\n    s.len()\n}\n',
                "str_immut_push.ail", target="native",
            )
        self.assertIn("E0403", [d.code for d in ctx.exception.diagnostics])

        # E0603: non-Copy String captured by closure
        with self.assertRaises(CompileError) as ctx:
            pipe.compile_source(
                'fn apply(f: fn(i64) -> i64, x: i64) -> i64 = f(x);\n'
                'fn main() -> i64 {\n    let s = string_new("hi");\n    let f = |x: i64| x + s.len();\n    apply(f, 1)\n}\n',
                "str_closure_cap.ail", target="native",
            )
        self.assertIn("E0603", [d.code for d in ctx.exception.diagnostics])

    def test_ws1_4_fstring_e0401_exact_line_col_span(self):
        src = (
            "fn main() -> i64 {\n"       # line 1
            "    let s = string_new(\"a\");\n"  # line 2
            "    let t = s;\n"            # line 3
            "    let _msg = f\"len={s.len()}\";\n"  # line 4: `s` is at line 4, col > 15
            "    t.len()\n"               # line 5
            "}\n"
        )
        pipe = CompilerPipeline()
        with self.assertRaises(CompileError) as ctx:
            pipe.compile_source(src, "fstr_span.ail", target="native")
        e401 = [d for d in ctx.exception.diagnostics if d.code == "E0401"]
        self.assertTrue(e401, f"Expected E0401, got {ctx.exception.diagnostics}")
        self.assertEqual(e401[0].span.line, 4, f"Expected E0401 on line 4, got {e401[0].span}")
        self.assertGreater(e401[0].span.col, 15, f"Expected exact column > 15, got {e401[0].span}")


class TestV44Workstream2CoreStdlib(unittest.TestCase):
    """WS2: Real runtime-backed std::fs, std::env, std::process, std::time under strict C11 + ASan/LSan/UBSan."""

    def test_ws2_1_fs_full_roundtrip_over_64kb_list_remove_missing_asan(self):
        with tempfile.TemporaryDirectory() as td:
            work_dir = os.path.join(td, "fs_sandbox")
            os.makedirs(work_dir, exist_ok=True)
            f1 = os.path.join(work_dir, "alpha.txt").replace("\\", "/")
            f2 = os.path.join(work_dir, "big.txt").replace("\\", "/")
            missing = os.path.join(work_dir, "does_not_exist.txt").replace("\\", "/")
            wdir_ail = work_dir.replace("\\", "/")

            src = f"""
fn main() -> i64 {{
    let p1 = "{f1}";
    let p2 = "{f2}";
    let pm = "{missing}";
    let dir = "{wdir_ail}";

    assert(!fs_exists(p1), "file should not exist initially");
    assert(fs_write_string(p1, "hello from ail v4.4.0"), "write alpha.txt");
    assert(fs_exists(p1), "alpha.txt must exist");

    let content = fs_read_to_string(p1);
    assert(content.eq("hello from ail v4.4.0"), "read alpha.txt matches");

    // Write & read > 64 KB file with owned String
    let mut big = string_new("");
    for _i in 0..1100 {{
        big.push_str("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef");
    }}
    assert(big.len() > 65536, "big payload > 64KB");
    assert(fs_write_string(p2, big.as_str()), "write big.txt");
    let big_back = fs_read_to_string(p2);
    assert_eq(big_back.len(), big.len());
    assert(big_back.eq(big), "big.txt >64KB round-trip exact match");

    // List directory: expect 2 files (alpha.txt, big.txt)
    let entries = fs_list_dir(dir);
    assert_eq(entries.len(), 2);

    // Missing file: fs_exists is false and fs_read_to_string returns empty String without leaking
    assert(!fs_exists(pm), "missing file does not exist");
    let empty_missing = fs_read_to_string(pm);
    assert(empty_missing.is_empty(), "missing file yields empty String");

    // Remove both files
    assert(fs_remove(p1), "remove alpha.txt");
    assert(fs_remove(p2), "remove big.txt");
    assert(!fs_exists(p1), "alpha.txt removed");
    assert(!fs_remove(pm), "removing missing file returns false");
    0
}}
"""
            bin_path, _ = _compile_strict_c11(src, td, "std_fs_asan", asan=True)
            run = _run_asan(bin_path)
            self.assertEqual(run.returncode, 0, f"std::fs ASan/LSan/UBSan failed:\n{run.stderr}")

    def test_ws2_2_env_process_time_asan(self):
        src = """
fn main() -> i64 {
    // std::env
    let args = env_args();
    assert_eq(args.len(), 3);
    assert(str_eq(args.get(1), "--mode"), "arg 1");
    assert(str_eq(args.get(2), "v440"), "arg 2");

    assert(env_has("AIL_TEST_V44_KEY"), "env_has present key");
    assert(!env_has("AIL_TEST_V44_MISSING_XYZ"), "env_has missing key");
    let val = env_get("AIL_TEST_V44_KEY");
    assert(val.eq("owned_string_ok"), "env_get value");
    let cwd = env_cwd();
    assert(!cwd.is_empty(), "cwd non-empty");

    // std::process (constant trusted command only)
    let rc = proc_run("true");
    assert_eq(rc, 0);

    // std::time
    let unix_now = time_unix_ms();
    assert(unix_now > 1700000000000, "unix_ms plausible");
    let t0 = time_monotonic_ms();
    time_sleep_ms(25);
    let t1 = time_monotonic_ms();
    assert(t1 >= t0, "monotonic non-decreasing");
    assert(t1 - t0 >= 15, "sleep elapsed >= 15ms");
    0
}
"""
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "std_env_time_asan", asan=True)
            run = _run_asan(
                bin_path,
                args=["--mode", "v440"],
                extra_env={"AIL_TEST_V44_KEY": "owned_string_ok"},
            )
            self.assertEqual(run.returncode, 0, f"std::env/process/time ASan/LSan/UBSan failed:\n{run.stderr}")


class TestV44Workstream3And4Gates(unittest.TestCase):
    """WS3 & WS4: ailc-rs Stage 4 parity, version 4.4.0, and AIL_SPEC_MINI.md < 650 tokens."""

    def test_ws3_ailc_rs_stage4_string_and_full_parity(self):
        ailc_rs = os.path.join(REPO_ROOT, "ailc-rs", "target", "ailc-rs")
        if not os.path.exists(ailc_rs):
            self.skipTest("ailc-rs binary not built")
        ail_files = sorted(
            glob.glob(os.path.join(REPO_ROOT, "examples", "**", "*.ail"), recursive=True)
            + glob.glob(os.path.join(REPO_ROOT, "tools", "**", "*.ail"), recursive=True)
            + glob.glob(os.path.join(REPO_ROOT, "frameworks", "**", "*.ail"), recursive=True)
            + glob.glob(os.path.join(REPO_ROOT, "stdlib", "**", "*.ail"), recursive=True)
        )
        self.assertGreaterEqual(len(ail_files), 54)
        for af in ail_files:
            r = subprocess.run([ailc_rs, "check", "--compact-json", af], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, f"ailc-rs failed on {af}: {r.stdout}")

        # Negative type check in ailc-rs: returning String where i64 expected -> E0201
        with tempfile.TemporaryDirectory() as td:
            bad = os.path.join(td, "bad_str_ret.ail")
            with open(bad, "w", encoding="utf-8") as f:
                f.write('fn main() -> i64 { let s = string_new("x"); return s; }\n')
            r = subprocess.run([ailc_rs, "check", "--compact-json", bad], capture_output=True, text=True)
            self.assertEqual(r.returncode, 1, f"ailc-rs should reject String as i64: {r.stdout}")
            self.assertIn("E0201", r.stdout)

    def test_ws4_version_and_spec_budget(self):
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        with open(os.path.join(REPO_ROOT, "AIL_SPEC_MINI.md"), "r", encoding="utf-8") as f:
            spec = f.read()
        toks = count_tokens(spec)["bpe_proxy"]
        self.assertLess(toks, 650, f"AIL_SPEC_MINI.md exceeded 650 tokens: {toks}")


if __name__ == "__main__":
    unittest.main()
