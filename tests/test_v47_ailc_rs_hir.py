"""AIL v4.7.0 Tests: ailc-rs Multi-File HIR, Transitive Import Graph, Prelude Shadowing & Differential Parity."""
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


def _run_ailc_rs(args: list[str], cwd: str | None = None) -> subprocess.CompletedProcess:
    return subprocess.run([AILC_RS] + args, capture_output=True, text=True, cwd=cwd or REPO_ROOT)


class TestV47AilcRsHir(unittest.TestCase):
    """WS1-WS3: Multi-file import resolution, cycle detection, HIR JSON, prelude shadowing & parity."""

    @classmethod
    def setUpClass(cls):
        if not os.path.exists(AILC_RS):
            build_sh = os.path.join(REPO_ROOT, "ailc-rs", "build.sh")
            r = subprocess.run(["sh", build_sh], capture_output=True, text=True, cwd=REPO_ROOT)
            if r.returncode != 0:
                raise RuntimeError(f"ailc-rs build failed:\n{r.stderr}")

    def test_ws1_multifile_import_graph_and_search_path(self):
        with tempfile.TemporaryDirectory() as td:
            inc_dir = os.path.join(td, "libs")
            os.makedirs(inc_dir, exist_ok=True)

            with open(os.path.join(inc_dir, "ext_math.ail"), "w", encoding="utf-8") as f:
                f.write(
                    "pub const SCALE: i64 = 10;\n"
                    "pub fn triple(x: i64) -> i64 = x * 3;\n"
                )

            with open(os.path.join(td, "helper.ail"), "w", encoding="utf-8") as f:
                f.write(
                    "use ext_math;\n"
                    "pub struct Point { x: i64, y: i64 }\n"
                    "pub fn add_scaled(p: Point) -> i64 = triple(p.x) + p.y + SCALE;\n"
                )

            main_path = os.path.join(td, "main.ail")
            with open(main_path, "w", encoding="utf-8") as f:
                f.write(
                    "use helper;\n"
                    "fn main() -> i64 {\n"
                    "    let p = Point { x: 4, y: 5 };\n"
                    "    add_scaled(p)\n"
                    "}\n"
                )

            # 1. check --compact-json with -I search path resolves transitive symbols (zero false E0202)
            r_chk = _run_ailc_rs(["check", "-I", inc_dir, "--compact-json", main_path])
            self.assertEqual(r_chk.returncode, 0, f"check failed: {r_chk.stdout} {r_chk.stderr}")
            d_chk = json.loads(r_chk.stdout)
            self.assertTrue(d_chk["ok"])
            self.assertEqual(d_chk["mod"], 3)
            self.assertEqual(len(d_chk["fp"]), 16)

            # 2. hir --json dumps modules, imports, functions, structs, enums, traits, consts, fingerprint
            r_hir = _run_ailc_rs(["hir", "-I", inc_dir, "--json", main_path])
            self.assertEqual(r_hir.returncode, 0, f"hir failed: {r_hir.stdout} {r_hir.stderr}")
            d_hir = json.loads(r_hir.stdout)
            for key in ("modules", "imports", "functions", "structs", "enums", "traits", "consts", "fingerprint"):
                self.assertIn(key, d_hir, f"hir --json missing key: {key}")
            self.assertEqual(len(d_hir["modules"]), 3)
            self.assertEqual(len(d_hir["imports"]), 2)
            fn_names = {fn["name"] for fn in d_hir["functions"]}
            self.assertTrue({"main", "add_scaled", "triple"}.issubset(fn_names))
            struct_names = {s["name"] for s in d_hir["structs"]}
            self.assertIn("Point", struct_names)
            const_names = {c["name"] for c in d_hir["consts"]}
            self.assertIn("SCALE", const_names)
            fp_before = d_hir["fingerprint"]
            self.assertTrue(fp_before.startswith(d_chk["fp"]))

            # 3. Editing an imported file immediately invalidates transitive fingerprint
            with open(os.path.join(inc_dir, "ext_math.ail"), "w", encoding="utf-8") as f:
                f.write(
                    "pub const SCALE: i64 = 20;\n"
                    "pub fn triple(x: i64) -> i64 = x * 3;\n"
                )
            r_hir2 = _run_ailc_rs(["hir", "-I", inc_dir, "--json", main_path])
            self.assertEqual(r_hir2.returncode, 0)
            fp_after = json.loads(r_hir2.stdout)["fingerprint"]
            self.assertNotEqual(fp_before, fp_after, "Transitive fingerprint must change when imported module changes")

    def test_ws1_circular_import_rejected_cleanly(self):
        with tempfile.TemporaryDirectory() as td:
            a_path = os.path.join(td, "a.ail")
            b_path = os.path.join(td, "b.ail")
            with open(a_path, "w", encoding="utf-8") as f:
                f.write("use b;\nfn fa() -> i64 = 1;\n")
            with open(b_path, "w", encoding="utf-8") as f:
                f.write("use a;\nfn fb() -> i64 = 2;\n")

            r_chk = _run_ailc_rs(["check", "--compact-json", a_path])
            self.assertEqual(r_chk.returncode, 1, f"Circular import must exit 1: {r_chk.stdout}")
            d = json.loads(r_chk.stdout)
            self.assertFalse(d["ok"])
            self.assertGreaterEqual(len(d["e"]), 1)
            self.assertEqual(d["e"][0]["c"], "E0002")
            self.assertIn("circular", d["e"][0]["m"].lower())
            toks = count_tokens(json.dumps(d["e"][0]))["bpe_proxy"]
            self.assertLessEqual(toks, 50, f"Compact diagnostic exceeded 50 tokens: {toks}")

            r_hir = _run_ailc_rs(["hir", "--json", a_path])
            self.assertEqual(r_hir.returncode, 1)
            self.assertFalse(json.loads(r_hir.stdout)["ok"])

    def test_ws2_cross_module_error_detection_and_token_budget(self):
        with tempfile.TemporaryDirectory() as td:
            with open(os.path.join(td, "lib.ail"), "w", encoding="utf-8") as f:
                f.write("pub fn add2(a: i64, b: i64) -> i64 = a + b;\n")
            main_path = os.path.join(td, "main.ail")
            with open(main_path, "w", encoding="utf-8") as f:
                f.write("use lib;\nfn main() -> i64 = add2(1);\n")

            r = _run_ailc_rs(["check", "--compact-json", main_path])
            self.assertEqual(r.returncode, 1, f"Arity mismatch across module must exit 1: {r.stdout}")
            d = json.loads(r.stdout)
            self.assertFalse(d["ok"])
            self.assertEqual(d["e"][0]["c"], "E0203")
            toks = count_tokens(json.dumps(d["e"][0]))["bpe_proxy"]
            self.assertLessEqual(toks, 50, f"Compact diagnostic exceeded 50 tokens: {toks}")

    def test_ws2_prelude_option_result_and_user_shadowing(self):
        with tempfile.TemporaryDirectory() as td:
            # Unshadowed: prelude Option & Result injected
            p_unshadowed = os.path.join(td, "unshadowed.ail")
            with open(p_unshadowed, "w", encoding="utf-8") as f:
                f.write(
                    "fn wrap(x: i64) -> Option<i64> = Option::Some(x);\n"
                    "fn main() -> i64 { let _o = wrap(1); 0 }\n"
                )
            r1 = _run_ailc_rs(["hir", "--json", p_unshadowed])
            self.assertEqual(r1.returncode, 0, r1.stdout)
            d1 = json.loads(r1.stdout)
            enums1 = {e["name"]: e["prelude"] for e in d1["enums"]}
            self.assertEqual(enums1.get("Option"), True)
            self.assertEqual(enums1.get("Result"), True)

            # Shadowed: user defines custom Option & Result without conflict
            p_shadowed = os.path.join(td, "shadowed.ail")
            with open(p_shadowed, "w", encoding="utf-8") as f:
                f.write(
                    "enum Option { CustomSome(i64), CustomNone }\n"
                    "enum Result { CustomOk(i64), CustomErr(i64) }\n"
                    "fn main() -> i64 {\n"
                    "    let o = Option::CustomSome(42);\n"
                    "    match o { Option::CustomSome(v) => v, Option::CustomNone => 0 }\n"
                    "}\n"
                )
            r2_hir = _run_ailc_rs(["hir", "--json", p_shadowed])
            self.assertEqual(r2_hir.returncode, 0, r2_hir.stdout)
            d2 = json.loads(r2_hir.stdout)
            enums2 = {e["name"]: e["prelude"] for e in d2["enums"]}
            self.assertEqual(enums2.get("Option"), False)
            self.assertEqual(enums2.get("Result"), False)

            r2_chk = _run_ailc_rs(["check", "--compact-json", p_shadowed])
            self.assertEqual(r2_chk.returncode, 0, f"Shadowed Option/Result failed check: {r2_chk.stdout}")

    def test_ws3_differential_parity_all_repo_files(self):
        ail_files = sorted(
            f for d in ("examples", "tools", "frameworks", "stdlib")
            for f in glob.glob(os.path.join(REPO_ROOT, d, "**", "*.ail"), recursive=True)
        )
        self.assertGreaterEqual(len(ail_files), 55)

        rs_latencies_ms = []
        for af in ail_files:
            t0 = time.perf_counter()
            r_rs = _run_ailc_rs(["check", "--compact-json", af])
            rs_latencies_ms.append((time.perf_counter() - t0) * 1000.0)
            self.assertEqual(r_rs.returncode, 0, f"ailc-rs failed on {af}: {r_rs.stdout}")
            self.assertTrue(json.loads(r_rs.stdout)["ok"], f"ailc-rs ok!=true on {af}")

            r_py = subprocess.run(
                [sys.executable, "-m", "ailc.cli", "check", af, "--json", "--compact"],
                capture_output=True, text=True, cwd=REPO_ROOT,
            )
            self.assertEqual(r_py.returncode, 0, f"Python ailc failed on {af}: {r_py.stdout}")
            self.assertTrue(json.loads(r_py.stdout)["ok"], f"Python ailc ok!=true on {af}")

        median_ms = statistics.median(rs_latencies_ms)
        self.assertLess(median_ms, 50.0, f"ailc-rs median check latency unexpectedly slow: {median_ms:.2f} ms")

    def test_ws4_version_and_spec_token_budget(self):
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        with open(os.path.join(REPO_ROOT, "AIL_SPEC_MINI.md"), "r", encoding="utf-8") as f:
            spec = f.read()
        toks = count_tokens(spec)["bpe_proxy"]
        self.assertLess(toks, 650, f"AIL_SPEC_MINI.md exceeded 650 tokens: {toks}")


if __name__ == "__main__":
    unittest.main()
