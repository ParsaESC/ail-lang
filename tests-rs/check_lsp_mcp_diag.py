#!/usr/bin/env python3
"""Frame-level regression tests: LSP UTF-16/workspace-symbol/signature-help/
formatting/warnings, MCP ail_test/ail_fmt/ail_lint, diagnostics JSON v1.

Usage: python3 tests-rs/check_lsp_mcp_diag.py   (builds ailc-rs first)
Exit 0 = all pass. Prints one line per check plus a summary count.
"""
import json
import os
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "ailc-rs", "target", "ailc-rs")
PASS = 0
FAIL = 0


def ok(name, cond, detail=""):
    global PASS, FAIL
    if cond:
        PASS += 1
        print(f"ok   {name}")
    else:
        FAIL += 1
        print(f"FAIL {name}: {detail}")


def u16(s):
    return len(s.encode("utf-16-le")) // 2


# ── LSP client (Content-Length framing) ──────────────────────────────────
class Lsp:
    def __init__(self, cwd):
        self.p = subprocess.Popen([BIN, "lsp"], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, cwd=cwd)
        self.buf = b""
        self.notes = []

    def send(self, obj):
        body = json.dumps(obj).encode()
        self.p.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.p.stdin.flush()

    def read_msg(self):
        while b"\r\n\r\n" not in self.buf:
            chunk = self.p.stdout.read1(65536)
            if not chunk:
                raise EOFError("lsp closed")
            self.buf += chunk
        head, self.buf = self.buf.split(b"\r\n\r\n", 1)
        length = int(head.split(b":")[1].strip())
        while len(self.buf) < length:
            chunk = self.p.stdout.read1(65536)
            if not chunk:
                raise EOFError("lsp closed mid-frame")
            self.buf += chunk
        body, self.buf = self.buf[:length], self.buf[length:]
        return json.loads(body)

    def request(self, rid, method, params):
        self.send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        while True:
            msg = self.read_msg()
            if msg.get("id") == rid:
                return msg
            self.notes.append(msg)

    def notify(self, method, params):
        self.send({"jsonrpc": "2.0", "method": method, "params": params})

    def next_diag(self, uri):
        for i, n in enumerate(self.notes):
            if n.get("method") == "textDocument/publishDiagnostics" \
                    and n["params"]["uri"] == uri:
                return self.notes.pop(i)["params"]["diagnostics"]
        while True:
            msg = self.read_msg()
            if msg.get("method") == "textDocument/publishDiagnostics" \
                    and msg["params"]["uri"] == uri:
                return msg["params"]["diagnostics"]
            self.notes.append(msg)

    def close(self):
        try:
            self.request(99, "shutdown", {})
            self.notify("exit", {})
            self.p.wait(timeout=10)
        except Exception:
            self.p.kill()


