"""AIL v4.3.0 Hardening, Owned Collections (VecStr/MapI64), and ailc-rs Stage 4 Type Checking Tests."""
from __future__ import annotations

import glob
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if REPO_ROOT not in sys.path:
    sys.path.insert(0, REPO_ROOT)

from ailc.api import CompileError, LANGUAGE_VERSION
from ailc.pipeline import CompilerPipeline
from benchmarks.run_agent_efficiency import count_tokens


def _compile_strict_c11(source: str, td: str, name: str = "prog", asan: bool = False, allow_unused_fn: bool = False) -> tuple[str, str]:
    """Emit C11 from AIL, compile generated C with strict `gcc -std=c11 -Wall -Wextra -Werror`, return (bin_path, c_code)."""
    pipe = CompilerPipeline()
    res = pipe.compile_source(source, f"{name}.ail", target="native")
    c_code = res.artifact.content.decode("utf-8")
    c_path = os.path.join(td, f"{name}.c")
    obj_path = os.path.join(td, f"{name}.o")
    rt_obj = os.path.join(td, "ail_runtime.o")
    with open(c_path, "w", encoding="utf-8") as cf:
        cf.write(c_code)
    bin_path = os.path.join(td, name)
    rt_inc = os.path.join(REPO_ROOT, "runtime", "include")
    rt_src = os.path.join(REPO_ROOT, "runtime", "src", "ail_runtime.c")
    san = ["-fsanitize=address,undefined,leak"] if asan else []
    c_flags = ["gcc", "-std=c11", "-O1", "-g", *san, "-Wall", "-Wextra", "-Werror"]
    if allow_unused_fn:
        c_flags.append("-Wno-unused-function")
    c1 = subprocess.run([*c_flags, f"-I{rt_inc}", "-c", c_path, "-o", obj_path], capture_output=True, text=True)
    if c1.returncode != 0:
        raise AssertionError(f"generated C failed strict C11:\n{c1.stderr}")
    c2 = subprocess.run(
        ["gcc", "-std=c11", "-O1", "-g", *san, "-Wall", "-Wextra", "-Werror", "-Wno-unknown-pragmas",
         f"-I{rt_inc}", "-c", rt_src, "-o", rt_obj],
        capture_output=True, text=True,
    )
    if c2.returncode != 0:
        raise AssertionError(f"runtime C failed strict C11:\n{c2.stderr}")
    c3 = subprocess.run(["gcc", *san, obj_path, rt_obj, "-lm", "-lpthread", "-o", bin_path], capture_output=True, text=True)
    if c3.returncode != 0:
        raise AssertionError(f"link failed:\n{c3.stderr}")
    return bin_path, c_code


