"""Tests for AIL toolchain: fmt, lint, doc, test runner, bench runner, REPL, and LSP server."""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from ailc.docgen import generate_docs
from ailc.fmt import format_source
from ailc.lint import lint_source
from ailc.lsp import AILLanguageServer
from ailc.pipeline import CompilerPipeline
from ailc.repl import eval_snippet

ROOT = Path(__file__).resolve().parent.parent
AIL_CMD = [sys.executable, "-m", "ailc.cli"]
AIL_ENV = {**os.environ, "PYTHONPATH": str(ROOT) + (os.pathsep + os.environ["PYTHONPATH"] if os.environ.get("PYTHONPATH") else "")}


class TestToolchain(unittest.TestCase):
    def test_formatter(self):
        messy = "fn main()->i64{\nlet x=1;\nreturn x;\n}\n"
        formatted = format_source(messy)
        self.assertIn("    let x=1;\n", formatted)

    def test_linter(self):
        src = 'struct bad_name { x: i64 }\nfn BadFn() { let mut unused = 1; let mut never_mut = 2; println(never_mut); }\n'
        diags = lint_source(src, "lint.ail")
        codes = {d.code for d in diags}
        self.assertIn("W0001", codes)
        self.assertIn("W0002", codes)
        self.assertIn("W0003", codes)
        self.assertIn("W0004", codes)

    def test_docgen_stdlib(self):
        with tempfile.TemporaryDirectory() as td:
            idx = generate_docs(list((ROOT / "stdlib").glob("*.ail")), Path(td), title="AIL Stdlib")
            self.assertTrue(idx.exists())
            html = idx.read_text(encoding="utf-8")
            self.assertIn("linear_tanh", html)
            self.assertIn("sigmoid_f64", html)

    def test_repl_eval(self):
        pipe = CompilerPipeline()
        hist = ["let x = 20;"]
        out = eval_snippet(hist, "x + 22", pipe)
        self.assertEqual(out.strip(), "42")

    def test_lsp_protocol(self):
        srv = AILLanguageServer()
        init_res = srv.handle_message({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
        self.assertEqual(init_res[0]["result"]["serverInfo"]["name"], "ail-lsp")

        # Open a document with a compile-time tensor shape mismatch
        bad_src = "fn main() { let a = tensor_zeros(2, 3); let b = tensor_zeros(5, 2); let c = a @ b; }\n"
        diags_msg = srv.handle_message({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {"textDocument": {"uri": "file:///test.ail", "text": bad_src}},
        })
        diags = diags_msg[0]["params"]["diagnostics"]
        self.assertEqual(len(diags), 1)
        self.assertEqual(diags[0]["code"], "E0301")

        # Hover & completion
        hover_res = srv.handle_message({
            "jsonrpc": "2.0", "id": 2, "method": "textDocument/hover",
            "params": {"textDocument": {"uri": "file:///test.ail"}, "position": {"line": 0, "character": 22}},
        })
        self.assertIn("tensor_zeros", hover_res[0]["result"]["contents"]["value"])

        comp_res = srv.handle_message({"jsonrpc": "2.0", "id": 3, "method": "textDocument/completion", "params": {}})
        labels = {item["label"] for item in comp_res[0]["result"]}
        self.assertIn("Tensor", labels)
        self.assertIn("tensor_matmul", labels)

    def test_cli_new_test_bench(self):
        with tempfile.TemporaryDirectory() as td:
            res = subprocess.run([*AIL_CMD, "new", "demo_proj"], cwd=td, env=AIL_ENV, capture_output=True, text=True)
            self.assertEqual(res.returncode, 0, res.stderr)
            proj = Path(td) / "demo_proj"
            res_test = subprocess.run([*AIL_CMD, "test"], cwd=proj, env=AIL_ENV, capture_output=True, text=True)
            self.assertEqual(res_test.returncode, 0, res_test.stderr)
            self.assertIn("1 passed; 0 failed", res_test.stdout)

            (proj / "tests" / "b_bench.ail").write_text(
                '@bench\nfn bench_sum() { let mut s = 0; for i in 0..10000 { s += i; } assert(s > 0, "ok"); }\n',
                encoding="utf-8",
            )
            res_bench = subprocess.run([*AIL_CMD, "bench"], cwd=proj, env=AIL_ENV, capture_output=True, text=True)
            self.assertEqual(res_bench.returncode, 0, res_bench.stderr)
            self.assertIn("bench bench_sum:", res_bench.stdout)


if __name__ == "__main__":
    unittest.main()
