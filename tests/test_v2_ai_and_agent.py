"""Tests for AIL v2.0.0: Extreme Speed, AI-Nativeness, and Agent-First Tooling."""
import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from ailc.agent_tools import AgentLockManager, check_source, explain_error, fix_source, generate_agent_context, index_project, refactor_rename
from ailc.lsp import AILLanguageServer
from ailc.pipeline import CompilerPipeline

ROOT = Path(__file__).resolve().parent.parent
AIL_CMD = [sys.executable, "-m", "ailc.cli"]


class TestAILv2(unittest.TestCase):
    def test_v2_ai_native_stack_example(self):
        res = subprocess.run([*AIL_CMD, "run", "--release", "examples/12_ai_v2_stack/main.ail"], cwd=ROOT, capture_output=True, text=True, timeout=30)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("AIL v2.0.0 AI-native stack verified!", res.stdout)

    def test_v2_llvm_and_rocm_backends(self):
        pipe = CompilerPipeline()
        src = 'pub fn fma_demo(a: f64, b: f64, c: f64) -> f64 { let p = a * b; return p + c; }\n'
        llvm_res = pipe.compile_source(src, "fma.ail", target="llvm")
        ll = llvm_res.artifact.content.decode("utf-8")
        self.assertIn("define dso_local double @fma_demo", ll)
        self.assertIn("fmul fast double", ll)

        ksrc = '@kernel\npub fn k(out: *mut f64, n: i64) { let i = block_idx_x() * block_dim_x() + thread_idx_x(); if i < n { out[i] = 1.0; } }\n'
        rocm_res = pipe.compile_source(ksrc, "k.ail", target="rocm")
        hip = rocm_res.artifact.content.decode("utf-8")
        self.assertIn("hip/hip_runtime.h", hip)
        self.assertIn("hipBlockIdx_x", hip)

    def test_v2_tensor_fusion_pass(self):
        pipe = CompilerPipeline()
        src = '''
        fn main() -> i64 {
            let a = tensor_fill(2, 2, 2.0);
            let b = tensor_fill(2, 2, 3.0);
            let c = tensor_fill(2, 2, 1.0);
            let y = tensor_add(tensor_mul(a, b), c);
            return 0;
        }
        '''
        res = pipe.compile_source(src, "fuse.ail")
        self.assertEqual(res.mir.pass_stats["tensor-fusion"], 1)

    def test_v2_deterministic_byte_identical_builds(self):
        src = 'fn main() -> i64 { println("deterministic"); return 0; }\n'
        pipe = CompilerPipeline()
        with tempfile.TemporaryDirectory() as td:
            b1 = Path(td) / "bin1"
            b2 = Path(td) / "bin2"
            pipe.compile_source(src, "det.ail", output_path=b1, release=True)
            pipe.compile_source(src, "det.ail", output_path=b2, release=True)
            h1 = hashlib.sha256(b1.read_bytes()).hexdigest()
            h2 = hashlib.sha256(b2.read_bytes()).hexdigest()
            self.assertEqual(h1, h2)

    def test_v2_agent_fix_idempotent(self):
        # Test E0403 (missing mut) + E0401 (use after move) + E0202 (missing std::math import)
        buggy = '''
fn main() -> i64 {
    let x = 1;
    x = 2;
    let a = tensor_zeros(2, 2);
    let b = a;
    let c = a;
    let s = sigmoid_f64(0.0);
    return 0;
}
'''
        r1 = fix_source(buggy, "buggy.ail")
        self.assertTrue(r1["ok"], r1["remaining_diagnostics"])
        self.assertEqual(len(r1["fixes_applied"]), 3)
        # Idempotency check: running fix_source again makes 0 changes
        r2 = fix_source(r1["fixed_source"], "buggy.ail")
        self.assertTrue(r2["ok"])
        self.assertFalse(r2["changed"])

    def test_v2_agent_explain_index_context_refactor_locks(self):
        exp = explain_error("E0301")
        self.assertTrue(exp["ok"])
        self.assertIn("failing", exp)
        self.assertIn("passing", exp)

        idx = index_project(ROOT / "stdlib")
        self.assertGreaterEqual(idx["module_count"], 24)
        self.assertGreater(idx["symbol_count"], 20)

        with tempfile.TemporaryDirectory() as td:
            td_p = Path(td)
            ctx_path = generate_agent_context(ROOT / "stdlib", td_p / "AIL.agent.md")
            self.assertIn("AIL Agent Context", ctx_path.read_text(encoding="utf-8"))

            f = td_p / "sample.ail"
            f.write_text("fn old_name(x: i64) -> i64 { return x; }\nfn main() -> i64 { return old_name(1); }\n", encoding="utf-8")
            ref = refactor_rename(f, "old_name", "new_name", apply=True)
            self.assertTrue(ref["ok"])
            self.assertIn("new_name(1)", f.read_text(encoding="utf-8"))

            mgr = AgentLockManager(td_p)
            self.assertTrue(mgr.lock_file("agent-1", "src/main.ail")["ok"])
            self.assertFalse(mgr.lock_file("agent-2", "src/main.ail")["ok"])
            self.assertTrue(mgr.unlock_file("agent-1", "src/main.ail")["ok"])

    def test_v2_lsp_3_17_capabilities(self):
        srv = AILLanguageServer()
        init = srv.handle_message({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})[0]
        caps = init["result"]["capabilities"]
        self.assertTrue(caps["codeActionProvider"])
        self.assertTrue(caps["definitionProvider"])
        self.assertTrue(caps["renameProvider"])
        self.assertTrue(caps["inlayHintProvider"])

        src = "fn helper(x: i64) -> i64 { return x; }\nfn main() { let a = tensor_zeros(2, 3); let b = helper(1); }\n"
        srv.handle_message({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": "file:///a.ail", "text": src}}})
        syms = srv.handle_message({"jsonrpc": "2.0", "id": 2, "method": "textDocument/documentSymbol", "params": {"textDocument": {"uri": "file:///a.ail"}}})[0]["result"]
        self.assertEqual({s["name"] for s in syms}, {"helper", "main"})
        hints = srv.handle_message({"jsonrpc": "2.0", "id": 3, "method": "textDocument/inlayHint", "params": {"textDocument": {"uri": "file:///a.ail"}}})[0]["result"]
        self.assertIn("Tensor<f64, [2, 3]>", hints[0]["label"])

    def test_v2_cli_json_verify_setup_test_formats(self):
        r_setup = subprocess.run([*AIL_CMD, "setup", "--json"], cwd=ROOT, capture_output=True, text=True)
        self.assertEqual(r_setup.returncode, 0)
        self.assertTrue(json.loads(r_setup.stdout)["ok"])

        r_ver = subprocess.run([*AIL_CMD, "verify", "stdlib", "--json"], cwd=ROOT, capture_output=True, text=True)
        self.assertEqual(r_ver.returncode, 0, r_ver.stdout)
        self.assertTrue(json.loads(r_ver.stdout)["ok"])

        with tempfile.TemporaryDirectory() as td:
            tf = Path(td) / "snap_test.ail"
            tf.write_text('@test\nfn t_one() { assert_eq(1 + 1, 2); }\n', encoding="utf-8")
            r_json = subprocess.run([*AIL_CMD, "test", tf.as_posix(), "--format", "json", "--snapshot", "--repro", "42"], cwd=ROOT, capture_output=True, text=True)
            self.assertEqual(r_json.returncode, 0, r_json.stdout + r_json.stderr)
            data = json.loads(r_json.stdout)
            self.assertTrue(data["ok"])
            self.assertEqual(data["seed"], 42)
            r_chk = subprocess.run([*AIL_CMD, "test", tf.as_posix(), "--format", "tap", "--snapshot", "--check"], cwd=ROOT, capture_output=True, text=True)
            self.assertEqual(r_chk.returncode, 0, r_chk.stdout)
            self.assertIn("TAP version 14", r_chk.stdout)


if __name__ == "__main__":
    unittest.main()
