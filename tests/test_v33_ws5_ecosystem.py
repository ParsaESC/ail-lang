"""Workstream 5 tests for AIL v3.3.0:
- ailc-rs full recursive-descent AST parser & differential parity with Python ailc
- Semantic LSP (HIR hover, struct dot-completion, enum :: completion, signatureHelp, AST definition, diagnostics)
- Upgraded frameworks/ail_http and frameworks/ail_serde compiling & executing natively
"""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

from ailc.lexer import tokenize
from ailc.parser import parse
from ailc.lsp import AILLanguageServer
from ailc.pipeline import CompilerPipeline


REPO_ROOT = Path(__file__).resolve().parent.parent
AILC_RS_BIN = REPO_ROOT / "ailc-rs" / "target" / "ailc-rs"


class TestWS5Ecosystem(unittest.TestCase):
    @unittest.skipUnless(AILC_RS_BIN.exists(), "ailc-rs binary not built")
    def test_ailc_rs_differential_ast_parity(self):
        # Verify differential AST parity on frameworks/ail_http, frameworks/ail_serde, and v3.3 syntax
        sample_v33 = """
use std::io;

pub const LIMIT: i64 = 100;

pub trait Measurable {
    fn size(&self) -> i64;
}

pub struct Boxed {
    val: i64,
}

pub enum Shape {
    Circle(f64),
    Rect(f64, f64),
}

impl Measurable for Boxed {
    fn size(&self) -> i64 {
        return self.val;
    }
}

fn demo(x: i64) -> i64 {
    let mut acc: i64 = 0;
    for i in 1..=x {
        acc += i;
    }
    let s = Shape::Circle(2.5);
    let k = match s {
        Shape::Circle(r) => 1,
        Shape::Rect(w, h) => 2,
    };
    return acc + k;
}
"""
        with tempfile.NamedTemporaryFile("w", suffix=".ail", delete=False) as tf:
            tf.write(sample_v33)
            tmp_path = Path(tf.name)
        try:
            for path in [
                REPO_ROOT / "frameworks" / "ail_http" / "src" / "main.ail",
                REPO_ROOT / "frameworks" / "ail_serde" / "src" / "main.ail",
                tmp_path,
            ]:
                src = path.read_text()
                py_ast = parse(tokenize(src, str(path)), str(path))

                p = subprocess.run(
                    [str(AILC_RS_BIN), "ast", str(path)],
                    capture_output=True, text=True, check=True,
                )
                rs_ast = json.loads(p.stdout)

                self.assertEqual(
                    rs_ast["uses"],
                    ["::".join(u.path) for u in py_ast.uses],
                    f"uses mismatch on {path.name}",
                )
                self.assertEqual(
                    [s["name"] for s in rs_ast["structs"]],
                    [s.name for s in py_ast.structs],
                    f"structs mismatch on {path.name}",
                )
                self.assertEqual(
                    [e["name"] for e in rs_ast["enums"]],
                    [e.name for e in py_ast.enums],
                    f"enums mismatch on {path.name}",
                )
                self.assertEqual(
                    rs_ast["traits"],
                    [t.name for t in py_ast.traits],
                    f"traits mismatch on {path.name}",
                )
                self.assertEqual(
                    [f["name"] for f in rs_ast["functions"]],
                    [f.name for f in py_ast.functions],
                    f"functions mismatch on {path.name}",
                )
                self.assertGreater(rs_ast["stmt_count"], 5, f"expected parsed statements on {path.name}")
                self.assertGreater(rs_ast["expr_count"], 10, f"expected parsed expressions on {path.name}")
        finally:
            tmp_path.unlink(missing_ok=True)

    def test_semantic_lsp_hover_completion_signature_and_definition(self):
        src = (
            "struct Point {\n"               # line 0
            "    x: i64,\n"                  # line 1
            "    y: i64,\n"                  # line 2
            "}\n"                            # line 3
            "enum Color {\n"                 # line 4
            "    Red,\n"                     # line 5
            "    Rgb(i64, i64, i64),\n"      # line 6
            "}\n"                            # line 7
            "impl Point {\n"                 # line 8
            "    fn sum(&self) -> i64 {\n"   # line 9
            "        return self.x + self.y;\n"  # line 10
            "    }\n"                        # line 11
            "}\n"                            # line 12
            "fn add_pts(a: Point, b: Point) -> i64 {\n"  # line 13
            "    return a.x + b.y;\n"        # line 14
            "}\n"                            # line 15
            "fn main() -> i64 {\n"           # line 16
            "    let p = Point { x: 1, y: 2 };\n"  # line 17
            "    let q = Point { x: 3, y: 4 };\n"  # line 18
            "    let c = Color::Red;\n"      # line 19
            "    return add_pts(p, q);\n"    # line 20
            "}\n"                            # line 20
        )
        srv = AILLanguageServer()
        uri = "file:///test_lsp.ail"
        open_msgs = srv.handle_message({
            "jsonrpc": "2.0", "method": "textDocument/didOpen",
            "params": {"textDocument": {"uri": uri, "text": src}},
        })
        self.assertEqual(open_msgs[0]["params"]["diagnostics"], [])

        # 1. Hover on `add_pts` (line 19, col 13)
        h_fn = srv.handle_message({
            "jsonrpc": "2.0", "id": 1, "method": "textDocument/hover",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 20, "character": 13}},
        })[0]["result"]["contents"]["value"]
        self.assertIn("fn add_pts(a: Point, b: Point) -> i64", h_fn)

        # 2. Hover on local `p` (line 17, col 8)
        h_var = srv.handle_message({
            "jsonrpc": "2.0", "id": 2, "method": "textDocument/hover",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 17, "character": 8}},
        })[0]["result"]["contents"]["value"]
        self.assertIn("let p: Point", h_var)

        # 3. Dot-completion on `p.` -> fields x, y + method sum
        src_dot = src.replace("return add_pts(p, p);", "let z = p.\n    return 0;")
        srv.documents[uri] = src_dot
        # Note: `_analyze` uses valid syntax, so test dot completion on valid line with `p.` prefix
        srv.documents[uri] = src
        # Place cursor right after `a.` on line 14 ("    return a.x + b.y;", col 13 is right after `a.`)
        comp_dot = srv.handle_message({
            "jsonrpc": "2.0", "id": 3, "method": "textDocument/completion",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 14, "character": 13}},
        })[0]["result"]
        dot_labels = {item["label"] for item in comp_dot}
        self.assertIn("x", dot_labels)
        self.assertIn("y", dot_labels)
        self.assertIn("sum", dot_labels)

        # 4. Path completion on `Color::` (line 18: "    let c = Color::Red;", col 19 is right after `Color::`)
        comp_enum = srv.handle_message({
            "jsonrpc": "2.0", "id": 4, "method": "textDocument/completion",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 19, "character": 19}},
        })[0]["result"]
        enum_labels = {item["label"] for item in comp_enum}
        self.assertEqual(enum_labels, {"Red", "Rgb"})

        # 5. Signature help inside `add_pts(p, p)` (line 19, col 23 is after comma -> activeParameter 1)
        sig = srv.handle_message({
            "jsonrpc": "2.0", "id": 5, "method": "textDocument/signatureHelp",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 20, "character": 23}},
        })[0]["result"]
        self.assertIsNotNone(sig)
        self.assertEqual(sig["activeParameter"], 1)
        self.assertIn("add_pts", sig["signatures"][0]["label"])

        # 6. Go-to-definition on `Point` (line 17, col 14) -> line 0
        defn = srv.handle_message({
            "jsonrpc": "2.0", "id": 6, "method": "textDocument/definition",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 17, "character": 14}},
        })[0]["result"]
        self.assertEqual(defn["range"]["start"]["line"], 0)

    def test_frameworks_ail_http_and_ail_serde_execute(self):
        for fw in ("ail_http", "ail_serde"):
            src_path = REPO_ROOT / "frameworks" / fw / "src" / "main.ail"
            with tempfile.TemporaryDirectory() as td:
                bin_path = Path(td) / fw
                res = CompilerPipeline().compile_source(
                    src_path.read_text(),
                    filename=str(src_path),
                    target="native",
                    output_path=bin_path,
                )
                self.assertIsNotNone(res.artifact)
                p = subprocess.run([str(bin_path)], capture_output=True, text=True, timeout=15)
                self.assertEqual(p.returncode, 0, f"{fw} failed:\nstdout={p.stdout}\nstderr={p.stderr}")
                self.assertIn("passed", p.stdout)


if __name__ == "__main__":
    unittest.main()