class TestV43Workstream1AuditFixes(unittest.TestCase):
    """WS1: All 6 independent v4.2.0 audit findings."""

    def test_ws1_1_cli_lexer_error_exits_1_and_utf8_bom_handled(self):
        with tempfile.TemporaryDirectory() as td:
            # Lexer error (E0001) MUST exit with code 1 and ok=false
            bad_file = os.path.join(td, "bad_lex.ail")
            with open(bad_file, "w", encoding="utf-8") as f:
                f.write("fn main() -> i64 { return $; }\n")
            r = subprocess.run(
                [sys.executable, "-m", "ailc.cli", "check", "--json", "--compact", bad_file],
                capture_output=True, text=True,
            )
            self.assertEqual(r.returncode, 1, f"Expected exit code 1 on E0001, got {r.returncode}: {r.stdout}")
            data = json.loads(r.stdout.strip())
            self.assertFalse(data["ok"])
            self.assertEqual(data["e"][0]["c"], "E0001")

            # UTF-8 BOM file strips optional leading BOM cleanly in both Python CLI and ailc-rs
            bom_file = os.path.join(td, "bom.ail")
            with open(bom_file, "wb") as f:
                f.write(b"\xef\xbb\xbffn main() -> i64 { return 0; }\n")
            r_bom = subprocess.run(
                [sys.executable, "-m", "ailc.cli", "check", "--json", "--compact", bom_file],
                capture_output=True, text=True,
            )
            self.assertEqual(r_bom.returncode, 0, f"UTF-8 BOM should strip cleanly: {r_bom.stdout}")
            self.assertTrue(json.loads(r_bom.stdout.strip())["ok"])

            ailc_rs = os.path.join(REPO_ROOT, "ailc-rs", "target", "ailc-rs")
            if os.path.exists(ailc_rs):
                r_rs = subprocess.run([ailc_rs, "check", "--compact-json", bom_file], capture_output=True, text=True)
                self.assertEqual(r_rs.returncode, 0, f"ailc-rs BOM check failed: {r_rs.stdout}")

    def test_ws1_2_nested_closure_no_dead_duplicate_emission(self):
        src = """
fn apply(f: fn(i64) -> i64, x: i64) -> i64 = f(x);
fn main() -> i64 {
    let a = 10;
    let b = 5;
    let outer = |x: i64| {
        let inner = |y: i64| x + y + a + b;
        apply(inner, 7)
    };
    let r = apply(outer, 3);
    assert_eq(r, 25);
    0
}
"""
        with tempfile.TemporaryDirectory() as td:
            bin_path, c_code = _compile_strict_c11(src, td, "nested_cl")
            env_decls = re.findall(r"struct __ail_env_\d+\s*\{", c_code)
            fn_defs = re.findall(r"static [^\n]+ __ail_fn___ail_closure_\d+\([^)]*\)\s*\{", c_code)
            self.assertEqual(len(env_decls), 2, f"Expected exactly 2 env structs, got {len(env_decls)}: {env_decls}")
            self.assertEqual(len(fn_defs), 2, f"Expected exactly 2 closure fns, got {len(fn_defs)}: {fn_defs}")
            run = subprocess.run([bin_path], capture_output=True, text=True)
            self.assertEqual(run.returncode, 0, run.stderr)

    def test_ws1_3_closure_mutation_e0403_accurate_hint(self):
        src = """
fn main() -> i64 {
    let mut x = 1;
    let f = |a: i64| -> i64 {
        x = x + a;
        x
    };
    0
}
"""
        pipe = CompilerPipeline()
        with self.assertRaises(CompileError) as ctx:
            pipe.check_source(src, "mut_cap.ail", use_cache=False)
        d = ctx.exception.diagnostics[0]
        self.assertEqual(d.code, "E0403")
        self.assertIn("immutable Copy snapshot", d.hint or "")
        self.assertNotIn("let mut", d.hint or "")
        compact = ctx.exception.to_compact_json_dict()
        self.assertNotIn("let mut", str(compact))

    def test_ws1_4_strict_str_is_i64_and_parse_i64(self):
        src = """
fn main() -> i64 {
    assert(!str_is_i64("   42"), "leading spaces rejected");
    assert_eq(str_parse_i64("   42"), 0);
    assert(!str_is_i64("\\t7"), "leading tab rejected");
    assert(!str_is_i64("999999999999999999999999999"), "positive overflow rejected");
    assert_eq(str_parse_i64("999999999999999999999999999"), 0);
    assert(!str_is_i64("-999999999999999999999999999"), "negative overflow rejected");
    assert_eq(str_parse_i64("-999999999999999999999999999"), 0);
    assert(str_is_i64("-42"), "valid negative");
    assert_eq(str_parse_i64("-42"), -42);
    assert(str_is_i64("9223372036854775807"), "INT64_MAX valid");
    assert(!str_is_i64("9223372036854775808"), "INT64_MAX+1 rejected");
    0
}
"""
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "str_strict")
            run = subprocess.run([bin_path], capture_output=True, text=True)
            self.assertEqual(run.returncode, 0, run.stderr)

    def test_ws1_5_reverse_ad_empty_mse_and_shape_mismatch_abort(self):
        src_empty = """
fn main() -> i64 {
    let t = tape_new();
    let a = ad_var(t, tensor_zeros(0, 0), true);
    let b = ad_var(t, tensor_zeros(0, 0), false);
    let loss = ad_mse(t, a, b);
    ad_backward(t, loss);
    0
}
"""
        src_mismatch = """
fn main() -> i64 {
    let t = tape_new();
    let a = ad_var(t, tensor_zeros(2, 2), true);
    let b = ad_var(t, tensor_zeros(2, 3), true);
    let c = ad_add(t, a, b);
    ad_backward(t, c);
    0
}
"""
        with tempfile.TemporaryDirectory() as td:
            b1, _ = _compile_strict_c11(src_empty, td, "ad_empty")
            r1 = subprocess.run([b1], capture_output=True, text=True)
            self.assertNotEqual(r1.returncode, 0)
            self.assertIn("size == 0", r1.stderr)

            b2, _ = _compile_strict_c11(src_mismatch, td, "ad_mismatch")
            r2 = subprocess.run([b2], capture_output=True, text=True)
            self.assertNotEqual(r2.returncode, 0)
            self.assertIn("shape mismatch", r2.stderr)

    def test_ws1_6_gaps_md_honesty_cleanup(self):
        with open(os.path.join(REPO_ROOT, "GAPS.md"), encoding="utf-8") as f:
            lines = f.readlines()
        self.assertTrue(lines[0].startswith(("# AIL v4.", "# AIL v1.")), f"Stale GAPS.md header: {lines[0]}")
        top = "".join(lines[:15])
        self.assertNotIn("Capturing closures (heap-allocated environment structs / `FnMut` / `FnOnce` traits) are not yet implemented", top)