def test_lsp(tmp):
    with open(os.path.join(tmp, "other.ail"), "w") as f:
        f.write("pub fn helper_add(a: i64, b: i64) -> i64 {\n    return a + b;\n}\n")
    lsp = Lsp(tmp)
    root_uri = "file://" + tmp
    r = lsp.request(1, "initialize", {"rootUri": root_uri, "capabilities": {}})
    caps = r.get("result", {}).get("capabilities", {})
    ok("lsp_cap_workspace_symbol", bool(caps.get("workspaceSymbolProvider")), str(caps))
    ok("lsp_cap_signature_help", bool(caps.get("signatureHelpProvider")), str(caps))
    ok("lsp_cap_formatting", bool(caps.get("documentFormattingProvider")), str(caps))
    lsp.notify("initialized", {})

    # Persian (BMP, 2-byte) + emoji (astral, surrogate pair) before the error.
    prefix = 'fn main() { let s = "سلام😀"; println('
    src = prefix + "missing_name); }\n"
    uri = root_uri + "/main.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri, "languageId": "ail", "version": 1, "text": src}})
    diags = lsp.next_diag(uri)
    exp = u16(prefix)
    hit = [d for d in diags if d.get("code") == "E0202"]
    ok("lsp_diag_persian_emoji_utf16",
       bool(hit) and hit[0]["range"]["start"]["character"] == exp
       and hit[0]["range"]["end"]["character"] == exp + len("missing_name"),
       f"expected start {exp}, got {diags}")

    # W0602 honesty warning surfaced with severity 2 (Warning).
    src2 = "async fn f() -> i64 { return 1; }\nfn main() { println(f().await); }\n"
    uri2 = root_uri + "/async.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri2, "languageId": "ail", "version": 1, "text": src2}})
    diags2 = lsp.next_diag(uri2)
    ok("lsp_warning_w0602_severity2",
       any(d.get("code") == "W0602" and d.get("severity") == 2 for d in diags2),
       str(diags2))

    # Incremental didChange addressed in UTF-16 units after an emoji.
    base = 'fn main() { let s = "😀"; println(1); }\n'
    uri3 = root_uri + "/inc.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri3, "languageId": "ail", "version": 1, "text": base}})
    lsp.next_diag(uri3)
    one_at = u16(base[:base.index("println(1)") + len("println(")])
    lsp.notify("textDocument/didChange", {
        "textDocument": {"uri": uri3, "version": 2},
        "contentChanges": [{"range": {"start": {"line": 0, "character": one_at},
                                      "end": {"line": 0, "character": one_at + 1}},
                            "text": "missing_name"}]})
    diags3 = lsp.next_diag(uri3)
    ok("lsp_incremental_change_utf16",
       any(d.get("code") == "E0202"
           and d["range"]["start"]["character"] == one_at for d in diags3),
       f"expected E0202 at {one_at}, got {diags3}")

    # Hover addressed in UTF-16 units after an emoji on the same line.
    hover_src = ('fn target_fn(x: i64) -> i64 { return x; }\n'
                 'fn main() { let s = "😀سلام"; println(target_fn(1)); }\n')
    uri4 = root_uri + "/hover.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri4, "languageId": "ail", "version": 1, "text": hover_src}})
    lsp.next_diag(uri4)
    line1 = hover_src.split("\n")[1]
    pos = u16(line1[:line1.index("target_fn(1)")]) + 2
    r = lsp.request(5, "textDocument/hover",
                    {"textDocument": {"uri": uri4}, "position": {"line": 1, "character": pos}})
    val = json.dumps(r.get("result") or {})
    ok("lsp_hover_utf16", "target_fn" in val, val)

    # workspace/symbol finds symbols in open docs and files under rootUri.
    r = lsp.request(6, "workspace/symbol", {"query": "helper"})
    syms = r.get("result") or []
    ok("lsp_workspace_symbol_disk",
       any(s.get("name") == "helper_add" and "other.ail" in s["location"]["uri"]
           for s in syms), json.dumps(syms))
    r = lsp.request(7, "workspace/symbol", {"query": "target"})
    syms = r.get("result") or []
    ok("lsp_workspace_symbol_open_doc",
       any(s.get("name") == "target_fn" for s in syms), json.dumps(syms))

    # Signature help inside a call, active parameter after the comma.
    sig_src = ("fn add(a: i64, b: i64) -> i64 { return a + b; }\n"
               "fn main() { println(add(1, )); }\n")
    uri5 = root_uri + "/sig.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri5, "languageId": "ail", "version": 1, "text": sig_src}})
    lsp.next_diag(uri5)
    line1 = sig_src.split("\n")[1]
    pos = line1.index("add(1, ") + len("add(1, ")
    r = lsp.request(8, "textDocument/signatureHelp",
                    {"textDocument": {"uri": uri5}, "position": {"line": 1, "character": pos}})
    res = r.get("result") or {}
    sigs = res.get("signatures") or []
    ok("lsp_signature_help",
       bool(sigs) and "add" in sigs[0].get("label", "")
       and res.get("activeParameter") == 1
       and len(sigs[0].get("parameters", [])) == 2,
       json.dumps(res))

    # Formatting returns edits that reindent the document.
    fmt_src = "fn main() {\nprintln(1);\n}\n"
    uri6 = root_uri + "/fmt.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri6, "languageId": "ail", "version": 1, "text": fmt_src}})
    lsp.next_diag(uri6)
    r = lsp.request(9, "textDocument/formatting",
                    {"textDocument": {"uri": uri6},
                     "options": {"tabSize": 4, "insertSpaces": True}})
    edits = r.get("result") or []
    ok("lsp_formatting",
       bool(edits) and "    println(1);" in edits[0].get("newText", ""),
       json.dumps(edits))
    lsp.close()


