"""AIL v4.12.0 End-to-End Built-in `ailc-rs mcp` Stdio MCP Server Test Suite."""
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

EXPECTED_TOOLS = {
    "ail_check",
    "ail_fix",
    "ail_hir",
    "ail_map",
    "ail_query",
    "ail_emit_c",
    "ail_build",
    "ail_run",
    "ail_spec_mini",
}


class McpClient:
    """Minimal newline-delimited JSON-RPC 2.0 stdio client for `ailc-rs mcp`."""

    def __init__(self) -> None:
        self.proc = subprocess.Popen(
            [str(AILC_RS), "mcp"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=str(REPO_ROOT),
            text=True,
            bufsize=1,
        )
        self._next_id = 1

    def send_raw(self, line: str) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write(line + "\n")
        self.proc.stdin.flush()

    def recv(self) -> dict:
        assert self.proc.stdout is not None
        line = self.proc.stdout.readline()
        if not line:
            stderr = self.proc.stderr.read() if self.proc.stderr else ""
            raise RuntimeError(f"MCP server closed stdout unexpectedly. stderr={stderr!r}")
        return json.loads(line)

    def request(self, method: str, params: dict | None = None) -> dict:
        req_id = self._next_id
        self._next_id += 1
        payload: dict = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            payload["params"] = params
        self.send_raw(json.dumps(payload, separators=(",", ":")))
        resp = self.recv()
        assert resp.get("jsonrpc") == "2.0"
        assert resp.get("id") == req_id
        return resp

    def notify(self, method: str, params: dict | None = None) -> None:
        payload: dict = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            payload["params"] = params
        self.send_raw(json.dumps(payload, separators=(",", ":")))

    def call_tool(self, name: str, arguments: dict) -> dict:
        return self.request("tools/call", {"name": name, "arguments": arguments})

    def close(self) -> tuple[int, str]:
        if self.proc.stdin:
            self.proc.stdin.close()
        rc = self.proc.wait(timeout=10)
        stderr = self.proc.stderr.read() if self.proc.stderr else ""
        if self.proc.stdout:
            self.proc.stdout.close()
        if self.proc.stderr:
            self.proc.stderr.close()
        return rc, stderr


def _tool_text(resp: dict) -> str:
    result = resp["result"]
    content = result["content"]
    assert isinstance(content, list) and len(content) >= 1
    assert content[0]["type"] == "text"
    return content[0]["text"]


class TestV412McpServer(unittest.TestCase):
    def setUp(self) -> None:
        self.assertTrue(AILC_RS.is_file(), f"Missing native binary: {AILC_RS}")

    def test_01_lifecycle_handshake_and_tools_list(self) -> None:
        client = McpClient()
        try:
            init = client.request(
                "initialize",
                {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": {"name": "test-client", "version": "1.0.0"},
                },
            )
            res = init["result"]
            self.assertEqual(res["protocolVersion"], "2024-11-05")
            self.assertIn("tools", res["capabilities"])
            self.assertEqual(res["serverInfo"]["name"], "ailc-rs")
            self.assertTrue(res["serverInfo"]["version"].startswith(("4.", "1.")))

            # Notification must not emit a response; next ping must match its own id.
            client.notify("notifications/initialized", {})
            pong = client.request("ping", {})
            self.assertEqual(pong["result"], {})

            tools_resp = client.request("tools/list", {})
            tools = tools_resp["result"]["tools"]
            names = {t["name"] for t in tools}
            self.assertEqual(names, EXPECTED_TOOLS)
            for t in tools:
                self.assertIn("description", t)
                self.assertIn("inputSchema", t)
                self.assertEqual(t["inputSchema"]["type"], "object")
        finally:
            rc, _ = client.close()
            self.assertEqual(rc, 0)

    def test_02_ail_check_valid_and_compact_diagnostics(self) -> None:
        client = McpClient()
        try:
            client.request("initialize", {})
            client.notify("notifications/initialized", {})

            # Valid source
            ok_resp = client.call_tool(
                "ail_check",
                {"source": "fn add(a: i64, b: i64) -> i64 = a + b;\nfn main() { println(add(2, 3)); }\n"},
            )
            self.assertFalse(ok_resp["result"].get("isError", False))
            ok_data = json.loads(_tool_text(ok_resp))
            self.assertTrue(ok_data["ok"])

            # E0201 type mismatch
            e0201_resp = client.call_tool(
                "ail_check",
                {"source": "fn main() { let x: i64 = \"hello\"; println(x); }\n"},
            )
            self.assertTrue(e0201_resp["result"].get("isError", False))
            raw_e0201 = _tool_text(e0201_resp)
            data_e0201 = json.loads(raw_e0201)
            self.assertFalse(data_e0201["ok"])
            codes = [e["c"] for e in data_e0201["e"]]
            self.assertIn("E0201", codes)
            tokens_per_diag = (len(raw_e0201) / 4.0) / max(1, len(data_e0201["e"]))
            self.assertLessEqual(tokens_per_diag, 50.0, f"Too verbose: {tokens_per_diag} tokens/diag")

            # E0401 use-after-move (including inside f-string)
            e0401_resp = client.call_tool(
                "ail_check",
                {"source": "fn main() { let v = vec_i64_new(); let w = v; println(f\"{v.len()}\"); }\n"},
            )
            self.assertTrue(e0401_resp["result"].get("isError", False))
            raw_e0401 = _tool_text(e0401_resp)
            data_e0401 = json.loads(raw_e0401)
            self.assertFalse(data_e0401["ok"])
            self.assertIn("E0401", [e["c"] for e in data_e0401["e"]])
            tokens_per_diag = (len(raw_e0401) / 4.0) / max(1, len(data_e0401["e"]))
            self.assertLessEqual(tokens_per_diag, 50.0, f"Too verbose: {tokens_per_diag} tokens/diag")

            # Check via file path
            sample = REPO_ROOT / "examples" / "hello.ail"
            if sample.is_file():
                path_resp = client.call_tool("ail_check", {"path": str(sample)})
                self.assertTrue(json.loads(_tool_text(path_resp))["ok"])
        finally:
            rc, _ = client.close()
            self.assertEqual(rc, 0)

    def test_03_ail_fix_idempotency(self) -> None:
        client = McpClient()
        try:
            client.request("initialize", {})
            broken = "fn main() {\n    let x = 1;\n    x = 2;\n    println(x);\n}\n"
            r1 = client.call_tool("ail_fix", {"source": broken})
            d1 = json.loads(_tool_text(r1))
            self.assertTrue(d1["changed"])
            self.assertIn("let mut x = 1;", d1["source"])
            self.assertTrue(d1["ok"])

            # Second pass must be idempotent
            r2 = client.call_tool("ail_fix", {"source": d1["source"]})
            d2 = json.loads(_tool_text(r2))
            self.assertFalse(d2["changed"])
            self.assertEqual(d2["source"], d1["source"])
            self.assertTrue(d2["ok"])
        finally:
            rc, _ = client.close()
            self.assertEqual(rc, 0)

    def test_04_hir_map_query_emit_c_build_run_spec(self) -> None:
        client = McpClient()
        src = (
            "struct Pair { a: i64, b: i64 }\n"
            "fn sum_pair(p: Pair) -> i64 = p.a + p.b;\n"
            "fn main() {\n"
            "    let p = Pair { a: 19, b: 23 };\n"
            "    println(f\"sum={sum_pair(p)}\");\n"
            "}\n"
        )
        try:
            client.request("initialize", {})

            # ail_hir
            hir_resp = client.call_tool("ail_hir", {"source": src})
            hir_data = json.loads(_tool_text(hir_resp))
            self.assertEqual(len(hir_data["fingerprint"]), 64)
            self.assertTrue(hir_data["ok"])
            self.assertIn("functions", hir_data)
            self.assertIn("structs", hir_data)

            # ail_map
            map_resp = client.call_tool("ail_map", {"source": src})
            map_text = _tool_text(map_resp)
            self.assertIn("sum_pair", map_text)
            self.assertIn("Pair", map_text)

            # ail_query
            q_resp = client.call_tool("ail_query", {"source": src, "symbol": "sum_pair"})
            q_data = json.loads(_tool_text(q_resp))
            self.assertTrue(q_data["found"])
            self.assertGreaterEqual(len(q_data["matches"]), 1)

            q_miss = client.call_tool("ail_query", {"source": src, "symbol": "no_such_sym"})
            q_miss_data = json.loads(_tool_text(q_miss))
            self.assertFalse(q_miss_data["found"])

            # ail_emit_c
            c_resp = client.call_tool("ail_emit_c", {"source": src})
            c_text = _tool_text(c_resp)
            self.assertIn("__ail_fn_sum_pair", c_text)
            self.assertIn("int main(", c_text)

            # ail_build
            with tempfile.TemporaryDirectory() as td:
                out_bin = str(Path(td) / "pair_demo")
                b_resp = client.call_tool("ail_build", {"source": src, "output_path": out_bin})
                b_data = json.loads(_tool_text(b_resp))
                self.assertTrue(b_data["ok"], b_data)
                built_path = b_data["output_path"]
                self.assertTrue(os.path.isfile(built_path))
                run_out = subprocess.run([built_path], capture_output=True, text=True, check=True)
                self.assertEqual(run_out.stdout.strip(), "sum=42")

            # ail_run (verifies stdout hygiene: program prints "sum=42" without corrupting JSON-RPC stdout)
            r_resp = client.call_tool("ail_run", {"source": src})
            r_data = json.loads(_tool_text(r_resp))
            self.assertTrue(r_data["ok"])
            self.assertEqual(r_data["exit_code"], 0)
            self.assertEqual(r_data["stdout"].strip(), "sum=42")

            # ail_spec_mini
            spec_resp = client.call_tool("ail_spec_mini", {})
            spec_text = _tool_text(spec_resp)
            self.assertIn("Spec Mini", spec_text)
            self.assertLess(len(spec_text) // 4, 650)
        finally:
            rc, _ = client.close()
            self.assertEqual(rc, 0)

    def test_05_json_parser_hardening_and_error_recovery(self) -> None:
        client = McpClient()
        try:
            client.request("initialize", {})

            # Malformed JSON -> -32700 Parse error, server stays alive
            client.send_raw("{not valid json")
            err1 = client.recv()
            self.assertEqual(err1["error"]["code"], -32700)

            # Deep nesting > MAX_JSON_DEPTH (64) -> -32700 without crash
            deep = "[" * 70 + "]" * 70
            client.send_raw(f'{{"jsonrpc":"2.0","id":99,"method":"ping","params":{deep}}}')
            err_deep = client.recv()
            self.assertEqual(err_deep["error"]["code"], -32700)

            # Unknown method -> -32601
            err_method = client.request("nonexistent/method", {})
            self.assertEqual(err_method["error"]["code"], -32601)

            # Unknown tool -> -32602
            err_tool = client.call_tool("ail_does_not_exist", {})
            self.assertEqual(err_tool["error"]["code"], -32602)

            # Missing required arguments -> -32602
            err_args = client.call_tool("ail_check", {})
            self.assertEqual(err_args["error"]["code"], -32602)

            # Escaped quotes, backslashes, \n, \t, \u0041 in JSON strings
            escaped_src = 'fn main() {\n\tprintln("A=\\u0041 \\"ok\\" \\\\");\n}\n'
            esc_resp = client.call_tool("ail_check", {"source": escaped_src})
            self.assertTrue(json.loads(_tool_text(esc_resp))["ok"])

            # Server still alive after all errors
            pong = client.request("ping", {})
            self.assertEqual(pong["result"], {})
        finally:
            rc, _ = client.close()
            self.assertEqual(rc, 0)

    def test_06_persistent_mcp_latency_and_version(self) -> None:
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))
        client = McpClient()
        src = "fn sq(x: i64) -> i64 = x * x;\nfn main() { println(sq(7)); }\n"
        times_ms: list[float] = []
        try:
            client.request("initialize", {})
            for _ in range(25):
                t0 = time.perf_counter()
                resp = client.call_tool("ail_check", {"source": src})
                dt = (time.perf_counter() - t0) * 1000.0
                self.assertTrue(json.loads(_tool_text(resp))["ok"])
                times_ms.append(dt)
        finally:
            rc, _ = client.close()
            self.assertEqual(rc, 0)
        med = statistics.median(times_ms)
        self.assertLess(med, 50.0, f"Median MCP ail_check latency too slow: {med:.2f} ms")


if __name__ == "__main__":
    unittest.main()
