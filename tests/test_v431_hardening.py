"""AIL v4.3.1 Hardening Tests: FStringExpr Move/Borrow Checker, NULL Guard, and Collection Stress Tests."""
from __future__ import annotations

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


def _run_asan(bin_path: str) -> subprocess.CompletedProcess:
    env = dict(os.environ)
    env["ASAN_OPTIONS"] = "detect_leaks=1"
    env["UBSAN_OPTIONS"] = "print_stacktrace=1:halt_on_error=1"
    return subprocess.run([bin_path], capture_output=True, text=True, env=env)


class TestV431Workstream1AuditFixes(unittest.TestCase):
    """WS1: FStringExpr move/borrow checking, NULL guard, and honest ring-buffer documentation."""

    def _assert_e0401(self, src: str, label: str) -> None:
        pipe = CompilerPipeline()
        with self.assertRaises(CompileError, msg=f"{label} should raise CompileError(E0401)") as ctx:
            pipe.compile_source(src, f"{label}.ail", target="native")
        codes = [d.code for d in ctx.exception.diagnostics]
        self.assertIn("E0401", codes, f"{label}: expected E0401, got {codes}")

    def test_ws1_1_fstring_use_after_move_all_four_repros(self):
        # Repro 1: VecI64 moved then interpolated in f-string
        self._assert_e0401(
            """
fn main() -> i64 {
    let v = vec_i64_new();
    let w = v;
    let _s = f"{v.len()}";
    w.len()
}
""",
            "fstring_uam_veci64",
        )

        # Repro 2: VecStr moved then interpolated in f-string
        self._assert_e0401(
            """
fn main() -> i64 {
    let v = ["a"];
    let w = v;
    let _s = f"{v.len()}";
    w.len()
}
""",
            "fstring_uam_vecstr",
        )

        # Repro 3: MapI64 moved then interpolated in f-string
        self._assert_e0401(
            """
fn main() -> i64 {
    let m = map_i64_new();
    let m2 = m;
    let _s = f"{m.len()}";
    m2.len()
}
""",
            "fstring_uam_mapi64",
        )

        # Repro 4: VecStr moved into function call then interpolated in println(f"...")
        self._assert_e0401(
            """
fn take_v(v: VecStr) -> i64 = v.len();
fn main() {
    let v = ["a"];
    let _n = take_v(v);
    println(f"{v.len()}");
}
""",
            "fstring_uam_fn_call",
        )

    def test_ws1_1_compound_expr_use_after_move_audit(self):
        # IfExpr branch use-after-move
        self._assert_e0401(
            """
fn main() -> i64 {
    let v = ["a"];
    let w = v;
    let n = if true { v.len() } else { 0 };
    n + w.len()
}
""",
            "if_expr_uam",
        )

        # TupleLitExpr use-after-move
        self._assert_e0401(
            """
fn main() -> i64 {
    let v = ["a"];
    let w = v;
    let _t = (v.len(), 1);
    w.len()
}
""",
            "tuple_lit_uam",
        )

        # ArrayLitExpr use-after-move
        self._assert_e0401(
            """
fn main() -> i64 {
    let v = vec_i64_new();
    let w = v;
    let _a = [v.len(), 2];
    w.len()
}
""",
            "array_lit_uam",
        )

        # StructLitExpr use-after-move
        self._assert_e0401(
            """
struct BoxLen { n: i64 }
fn main() -> i64 {
    let v = ["a"];
    let w = v;
    let b = BoxLen { n: v.len() };
    b.n + w.len()
}
""",
            "struct_lit_uam",
        )

        # MatchExpr scrutinee / arm use-after-move
        self._assert_e0401(
            """
fn main() -> i64 {
    let v = ["a"];
    let w = v;
    let n = match v.len() {
        0 => 0,
        _ => 1,
    };
    n + w.len()
}
""",
            "match_expr_uam",
        )

    def test_ws1_2_vec_str_push_null_guard_asan(self):
        rt_src = os.path.join(REPO_ROOT, "runtime", "src", "ail_runtime.c")
        rt_inc = os.path.join(REPO_ROOT, "runtime", "include")
        with open(rt_src, "r", encoding="utf-8") as f:
            c_text = f.read()
        idx = c_text.find("void ail_vec_str_push(")
        self.assertGreater(idx, -1)
        self.assertIn("if (!v) return;", c_text[idx:idx + 200])

        # Execute a tiny strict-C11 + ASan/UBSan harness calling ail_vec_str_push(NULL, "safe")
        harness = """
#include "ail_runtime.h"
int main(void) {
    ail_vec_str_push(NULL, "safe");
    ail_vec_str_push(NULL, NULL);
    return 0;
}
"""
        with tempfile.TemporaryDirectory() as td:
            c_path = os.path.join(td, "null_guard.c")
            bin_path = os.path.join(td, "null_guard")
            with open(c_path, "w", encoding="utf-8") as f:
                f.write(harness)
            c1 = subprocess.run(
                [
                    "gcc", "-std=c11", "-O1", "-g", "-fsanitize=address,undefined,leak",
                    "-Wall", "-Wextra", "-Werror", "-Wno-unknown-pragmas",
                    f"-I{rt_inc}", c_path, rt_src, "-lm", "-lpthread", "-o", bin_path,
                ],
                capture_output=True, text=True,
            )
            self.assertEqual(c1.returncode, 0, f"NULL guard harness failed compile:\n{c1.stderr}")
            run = _run_asan(bin_path)
            self.assertEqual(run.returncode, 0, f"NULL guard harness failed ASan:\n{run.stderr}")

    def test_ws1_3_gaps_documents_vec_str_pop_ring_buffer_cap(self):
        with open(os.path.join(REPO_ROOT, "GAPS.md"), "r", encoding="utf-8") as f:
            gaps = f.read()
        self.assertIn("ail_vec_str_pop", gaps)
        self.assertIn("4095", gaps)