# ── MCP client (newline JSON-RPC) ────────────────────────────────────────
def mcp(calls, cwd=ROOT, env=None):
    inp = "\n".join(json.dumps(c) for c in calls) + "\n"
    e = dict(os.environ)
    e.update(env or {})
    p = subprocess.run([BIN, "mcp"], input=inp, capture_output=True,
                       text=True, cwd=cwd, env=e, timeout=180)
    out = []
    for line in p.stdout.splitlines():
        line = line.strip()
        if line:
            out.append(json.loads(line))
    return {m.get("id"): m for m in out}, p


def tool_text(resp):
    try:
        return resp["result"]["content"][0]["text"]
    except Exception:
        return ""


def call(rid, name, args):
    return {"jsonrpc": "2.0", "id": rid, "method": "tools/call",
            "params": {"name": name, "arguments": args}}


def check_diag_v1(name, payload, expect_code=None):
    """Conformance: diagnostics JSON schema v1 envelope + entry shape."""
    good = isinstance(payload, dict) \
        and payload.get("schema") == "ail-diagnostics" \
        and payload.get("version") == 1 \
        and isinstance(payload.get("ok"), bool) \
        and isinstance(payload.get("diagnostics"), list)
    detail = json.dumps(payload)[:400]
    if good:
        for d in payload["diagnostics"]:
            span = d.get("span") or {}
            start, end = span.get("start") or {}, span.get("end") or {}
            good = good and isinstance(d.get("code"), str) and bool(d["code"]) \
                and d.get("severity") in ("error", "warning") \
                and isinstance(d.get("message"), str) \
                and isinstance(d.get("fix_hint"), str) \
                and ("example" in d) \
                and isinstance(start.get("line"), int) and start["line"] >= 1 \
                and isinstance(start.get("column"), int) and start["column"] >= 1 \
                and isinstance(end.get("line"), int) \
                and isinstance(end.get("column"), int)
            if expect_code and d["code"] == expect_code:
                good = good and isinstance(d.get("example"), str) and bool(d["example"])
        if expect_code:
            good = good and any(d["code"] == expect_code for d in payload["diagnostics"])
    ok(name, good, detail)


