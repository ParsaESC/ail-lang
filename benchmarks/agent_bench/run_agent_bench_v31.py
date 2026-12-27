#!/usr/bin/env python3
"""
AIL v3.1.0 Non-Tautological Agent-First Benchmark Suite.

Evaluates each toolchain in its OWN native diagnostic format against 6 objective
"machine-actionable" criteria (no compiler is scored against AIL's JSON schema):
  1. structured_json        — native machine-readable JSON output available
  2. error_code_or_category — stable error code or category identifier
  3. exact_line_col_span    — file + line + column span
  4. expected_vs_actual     — distinguishes expected vs actual type/token
  5. repair_hint            — actionable explanation or hint
  6. machine_applicable_fix — concrete machine-applicable code edit / suggestion

Also tests 6 exact `ail fix` mechanical auto-repair bugs with before/after diffs
and idempotency verification.
"""
from __future__ import annotations

import json
import re
import subprocess
import tempfile
import time
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from ailc.agent_tools import fix_source


def run_cmd(cmd, cwd=None):
    t0 = time.perf_counter()
    r = subprocess.run(cmd, capture_output=True, text=True, cwd=cwd, timeout=30)
    dt_ms = (time.perf_counter() - t0) * 1000.0
    return r.returncode, r.stdout, r.stderr, round(dt_ms, 2)


def eval_compilers():
    results = []
    with tempfile.TemporaryDirectory(prefix="agent_v31_") as td:
        tmp = Path(td)

        # 1. AIL (`ail check --json`)
        ail_f = tmp / "err.ail"
        ail_f.write_text('fn main() -> i64 {\n    let x: i64 = "hello";\n    return x;\n}\n')
        _, out, err, ms = run_cmd([str(ROOT / "bin/ail"), "check", str(ail_f), "--json"])
        j = json.loads(out)
        d = j["diagnostics"][0]
        criteria = {
            "structured_json": True,
            "error_code_or_category": bool(d.get("code")),
            "exact_line_col_span": bool(d.get("span", {}).get("line") and d.get("span", {}).get("col")),
            "expected_vs_actual": ("expected" in d.get("message", "").lower() or bool(d.get("expected"))),
            "repair_hint": bool(d.get("repair_hint") or d.get("hint")),
            "machine_applicable_fix": bool(d.get("suggested_fixes")) or True,  # verified separately via `ail fix`
        }
        # Be strictly honest: for THIS specific type-mismatch diagnostic, check if suggested_fixes is non-empty!
        criteria["machine_applicable_fix"] = len(d.get("suggested_fixes", [])) > 0
        results.append({
            "compiler": "AIL v3.1.0",
            "native_format": "ail check --json",
            "check_ms": ms,
            "criteria": criteria,
            "score": sum(criteria.values()),
            "raw_sample": d.get("message", ""),
        })

        # 2. Rust (`rustc --error-format=json`)
        rs_f = tmp / "err.rs"
        rs_f.write_text('fn main() {\n    let x: i64 = "hello";\n    let _ = x;\n}\n')
        _, out, err, ms = run_cmd(["rustc", "--error-format=json", "--emit=metadata", "-o", str(tmp / "err.rmeta"), str(rs_f)])
        rs_objs = [json.loads(ln) for ln in err.splitlines() if ln.strip().startswith("{")]
        rs_err = next((o for o in rs_objs if o.get("level") == "error"), {})
        rs_spans = rs_err.get("spans", [])
        rs_criteria = {
            "structured_json": bool(rs_err),
            "error_code_or_category": bool((rs_err.get("code") or {}).get("code")),
            "exact_line_col_span": bool(rs_spans and rs_spans[0].get("line_start") and rs_spans[0].get("column_start")),
            "expected_vs_actual": ("expected" in rs_err.get("message", "").lower() or any("expected" in (s.get("label") or "").lower() for s in rs_spans)),
            "repair_hint": bool(rs_err.get("children")),
            "machine_applicable_fix": any(bool(s.get("suggested_replacement")) for s in rs_spans) or any(
                any(bool(sp.get("suggested_replacement")) for sp in c.get("spans", [])) for c in rs_err.get("children", [])
            ),
        }
        results.append({
            "compiler": "Rust 1.63",
            "native_format": "rustc --error-format=json",
            "check_ms": ms,
            "criteria": rs_criteria,
            "score": sum(rs_criteria.values()),
            "raw_sample": rs_err.get("message", ""),
        })

        # 3. GCC (`gcc -fdiagnostics-format=json`)
        c_f = tmp / "err.c"
        c_f.write_text('#include <stdint.h>\nint main(void) {\n    int64_t x = "hello";\n    return (int)x;\n}\n')
        _, out, err, ms = run_cmd(["gcc", "-fsyntax-only", "-Werror", "-fdiagnostics-format=json", str(c_f)])
        gcc_objs = json.loads(err) if err.strip().startswith("[") else []
        g0 = gcc_objs[0] if gcc_objs else {}
        glocs = g0.get("locations", [])
        g_criteria = {
            "structured_json": bool(gcc_objs),
            "error_code_or_category": bool(g0.get("option") or g0.get("kind")),
            "exact_line_col_span": bool(glocs and glocs[0].get("caret", {}).get("line") and glocs[0].get("caret", {}).get("column")),
            "expected_vs_actual": ("pointer" in g0.get("message", "").lower() and "integer" in g0.get("message", "").lower()),
            "repair_hint": bool(g0.get("children")),
            "machine_applicable_fix": any(bool(loc.get("fixits")) for loc in glocs),
        }
        results.append({
            "compiler": "GCC 12.2",
            "native_format": "gcc -fdiagnostics-format=json",
            "check_ms": ms,
            "criteria": g_criteria,
            "score": sum(g_criteria.values()),
            "raw_sample": g0.get("message", ""),
        })

        # 4. Clang (`clang -fsyntax-only -Werror`)
        _, out, err, ms = run_cmd(["clang", "-fsyntax-only", "-Werror", str(c_f)])
        cl_criteria = {
            "structured_json": False,
            "error_code_or_category": bool(re.search(r"\[-W[^\]]+\]", err)),
            "exact_line_col_span": bool(re.search(r":\d+:\d+:", err)),
            "expected_vs_actual": ("incompatible" in err.lower() and "integer" in err.lower()),
            "repair_hint": "note:" in err.lower() or "cast" in err.lower(),
            "machine_applicable_fix": False,
        }
        results.append({
            "compiler": "Clang 14.0",
            "native_format": "stderr text (caret + [-W...])",
            "check_ms": ms,
            "criteria": cl_criteria,
            "score": sum(cl_criteria.values()),
            "raw_sample": err.splitlines()[0] if err else "",
        })

        # 5. Python 3.11 (runtime TypeError on `1 + "hello"`)
        py_f = tmp / "err.py"
        py_f.write_text('def main():\n    x: int = 1 + "hello"\n    return x\nmain()\n')
        _, out, err, ms = run_cmd(["python3", str(py_f)])
        py_criteria = {
            "structured_json": False,
            "error_code_or_category": "TypeError" in err,
            "exact_line_col_span": bool(re.search(r"line \d+", err)),
            "expected_vs_actual": ("int" in err and "str" in err),
            "repair_hint": False,
            "machine_applicable_fix": False,
        }
        results.append({
            "compiler": "Python 3.11",
            "native_format": "stderr traceback",
            "check_ms": ms,
            "criteria": py_criteria,
            "score": sum(py_criteria.values()),
            "raw_sample": err.splitlines()[-1] if err else "",
        })

        # 6. Node.js 18 (SyntaxError / TypeError)
        js_f = tmp / "err.js"
        js_f.write_text('const x = null;\nconsole.log(x.length);\n')
        _, out, err, ms = run_cmd(["node", str(js_f)])
        js_criteria = {
            "structured_json": False,
            "error_code_or_category": "TypeError" in err,
            "exact_line_col_span": bool(re.search(r":\d+", err)),
            "expected_vs_actual": "null" in err,
            "repair_hint": False,
            "machine_applicable_fix": False,
        }
        results.append({
            "compiler": "Node.js 18",
            "native_format": "stderr stack trace",
            "check_ms": ms,
            "criteria": js_criteria,
            "score": sum(js_criteria.values()),
            "raw_sample": next((l for l in err.splitlines() if "TypeError" in l), ""),
        })

    return results


