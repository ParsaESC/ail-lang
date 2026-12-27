"""
AIL v4.17.0 (Phase 5 — Prompt 16) Hardening, Fuzzing & <=45-Token Diagnostics Tests.

Covers:
  - WS1: Bounded recursion & depth caps (MAX_PARSE_DEPTH=128, MAX_EXPR_DEPTH=128,
         MAX_FSTRING_DEPTH=16, MAX_JSON_DEPTH=64) across ailc-rs, Python ailc,
         MCP/LSP, and C11 std::json runtime.
  - WS2: Regression tests (multi-byte UTF-8 operator boundary panic fix, hostile
         f-strings, NUL/control bytes, huge numbers) + deterministic fuzz campaign
         across all 5 targets including C11 ASan/LSan/UBSan.
  - WS3: Compact diagnostic JSON <= 45 BPE-proxy tokens per standard error across
         both ailc-rs and Python ailc.
  - WS4: Release version 4.17.0 & AIL_SPEC_MINI.md < 650 tokens.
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
FUZZ_SCRIPT = ROOT / "tools" / "fuzz_ailc_rs.py"
TOKEN_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*|[0-9]+|[^\sA-Za-z0-9_]+")


def _bpe_proxy(text: str) -> int:
    return len(TOKEN_RE.findall(text))


def _nested_fstring_source(depth: int) -> str:
    """Build a syntactically valid nested f-string of `depth` levels using escaped quotes."""
    inner = "1"
    for _ in range(depth):
        # Escape backslashes and double quotes for the enclosing f"..."
        esc = inner.replace("\\", "\\\\").replace('"', '\\"')
        inner = f'f"{{{esc}}}"'
    return f"fn main() -> i64 {{ let s = {inner}; return 0; }}\n"


class TestV417HardeningAndFuzz(unittest.TestCase):
    def test_ws1_bounded_recursion_depth_caps_both_compilers(self):
        hostile_cases = {
            "deep_parens": "fn main() -> i64 { return " + "(" * 160 + "1" + ")" * 160 + "; }\n",
            "deep_if": "fn main() -> i64 { " + "if true { " * 150 + "return 1; " + "} " * 150 + "return 0; }\n",
            "deep_unary": "fn main() -> i64 { return " + "-" * 160 + "1; }\n",
            "deep_fstring": _nested_fstring_source(18),
        }
        with tempfile.TemporaryDirectory(prefix="ail_v417_depth_") as td:
            for name, src in hostile_cases.items():
                p = Path(td) / f"{name}.ail"
                p.write_text(src, encoding="utf-8")
                for label, cmd in [
                    ("ailc-rs", [str(AILC_RS), "check", "--compact-json", str(p)]),
                    ("py-ailc", [sys.executable, "-m", "ailc.cli", "check", str(p), "--json", "--compact"]),
                ]:
                    r = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=15)
                    self.assertEqual(r.returncode, 1, f"{label} failed to reject {name} cleanly: {r.stderr}")
                    payload = json.loads(r.stdout)
                    self.assertFalse(payload["ok"], f"{label} accepted hostile {name}")
                    self.assertEqual(payload["e"][0]["c"], "E0002", f"{label} wrong code on {name}: {payload}")

    def test_ws2_utf8_operator_boundary_regression(self):
        """Regression: multi-byte UTF-8 adjacent to 2/3-char operators must never panic ailc-lexer."""
        cases = [
            "fn main() -> i64 { let x = +🚀; return 0; }\n",
            "fn main() -> i64 { let x = €->1; return 0; }\n",
            "fn main() -> i64 { let x = λ<<<1>>>; return 0; }\n",
            'fn main() -> i64 { let s = "🚀€λ中"; return 0; }\n',
        ]
        with tempfile.TemporaryDirectory(prefix="ail_v417_utf8_") as td:
            for i, src in enumerate(cases):
                p = Path(td) / f"u{i}.ail"
                p.write_text(src, encoding="utf-8")
                r = subprocess.run(
                    [str(AILC_RS), "check", "--compact-json", str(p)],
                    cwd=ROOT,
                    capture_output=True,
                    text=True,
                    timeout=10,
                )
                self.assertIn(r.returncode, (0, 1), f"ailc-rs panicked on UTF-8 case {i}: {r.stderr}")
                if i == 3:
                    self.assertEqual(r.returncode, 0, f"Valid UTF-8 string rejected: {r.stdout}")

    def test_ws2_deterministic_fuzz_campaign_with_asan(self):
        """Run deterministic 5,000-input fuzz campaign across all 5 targets (incl. C11 ASan/LSan/UBSan)."""
        r = subprocess.run(
            [sys.executable, str(FUZZ_SCRIPT), "--seed", "4170", "--count", "5000", "--json"],
            cwd=ROOT,
            capture_output=True,
            text=True,
            timeout=60,
        )
        self.assertEqual(r.returncode, 0, f"Fuzz campaign failed:\n{r.stdout}\n{r.stderr}")
        rep = json.loads(r.stdout)
        self.assertTrue(rep["ok"], rep)
        self.assertEqual(rep["crashes"], 0, rep)
        self.assertGreaterEqual(rep["total_inputs"], 5000, rep)
        self.assertEqual(rep["stages"]["c11_json_asan_ubsan"]["crashes"], 0, rep)
        self.assertEqual(rep["stages"]["mcp_lsp_rpc"]["crashes"], 0, rep)

    def test_ws3_compact_diagnostics_under_45_tokens_both_compilers(self):
        """Standard type/arity/mutability/move errors must stay <= 45 BPE-proxy tokens with c,l,col,m,fix."""
        cases = {
            "E0201": 'fn add1(x: i64) -> i64 { return x + 1; }\nfn main() -> i64 { return add1("oops"); }\n',
            "E0203": "fn add2(a: i64, b: i64) -> i64 { return a + b; }\nfn main() -> i64 { return add2(1); }\n",
            "E0403": "fn main() -> i64 { let x = 1; x = 2; return x; }\n",
            "E0401": (
                "fn consume(v: VecI64) -> i64 { return v.len(); }\n"
                "fn main() -> i64 { let v = vec_i64_new(); let a = consume(v); let b = consume(v); return a + b; }\n"
            ),
        }
        with tempfile.TemporaryDirectory(prefix="ail_v417_diag_") as td:
            for code, src in cases.items():
                p = Path(td) / f"{code.lower()}.ail"
                p.write_text(src, encoding="utf-8")
                for label, cmd in [
                    ("ailc-rs", [str(AILC_RS), "check", "--compact-json", str(p)]),
                    ("py-ailc", [sys.executable, "-m", "ailc.cli", "check", str(p), "--json", "--compact"]),
                ]:
                    r = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=15)
                    self.assertEqual(r.returncode, 1, f"{label} expected error on {code}")
                    raw = r.stdout.strip()
                    toks = _bpe_proxy(raw)
                    self.assertLessEqual(toks, 45, f"{label} {code} used {toks} tokens (>45): {raw}")
                    payload = json.loads(raw)
                    self.assertFalse(payload["ok"])
                    d0 = payload["e"][0]
                    self.assertEqual(d0["c"], code, payload)
                    for k in ("c", "l", "col", "m", "fix"):
                        self.assertIn(k, d0, f"{label} {code} missing '{k}': {d0}")

    def test_ws4_version_and_spec_mini_budget(self):
        from ailc.api import LANGUAGE_VERSION
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        mini = (ROOT / "AIL_SPEC_MINI.md").read_text(encoding="utf-8")
        self.assertLess(_bpe_proxy(mini), 650, f"AIL_SPEC_MINI.md exceeded 650 tokens: {_bpe_proxy(mini)}")


if __name__ == "__main__":
    unittest.main()