def test_mcp_and_diag(tmp):
    calls = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
        call(3, "ail_fmt", {"source": "fn main() {\nprintln(1);\n}\n"}),
        call(4, "ail_fmt", {"source": "fn main() {\n    println(1);\n}\n", "check": True}),
        call(5, "ail_lint", {"source": "fn BadFunction() -> i64 { let unused = 1; return 2; }\n"}),
        call(6, "ail_check", {"source": "fn main() { println(missing_name); }\n",
                              "diagnostics": "v1"}),
        call(7, "ail_test", {"path": "tests-rs/fixtures/passing.ail"}),
        call(8, "ail_test", {"source": "@test fn t_ok() { assert(1 == 1); }\n"
                                       "fn main() { println(0); }\n"}),
        call(9, "ail_lint", {"path": "../outside.ail"}),
    ]
    res, _ = mcp(calls)
    tools = [t["name"] for t in res.get(2, {}).get("result", {}).get("tools", [])]
    for t in ("ail_test", "ail_fmt", "ail_lint"):
        ok(f"mcp_list_{t}", t in tools, str(tools))
    ok("mcp_tool_count_16", len(tools) == 16, f"{len(tools)} tools: {tools}")

    fmt = json.loads(tool_text(res[3]) or "{}")
    ok("mcp_ail_fmt_source", fmt.get("changed") is True
       and "    println(1);" in fmt.get("formatted", ""), json.dumps(fmt))
    fmt2 = json.loads(tool_text(res[4]) or "{}")
    ok("mcp_ail_fmt_check_clean", fmt2.get("changed") is False and fmt2.get("ok") is True,
       json.dumps(fmt2))

    lint = json.loads(tool_text(res[5]) or "{}")
    check_diag_v1("mcp_ail_lint_v1", lint, expect_code="W0001")
    ok("mcp_ail_lint_unused", any(d["code"] == "W0004" for d in lint.get("diagnostics", [])),
       json.dumps(lint)[:300])

    chk = json.loads(tool_text(res[6]) or "{}")
    check_diag_v1("mcp_ail_check_v1", chk, expect_code="E0202")

    tst = json.loads(tool_text(res[7]) or "{}")
    ok("mcp_ail_test_path", tst.get("ok") is True and tst.get("passed") == 3,
       json.dumps(tst)[:300])
    tst2 = json.loads(tool_text(res[8]) or "{}")
    ok("mcp_ail_test_source", tst2.get("ok") is True and tst2.get("passed") == 1,
       json.dumps(tst2)[:300])
    ok("mcp_ail_lint_sandbox", "escapes MCP workspace root" in json.dumps(res.get(9, {})),
       json.dumps(res.get(9, {}))[:300])

    # ail_fmt with path: check mode must not rewrite; write mode must.
    target = os.path.join(tmp, "fmtme.ail")
    with open(target, "w") as f:
        f.write("fn main() {\nprintln(1);\n}\n")
    res, _ = mcp([call(1, "ail_fmt", {"path": "fmtme.ail", "check": True}),
                  call(2, "ail_fmt", {"path": "fmtme.ail", "write": True})], cwd=tmp)
    with open(target) as f:
        after = f.read()
    ok("mcp_ail_fmt_write", "    println(1);" in after, repr(after))

    # CLI --diag-json conformance (error + warning-only success).
    bad = os.path.join(tmp, "bad.ail")
    with open(bad, "w") as f:
        f.write("fn main() { println(missing_name); }\n")
    p = subprocess.run([BIN, "check", "--diag-json", bad],
                       capture_output=True, text=True, cwd=ROOT, timeout=60)
    try:
        payload = json.loads(p.stdout)
    except Exception:
        payload = {}
    ok("cli_diag_json_exit", p.returncode == 1, f"exit={p.returncode} out={p.stdout[:200]}")
    check_diag_v1("cli_diag_json_v1", payload, expect_code="E0202")
    ok("cli_diag_json_file", bool(payload.get("diagnostics"))
       and payload["diagnostics"][0]["span"].get("file", "").endswith("bad.ail"),
       json.dumps(payload)[:300])

    warn = os.path.join(tmp, "warn.ail")
    with open(warn, "w") as f:
        f.write("async fn f() -> i64 { return 1; }\nfn main() { println(f().await); }\n")
    p = subprocess.run([BIN, "check", "--diag-json", warn],
                       capture_output=True, text=True, cwd=ROOT, timeout=60)
    try:
        payload = json.loads(p.stdout)
    except Exception:
        payload = {}
    check_diag_v1("cli_diag_json_warning", payload, expect_code="W0602")
    ok("cli_diag_json_warning_ok", p.returncode == 0 and payload.get("ok") is True,
       f"exit={p.returncode} out={p.stdout[:200]}")

    # Regression: undefined fn must be E0202 even with `use` imports
    # (was suppressed; typoed calls passed check and failed in C).
    undef = os.path.join(tmp, "undef.ail")
    with open(undef, "w") as f:
        f.write("use std::io;\nfn main() -> i64 { println(nonexistent_fn_xyz(1)); return 0; }\n")
    p = subprocess.run([BIN, "check", "--diag-json", undef],
                       capture_output=True, text=True, cwd=ROOT, timeout=60)
    try:
        payload = json.loads(p.stdout)
    except Exception:
        payload = {}
    check_diag_v1("cli_undefined_fn_with_use", payload, expect_code="E0202")

    # Schema document shipped and parseable, version pinned.
    schema_path = os.path.join(ROOT, "docs", "diagnostics-v1.schema.json")
    try:
        with open(schema_path) as f:
            schema = json.load(f)
        good = schema.get("properties", {}).get("version", {}).get("const") == 1
    except Exception as e:
        good, schema = False, str(e)
    ok("diag_schema_file", good, str(schema)[:200])


def main():
    env = dict(os.environ)
    env["PATH"] = os.path.expanduser("~/.cargo/bin") + os.pathsep + env.get("PATH", "")
    if subprocess.run(["sh", "ailc-rs/build.sh"], cwd=ROOT, env=env,
                      capture_output=True).returncode != 0:
        print("FAIL build")
        return 1
    with tempfile.TemporaryDirectory() as tmp:
        test_lsp(tmp)
        test_mcp_and_diag(tmp)
    print(f"lsp_mcp_diag: {PASS} passed, {FAIL} failed")
    return 1 if FAIL else 0


if __name__ == "__main__":
    sys.exit(main())
