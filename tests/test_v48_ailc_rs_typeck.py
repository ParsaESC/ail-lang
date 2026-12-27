"""AIL v4.8.0 Tests: ailc-rs Full Type Checker & Inference Differential Parity Suite."""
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


class TestV48AilcRsTypeck(unittest.TestCase):
    """WS1-WS4: Portable build.sh, full typeck (generics/traits/match/closures/?/contracts), and differential parity."""

    @classmethod
    def setUpClass(cls):
        if not os.path.exists(AILC_RS):
            build_sh = os.path.join(REPO_ROOT, "ailc-rs", "build.sh")
            r = subprocess.run(["sh", build_sh], capture_output=True, text=True, cwd=REPO_ROOT)
            if r.returncode != 0:
                raise RuntimeError(f"ailc-rs build failed:\n{r.stderr}")

    def test_ws1_build_sh_uses_portable_wc_c(self):
        with open(os.path.join(REPO_ROOT, "ailc-rs", "build.sh"), "r", encoding="utf-8") as f:
            sh = f.read()
        self.assertIn("wc -c < target/ailc-rs", sh)
        self.assertNotIn("stat -c%s", sh)

    def test_ws2_positive_generics_traits_match_closures_try_contracts(self):
        src = """
trait Doubleable {
    fn doubled(&self) -> i64;
}

struct Num { val: i64 }

impl Doubleable for Num {
    fn doubled(&self) -> i64 = self.val * 2;
}

fn id<T>(x: T) -> T = x;

fn apply_double<T: Doubleable>(x: T) -> i64 = x.doubled();

enum Status { Ready(i64), Empty }

@pre(x >= 0)
@post(result >= x)
fn safe_inc(x: i64) -> i64 = x + 1;

fn opt_pipeline(o: Option<i64>) -> Option<i64> {
    let v = o?;
    Option::Some(v + 1)
}

fn main() -> i64 {
    let n: i64 = id(21);
    let box_n = Num { val: n };
    let d = apply_double(box_n);
    let st = Status::Ready(d);
    let out = match st {
        Status::Ready(v) => v,
        Status::Empty => 0,
    };
    let k = 2;
    let xs = [1, 2, 3];
    let ys = xs.filter(|x| x > 1).map(|x| x + k);
    let _s = ys.fold(0, |acc, x| acc + x);
    let _o = opt_pipeline(Option::Some(out));
    safe_inc(out)
}
"""
        with tempfile.TemporaryDirectory() as td:
            p = os.path.join(td, "pos_typeck.ail")
            with open(p, "w", encoding="utf-8") as f:
                f.write(src)
            r_rs = _run_ailc_rs(["check", "--compact-json", p])
            self.assertEqual(r_rs.returncode, 0, f"ailc-rs failed valid program: {r_rs.stdout}")
            self.assertTrue(json.loads(r_rs.stdout)["ok"])
            r_py = _run_py_ailc(p)
            self.assertEqual(r_py.returncode, 0, f"Python ailc failed valid program: {r_py.stdout}")
            self.assertTrue(json.loads(r_py.stdout)["ok"])

    def test_ws3_differential_parity_all_valid_repo_files(self):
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
            self.assertTrue(json.loads(r_rs.stdout)["ok"])

            r_py = _run_py_ailc(af)
            self.assertEqual(r_py.returncode, 0, f"Python ailc failed on {af}: {r_py.stdout}")
            self.assertTrue(json.loads(r_py.stdout)["ok"])

        median_ms = statistics.median(rs_latencies_ms)
        self.assertLess(median_ms, 50.0, f"ailc-rs median latency too high: {median_ms:.2f} ms")

    def test_ws3_differential_parity_negative_matrix(self):
        """Compare ailc-rs vs Python ailc across E0201, E0202, E0203, E0204, E0205, E0403, E0603."""
        cases = [
            ("e0201_type_mismatch", "E0201", 'fn main() -> i64 { let x: i64 = "bad"; x }'),
            ("e0201_generic_return", "E0201", 'fn id<T>(x: T) -> T = x;\nfn main() -> i64 { let s: str = id(42); 0 }'),
            ("e0201_try_wrong_ret", "E0201", 'fn bad(o: Option<i64>) -> i64 { let v = o?; v }'),
            ("e0201_pre_nonbool", "E0201", '@pre(42)\nfn f(x: i64) -> i64 = x;\nfn main() -> i64 = f(1);'),
            ("e0201_post_nonbool", "E0201", '@post(result + 1)\nfn f(x: i64) -> i64 = x;\nfn main() -> i64 = f(1);'),
            ("e0202_undefined_fn", "E0202", 'fn main() -> i64 { nope(1) }'),
            ("e0203_wrong_arity", "E0203", 'fn add(a: i64, b: i64) -> i64 = a + b;\nfn main() -> i64 = add(1);'),
            ("e0204_match_user_enum", "E0204", 'enum Color { Red, Green, Blue }\nfn f(c: Color) -> i64 { match c { Color::Red => 1, Color::Green => 2 } }'),
            ("e0204_match_option", "E0204", 'fn f(o: Option<i64>) -> i64 { match o { Option::Some(v) => v } }'),
            ("e0205_trait_bound", "E0205", 'trait Show { fn show(&self) -> i64; }\nstruct S { x: i64 }\nfn use_show<T: Show>(v: T) -> i64 { 0 }\nfn main() -> i64 { let s = S { x: 1 }; use_show(s) }'),
            ("e0205_missing_trait_method", "E0205", 'trait Show { fn show(&self) -> i64; fn tag(&self) -> i64; }\nstruct S { x: i64 }\nimpl Show for S { fn show(&self) -> i64 = self.x; }\nfn main() -> i64 = 0;'),
            ("e0403_closure_mutation", "E0403", 'fn main() -> i64 { let mut x = 1; let f = |a: i64| { x = a; x }; f(2) }'),
            ("e0603_closure_noncopy", "E0603", 'fn main() -> i64 { let v = vec_i64_new(); let f = |a: i64| v.len() + a; f(1) }'),
            ("e0603_closure_escape", "E0603", 'fn make() -> fn(i64) -> i64 { let k = 5; |x: i64| x + k }\nfn main() -> i64 = 0;'),
        ]
        with tempfile.TemporaryDirectory() as td:
            for name, exp_code, src in cases:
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
                    self.assertFalse(d_rs["ok"])
                    self.assertFalse(d_py["ok"])

                    rs_codes = {e["c"] for e in d_rs["e"]}
                    py_codes = {e["c"] for e in d_py["e"]}
                    self.assertIn(exp_code, rs_codes, f"ailc-rs missing {exp_code} on {name}: {d_rs}")
                    self.assertIn(exp_code, py_codes, f"Python ailc missing {exp_code} on {name}: {d_py}")

                    for err in d_rs["e"]:
                        toks = count_tokens(json.dumps(err))["bpe_proxy"]
                        self.assertLessEqual(toks, 50, f"ailc-rs diagnostic exceeded 50 tokens on {name}: {toks} ({err})")

    def test_ws4_version_and_spec_token_budget(self):
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        with open(os.path.join(REPO_ROOT, "AIL_SPEC_MINI.md"), "r", encoding="utf-8") as f:
            spec = f.read()
        toks = count_tokens(spec)["bpe_proxy"]
        self.assertLess(toks, 650, f"AIL_SPEC_MINI.md exceeded 650 tokens: {toks}")


if __name__ == "__main__":
    unittest.main()
