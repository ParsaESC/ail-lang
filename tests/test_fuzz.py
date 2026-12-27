"""Deterministic Parser, Typechecker, Shape Checker & Borrow Checker Fuzz Suite."""
import random
import unittest

from ailc.api import CompileError
from ailc.pipeline import CompilerPipeline

TOKENS_POOL = [
    "fn", "let", "mut", "struct", "impl", "if", "else", "while", "for", "in",
    "return", "spawn", "Tensor", "<", ">", "[", "]", "{", "}", "(", ")",
    ",", ";", ":", "=", "+", "-", "*", "/", "@", "&", "&mut", "->", "..",
    "x", "y", "a", "b", "i64", "f64", "bool", "0", "1", "2", "3", "3.14",
    '"str"', "true", "false", "@derive", "@kernel", "tensor_zeros",
]


class TestCompilerFuzzing(unittest.TestCase):
    def test_fuzz_lexer_parser_typechecker_200_cases(self):
        rng = random.Random(20261220)
        pipe = CompilerPipeline()
        for case_id in range(200):
            length = rng.randint(1, 35)
            src = " ".join(rng.choice(TOKENS_POOL) for _ in range(length))
            try:
                pipe.compile_source(src, f"fuzz_{case_id}.ail")
            except CompileError:
                pass  # Expected clean diagnostic error

    def test_fuzz_structured_tensor_expressions(self):
        rng = random.Random(998877)
        pipe = CompilerPipeline()
        for case_id in range(100):
            r1, c1 = rng.randint(1, 5), rng.randint(1, 5)
            r2, c2 = rng.randint(1, 5), rng.randint(1, 5)
            src = f"""
            fn main() -> i64 {{
                let a: Tensor<f64, [{r1}, {c1}]> = tensor_zeros({r1}, {c1});
                let b: Tensor<f64, [{r2}, {c2}]> = tensor_zeros({r2}, {c2});
                let c = a @ b;
                return 0;
            }}
            """
            if c1 == r2:
                res = pipe.compile_source(src, f"t_{case_id}.ail")
                self.assertIsNotNone(res.artifact)
            else:
                with self.assertRaises(CompileError) as ctx:
                    pipe.compile_source(src, f"t_{case_id}.ail")
                self.assertEqual(ctx.exception.diagnostics[0].code, "E0301")


if __name__ == "__main__":
    unittest.main()
