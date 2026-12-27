"""AIL v4.13.0 End-to-End Built-in `ailc-rs lsp` Stdio Language Server Test Suite."""
from __future__ import annotations

import json
import os
import statistics
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from ailc.api import LANGUAGE_VERSION

REPO_ROOT = Path(__file__).resolve().parent.parent
AILC_RS = REPO_ROOT / "ailc-rs" / "target" / ("ailc-rs.exe" if os.name == "nt" else "ailc-rs")


class LspClient:
    """Real Content-Length framed LSP 3.17 stdio client for `ailc-rs lsp`."""

    def __init__(self) -> None:
        self.proc = subprocess.Popen(
            [str(AILC_RS), "lsp"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=str(REPO_ROOT),
        )
        self._next_id = 1

    def send(self, payload: dict) -> None:
        assert self.proc.stdin is not None
        body = json.dumps(payload, separators=(",", ":")).encode("utf-8")
        header = f"Content-Length: {len(body)}\r\n\r\n".encode("ascii")
        self.proc.stdin.write(header + body)
        self.proc.stdin.flush()

    def recv(self) -> dict:
        assert self.proc.stdout is not None
        content_length = None
        while True:
            line = self.proc.stdout.readline()
            if not line:
                stderr = self.proc.stderr.read().decode("utf-8", errors="replace") if self.proc.stderr else ""
                raise RuntimeError(f"LSP server closed stdout unexpectedly. stderr={stderr!r}")
            s = line.decode("ascii", errors="replace").strip()
            if not s:
                if content_length is not None:
                    break
                continue
            if ":" in s:
                k, v = s.split(":", 1)
                if k.strip().lower() == "content-length":
                    content_length = int(v.strip())
        assert content_length is not None
        body = self.proc.stdout.read(content_length)
        return json.loads(body.decode("utf-8"))

    def request(self, method: str, params: dict | None = None) -> dict:
        req_id = self._next_id
        self._next_id += 1
        msg: dict = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            msg["params"] = params
        self.send(msg)
        while True:
            resp = self.recv()
            if resp.get("id") == req_id:
                return resp

    def notify(self, method: str, params: dict | None = None) -> None:
        msg: dict = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        self.send(msg)

    def shutdown_and_exit(self) -> int:
        resp = self.request("shutdown", {})
        assert resp.get("result") is None
        self.notify("exit", {})
        if self.proc.stdin:
            self.proc.stdin.close()
        rc = self.proc.wait(timeout=10)
        if self.proc.stdout:
            self.proc.stdout.close()
        if self.proc.stderr:
            self.proc.stderr.close()
        return rc


class TestV413LspServer(unittest.TestCase):
    def setUp(self) -> None:
        self.assertTrue(AILC_RS.is_file(), f"Missing native binary: {AILC_RS}")

    def test_01_initialize_capabilities_and_shutdown(self) -> None:
        client = LspClient()
        init = client.request("initialize", {"processId": None, "rootUri": None, "capabilities": {}})
        res = init["result"]
        caps = res["capabilities"]
        self.assertTrue(caps["definitionProvider"])
        self.assertTrue(caps["hoverProvider"])
        self.assertTrue(caps["documentSymbolProvider"])
        self.assertIn("codeActionProvider", caps)
        self.assertEqual(res["serverInfo"]["name"], "ailc-rs")
        self.assertTrue(res["serverInfo"]["version"].startswith(("4.", "1.")))

        client.notify("initialized", {})
        rc = client.shutdown_and_exit()
        self.assertEqual(rc, 0)

    def test_02_live_diagnostics_didopen_didchange_didclose(self) -> None:
        client = LspClient()
        try:
            client.request("initialize", {})
            client.notify("initialized", {})
            uri = "file:///tmp/test_v413_diag.ail"

            # Valid code -> empty diagnostics
            valid_src = "fn sq(x: i64) -> i64 = x * x;\nfn main() { println(sq(5)); }\n"
            client.notify(
                "textDocument/didOpen",
                {"textDocument": {"uri": uri, "languageId": "ail", "version": 1, "text": valid_src}},
            )
            notif = client.recv()
            self.assertEqual(notif["method"], "textDocument/publishDiagnostics")
            self.assertEqual(notif["params"]["uri"], uri)
            self.assertEqual(notif["params"]["diagnostics"], [])

            # E0201 type mismatch
            e0201_src = "fn main() {\n    let x: i64 = \"oops\";\n    println(x);\n}\n"
            client.notify(
                "textDocument/didChange",
                {"textDocument": {"uri": uri, "version": 2}, "contentChanges": [{"text": e0201_src}]},
            )
            notif = client.recv()
            diags = notif["params"]["diagnostics"]
            self.assertTrue(any(d["code"] == "E0201" for d in diags), diags)
            self.assertEqual(diags[0]["severity"], 1)
            self.assertEqual(diags[0]["source"], "ailc-rs")
            self.assertEqual(diags[0]["range"]["start"]["line"], 1)

            # E0401 use-after-move inside f-string
            e0401_src = "fn main() {\n    let v = vec_i64_new();\n    let w = v;\n    println(f\"{v.len()}\");\n}\n"
            client.notify(
                "textDocument/didChange",
                {"textDocument": {"uri": uri, "version": 3}, "contentChanges": [{"text": e0401_src}]},
            )
            notif = client.recv()
            diags = notif["params"]["diagnostics"]
            self.assertTrue(any(d["code"] == "E0401" for d in diags), diags)

            # E0403 immutable assignment
            e0403_src = "fn main() {\n    let x = 1;\n    x = 2;\n    println(x);\n}\n"
            client.notify(
                "textDocument/didChange",
                {"textDocument": {"uri": uri, "version": 4}, "contentChanges": [{"text": e0403_src}]},
            )
            notif = client.recv()
            diags = notif["params"]["diagnostics"]
            self.assertTrue(any(d["code"] == "E0403" for d in diags), diags)

            # didClose clears diagnostics
            client.notify("textDocument/didClose", {"textDocument": {"uri": uri}})
            clear_notif = client.recv()
            self.assertEqual(clear_notif["params"]["diagnostics"], [])
        finally:
            self.assertEqual(client.shutdown_and_exit(), 0)

    def test_03_definition_hover_codeaction_document_symbols(self) -> None:
        client = LspClient()
        try:
            client.request("initialize", {})
            client.notify("initialized", {})

            with tempfile.TemporaryDirectory() as td:
                helper_path = Path(td) / "helper.ail"
                helper_path.write_text("pub fn triple(n: i64) -> i64 = n * 3;\n")
                main_path = Path(td) / "main.ail"
                src = (
                    "use helper;\n"
                    "const LIMIT: i64 = 10;\n"
                    "struct Pt { x: i64, y: i64 }\n"
                    "enum Mode { Fast, Safe }\n"
                    "fn add(a: i64, b: i64) -> i64 = a + b;\n"
                    "fn main() {\n"
                    "    let p = Pt { x: 1, y: 2 };\n"
                    "    let s = add(p.x, triple(LIMIT));\n"
                    "    println(s);\n"
                    "}\n"
                )
                main_path.write_text(src)
                uri = f"file://{main_path}"

                client.notify(
                    "textDocument/didOpen",
                    {"textDocument": {"uri": uri, "languageId": "ail", "version": 1, "text": src}},
                )
                diag_notif = client.recv()
                self.assertEqual(diag_notif["params"]["diagnostics"], [])

                # 1. textDocument/documentSymbol
                sym_resp = client.request("textDocument/documentSymbol", {"textDocument": {"uri": uri}})
                sym_names = {s["name"] for s in sym_resp["result"]}
                self.assertTrue({"LIMIT", "Pt", "Mode", "add", "main"}.issubset(sym_names), sym_names)

                # 2. textDocument/definition (local fn `add` called on line 7)
                def_local = client.request(
                    "textDocument/definition",
                    {"textDocument": {"uri": uri}, "position": {"line": 7, "character": 13}},
                )
                self.assertEqual(def_local["result"]["uri"], uri)
                self.assertEqual(def_local["result"]["range"]["start"]["line"], 4)

                # 3. textDocument/definition (imported fn `triple` called on line 7)
                col_triple = src.splitlines()[7].index("triple") + 2
                def_imp = client.request(
                    "textDocument/definition",
                    {"textDocument": {"uri": uri}, "position": {"line": 7, "character": col_triple}},
                )
                self.assertIsNotNone(def_imp["result"])
                self.assertTrue(def_imp["result"]["uri"].endswith("helper.ail"), def_imp["result"])
                self.assertEqual(def_imp["result"]["range"]["start"]["line"], 0)

                # 4. textDocument/hover (on `add` and `Pt`)
                hov_fn = client.request(
                    "textDocument/hover",
                    {"textDocument": {"uri": uri}, "position": {"line": 7, "character": 13}},
                )
                self.assertIn("fn add(a: i64, b: i64) -> i64", hov_fn["result"]["contents"]["value"])

                col_pt = src.splitlines()[6].index("Pt") + 1
                hov_st = client.request(
                    "textDocument/hover",
                    {"textDocument": {"uri": uri}, "position": {"line": 6, "character": col_pt}},
                )
                self.assertIn("struct Pt", hov_st["result"]["contents"]["value"])

                # 5. textDocument/codeAction (missing mut -> quickfix WorkspaceEdit)
                broken = "fn main() {\n    let x = 1;\n    x = 2;\n    println(x);\n}\n"
                client.notify(
                    "textDocument/didChange",
                    {"textDocument": {"uri": uri, "version": 2}, "contentChanges": [{"text": broken}]},
                )
                broken_diags = client.recv()["params"]["diagnostics"]
                self.assertTrue(any(d["code"] == "E0403" for d in broken_diags))

                ca_resp = client.request(
                    "textDocument/codeAction",
                    {
                        "textDocument": {"uri": uri},
                        "range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 5}},
                        "context": {"diagnostics": broken_diags},
                    },
                )
                actions = ca_resp["result"]
                self.assertGreaterEqual(len(actions), 1)
                self.assertEqual(actions[0]["kind"], "quickfix")
                new_text = actions[0]["edit"]["changes"][uri][0]["newText"]
                self.assertIn("let mut x = 1;", new_text)

                # Applying quickfix resolves all diagnostics
                client.notify(
                    "textDocument/didChange",
                    {"textDocument": {"uri": uri, "version": 3}, "contentChanges": [{"text": new_text}]},
                )
                fixed_diags = client.recv()["params"]["diagnostics"]
                self.assertEqual(fixed_diags, [])
        finally:
            self.assertEqual(client.shutdown_and_exit(), 0)

    def test_04_vscode_extension_manifests_and_version(self) -> None:
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        ext_dir = REPO_ROOT / "extensions" / "vscode-ail"
        pkg = json.loads((ext_dir / "package.json").read_text())
        self.assertTrue(pkg["version"].startswith(("4.", "1.")))
        self.assertEqual(pkg["contributes"]["languages"][0]["id"], "ail")
        lang_cfg = json.loads((ext_dir / "language-configuration.json").read_text())
        self.assertEqual(lang_cfg["comments"]["lineComment"], "//")
        grammar = json.loads((ext_dir / "syntaxes" / "ail.tmLanguage.json").read_text())
        self.assertEqual(grammar["scopeName"], "source.ail")
        self.assertFalse((ext_dir / "node_modules").exists())


if __name__ == "__main__":
    unittest.main()