class TestV431Workstream2CollectionStress(unittest.TestCase):
    """WS2: VecStr & MapI64 stress and edge-case tests under strict C11 + ASan/LSan/UBSan."""

    def test_ws2_1_map_i64_heavy_tombstone_churn_rehashes_asan(self):
        src = """
fn main() -> i64 {
    let mut m = map_i64_new();
    // Phase 1: Insert 300 distinct keys (triggers multiple table doublings)
    for i in 0..300 {
        let k = f"key_{i}";
        m.set(k, i * 10 + 1);
    }
    assert_eq(m.len(), 300);

    // Phase 2: Delete 200 keys (heavy tombstone creation)
    for i in 0..200 {
        let k = f"key_{i}";
        assert(m.del(k), "expected delete to succeed");
    }
    assert_eq(m.len(), 100);
    assert(!m.del("key_0"), "double delete must return false");
    assert(!m.has("key_199"), "deleted key must not exist");
    assert(m.has("key_200"), "live key must exist");
    assert_eq(m.get("key_250"), 2501);

    // Phase 3: Re-insert 150 previously deleted keys + 100 brand-new keys (triggers rehash over tombstones)
    for i in 0..150 {
        let k = f"key_{i}";
        m.set(k, i * 100);
    }
    for i in 300..400 {
        let k = f"key_{i}";
        m.set(k, i + 7);
    }
    assert_eq(m.len(), 350);

    // Phase 4: Overwrite existing live keys (must not create duplicates or change len)
    for i in 200..250 {
        let k = f"key_{i}";
        m.set(k, i * 2);
    }
    assert_eq(m.len(), 350);

    // Verify exact key equality, no lost keys, no duplicate keys
    for i in 0..150 {
        let k = f"key_{i}";
        assert(m.has(k), "reinserted key missing");
        assert_eq(m.get(k), i * 100);
    }
    for i in 150..200 {
        let k = f"key_{i}";
        assert(!m.has(k), "deleted key resurrected");
        assert_eq(m.get(k), 0);
    }
    for i in 200..250 {
        let k = f"key_{i}";
        assert(m.has(k), "overwritten key missing");
        assert_eq(m.get(k), i * 2);
    }
    for i in 250..300 {
        let k = f"key_{i}";
        assert(m.has(k), "untouched key missing");
        assert_eq(m.get(k), i * 10 + 1);
    }
    for i in 300..400 {
        let k = f"key_{i}";
        assert(m.has(k), "new key missing");
        assert_eq(m.get(k), i + 7);
    }

    let ks = m.keys();
    assert_eq(ks.len(), 350);
    0
}
"""
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "map_churn_asan", asan=True)
            run = _run_asan(bin_path)
            self.assertEqual(run.returncode, 0, f"MapI64 churn failed ASan/LSan/UBSan:\n{run.stderr}")

    def test_ws2_2_empty_key_long_strings_clone_independence_and_raii_order_asan(self):
        long_str = "long_" + ("0123456789abcdef" * 80)  # 1,285 bytes
        src = f"""
fn main() -> i64 {{
    let mut m = map_i64_new();
    // Empty string key ""
    m.set("", 42);
    assert(m.has(""), "empty key must exist");
    assert_eq(m.get(""), 42);

    // Long string key (1,285 bytes)
    let long_k = "{long_str}";
    assert(str_len(long_k) > 1200, "long key should exceed 1200 bytes");
    m.set(long_k, 999);
    assert(m.has(long_k), "long key must exist");
    assert_eq(m.get(long_k), 999);

    // Clone independence for MapI64 + nested scope RAII drop order
    if true {{
        let mut m_clone = m.clone();
        m_clone.set("", 777);
        m_clone.set("only_in_clone", 123);
        assert(m_clone.del(long_k), "clone delete long key");
        assert_eq(m_clone.get(""), 777);
        assert_eq(m_clone.len(), 2);
        // Original must be unaffected
        assert_eq(m.get(""), 42);
        assert(m.has(long_k), "original long key must remain");
        assert(!m.has("only_in_clone"), "original must not see clone key");
        assert_eq(m.len(), 2);
    }}
    // Original still intact after clone dropped at inner scope exit
    assert_eq(m.get(""), 42);
    assert_eq(m.get(long_k), 999);

    // Long strings + clone independence for VecStr
    let mut vs = vec_str_new();
    vs.push("");
    vs.push(long_k);
    if true {{
        let mut vs_clone = vs.clone();
        vs_clone.set(0, "mutated");
        vs_clone.push("extra");
        assert_eq(vs_clone.len(), 3);
        assert(str_eq(vs_clone.get(0), "mutated"), "clone slot 0 mutated");
        // Original unaffected
        assert_eq(vs.len(), 2);
        assert(str_eq(vs.get(0), ""), "original slot 0 intact");
        assert(str_eq(vs.get(1), long_k), "original slot 1 intact");
    }}
    assert_eq(vs.len(), 2);
    assert(str_eq(vs.get(1), long_k), "original slot 1 intact after inner drop");
    0
}}
"""
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "edge_clone_asan", asan=True)
            run = _run_asan(bin_path)
            self.assertEqual(run.returncode, 0, f"Edge/clone/RAII test failed ASan/LSan/UBSan:\n{run.stderr}")

    def test_ws2_3_vec_str_self_aliasing_across_realloc_asan(self):
        src = """
fn main() -> i64 {
    let mut v = vec_str_new();
    v.push("seed_value_for_self_alias");
    // Self-alias set: v.set(0, v.get(0)) must copy before freeing old slot
    for _i in 0..10 {
        v.set(0, v.get(0));
    }
    assert(str_eq(v.get(0), "seed_value_for_self_alias"), "self-alias set corrupted value");

    // Self-alias push across multiple realloc doublings (cap 16 -> 32 -> 64)
    for i in 0..50 {
        let src_val = v.get(i);
        v.push(src_val);
    }
    assert_eq(v.len(), 51);
    for i in 0..51 {
        assert(str_eq(v.get(i), "seed_value_for_self_alias"), "self-alias push corrupted value");
    }

    // Direct nested call form: v.push(v.get(0)) across another realloc (64 -> 128)
    for _i in 0..30 {
        v.push(v.get(0));
    }
    assert_eq(v.len(), 81);
    assert(str_eq(v.get(80), "seed_value_for_self_alias"), "direct self-alias push corrupted value");
    0
}
"""
        with tempfile.TemporaryDirectory() as td:
            bin_path, _ = _compile_strict_c11(src, td, "vec_self_alias_asan", asan=True)
            run = _run_asan(bin_path)
            self.assertEqual(run.returncode, 0, f"VecStr self-alias test failed ASan/LSan/UBSan:\n{run.stderr}")


class TestV431Workstream3ReleaseGates(unittest.TestCase):
    """WS3: Version bump and AIL_SPEC_MINI.md token budget."""

    def test_ws3_version_and_spec_budget(self):
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        with open(os.path.join(REPO_ROOT, "AIL_SPEC_MINI.md"), "r", encoding="utf-8") as f:
            spec = f.read()
        toks = count_tokens(spec)["bpe_proxy"]
        self.assertLess(toks, 650, f"AIL_SPEC_MINI.md exceeded 650 tokens: {toks}")


if __name__ == "__main__":
    unittest.main()