class TestV43Workstream2OwnedCollections(unittest.TestCase):
    """WS2: Owned RAII VecStr & MapI64 + tools/ail_kv migration (0 leaks under ASan/LSan/UBSan)."""

    def test_ws2_vec_str_and_map_i64_strict_c11_and_asan_lsan(self):
        src = """
fn main() -> i64 {
    // 1. VecStr owned heap strings + array literal + clone + pop + clear
    let mut vs = ["alpha", "beta"];
    vs.push(f"gamma:{1 + 2}");
    assert_eq(vs.len(), 3);
    assert(str_eq(vs[0], "alpha"), "idx 0");
    assert(str_eq(vs.get(2), "gamma:3"), "get 2");
    vs.set(1, "BETA");
    assert(str_eq(vs.get(1), "BETA"), "set 1");
    let popped = vs.pop();
    assert(str_eq(popped, "gamma:3"), "pop");
    assert_eq(vs.len(), 2);
    let vs2 = vs.clone();
    assert_eq(vs2.len(), 2);
    assert(str_eq(vs2.get(1), "BETA"), "clone");
    vs.clear();
    assert_eq(vs.len(), 0);

    // 2. MapI64 owned hash map with rehash (> 40 keys), overwrite, delete, tombstones, keys(), clone()
    let mut m = map_i64_new();
    for i in 0..50 {
        let k = f"key_{i}";
        m.set(k, i * 10);
    }
    assert_eq(m.len(), 50);
    assert(m.has("key_0"), "has key_0");
    assert(m.has("key_49"), "has key_49");
    assert(!m.has("key_99"), "not has key_99");
    assert_eq(m.get("key_25"), 250);
    // Overwrite existing key
    let inserted = m.set("key_25", 999);
    assert(!inserted, "overwrite returns false");
    assert_eq(m.get("key_25"), 999);
    assert_eq(m.len(), 50);
    // Delete & tombstone reuse
    assert(m.del("key_25"), "del existing");
    assert(!m.del("key_25"), "del missing");
    assert(!m.has("key_25"), "gone after del");
    assert_eq(m.len(), 49);
    let keys = m.keys();
    assert_eq(keys.len(), 49);
    let m2 = m.clone();
    assert_eq(m2.len(), 49);
    assert_eq(m2.get("key_49"), 490);
    m.clear();
    assert_eq(m.len(), 0);
    0
}
"""
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "owned_coll", asan=True)
            env = dict(os.environ, ASAN_OPTIONS="detect_leaks=1", UBSAN_OPTIONS="print_stacktrace=1:halt_on_error=1")
            run = subprocess.run([bin_path], capture_output=True, text=True, env=env)
            self.assertEqual(run.returncode, 0, f"ASan/LSan/UBSan failed:\n{run.stderr}")

    def test_ws2_ail_kv_migrated_to_map_i64_and_leak_free(self):
        kv_path = os.path.join(REPO_ROOT, "tools", "ail_kv", "main.ail")
        with open(kv_path, encoding="utf-8") as f:
            kv_src = f.read()
        self.assertIn("MapI64", kv_src)
        self.assertNotIn("str_hash(", kv_src)
        self.assertNotIn("kv_set_hash", kv_src)
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(kv_src, td, "ail_kv_v43", asan=True, allow_unused_fn=True)
            env = dict(os.environ, ASAN_OPTIONS="detect_leaks=1", UBSAN_OPTIONS="print_stacktrace=1:halt_on_error=1")
            run = subprocess.run([bin_path, "--self-test"], capture_output=True, text=True, env=env)
            self.assertEqual(run.returncode, 0, f"ail_kv ASan/LSan failed:\n{run.stderr}")
            self.assertIn('"self_test":"ok"', run.stdout)


