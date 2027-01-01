#!/usr/bin/env python3
"""Frame-level regression tests: LSP UTF-16/workspace-symbol/signature-help/
formatting (incl. CRLF + multi-range formatting)/codeLens/warnings, VS Code
extension command registration, MCP ail_test/ail_fmt/ail_lint,
diagnostics JSON v1.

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
    ok("lsp_cap_range_formatting", bool(caps.get("documentRangeFormattingProvider")), str(caps))
    # LSP 3.18: multi-range support is advertised as rangesSupport on
    # the range-formatting provider options (not a bare boolean).
    ok("lsp_cap_ranges_formatting",
       isinstance(caps.get("documentRangeFormattingProvider"), dict)
       and caps["documentRangeFormattingProvider"].get("rangesSupport") is True,
       str(caps))
    ok("lsp_cap_inlay_hint", bool(caps.get("inlayHintProvider")), str(caps))
    ok("lsp_cap_code_lens",
       isinstance(caps.get("codeLensProvider"), dict)
       and caps["codeLensProvider"].get("resolveProvider") is False,
       str(caps))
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

    # Range formatting: only the requested lines change; the range is
    # expanded to whole lines; whole-file range == full formatting;
    # already-formatted / reversed ranges are [] (no-op, like full
    # formatting); out-of-bounds positions clamp instead of erroring.
    rid = [50]

    def apply_edits(src, edits):
        def offset(line, char16):
            lines = src.split("\n")
            base = sum(len(l) + 1 for l in lines[:line])
            col, units = 0, 0
            for ch in lines[line]:
                if units >= char16:
                    break
                units += 2 if ord(ch) > 0xFFFF else 1
                col += 1
            return base + col
        out = src
        for e in sorted(edits, key=lambda e: (e["range"]["start"]["line"],
                                              e["range"]["start"]["character"]),
                        reverse=True):
            s = offset(e["range"]["start"]["line"], e["range"]["start"]["character"])
            t = offset(e["range"]["end"]["line"], e["range"]["end"]["character"])
            out = out[:s] + e["newText"] + out[t:]
        return out

    range_src = ("fn main() {\n"      # 0
                 "println(1);\n"       # 1
                 "println(2);\n"       # 2
                 "}\n")                # 3
    uri_r = root_uri + "/range_fmt.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_r, "languageId": "ail", "version": 1,
                                 "text": range_src}})
    lsp.next_diag(uri_r)

    def range_fmt(uri, sl, sc, el, ec):
        rid[0] += 1
        r = lsp.request(rid[0], "textDocument/rangeFormatting", {
            "textDocument": {"uri": uri},
            "range": {"start": {"line": sl, "character": sc},
                      "end": {"line": el, "character": ec}},
            "options": {"tabSize": 4, "insertSpaces": True}})
        return r

    r = range_fmt(uri_r, 1, 0, 1, 11)
    got = apply_edits(range_src, r.get("result") or [])
    ok("lsp_range_fmt_only_selected_line",
       got == "fn main() {\n    println(1);\nprintln(2);\n}\n",
       f"{got!r} edits={json.dumps(r.get('result'))} err={r.get('error')}")
    # Mid-line start/end expand to whole lines.
    r = range_fmt(uri_r, 1, 3, 2, 4)
    got = apply_edits(range_src, r.get("result") or [])
    ok("lsp_range_fmt_midline_expands",
       got == "fn main() {\n    println(1);\n    println(2);\n}\n", repr(got))
    # End at column 0 excludes that line.
    r = range_fmt(uri_r, 1, 0, 2, 0)
    got = apply_edits(range_src, r.get("result") or [])
    ok("lsp_range_fmt_end_col0_excludes",
       got == "fn main() {\n    println(1);\nprintln(2);\n}\n", repr(got))
    # Empty range formats the line it sits on.
    r = range_fmt(uri_r, 2, 5, 2, 5)
    got = apply_edits(range_src, r.get("result") or [])
    ok("lsp_range_fmt_empty_range_line",
       got == "fn main() {\nprintln(1);\n    println(2);\n}\n", repr(got))
    # Whole-file range applied == full formatting applied.
    rid[0] += 1
    full = lsp.request(rid[0], "textDocument/formatting",
                       {"textDocument": {"uri": uri_r},
                        "options": {"tabSize": 4, "insertSpaces": True}})
    r = range_fmt(uri_r, 0, 0, 3, 1)
    ok("lsp_range_fmt_whole_file_equals_full",
       apply_edits(range_src, r.get("result") or [])
       == apply_edits(range_src, full.get("result") or [])
       == "fn main() {\n    println(1);\n    println(2);\n}\n",
       json.dumps(r.get("result")))
    # Out-of-bounds end clamps to the document (still whole-file result).
    r = range_fmt(uri_r, 0, 0, 999, 999)
    ok("lsp_range_fmt_oob_clamps",
       apply_edits(range_src, r.get("result") or [])
       == "fn main() {\n    println(1);\n    println(2);\n}\n",
       json.dumps(r.get("result")))
    # Reversed range is a no-op [], not an error.
    r = range_fmt(uri_r, 2, 0, 1, 0)
    ok("lsp_range_fmt_reversed_noop",
       r.get("result") == [] and "error" not in r, json.dumps(r))

    # Already-formatted range -> [] (consistent with full formatting).
    clean_src = "fn main() {\n    println(1);\n}\n"
    uri_c = root_uri + "/range_clean.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_c, "languageId": "ail", "version": 1,
                                 "text": clean_src}})
    lsp.next_diag(uri_c)
    r = range_fmt(uri_c, 1, 0, 1, 15)
    ok("lsp_range_fmt_already_formatted_empty", r.get("result") == [],
       json.dumps(r.get("result")))

    # Braces inside strings/comments do not affect depth and interiors
    # are preserved verbatim; a range starting inside a block comment
    # matches the full formatter's lines for that region.
    tricky_src = ("fn main() {\n"                       # 0
                  'let s = "}{{{ سلام😀";\n'             # 1
                  "// }}} comment\n"                     # 2
                  "/* block {\n"                         # 3
                  "still comment } */\n"                 # 4
                  "println(s);\n"                        # 5
                  "}\n")                                 # 6
    uri_t = root_uri + "/range_tricky.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_t, "languageId": "ail", "version": 1,
                                 "text": tricky_src}})
    lsp.next_diag(uri_t)
    r = range_fmt(uri_t, 1, 0, 5, 11)
    got = apply_edits(tricky_src, r.get("result") or [])
    ok("lsp_range_fmt_string_comment_braces",
       got == ("fn main() {\n"
               '    let s = "}{{{ سلام😀";\n'
               "    // }}} comment\n"
               "    /* block {\n"
               "    still comment } */\n"
               "    println(s);\n"
               "}\n"), repr(got))
    # Range wholly inside the string on line 1: interior untouched.
    s_line = tricky_src.split("\n")[1]
    r = range_fmt(uri_t, 1, u16(s_line[:s_line.index("سلام")]),
                  1, u16(s_line[:s_line.index("سلام")]) + 2)
    got = apply_edits(tricky_src, r.get("result") or [])
    ok("lsp_range_fmt_inside_string_no_corrupt",
       'let s = "}{{{ سلام😀";' in got and got.count("سلام") == 1, repr(got))

    # Persian/emoji on the final line without trailing newline: the
    # edit end character is the UTF-16 length, and the canonical
    # trailing newline is added when the range reaches EOF.
    uni_src2 = 'fn main() {\nlet s = "سلام😀";\nprintln(s);\n}'
    uri_u = root_uri + "/range_uni.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_u, "languageId": "ail", "version": 1,
                                 "text": uni_src2}})
    lsp.next_diag(uri_u)
    r = range_fmt(uri_u, 1, 0, 3, 1)
    got = apply_edits(uni_src2, r.get("result") or [])
    ok("lsp_range_fmt_persian_emoji_eof",
       got == 'fn main() {\n    let s = "سلام😀";\n    println(s);\n}\n',
       repr(got))
    emoji_eof = 'fn main() { let s = "😀"; }'
    uri_e = root_uri + "/range_emoji_eof.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_e, "languageId": "ail", "version": 1,
                                 "text": emoji_eof}})
    lsp.next_diag(uri_e)
    r = range_fmt(uri_e, 0, 0, 0, u16(emoji_eof))
    edits_e = r.get("result") or []
    ok("lsp_range_fmt_emoji_eof_utf16_end",
       bool(edits_e)
       and edits_e[0]["range"]["end"]["character"] == u16(emoji_eof)
       and apply_edits(emoji_eof, edits_e) == emoji_eof + "\n",
       json.dumps(edits_e))

    # Emoji on the final line, range on that line only (no whole-doc
    # delegation): edit end is the line's UTF-16 length, not bytes.
    eof_line = 'println("😀سلام");'
    eof_src = "fn main() {\n" + eof_line
    uri_f = root_uri + "/range_eof_line.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_f, "languageId": "ail", "version": 1,
                                 "text": eof_src}})
    lsp.next_diag(uri_f)
    r = range_fmt(uri_f, 1, 0, 1, u16(eof_line))
    edits_f = r.get("result") or []
    ok("lsp_range_fmt_eof_line_utf16_end",
       bool(edits_f)
       and edits_f[0]["range"]["end"] == {"line": 1, "character": u16(eof_line)}
       and apply_edits(eof_src, edits_f)
       == 'fn main() {\n    println("😀سلام");\n',
       json.dumps(edits_f))

    # Blank-line runs inside the range collapse to one, like full fmt.
    blank_src = "fn main() {\n\n\n\nprintln(1);\n}\n"
    uri_b = root_uri + "/range_blank.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_b, "languageId": "ail", "version": 1,
                                 "text": blank_src}})
    lsp.next_diag(uri_b)
    r = range_fmt(uri_b, 1, 0, 4, 11)
    got = apply_edits(blank_src, r.get("result") or [])
    ok("lsp_range_fmt_blank_collapse",
       got == "fn main() {\n\n    println(1);\n}\n", repr(got))

    # CRLF documents: range formatting must preserve CRLF line endings
    # (no mixed endings, no spurious edit on an already-formatted CRLF
    # range) and keep UTF-16 offsets exact. Full-document formatting
    # still normalizes to LF (canonical formatter); a partial range
    # must not convert only the touched lines.
    crlf_src = "fn main() {\r\nprintln(1);\r\nprintln(2);\r\n}\r\n"
    uri_crlf = root_uri + "/range_crlf.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_crlf, "languageId": "ail", "version": 1,
                                 "text": crlf_src}})
    lsp.next_diag(uri_crlf)
    r = range_fmt(uri_crlf, 1, 0, 1, 11)
    got = apply_edits(crlf_src, r.get("result") or [])
    ok("lsp_range_fmt_crlf_preserved",
       got == "fn main() {\r\n    println(1);\r\nprintln(2);\r\n}\r\n",
       f"{got!r} edits={json.dumps(r.get('result'))}")
    crlf_clean = "fn main() {\r\n    println(1);\r\n}\r\n"
    uri_crlf_clean = root_uri + "/range_crlf_clean.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_crlf_clean, "languageId": "ail",
                                 "version": 1, "text": crlf_clean}})
    lsp.next_diag(uri_crlf_clean)
    r = range_fmt(uri_crlf_clean, 1, 0, 1, 15)
    ok("lsp_range_fmt_crlf_already_formatted_empty",
       r.get("result") == [], json.dumps(r.get("result")))
    crlf_blank = "fn main() {\r\n\r\n\r\nprintln(1);\r\n}\r\n"
    uri_crlf_blank = root_uri + "/range_crlf_blank.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_crlf_blank, "languageId": "ail",
                                 "version": 1, "text": crlf_blank}})
    lsp.next_diag(uri_crlf_blank)
    r = range_fmt(uri_crlf_blank, 1, 0, 3, 11)
    got = apply_edits(crlf_blank, r.get("result") or [])
    ok("lsp_range_fmt_crlf_blank_collapse",
       got == "fn main() {\r\n\r\n    println(1);\r\n}\r\n", repr(got))
    # CRLF doc whose final line has no terminator and holds Persian +
    # emoji: edit end is the UTF-16 length and the ensured trailing
    # newline uses the document's CRLF ending, not a bare LF.
    crlf_eof_line = 'println("😀سلام");'
    crlf_eof = "fn main() {\r\n" + crlf_eof_line
    uri_crlf_eof = root_uri + "/range_crlf_eof.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_crlf_eof, "languageId": "ail",
                                 "version": 1, "text": crlf_eof}})
    lsp.next_diag(uri_crlf_eof)
    r = range_fmt(uri_crlf_eof, 1, 0, 1, u16(crlf_eof_line))
    edits_crlf_eof = r.get("result") or []
    ok("lsp_range_fmt_crlf_eof_utf16_and_eol",
       bool(edits_crlf_eof)
       and edits_crlf_eof[0]["range"]["end"]
       == {"line": 1, "character": u16(crlf_eof_line)}
       and apply_edits(crlf_eof, edits_crlf_eof)
       == 'fn main() {\r\n    println("😀سلام");\r\n',
       json.dumps(edits_crlf_eof))

    # Multi-range formatting (LSP 3.18 textDocument/rangesFormatting):
    # disjoint ranges format independently, untouched lines stay;
    # overlapping/duplicate/adjacent ranges merge so returned edits
    # never overlap; edits come back sorted by start line regardless
    # of input order; empty/reversed/already-formatted entries are
    # dropped, not errors; a set covering the whole document equals
    # full formatting; CRLF is preserved per range.
    multi_src = ("fn main() {\n"      # 0
                 "println(1);\n"       # 1
                 "    println(2);\n"   # 2 (already formatted)
                 "println(3);\n"       # 3
                 "println(4);\n"       # 4
                 "}\n")                # 5
    uri_m = root_uri + "/ranges_fmt.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_m, "languageId": "ail", "version": 1,
                                 "text": multi_src}})
    lsp.next_diag(uri_m)

    def ranges_fmt(uri, ranges):
        rid[0] += 1
        return lsp.request(rid[0], "textDocument/rangesFormatting", {
            "textDocument": {"uri": uri},
            "ranges": [{"start": {"line": sl, "character": sc},
                        "end": {"line": el, "character": ec}}
                       for (sl, sc, el, ec) in ranges],
            "options": {"tabSize": 4, "insertSpaces": True}})

    def no_overlap(edits):
        spans = sorted((e["range"]["start"]["line"], e["range"]["start"]["character"],
                        e["range"]["end"]["line"], e["range"]["end"]["character"])
                       for e in edits)
        return all(spans[i][2:] <= spans[i + 1][:2]
                   for i in range(len(spans) - 1))

    # Disjoint, given out of order: both format, line 2 untouched,
    # edits sorted ascending.
    r = ranges_fmt(uri_m, [(3, 0, 3, 11), (1, 0, 1, 11)])
    edits_m = r.get("result") or []
    ok("lsp_ranges_fmt_disjoint_sorted",
       apply_edits(multi_src, edits_m)
       == "fn main() {\n    println(1);\n    println(2);\n"
          "    println(3);\nprintln(4);\n}\n"
       and [e["range"]["start"]["line"] for e in edits_m] == [1, 3]
       and no_overlap(edits_m),
       f"edits={json.dumps(edits_m)} err={r.get('error')}")
    # Overlapping + duplicate ranges merge into one edit.
    r = ranges_fmt(uri_m, [(1, 0, 2, 0), (1, 3, 1, 11), (1, 0, 1, 11)])
    edits_m = r.get("result") or []
    ok("lsp_ranges_fmt_overlap_duplicate_merged",
       len(edits_m) == 1 and no_overlap(edits_m)
       and apply_edits(multi_src, edits_m)
       == "fn main() {\n    println(1);\n    println(2);\n"
          "println(3);\nprintln(4);\n}\n",
       json.dumps(edits_m))
    # Adjacent ranges are one contiguous selection: one merged edit.
    r = ranges_fmt(uri_m, [(3, 0, 3, 11), (4, 0, 4, 11)])
    edits_m = r.get("result") or []
    ok("lsp_ranges_fmt_adjacent_merged",
       len(edits_m) == 1
       and apply_edits(multi_src, edits_m)
       == "fn main() {\nprintln(1);\n    println(2);\n"
          "    println(3);\n    println(4);\n}\n",
       json.dumps(edits_m))
    # Empty list, and a list of only reversed ranges: [] not error.
    r = ranges_fmt(uri_m, [])
    ok("lsp_ranges_fmt_empty_list",
       r.get("result") == [] and "error" not in r, json.dumps(r))
    r = ranges_fmt(uri_m, [(3, 0, 1, 0)])
    ok("lsp_ranges_fmt_reversed_only_empty",
       r.get("result") == [] and "error" not in r, json.dumps(r))
    # Reversed + already-formatted entries drop out; the valid one
    # still formats.
    r = ranges_fmt(uri_m, [(3, 0, 1, 0), (2, 0, 2, 15), (4, 0, 4, 11)])
    edits_m = r.get("result") or []
    ok("lsp_ranges_fmt_bad_entries_dropped",
       len(edits_m) == 1
       and apply_edits(multi_src, edits_m)
       == "fn main() {\nprintln(1);\n    println(2);\n"
          "println(3);\n    println(4);\n}\n",
       json.dumps(edits_m))
    # Ranges whose union covers the whole document == full formatting.
    rid[0] += 1
    full_m = lsp.request(rid[0], "textDocument/formatting",
                         {"textDocument": {"uri": uri_m},
                          "options": {"tabSize": 4, "insertSpaces": True}})
    r = ranges_fmt(uri_m, [(0, 0, 2, 0), (2, 0, 5, 1)])
    ok("lsp_ranges_fmt_union_whole_doc_equals_full",
       apply_edits(multi_src, r.get("result") or [])
       == apply_edits(multi_src, full_m.get("result") or [])
       == "fn main() {\n    println(1);\n    println(2);\n"
          "    println(3);\n    println(4);\n}\n",
       json.dumps(r.get("result")))
    # CRLF document: every range keeps CRLF, no mixed endings.
    r = ranges_fmt(uri_crlf, [(1, 0, 1, 11), (2, 0, 2, 11)])
    got = apply_edits(crlf_src, r.get("result") or [])
    ok("lsp_ranges_fmt_crlf_preserved",
       got == "fn main() {\r\n    println(1);\r\n    println(2);\r\n}\r\n",
       f"{got!r} edits={json.dumps(r.get('result'))}")
    # Unknown document: [] not error (same as single-range).
    r = ranges_fmt(root_uri + "/never_opened.ail", [(0, 0, 0, 1)])
    ok("lsp_ranges_fmt_unknown_doc_empty",
       r.get("result") == [] and "error" not in r, json.dumps(r))

    # Scope-aware references: shadowing, other functions, param vs local.
    refs_src = (
        "fn helper(x: i64) -> i64 { return x + 1; }\n"          # 0
        "fn other(x: i64) -> i64 { let y = x; return y; }\n"    # 1
        "fn main() -> i64 {\n"                                  # 2
        "    let x = 10;\n"                                     # 3
        "    let a = x + helper(x);\n"                          # 4
        "    if a > 0 {\n"                                      # 5
        "        let x = 20;\n"                                 # 6
        "        println(x);\n"                                 # 7
        "    }\n"                                               # 8
        "    println(x);\n"                                     # 9
        "    return x;\n"                                       # 10
        "}\n"                                                   # 11
    )
    uri7 = root_uri + "/refs.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri7, "languageId": "ail", "version": 1, "text": refs_src}})
    lsp.next_diag(uri7)
    rid = [100]

    def ref_lines(uri, src, line, needle, include_decl=True, occurrence=0):
        text_line = src.split("\n")[line]
        idx = -1
        for _ in range(occurrence + 1):
            idx = text_line.index(needle, idx + 1)
        rid[0] += 1
        r = lsp.request(rid[0], "textDocument/references", {
            "textDocument": {"uri": uri},
            "position": {"line": line, "character": idx},
            "context": {"includeDeclaration": include_decl}})
        return sorted(loc["range"]["start"]["line"] for loc in (r.get("result") or []))

    ok("lsp_refs_outer_local_shadowed_inner",
       ref_lines(uri7, refs_src, 4, "x") == [3, 4, 4, 9, 10],
       str(ref_lines(uri7, refs_src, 4, "x")))
    ok("lsp_refs_exclude_declaration",
       ref_lines(uri7, refs_src, 4, "x", include_decl=False) == [4, 4, 9, 10])
    ok("lsp_refs_inner_shadow_only",
       ref_lines(uri7, refs_src, 7, "x") == [6, 7])
    ok("lsp_refs_param_not_other_fn",
       ref_lines(uri7, refs_src, 0, "x", occurrence=1) == [0, 0])
    ok("lsp_refs_top_level_fn",
       ref_lines(uri7, refs_src, 4, "helper") == [0, 4])
    ok("lsp_refs_top_level_fn_excl_decl",
       ref_lines(uri7, refs_src, 0, "helper", include_decl=False) == [4])

    # Inner let's RHS still reads the outer binding; a local shadowing a
    # top-level function name is not a reference to that function.
    refs2_src = (
        "fn compute(v: i64) -> i64 { return v * 2; }\n"         # 0
        "fn rhs() -> i64 {\n"                                   # 1
        "    let v = 1;\n"                                      # 2
        "    if v > 0 {\n"                                      # 3
        "        let v = v + 1;\n"                              # 4
        "        println(v);\n"                                 # 5
        "    }\n"                                               # 6
        "    let compute = 7;\n"                                # 7
        "    println(compute);\n"                               # 8
        "    return v + compute(3);\n"                          # 9
        "}\n"                                                   # 10
    )
    uri8 = root_uri + "/refs2.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri8, "languageId": "ail", "version": 1, "text": refs2_src}})
    lsp.next_diag(uri8)
    ok("lsp_refs_let_rhs_outer_binding",
       ref_lines(uri8, refs2_src, 2, "v") == [2, 3, 4, 9],
       str(ref_lines(uri8, refs2_src, 2, "v")))
    ok("lsp_refs_local_shadows_fn_name",
       ref_lines(uri8, refs2_src, 8, "compute") == [7, 8, 9])
    # compute(3) on line 9 resolves to the local (shadowing), not the fn:
    ok("lsp_refs_shadowed_call_is_local",
       ref_lines(uri8, refs2_src, 0, "compute") == [0])

    # Inlay hints: inferred let types + parameter names at call sites.
    inlay_src = (
        "fn add(a: i64, b: i64) -> i64 { return a + b; }\n"     # 0
        "fn use_it(a: i64) -> i64 { return add(a, 5); }\n"      # 1
        "fn main() -> i64 {\n"                                  # 2
        "    let total = add(1, 2);\n"                          # 3
        "    let ratio = 1.5;\n"                                # 4
        "    let label: str = \"x\";\n"                         # 5
        "    let flag = true;\n"                                # 6
        "    let mystery = unknown_thing(1);\n"                 # 7
        "    println(add(total, 3));\n"                         # 8
        "    return total;\n"                                   # 9
        "}\n"                                                   # 10
    )
    uri9 = root_uri + "/inlay.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri9, "languageId": "ail", "version": 1, "text": inlay_src}})
    lsp.next_diag(uri9)

    def inlay(uri, start_line, end_line):
        rid[0] += 1
        r = lsp.request(rid[0], "textDocument/inlayHint", {
            "textDocument": {"uri": uri},
            "range": {"start": {"line": start_line, "character": 0},
                      "end": {"line": end_line, "character": 0}}})
        return r.get("result") or []

    hints = inlay(uri9, 0, 11)
    by_label = [(h["position"]["line"], h["label"], h.get("kind")) for h in hints]
    ok("lsp_inlay_let_type_from_call",
       (3, ": i64", 1) in by_label, json.dumps(hints))
    ok("lsp_inlay_let_type_literals",
       (4, ": f64", 1) in by_label and (6, ": bool", 1) in by_label,
       json.dumps(hints))
    ok("lsp_inlay_no_hint_annotated_or_unknown",
       not any(line in (5, 7) and kind == 1 for line, _, kind in by_label),
       json.dumps(hints))
    ok("lsp_inlay_param_names",
       (3, "a:", 2) in by_label and (3, "b:", 2) in by_label
       and (8, "a:", 2) in by_label and (8, "b:", 2) in by_label,
       json.dumps(hints))
    # add(a, 5): first arg already named like the parameter -> no a: hint
    # on line 1, but b: for the literal.
    ok("lsp_inlay_param_name_skips_same_name_arg",
       (1, "b:", 2) in by_label and (1, "a:", 2) not in by_label,
       json.dumps(hints))
    # Type hint sits right after the binding name (UTF-16 column).
    total_hint = [h for h in hints if h["position"]["line"] == 3 and h["label"] == ": i64"]
    exp_col = inlay_src.split("\n")[3].index("total") + len("total")
    ok("lsp_inlay_type_hint_position",
       bool(total_hint) and total_hint[0]["position"]["character"] == exp_col,
       json.dumps(total_hint))
    # Range restriction: only hints inside the requested range.
    ranged = inlay(uri9, 4, 5)
    ok("lsp_inlay_range_restricted",
       bool(ranged) and all(h["position"]["line"] == 4 for h in ranged),
       json.dumps(ranged))
    # UTF-16: emoji before the binding on the same line.
    uni_src = 'fn main() { let s = "😀"; let n = 42; println(n); }\n'
    uri10 = root_uri + "/inlay_uni.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri10, "languageId": "ail", "version": 1, "text": uni_src}})
    lsp.next_diag(uri10)
    uhints = inlay(uri10, 0, 1)
    n_hint = [h for h in uhints if h["label"] == ": i64"]
    exp_u16 = u16(uni_src[:uni_src.index("let n") + len("let n")])
    ok("lsp_inlay_utf16_position",
       bool(n_hint) and n_hint[0]["position"]["character"] == exp_u16,
       f"expected {exp_u16}, got {json.dumps(uhints)}")

    # More scope edges: sequential shadow, param vs local, closure and
    # for/match bindings, fields and shadowed builtins not conflated.
    refs3_src = (
        "fn f(p: i64) -> i64 {\n"                               # 0
        "    let a = p;\n"                                      # 1
        "    let p = 2;\n"                                      # 2
        "    let b = p;\n"                                      # 3
        "    let q = 1;\n"                                      # 4
        "    println(q);\n"                                     # 5
        "    let q = 2;\n"                                      # 6
        "    println(q);\n"                                     # 7
        "    let g = |q: i64| q + 1;\n"                         # 8
        "    for q in 0..3 { println(q); }\n"                   # 9
        "    let len = 5;\n"                                    # 10
        "    println(len + b.len());\n"                         # 11
        "    return a + b + q;\n"                               # 12
        "}\n"                                                   # 13
    )
    uri11 = root_uri + "/refs3.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri11, "languageId": "ail", "version": 1, "text": refs3_src}})
    lsp.next_diag(uri11)
    ok("lsp_refs_param_vs_shadowing_local",
       ref_lines(uri11, refs3_src, 1, "p") == [0, 1]
       and ref_lines(uri11, refs3_src, 3, "p") == [2, 3])
    ok("lsp_refs_sequential_shadow",
       ref_lines(uri11, refs3_src, 5, "q") == [4, 5]
       and ref_lines(uri11, refs3_src, 7, "q") == [6, 7, 12])
    ok("lsp_refs_closure_param",
       ref_lines(uri11, refs3_src, 8, "q", occurrence=1) == [8, 8])
    ok("lsp_refs_for_var",
       ref_lines(uri11, refs3_src, 9, "q", occurrence=1) == [9, 9])
    ok("lsp_refs_field_not_local",
       ref_lines(uri11, refs3_src, 11, "len") == [10, 11])
    # documentHighlight is scope-aware too (same binding only).
    rid[0] += 1
    r = lsp.request(rid[0], "textDocument/documentHighlight", {
        "textDocument": {"uri": uri11},
        "position": {"line": 5, "character": refs3_src.split("\n")[5].index("q")}})
    hl = sorted(h["range"]["start"]["line"] for h in (r.get("result") or []))
    ok("lsp_highlight_scope_aware", hl == [4, 5], str(hl))

    # Inlay edges: inferred-from-ident, cast, comparison; no param
    # hints for a shadowed callee or a method call.
    inlay2_src = (
        "fn add(a: i64, b: i64) -> i64 { return a + b; }\n"     # 0
        "fn main() -> i64 {\n"                                  # 1
        "    let total = add(1, 2);\n"                          # 2
        "    let copy = total;\n"                               # 3
        "    let wide = total as f64;\n"                        # 4
        "    let big = total > 10;\n"                           # 5
        "    let add = 9;\n"                                    # 6
        "    println(add(1, 2));\n"                             # 7
        "    println(total.add(1));\n"                          # 8
        "    return copy;\n"                                    # 9
        "}\n"                                                   # 10
    )
    uri12 = root_uri + "/inlay2.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri12, "languageId": "ail", "version": 1, "text": inlay2_src}})
    lsp.next_diag(uri12)
    hints2 = inlay(uri12, 0, 11)
    by2 = [(h["position"]["line"], h["label"], h.get("kind")) for h in hints2]
    ok("lsp_inlay_inferred_from_ident_cast_compare",
       (3, ": i64", 1) in by2 and (4, ": f64", 1) in by2
       and (5, ": bool", 1) in by2, json.dumps(hints2))
    ok("lsp_inlay_no_param_hints_shadowed_or_method",
       not any(line in (7, 8) and kind == 2 for line, _, kind in by2),
       json.dumps(hints2))

    # CodeLens: only runnable top-level declarations get a lens —
    # `fn main` (ail.runFile) and `@test`/`@prop` fns (ail.runTests,
    # which runs every test in the file; the CLI has no per-test
    # filter, so the title says so). Plain fns, impl methods (even one
    # named `main`), and extern fns get none. Ranges are the fn name
    # in UTF-16; Persian/emoji on preceding lines must not shift them.
    lens_src = (
        "// سلام😀 leading comment\n"                              # 0
        "fn helper() -> i64 { return 1; }\n"                      # 1
        "pub fn main() { println(helper()); }\n"                  # 2
        "@test\n"                                                 # 3
        "fn t_ok() { assert(1 == 1); }\n"                         # 4
        "@prop(10)\n"                                             # 5
        "fn p_ok(x: i64) -> bool { return x == x; }\n"            # 6
        "struct S { x: i64 }\n"                                   # 7
        "impl S { fn main(&self) -> i64 { return self.x; } }\n"   # 8
        "extern fn ext_main() -> i64;\n"                          # 9
        "fn after() -> i64 { return helper(); }\n"                # 10
    )
    uri_lens = root_uri + "/lens.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_lens, "languageId": "ail", "version": 1,
                                 "text": lens_src}})
    lsp.next_diag(uri_lens)

    def code_lens(uri):
        rid[0] += 1
        r = lsp.request(rid[0], "textDocument/codeLens",
                        {"textDocument": {"uri": uri}})
        return r

    r = code_lens(uri_lens)
    lenses = r.get("result") or []
    summary = [(l["range"]["start"]["line"],
                l["range"]["start"]["character"],
                l["range"]["end"]["character"],
                (l.get("command") or {}).get("command"),
                (l.get("command") or {}).get("arguments"))
               for l in lenses]
    ok("lsp_code_lens_runnable_top_level_only",
       summary == [(2, 7, 11, "ail.runFile", [uri_lens]),
                   (4, 3, 7, "ail.runTests", [uri_lens]),
                   (6, 3, 7, "ail.runTests", [uri_lens])],
       f"{summary} err={r.get('error')}")
    titles = [(l.get("command") or {}).get("title", "") for l in lenses]
    ok("lsp_code_lens_titles_honest",
       len(titles) == 3 and "Run" in titles[0]
       and all("test" in t.lower() for t in titles[1:]),
       str(titles))
    # Persian/emoji before the declaration on the SAME line: the name
    # range is UTF-16, not bytes or chars.
    uni_lens_prefix = "/* سلام😀 */ fn "
    uni_lens_src = uni_lens_prefix + "main() { println(1); }\n"
    uri_lens_uni = root_uri + "/lens_uni.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_lens_uni, "languageId": "ail",
                                 "version": 1, "text": uni_lens_src}})
    lsp.next_diag(uri_lens_uni)
    r = code_lens(uri_lens_uni)
    ulenses = r.get("result") or []
    exp_start = u16(uni_lens_prefix)
    ok("lsp_code_lens_utf16_same_line",
       len(ulenses) == 1
       and ulenses[0]["range"] == {"start": {"line": 0, "character": exp_start},
                                   "end": {"line": 0,
                                           "character": exp_start + len("main")}},
       f"expected start {exp_start}, got {json.dumps(ulenses)}")
    # Unknown document and unparseable document: [] , not an error.
    r = code_lens(root_uri + "/never_opened.ail")
    ok("lsp_code_lens_unknown_doc_empty",
       r.get("result") == [] and "error" not in r, json.dumps(r))
    uri_broken = root_uri + "/lens_broken.ail"
    lsp.notify("textDocument/didOpen",
               {"textDocument": {"uri": uri_broken, "languageId": "ail",
                                 "version": 1, "text": "fn main( {\n"}})
    lsp.next_diag(uri_broken)
    r = code_lens(uri_broken)
    ok("lsp_code_lens_broken_doc_empty",
       r.get("result") == [] and "error" not in r, json.dumps(r))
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


def test_extension_commands():
    """CodeLens command ids must be real VS Code commands: contributed
    in the extension manifest and registered in extension.js, so a
    lens is never a dead click."""
    ext_dir = os.path.join(ROOT, "extensions", "vscode-ail")
    try:
        with open(os.path.join(ext_dir, "package.json")) as f:
            manifest = json.load(f)
        with open(os.path.join(ext_dir, "extension.js")) as f:
            ext_js = f.read()
    except Exception as e:
        ok("vscode_ext_commands", False, str(e))
        return
    contributed = {c.get("command")
                   for c in manifest.get("contributes", {}).get("commands", [])}
    for cmd in ("ail.runFile", "ail.runTests"):
        ok(f"vscode_ext_contributes_{cmd}", cmd in contributed,
           str(contributed))
        ok(f"vscode_ext_registers_{cmd}",
           f'registerCommand("{cmd}"' in ext_js, "not registered in extension.js")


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
    test_extension_commands()
    print(f"lsp_mcp_diag: {PASS} passed, {FAIL} failed")
    return 1 if FAIL else 0


if __name__ == "__main__":
    sys.exit(main())
