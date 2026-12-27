"""
AIL v2.0.0 Language Server Protocol (LSP 3.17) Server (`ail lsp`).

Implements JSON-RPC 2.0 over stdio supporting:
  - initialize / shutdown / exit
  - textDocument/didOpen & didChange -> live publishDiagnostics
  - textDocument/codeAction (mechanical quick fixes from ail fix)
  - textDocument/hover (builtins, Tensor types, user docs)
  - textDocument/completion (ranked keywords, types, builtins)
  - textDocument/definition, textDocument/references, textDocument/rename
  - textDocument/documentSymbol, workspace/symbol
  - textDocument/semanticTokens/full, textDocument/inlayHint, textDocument/prepareCallHierarchy
"""
from __future__ import annotations

import json
import re
import sys
from typing import Any, BinaryIO, Dict, List, Optional

from ailc.agent_tools import fix_source
from ailc.api import CompileError, LANGUAGE_VERSION
from ailc.ast_nodes import LetStmt, IfStmt, WhileStmt, ForStmt, SpawnStmt
from ailc.hir import BUILTIN_FNS, lower_to_hir, HIRModule
from ailc.lexer import KEYWORDS, tokenize
from ailc.parser import parse
from ailc.pipeline import CompilerPipeline


class AILLanguageServer:
    def __init__(self) -> None:
        self.pipeline = CompilerPipeline()
        self.documents: Dict[str, str] = {}
        self.shutdown_requested = False

    def handle_message(self, msg: Dict[str, Any]) -> List[Dict[str, Any]]:
        method = msg.get("method")
        msg_id = msg.get("id")
        params = msg.get("params") or {}
        outgoing: List[Dict[str, Any]] = []

        if method == "initialize":
            outgoing.append({
                "jsonrpc": "2.0",
                "id": msg_id,
                "result": {
                    "capabilities": {
                        "textDocumentSync": 1,
                        "hoverProvider": True,
                        "completionProvider": {"triggerCharacters": [".", ":"]},
                        "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
                        "codeActionProvider": True,
                        "definitionProvider": True,
                        "referencesProvider": True,
                        "renameProvider": True,
                        "documentSymbolProvider": True,
                        "workspaceSymbolProvider": True,
                        "inlayHintProvider": True,
                        "callHierarchyProvider": True,
                        "semanticTokensProvider": {
                            "legend": {"tokenTypes": ["keyword", "function", "type", "number", "string"], "tokenModifiers": []},
                            "full": True,
                        },
                    },
                    "serverInfo": {"name": "ail-lsp", "version": LANGUAGE_VERSION},
                },
            })
        elif method == "textDocument/didOpen":
            td = params.get("textDocument", {})
            uri, text = td.get("uri", ""), td.get("text", "")
            self.documents[uri] = text
            outgoing.append(self._diagnose(uri, text))
        elif method == "textDocument/didChange":
            td = params.get("textDocument", {})
            uri = td.get("uri", "")
            changes = params.get("contentChanges", [])
            if changes:
                self.documents[uri] = changes[-1].get("text", "")
                outgoing.append(self._diagnose(uri, self.documents[uri]))
        elif method == "textDocument/codeAction":
            uri = params.get("textDocument", {}).get("uri", "")
            text = self.documents.get(uri, "")
            fix_res = fix_source(text, uri)
            actions = []
            if fix_res["changed"]:
                actions.append({
                    "title": "; ".join(f["action"] for f in fix_res["fixes_applied"]),
                    "kind": "quickfix",
                    "edit": {
                        "changes": {
                            uri: [{
                                "range": {"start": {"line": 0, "character": 0}, "end": {"line": len(text.splitlines()) + 1, "character": 0}},
                                "newText": fix_res["fixed_source"],
                            }]
                        }
                    },
                })
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": actions})
        elif method == "textDocument/hover":
            uri = params.get("textDocument", {}).get("uri", "")
            pos = params.get("position", {})
            text = self.documents.get(uri, "")
            contents = self._semantic_hover(uri, text, pos.get("line", 0), pos.get("character", 0))
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": {"contents": {"kind": "markdown", "value": contents}}})
        elif method == "textDocument/completion":
            uri = params.get("textDocument", {}).get("uri", "")
            pos = params.get("position", {})
            text = self.documents.get(uri, "")
            items = self._semantic_completion(uri, text, pos.get("line", 0), pos.get("character", 0))
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": items})
        elif method == "textDocument/signatureHelp":
            uri = params.get("textDocument", {}).get("uri", "")
            pos = params.get("position", {})
            text = self.documents.get(uri, "")
            sig_help = self._signature_help(uri, text, pos.get("line", 0), pos.get("character", 0))
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": sig_help})
        elif method == "textDocument/definition":
            uri = params.get("textDocument", {}).get("uri", "")
            pos = params.get("position", {})
            text = self.documents.get(uri, "")
            word = self._word_at(text, pos.get("line", 0), pos.get("character", 0))
            loc = self._find_definition(uri, text, word)
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": loc})
        elif method == "textDocument/references":
            uri = params.get("textDocument", {}).get("uri", "")
            pos = params.get("position", {})
            text = self.documents.get(uri, "")
            word = self._word_at(text, pos.get("line", 0), pos.get("character", 0))
            refs = self._find_references(uri, text, word)
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": refs})
        elif method == "textDocument/rename":
            uri = params.get("textDocument", {}).get("uri", "")
            pos = params.get("position", {})
            new_name = params.get("newName", "")
            text = self.documents.get(uri, "")
            word = self._word_at(text, pos.get("line", 0), pos.get("character", 0))
            edits = [{"range": r["range"], "newText": new_name} for r in self._find_references(uri, text, word)]
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": {"changes": {uri: edits}}})
        elif method in ("textDocument/documentSymbol", "workspace/symbol"):
            uri = params.get("textDocument", {}).get("uri", "")
            uris = [uri] if uri else list(self.documents.keys())
            syms = []
            for u in uris:
                syms.extend(self._doc_symbols(u, self.documents.get(u, "")))
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": syms})
        elif method == "textDocument/semanticTokens/full":
            uri = params.get("textDocument", {}).get("uri", "")
            data = self._semantic_tokens(self.documents.get(uri, ""))
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": {"data": data}})
        elif method == "textDocument/inlayHint":
            uri = params.get("textDocument", {}).get("uri", "")
            hints = self._inlay_hints(self.documents.get(uri, ""))
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": hints})
        elif method == "textDocument/prepareCallHierarchy":
            uri = params.get("textDocument", {}).get("uri", "")
            pos = params.get("position", {})
            word = self._word_at(self.documents.get(uri, ""), pos.get("line", 0), pos.get("character", 0))
            items = [{"name": word, "kind": 12, "uri": uri, "range": {"start": pos, "end": pos}, "selectionRange": {"start": pos, "end": pos}}] if word else []
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": items})
        elif method == "shutdown":
            self.shutdown_requested = True
            outgoing.append({"jsonrpc": "2.0", "id": msg_id, "result": None})
        return outgoing

    def _diagnose(self, uri: str, text: str) -> Dict[str, Any]:
        diags: List[Dict[str, Any]] = []
        try:
            self.pipeline.check_source(text, uri)
        except CompileError as e:
            for d in e.diagnostics:
                line0 = max(0, d.span.line - 1)
                col0 = max(0, d.span.col - 1)
                diags.append({
                    "range": {"start": {"line": line0, "character": col0}, "end": {"line": line0, "character": col0 + 1}},
                    "severity": 1 if d.severity == "error" else 2,
                    "code": d.code,
                    "source": "ailc",
                    "message": d.message,
                })
        return {"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": diags}}

    def _word_at(self, text: str, line: int, col: int) -> str:
        lines = text.splitlines()
        if line < 0 or line >= len(lines):
            return ""
        s = lines[line]
        if col < 0 or col >= len(s):
            return ""
        l, r = col, col
        while l > 0 and (s[l - 1].isalnum() or s[l - 1] == "_"):
            l -= 1
        while r < len(s) and (s[r].isalnum() or s[r] == "_"):
            r += 1
        return s[l:r]

    def _analyze(self, uri: str, text: str):
        prog = None
        hir = None
        try:
            prog = parse(tokenize(text, uri), uri)
            hir = lower_to_hir(prog)
        except Exception:
            pass
        return prog, hir

    def _fn_var_types(self, fn) -> Dict[str, tuple]:
        out: Dict[str, tuple] = {}
        for pn, pt, pm in fn.params:
            out[pn] = (pt, pm)
        def walk(stmts):
            for s in stmts:
                if isinstance(s, LetStmt):
                    ty = fn.expr_types.get(id(s.value))
                    if ty is not None:
                        out[s.name] = (ty, s.is_mut)
                elif isinstance(s, IfStmt):
                    walk(s.then_body); walk(s.else_body)
                elif isinstance(s, (WhileStmt, ForStmt, SpawnStmt)):
                    walk(s.body)
        walk(fn.body)
        return out

    def _semantic_hover(self, uri: str, text: str, line: int, col: int) -> str:
        word = self._word_at(text, line, col)
        if not word:
            return f"**AIL v{LANGUAGE_VERSION}**"
        prog, hir = self._analyze(uri, text)
        if hir is not None:
            for fn in hir.functions:
                if fn.name == word:
                    ps = ", ".join(f"{pn}: {pt}" for pn, pt, *_ in fn.params)
                    doc = f"\n{fn.doc}" if fn.doc else ""
                    return f"```ail\nfn {fn.name}({ps}) -> {fn.return_type}\n```{doc}"
            if word in hir.structs:
                st = hir.structs[word]
                flds = ", ".join(f"{n}: {t}" for n, t in st.fields)
                return f"```ail\nstruct {st.name} {{ {flds} }}\n```"
            if word in getattr(hir, "tagged_enums", {}):
                en = hir.tagged_enums[word]
                vs = ", ".join(vn + (f"({', '.join(str(t) for t in vpt)})" if vpt else "") for vn, _vt, vpt in en.variants)
                return f"```ail\nenum {en.name} {{ {vs} }}\n```"
            if word in getattr(hir, "enums", {}):
                return f"```ail\nenum {word}\n```"
            if word in getattr(hir, "traits", {}):
                tr = hir.traits[word]
                ms = ", ".join(m.name for m in tr.methods)
                return f"```ail\ntrait {tr.name} {{ {ms} }}\n```"
            if word in getattr(hir, "consts", {}):
                cty, _ = hir.consts[word]
                return f"```ail\nconst {word}: {cty}\n```"
            # Check local variables & parameters across functions
            for fn in hir.functions:
                vmap = self._fn_var_types(fn)
                if word in vmap:
                    vty, vmut = vmap[word]
                    mut_s = "mut " if vmut else ""
                    return f"```ail\nlet {mut_s}{word}: {vty}\n```"
        if word in BUILTIN_FNS:
            ptys, rty = BUILTIN_FNS[word]
            sig = f"fn {word}({', '.join(str(t) for t in ptys)}) -> {rty}"
            return f"```ail\n{sig}\n```\nBuilt-in AIL runtime function."
        if word == "Tensor":
            return "```ail\nTensor<dtype, [M, N]>\n```\nFirst-class statically shape-checked tensor type."
        return f"**AIL v{LANGUAGE_VERSION}** `{word}`"

    def _semantic_completion(self, uri: str, text: str, line: int, col: int) -> List[Dict[str, Any]]:
        lines = text.splitlines()
        prefix = lines[line][:col] if 0 <= line < len(lines) else ""
        prog, hir = self._analyze(uri, text)
        # Dot-completion on struct/variable receiver: `foo.`
        m_dot = re.search(r"([A-Za-z_][A-Za-z0-9_]*)\.\s*$", prefix)
        if m_dot and hir is not None:
            recv = m_dot.group(1)
            recv_ty = None
            for fn in hir.functions:
                vmap = self._fn_var_types(fn)
                if recv in vmap:
                    recv_ty = vmap[recv][0]
                    break
            if recv_ty is not None:
                st_name = recv_ty.name
                if recv_ty.kind == "ref" and recv_ty.inner is not None:
                    st_name = recv_ty.inner.name
                items: List[Dict[str, Any]] = []
                if st_name in hir.structs:
                    for fname, fty in hir.structs[st_name].fields:
                        items.append({"label": fname, "kind": 5, "detail": str(fty), "sortText": f"0_{fname}"})
                    for fn in hir.functions:
                        if fn.name.startswith(f"{st_name}__"):
                            mname = fn.name[len(st_name) + 2:]
                            items.append({"label": mname, "kind": 2, "detail": f"fn -> {fn.return_type}", "sortText": f"1_{mname}"})
                    if items:
                        return items
        # Path completion on Enum::
        m_path = re.search(r"([A-Za-z_][A-Za-z0-9_]*)::\s*$", prefix)
        if m_path and hir is not None:
            ename = m_path.group(1)
            if ename in getattr(hir, "tagged_enums", {}):
                return [{"label": vn, "kind": 20, "detail": ename, "sortText": f"0_{vn}"} for vn, _vt, _vpt in hir.tagged_enums[ename].variants]
            if ename in getattr(hir, "enums", {}):
                return [{"label": vname, "kind": 20, "detail": ename, "sortText": f"0_{vname}"} for vname in hir.enums[ename].keys()]

        items = []
        if hir is not None:
            for fn in hir.functions:
                if "__" not in fn.name:
                    items.append({"label": fn.name, "kind": 3, "detail": f"-> {fn.return_type}", "sortText": f"0_{fn.name}"})
            for sname in hir.structs:
                items.append({"label": sname, "kind": 22, "detail": "struct", "sortText": f"0_{sname}"})
            for ename in getattr(hir, "tagged_enums", {}):
                items.append({"label": ename, "kind": 13, "detail": "enum", "sortText": f"0_{ename}"})
        items.extend({"label": kw, "kind": 14, "sortText": f"1_{kw}"} for kw in sorted(KEYWORDS))
        items.append({"label": "Tensor", "kind": 7, "detail": "Tensor<f64, [M, N]>", "sortText": "0_Tensor"})
        for bname in sorted(BUILTIN_FNS.keys()):
            items.append({"label": bname, "kind": 3, "sortText": f"2_{bname}"})
        return items

    def _signature_help(self, uri: str, text: str, line: int, col: int) -> Optional[Dict[str, Any]]:
        lines = text.splitlines()
        if line < 0 or line >= len(lines):
            return None
        prefix = lines[line][:col]
        m = re.search(r"([A-Za-z_][A-Za-z0-9_]*)\(([^()]*)$", prefix)
        if not m:
            return None
        callee = m.group(1)
        active_param = m.group(2).count(",")
        _, hir = self._analyze(uri, text)
        if hir is not None:
            for fn in hir.functions:
                if fn.name == callee:
                    params_info = [{"label": f"{pn}: {pt}"} for pn, pt, *_ in fn.params]
                    label = f"fn {fn.name}({', '.join(p['label'] for p in params_info)}) -> {fn.return_type}"
                    return {"signatures": [{"label": label, "parameters": params_info}], "activeSignature": 0, "activeParameter": active_param}
        if callee in BUILTIN_FNS:
            ptys, rty = BUILTIN_FNS[callee]
            params_info = [{"label": str(t)} for t in ptys]
            label = f"fn {callee}({', '.join(str(t) for t in ptys)}) -> {rty}"
            return {"signatures": [{"label": label, "parameters": params_info}], "activeSignature": 0, "activeParameter": active_param}
        return None

    def _find_definition(self, uri: str, text: str, word: str) -> Optional[Dict[str, Any]]:
        if not word:
            return None
        prog, _ = self._analyze(uri, text)
        if prog is not None:
            for fn in prog.functions:
                if fn.name == word and fn.span.line > 0:
                    l0 = fn.span.line - 1
                    c0 = max(0, fn.span.col - 1)
                    return {"uri": uri, "range": {"start": {"line": l0, "character": c0}, "end": {"line": l0, "character": c0 + len(word)}}}
            for st in prog.structs:
                if st.name == word and st.span.line > 0:
                    l0 = st.span.line - 1
                    c0 = max(0, st.span.col - 1)
                    return {"uri": uri, "range": {"start": {"line": l0, "character": c0}, "end": {"line": l0, "character": c0 + len(word)}}}
            for en in getattr(prog, "enums", []):
                if en.name == word and en.span.line > 0:
                    l0 = en.span.line - 1
                    c0 = max(0, en.span.col - 1)
                    return {"uri": uri, "range": {"start": {"line": l0, "character": c0}, "end": {"line": l0, "character": c0 + len(word)}}}
            for tr in getattr(prog, "traits", []):
                if tr.name == word and tr.span.line > 0:
                    l0 = tr.span.line - 1
                    c0 = max(0, tr.span.col - 1)
                    return {"uri": uri, "range": {"start": {"line": l0, "character": c0}, "end": {"line": l0, "character": c0 + len(word)}}}
        pat = re.compile(rf"\b(?:fn|struct|enum|trait|const|let\s+(?:mut\s+)?){re.escape(word)}\b")
        for idx, line in enumerate(text.splitlines()):
            m = pat.search(line)
            if m:
                c = line.find(word, m.start())
                return {"uri": uri, "range": {"start": {"line": idx, "character": c}, "end": {"line": idx, "character": c + len(word)}}}
        return None

    def _find_references(self, uri: str, text: str, word: str) -> List[Dict[str, Any]]:
        if not word:
            return []
        pat = re.compile(rf"\b{re.escape(word)}\b")
        out = []
        for idx, line in enumerate(text.splitlines()):
            for m in pat.finditer(line):
                out.append({"uri": uri, "range": {"start": {"line": idx, "character": m.start()}, "end": {"line": idx, "character": m.end()}}})
        return out

    def _doc_symbols(self, uri: str, text: str) -> List[Dict[str, Any]]:
        try:
            prog = parse(tokenize(text, uri), uri)
        except CompileError:
            return []
        out = []
        for st in prog.structs:
            l = max(0, st.span.line - 1)
            out.append({"name": st.name, "kind": 23, "location": {"uri": uri, "range": {"start": {"line": l, "character": 0}, "end": {"line": l, "character": 1}}}})
        for fn in prog.functions:
            l = max(0, fn.span.line - 1)
            out.append({"name": fn.name, "kind": 12, "location": {"uri": uri, "range": {"start": {"line": l, "character": 0}, "end": {"line": l, "character": 1}}}})
        return out

    def _semantic_tokens(self, text: str) -> List[int]:
        try:
            toks = tokenize(text, "<lsp>")
        except CompileError:
            return []
        data: List[int] = []
        prev_line, prev_col = 0, 0
        for t in toks:
            if t.kind == "EOF":
                break
            ttype = 0 if t.value in KEYWORDS else 3 if t.kind in ("INT", "FLOAT") else 4 if t.kind == "STRING" else -1
            if ttype < 0:
                continue
            l0, c0 = max(0, t.span.line - 1), max(0, t.span.col - 1)
            dl = l0 - prev_line
            dc = c0 - prev_col if dl == 0 else c0
            data.extend([dl, dc, len(t.value), ttype, 0])
            prev_line, prev_col = l0, c0
        return data

    def _inlay_hints(self, text: str) -> List[Dict[str, Any]]:
        hints = []
        for idx, line in enumerate(text.splitlines()):
            m = re.search(r"\blet\s+(?:mut\s+)?(\w+)\s*=\s*tensor_(?:zeros|ones|fill|randn)\((\d+),\s*(\d+)", line)
            if m:
                col = m.end(1)
                hints.append({"position": {"line": idx, "character": col}, "label": f": Tensor<f64, [{m.group(2)}, {m.group(3)}]>", "kind": 1})
        return hints


def write_lsp_frame(stream: BinaryIO, payload: Dict[str, Any]) -> None:
    body = json.dumps(payload).encode("utf-8")
    stream.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii") + body)
    stream.flush()


def read_lsp_frame(stream: BinaryIO) -> Optional[Dict[str, Any]]:
    content_length = 0
    while True:
        line = stream.readline()
        if not line:
            return None
        s = line.decode("ascii", errors="ignore").strip()
        if s == "":
            break
        if s.lower().startswith("content-length:"):
            try:
                content_length = int(s.split(":", 1)[1].strip())
            except ValueError:
                return None
    if content_length <= 0 or content_length > 16 * 1024 * 1024:
        return None
    raw = stream.read(content_length)
    if len(raw) < content_length:
        return None
    return json.loads(raw.decode("utf-8"))


def run_lsp_stdio() -> None:
    server = AILLanguageServer()
    while True:
        msg = read_lsp_frame(sys.stdin.buffer)
        if msg is None or msg.get("method") == "exit":
            break
        for resp in server.handle_message(msg):
            write_lsp_frame(sys.stdout.buffer, resp)
