"""Unit tests for all 8 AIL compiler stages."""
import subprocess
import tempfile
import unittest
from pathlib import Path

from ailc.api import API_VERSION
from ailc.codegen import default_backend_registry
from ailc.hir import lower_to_hir
from ailc.lexer import tokenize
from ailc.lir import lower_to_lir
from ailc.macros import default_macro_registry, expand_macros
from ailc.mir import default_pass_registry, lower_to_mir
from ailc.parser import parse
from ailc.pipeline import CompilerPipeline


class TestCompilerStages(unittest.TestCase):
    def test_api_version(self):
        self.assertEqual(API_VERSION, "1.0.0")

    def test_lexer_tokens_and_doc_comments(self):
        src = '/// Add two numbers\nfn add(a: i64, b: i64) -> i64 { return a + b; }\n'
        toks = tokenize(src, "test.ail")
        self.assertEqual(toks[0].kind, "DOC_COMMENT")
        self.assertEqual(toks[0].value, "Add two numbers")
        self.assertEqual(toks[-1].kind, "EOF")

    def test_parser_and_macros(self):
        src = '@derive(Debug, Clone, Eq, Serialize)\nstruct S { a: i64, b: f64 }\n'
        prog = parse(tokenize(src, "s.ail"), "s.ail")
        expanded = expand_macros(prog, default_macro_registry())
        method_names = {m.name for imp in expanded.impls for m in imp.methods}
        self.assertEqual(method_names, {"debug_print", "clone", "eq", "schema_json"})

    def test_mir_optimization_passes(self):
        src = '''
        fn opt_demo(x: i64) -> i64 {
            let a = 2 + 3 * 4;
            let b = x + 0;
            let c = b * 1;
            if false {
                return 999;
            }
            return a + c;
            let dead = 123;
        }
        '''
        prog = parse(tokenize(src, "opt.ail"), "opt.ail")
        hir = lower_to_hir(prog)
        mir = lower_to_mir(hir, default_pass_registry())
        self.assertGreaterEqual(mir.pass_stats["constant-folding"], 2)
        self.assertGreaterEqual(mir.pass_stats["algebraic-simplification"], 2)
        self.assertGreaterEqual(mir.pass_stats["dead-code-elimination"], 2)

    def test_lir_struct_layout(self):
        src = 'struct Pair { flag: bool, val: i64 }\n'
        prog = parse(tokenize(src, "p.ail"), "p.ail")
        lir = lower_to_lir(lower_to_mir(lower_to_hir(prog)))
        layout = lir.layouts["Pair"]
        self.assertEqual(layout.align, 8)
        self.assertEqual(layout.size, 16)
        self.assertEqual(layout.fields[0][2], 0)
        self.assertEqual(layout.fields[1][2], 8)

    def test_wasm_backend_execution(self):
        src = 'pub fn mul_add(a: i64, b: i64, c: i64) -> i64 { return a * b + c; }\n'
        pipe = CompilerPipeline()
        with tempfile.TemporaryDirectory() as td:
            wp = Path(td) / "mod.wasm"
            pipe.compile_source(src, "mod.ail", target="wasm", output_path=wp)
            out = subprocess.check_output(
                ["node", "-e", f"const fs=require('fs'); WebAssembly.instantiate(fs.readFileSync({repr(str(wp))})).then(r=>console.log(r.instance.exports.mul_add(6n,7n,1n).toString()))"],
                text=True,
            ).strip()
            self.assertEqual(out, "43")

    def test_cuda_backend_emission(self):
        src = '''
        @kernel
        pub fn k(out: *mut f64, n: i64) {
            let i = block_idx_x() * block_dim_x() + thread_idx_x();
            if i < n { out[i] = 1.0; }
        }
        '''
        pipe = CompilerPipeline()
        res = pipe.compile_source(src, "k.ail", target="cuda")
        text = res.artifact.content.decode("utf-8")
        self.assertIn("__global__ void k", text)
        self.assertIn("blockIdx.x", text)
        self.assertIn("threadIdx.x", text)


if __name__ == "__main__":
    unittest.main()
