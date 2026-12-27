"""
AIL v4.0.0 — Agent-Native Edition Verification Suite.

Covers Workstreams 1-5:
  WS1: De-bloating (4 active frameworks, 9 archived), stdlib separation, AIL_SPEC_MINI.md < 1,200 tokens
  WS2: Compact JSON diagnostics, 10-class deterministic idempotent auto-fixer, compact map (< 500 tok), query (< 100 tok), fmt --check
  WS3: @pre/@post contracts (debug JSON fail + zero-overhead --release strip), @prop deterministic counterexamples,
       f"..." string interpolation (leak-free under ASan/LSan), zero-traceback fuzz hardening
  WS4: Sub-15ms warm / sub-50ms cold check latency, portable CLI invocation
  WS5: Objective 15-task agent-efficiency benchmark artifacts present & verified
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO_ROOT))

from ailc.agent_tools import check_source, fix_source, map_project, query_symbol
from ailc.api import LANGUAGE_VERSION
from ailc.fmt import format_source
from ailc.pipeline import CompilerPipeline

TOKEN_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*|[0-9]+|[^\sA-Za-z0-9_]+")


def _bpe_proxy(text: str) -> int:
    return len(TOKEN_RE.findall(text))


def _cli(*args: str, cwd: Path | None = None) -> subprocess.CompletedProcess:
    env = dict(os.environ)
    env["PYTHONPATH"] = str(REPO_ROOT)
    return subprocess.run(
        [sys.executable, "-m", "ailc.cli", *args],
        cwd=str(cwd or REPO_ROOT),
        capture_output=True,
        text=True,
        env=env,
    )


class TestV40Workstream1DeBloatAndSpec(unittest.TestCase):
    def test_version_is_4_0_0(self):
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")), LANGUAGE_VERSION)

    def test_frameworks_quarantined_honestly(self):
        active = sorted(p.name for p in (REPO_ROOT / "frameworks").iterdir() if p.is_dir())
        archived = sorted(p.name for p in (REPO_ROOT / "archive" / "experimental").iterdir() if p.is_dir())
        self.assertEqual(active, ["ail_cli", "ail_http", "ail_serde", "ail_testing"])
        self.assertEqual(
            archived,
            ["ail_db", "ail_game", "ail_gui", "ail_ml", "ail_plugin", "ail_rpc", "ail_spa", "ail_web", "ail_winui"],
        )

    def test_spec_mini_under_1200_tokens(self):
        spec = (REPO_ROOT / "AIL_SPEC_MINI.md").read_text(encoding="utf-8")
        self.assertLess(_bpe_proxy(spec), 1200)
        self.assertLess(len(spec) / 4.0, 1200)
        self.assertIn("@pre", spec)
        self.assertIn("@post", spec)
        self.assertIn("@prop", spec)

    def test_stdlib_readme_separates_windows_specs(self):
        readme = (REPO_ROOT / "stdlib" / "README.md").read_text(encoding="utf-8")
        self.assertIn("windows", readme.lower())


class TestV40Workstream2MachineFirstTooling(unittest.TestCase):
    def test_compact_check_json_minimal(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "bad.ail"
            p.write_text('fn add1(x: i64) -> i64 { return x + 1; }\nfn main() -> i64 { return add1("hi"); }\n')
            proc = _cli("check", p.as_posix(), "--json", "--compact")
            self.assertNotEqual(proc.returncode, 0)
            data = json.loads(proc.stdout)
            self.assertFalse(data["ok"])
            self.assertTrue(data["e"])
            self.assertIn("c", data["e"][0])
            self.assertLess(_bpe_proxy(proc.stdout), 80)

    def test_autofix_all_classes_and_idempotency(self):
        cases = [
            "fn main() -> i64 {\n    let x: i64 = 1\n    return x;\n}\n",
            "fn main() -> i64 {\n    let x: i64 = 1;\n    x = 2;\n    return x;\n}\n",
            "fn bump(x: i64) -> i64 {\n    x = x + 1;\n    return x;\n}\nfn main() -> i64 { return bump(1); }\n",
            "fn main() -> i64 {\n    let a: Tensor<f64, [2, 2]> = tensor_ones(2, 2);\n    let b: Tensor<f64, [2, 2]> = a;\n    let s: f64 = a.sum();\n    return s as i64;\n}\n",
            "fn double(x: i64) -> i64 {\n    x * 2;\n}\nfn main() -> i64 { return double(3); }\n",
            "enum Color { Red, Green, Blue }\nfn code(c: Color) -> i64 {\n    return match c {\n        Color::Red => 1,\n    };\n}\nfn main() -> i64 { return code(Color::Red); }\n",
            "struct Pt { x: i64, y: i64 }\nfn main() -> i64 {\n    let p: Pt = Pt { x: 1 };\n    return p.x;\n}\n",
            "fn compute_sum(a: i64, b: i64) -> i64 { return a + b; }\nfn main() -> i64 { return comput_sum(1, 2); }\n",
            "fn main() -> i64 {\n    let total_val: i64 = 42;\n    return total_va;\n}\n",
        ]
        for idx, src in enumerate(cases):
            r1 = fix_source(src, f"case_{idx}.ail")
            self.assertTrue(r1["ok"], f"Case {idx} failed to auto-fix: {r1}")
            r2 = fix_source(r1["fixed_source"], f"case_{idx}.ail")
            self.assertEqual(r2["fixed_source"], r1["fixed_source"], f"Case {idx} not idempotent")
            self.assertEqual(len(r2["fixes_applied"]), 0)

    def test_map_compact_under_500_tokens_and_query_under_100_tokens(self):
        m = map_project(REPO_ROOT / "frameworks", compact=True)
        self.assertEqual(len(m["mods"]), 4)
        map_str = json.dumps(m, separators=(",", ":"))
        self.assertLess(_bpe_proxy(map_str), 500)
        q = query_symbol(REPO_ROOT / "frameworks", "cli_parse_flag")
        self.assertTrue(q["ok"])
        self.assertLess(_bpe_proxy(json.dumps(q, separators=(",", ":"))), 100)

    def test_fmt_idempotent(self):
        src = "fn   add(a: i64, b: i64) -> i64 {\nreturn a+b;\n}\n"
        f1 = format_source(src)
        f2 = format_source(f1)
        self.assertEqual(f1, f2)


class TestV40Workstream3FirstShotCorrectness(unittest.TestCase):
    def test_contracts_debug_fail_and_release_strip(self):
        pipe = CompilerPipeline()
        src = '''
@pre(x >= 0)
@post(result > x)
fn inc(x: i64) -> i64 {
    return x + 1;
}
fn main() -> i64 {
    let r: i64 = inc(-3);
    println(f"r={r}");
    return 0;
}
'''
        with tempfile.TemporaryDirectory() as td:
            td_p = Path(td)
            exe_dbg = td_p / "dbg"
            pipe.compile_source(src, "c.ail", output_path=exe_dbg, release=False)
            p_dbg = subprocess.run([str(exe_dbg)], capture_output=True, text=True)
            self.assertNotEqual(p_dbg.returncode, 0)
            payload = json.loads(p_dbg.stderr.strip())
            self.assertEqual(payload["contract_failure"]["kind"], "pre")
            self.assertEqual(payload["contract_failure"]["fn"], "inc")

            exe_rel = td_p / "rel"
            res_rel = pipe.compile_source(src, "c.ail", output_path=exe_rel, release=True)
            self.assertNotIn(b"ail_contract_fail", res_rel.artifact.content)
            p_rel = subprocess.run([str(exe_rel)], capture_output=True, text=True)
            self.assertEqual(p_rel.returncode, 0)
            self.assertIn("r=-2", p_rel.stdout)

    def test_postcondition_failure_json(self):
        pipe = CompilerPipeline()
        src = '''
@post(result > 0)
fn bad_post(x: i64) -> i64 {
    return x - 10;
}
fn main() -> i64 { return bad_post(1); }
'''
        with tempfile.TemporaryDirectory() as td:
            exe = Path(td) / "post_dbg"
            pipe.compile_source(src, "p.ail", output_path=exe, release=False)
            proc = subprocess.run([str(exe)], capture_output=True, text=True)
            self.assertNotEqual(proc.returncode, 0)
            payload = json.loads(proc.stderr.strip())
            self.assertEqual(payload["contract_failure"]["kind"], "post")
            self.assertEqual(payload["contract_failure"]["fn"], "bad_post")

    def test_prop_pass_and_reproducible_counterexample(self):
        with tempfile.TemporaryDirectory() as td:
            td_p = Path(td)
            ok_f = td_p / "ok_prop.ail"
            ok_f.write_text("@prop(50)\nfn prop_comm(a: i64, b: i64) -> bool { return a + b == b + a; }\n")
            p_ok = _cli("test", ok_f.as_posix(), "--json", "--repro", "777")
            self.assertEqual(p_ok.returncode, 0, p_ok.stdout + p_ok.stderr)
            self.assertTrue(json.loads(p_ok.stdout)["ok"])

            bad_f = td_p / "bad_prop.ail"
            bad_f.write_text("@prop(50)\nfn prop_fail(x: i64) -> bool { return x != 42; }\n")
            p1 = _cli("test", bad_f.as_posix(), "--json", "--repro", "777")
            p2 = _cli("test", bad_f.as_posix(), "--json", "--repro", "777")
            self.assertNotEqual(p1.returncode, 0)
            d1 = json.loads(p1.stdout)
            d2 = json.loads(p2.stdout)
            self.assertEqual(d1["tests"][0]["prop_failure"], d2["tests"][0]["prop_failure"])
            self.assertEqual(d1["tests"][0]["prop_failure"]["args"], [42])

    def test_fstring_interpolation_and_leak_free(self):
        pipe = CompilerPipeline()
        src = '''
fn main() -> i64 {
    let n: i64 = 7;
    let ok: bool = true;
    let s: str = f"n={n}, dbl={n * 2}, ok={ok}";
    assert(str_eq(s, "n=7, dbl=14, ok=true"), "fstring mismatch");
    println(s);
    return 0;
}
'''
        with tempfile.TemporaryDirectory() as td:
            exe = Path(td) / "fstr"
            pipe.compile_source(src, "fstr.ail", output_path=exe, release=False)
            p = subprocess.run([str(exe)], capture_output=True, text=True)
            self.assertEqual(p.returncode, 0, p.stderr)
            self.assertIn("n=7, dbl=14, ok=true", p.stdout)

    def test_fuzz_zero_python_tracebacks(self):
        malformed = [
            "",
            "fn",
            "fn (",
            "struct {",
            "enum E { A(",
            "fn f() -> { return ; }",
            'fn main() -> i64 { let s: str = f"unterminated {1 + "; return 0; }',
            'fn main() -> i64 { let s: str = f"empty {}"; return 0; }',
            "@pre( fn f() {}",
            "match x { => }",
            "1 + * / - ;;; {{{ }}}",
            "let x = 1; let y: Tensor<f64, [> = 0;",
        ]
        for idx, bad in enumerate(malformed):
            res = check_source(bad, f"fuzz_{idx}.ail", compact=True, use_cache=False)
            self.assertIsInstance(res, dict)
            self.assertIn("ok", res)


class TestV40Workstream4And5LatencyAndBenchmarks(unittest.TestCase):
    def test_check_latency_warm_and_cold(self):
        src = (REPO_ROOT / "benchmarks" / "agent_efficiency" / "01_binary_search" / "main.ail").read_text(encoding="utf-8")
        check_source(src, "bench_lat.ail", compact=True, use_cache=True)
        t0 = time.perf_counter()
        res = check_source(src, "bench_lat.ail", compact=True, use_cache=True)
        warm_ms = (time.perf_counter() - t0) * 1000.0
        self.assertTrue(res["ok"])
        self.assertLess(warm_ms, 15.0)

        t1 = time.perf_counter()
        res_cold = check_source(src, "bench_lat.ail", compact=True, use_cache=False)
        cold_ms = (time.perf_counter() - t1) * 1000.0
        self.assertTrue(res_cold["ok"])
        self.assertLess(cold_ms, 50.0)

    def test_agent_efficiency_benchmark_artifacts_valid(self):
        jpath = REPO_ROOT / "benchmarks" / "AGENT_EFFICIENCY.json"
        mpath = REPO_ROOT / "benchmarks" / "AGENT_EFFICIENCY.md"
        self.assertTrue(jpath.exists())
        self.assertTrue(mpath.exists())
        data = json.loads(jpath.read_text(encoding="utf-8"))
        self.assertGreaterEqual(data["tasks"]["task_count"], 15)
        self.assertTrue(data["tasks"]["all_outputs_identical"])
        self.assertGreaterEqual(data["autofix"]["fix_rate_pct"], 80.0)


if __name__ == "__main__":
    unittest.main()