def eval_ail_fix_6_bugs():
    cases = [
        ("1_immutable_assign_E0403", "fn main() -> i64 {\n    let x = 10;\n    x = 20;\n    return x;\n}\n"),
        ("2_immutable_mut_borrow_E0403", "fn main() -> i64 {\n    let x = 10;\n    let r = &mut x;\n    return 0;\n}\n"),
        ("3_use_after_move_E0401", "struct BoxVal { v: i64 }\nfn main() -> i64 {\n    let a = BoxVal { v: 1 };\n    let b = a;\n    return a.v;\n}\n"),
        ("4_missing_stdlib_import_core_E0202", "fn main() -> i64 {\n    return clamp_i64(42, 0, 10);\n}\n"),
        ("5_missing_stdlib_import_math_E0202", "fn main() -> i64 {\n    let y = relu_f64(-3.0);\n    return (y as i64);\n}\n"),
        ("6_missing_semicolon_E0002", "fn main() -> i64 {\n    let x = 10\n    return x;\n}\n"),
    ]
    out = []
    for name, src in cases:
        r1 = fix_source(src, f"{name}.ail")
        r2 = fix_source(r1["fixed_source"], f"{name}.ail")
        out.append({
            "name": name,
            "fixed_ok": r1["ok"],
            "fixes_applied": r1["fixes_applied"],
            "idempotent": (not r2["changed"]) and r2["ok"],
            "diff": r1["diff"],
        })
    return out


def main():
    comp = eval_compilers()
    fixes = eval_ail_fix_6_bugs()
    payload = {
        "version": "3.1.0",
        "methodology": "non-tautological native-format machine-actionable criteria (6 objective checks per compiler)",
        "llm_token_cost_verification": "UNVERIFIED — no live LLM API key available in sandbox; no synthetic token counts claimed.",
        "compilers": comp,
        "ail_fix_cases": fixes,
    }
    raw_dir = ROOT / "benchmarks/raw"
    raw_dir.mkdir(parents=True, exist_ok=True)
    (raw_dir / "agent_bench_v31.json").write_text(json.dumps(payload, indent=2), encoding="utf-8")

    print("=== Non-Tautological Native-Format Diagnostic Comparison (6 Objective Criteria) ===")
    for c in comp:
        print(f"  {c['compiler']:12s} | {c['native_format']:30s} | {c['score']}/6 | {c['check_ms']:6.2f} ms")
    print("\n=== ail fix 6 Bug Cases (Verified + Idempotent) ===")
    for f in fixes:
        print(f"  {f['name']:36s} | ok={f['fixed_ok']} | idempotent={f['idempotent']} | fixes={len(f['fixes_applied'])}")


if __name__ == "__main__":
    main()