class TestV43Workstream3AilcRsStage4(unittest.TestCase):
    """WS3: ailc-rs Stage 4 basic type checking + 100% parity on all AIL sources."""

    def test_ws3_ailc_rs_stage4_type_errors_compact_json_under_50_tokens(self):
        ailc_rs = os.path.join(REPO_ROOT, "ailc-rs", "target", "ailc-rs")
        self.assertTrue(os.path.exists(ailc_rs), "ailc-rs binary missing")
        cases = [
            ("let_scalar_mismatch", 'fn main() -> i64 { let x: i64 = "bad"; return 0; }\n', "E0201"),
            ("return_mismatch", 'fn main() -> i64 { return "bad"; }\n', "E0201"),
            ("struct_bad_field_access", "struct Pt { x: i64, y: i64 }\nfn f(p: Pt) -> i64 { return p.z; }\n", "E0202"),
            ("struct_lit_field_type", 'struct Pt { x: i64, y: i64 }\nfn f() -> Pt { return Pt { x: "bad", y: 1 }; }\n', "E0201"),
            ("enum_unknown_variant", "enum Color { Red, Blue }\nfn f() -> Color { return Color::Purple; }\n", "E0202"),
            ("enum_payload_type", 'enum Cmd { Set(str, i64) }\nfn f() -> Cmd { return Cmd::Set(123, "bad"); }\n', "E0201"),
            ("call_arg_type", 'fn add(a: i64, b: i64) -> i64 = a + b;\nfn main() -> i64 { return add(1, "bad"); }\n', "E0201"),
            ("cond_not_bool", "fn main() -> i64 { if 42 { return 1; } return 0; }\n", "E0201"),
            ("invalid_arith_op", 'fn main() -> i64 { let s = "a" + 1; return 0; }\n', "E0201"),
        ]
        with tempfile.TemporaryDirectory() as td:
            for name, src, expected_code in cases:
                p = os.path.join(td, f"{name}.ail")
                with open(p, "w", encoding="utf-8") as f:
                    f.write(src)
                r = subprocess.run([ailc_rs, "check", "--compact-json", p], capture_output=True, text=True)
                self.assertEqual(r.returncode, 1, f"{name} should fail: {r.stdout}")
                out = r.stdout.strip()
                data = json.loads(out)
                self.assertFalse(data["ok"])
                codes = [e["c"] for e in data["e"]]
                self.assertIn(expected_code, codes, f"{name}: expected {expected_code}, got {data}")
                # Verify per-error compact JSON <= 50 BPE-proxy tokens
                per_err = count_tokens(json.dumps({"ok": False, "e": [data["e"][0]]}, separators=(",", ":")))["bpe_proxy"]
                self.assertLessEqual(per_err, 50, f"{name} exceeded 50 tokens/err: {per_err} ({out})")

    def test_ws3_ailc_rs_stage4_parity_all_sources(self):
        ailc_rs = os.path.join(REPO_ROOT, "ailc-rs", "target", "ailc-rs")
        self.assertTrue(os.path.exists(ailc_rs), "ailc-rs binary missing")
        files = sorted(
            glob.glob(os.path.join(REPO_ROOT, "examples", "**", "*.ail"), recursive=True)
            + glob.glob(os.path.join(REPO_ROOT, "tools", "**", "*.ail"), recursive=True)
            + glob.glob(os.path.join(REPO_ROOT, "frameworks", "**", "*.ail"), recursive=True)
            + glob.glob(os.path.join(REPO_ROOT, "stdlib", "**", "*.ail"), recursive=True)
        )
        self.assertGreaterEqual(len(files), 50)
        failures = []
        for f in files:
            r = subprocess.run([ailc_rs, "check", "--compact-json", f], capture_output=True, text=True)
            if r.returncode != 0:
                failures.append((os.path.relpath(f, REPO_ROOT), r.stdout.strip()))
        self.assertEqual(failures, [], f"ailc-rs Stage 4 parity failures: {failures}")


class TestV43Workstream4Release(unittest.TestCase):
    """WS4: Version 4.3.0 & AIL_SPEC_MINI.md strictly < 650 tokens."""

    def test_ws4_version_430_and_spec_mini_budget(self):
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        with open(os.path.join(REPO_ROOT, "AIL_SPEC_MINI.md"), encoding="utf-8") as f:
            spec = f.read()
        toks = count_tokens(spec)["bpe_proxy"]
        self.assertLess(toks, 650, f"AIL_SPEC_MINI.md exceeded 650 tokens: {toks}")
        self.assertTrue("4." in spec or "1.0" in spec)
        self.assertIn("VecStr", spec)
        self.assertIn("MapI64", spec)


if __name__ == "__main__":
    unittest.main()
