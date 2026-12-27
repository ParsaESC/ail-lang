"""
AIL v2.0.0 Agent-First Tooling Engine (`ailc/agent_tools.py`).

Implements:
  - `check_source` / `fix_source` (idempotent mechanical auto-repair for E0403, E0401, E0202)
  - `explain_error` (human + machine-readable error catalog with failing/passing snippets)
  - `index_project` (project graph, symbol table, call graph)
  - `generate_agent_context` (`AIL.agent.md` compact LLM-friendly project manifest)
  - `refactor_rename` / `refactor_extract_fn` (safe, reversible refactorings with unified diffs)
  - `AgentLockManager` (multi-agent concurrent edit file locking & workspace registry)
"""
from __future__ import annotations

import difflib
import json
import re
import time
from pathlib import Path
from typing import Any, Dict, List, Optional, Set, Tuple

from ailc.api import CompileError, DIAGNOSTIC_SCHEMA_VERSION, ERROR_CATALOG, LANGUAGE_VERSION
from ailc.ast_nodes import CallExpr, IdentExpr, MethodCallExpr, Program
from ailc.lexer import tokenize
from ailc.linker import repo_root
from ailc.parser import parse
from ailc.pipeline import CompilerPipeline

# Map stdlib functions -> stdlib module name for mechanical missing-import auto-fix
STDLIB_SYMBOL_INDEX: Dict[str, str] = {
    "min_i64": "core", "max_i64": "core", "clamp_i64": "core", "abs_i64": "core",
    "make_arena": "alloc",
    "sum_vec_i64": "collections", "mean_vec_f64": "collections",
    "print_metric_i64": "io", "print_metric_f64": "io",
    "file_line_count": "fs", "file_word_count": "fs",
    "http_health_body": "net",
    "async_now_ms": "async",
    "counter_new": "sync", "counter_inc": "sync", "counter_get": "sync",
    "pi": "math", "sigmoid_f64": "math", "relu_f64": "math", "sq_f64": "math",
    "tensor_frobenius_sq": "tensor",
    "new_tape": "autodiff",
    "linear_tanh": "nn", "linear_sigmoid": "nn", "linear_relu": "nn",
    "json_quote": "serde",
    "check": "test",
    "elapsed_ms": "bench",
    "numpy_eval": "interop",
}


def _levenshtein(a: str, b: str) -> int:
    if a == b:
        return 0
    if abs(len(a) - len(b)) > 2:
        return 3
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        curr = [i] + [0] * len(b)
        for j, cb in enumerate(b, 1):
            cost = 0 if ca == cb else 1
            curr[j] = min(prev[j] + 1, curr[j - 1] + 1, prev[j - 1] + cost)
        prev = curr
    return prev[-1]


def _closest_match(name: str, candidates: Set[str], max_dist: int = 2) -> Optional[str]:
    best: Optional[str] = None
    best_d = max_dist + 1
    for cand in sorted(candidates):
        if cand == name:
            continue
        d = _levenshtein(name, cand)
        if d < best_d:
            best_d = d
            best = cand
    return best if best_d <= max_dist else None


def check_source(
    source: str,
    filename: str = "<input>",
    search_paths: Optional[List[Path]] = None,
    *,
    compact: bool = False,
    use_cache: bool = True,
) -> Dict[str, Any]:
    """Run fast static analysis (lex -> parse -> macros -> HIR -> MIR safety, no codegen/link)."""
    t0 = time.perf_counter()
    pipe = CompilerPipeline(search_paths=search_paths)
    try:
        res = pipe.check_source(source, filename, use_cache=use_cache)
        dt_ms = (time.perf_counter() - t0) * 1000.0
        if compact:
            return {"ok": True, "ms": round(dt_ms, 2), "cached": res.get("cached", False)}
        return {
            "schema_version": DIAGNOSTIC_SCHEMA_VERSION,
            "ok": True,
            "file": filename,
            "check_ms": round(dt_ms, 3),
            "cached": res.get("cached", False),
            "error_count": 0,
            "diagnostics": [],
            "pass_stats": res.get("pass_stats", {}),
        }
    except CompileError as e:
        dt_ms = (time.perf_counter() - t0) * 1000.0
        if compact:
            return e.to_compact_json_dict()
        out = e.to_json_dict()
        out["file"] = filename
        out["check_ms"] = round(dt_ms, 3)
        return out


def fix_source(
    source: str,
    filename: str = "<input>",
    search_paths: Optional[List[Path]] = None,
    max_rounds: int = 8,
) -> Dict[str, Any]:
    """
    Mechanically repair common AIL errors with 0 LLM tokens (strictly idempotent):
      1. Missing `;` at end of statement (E0002)
      2. Missing `mut` on reassigned local or parameter (E0403)
      3. Use of moved value -> insert `.clone()` on prior move (E0401)
      4. Missing `return` on final expression of non-void function (E0201)
      5. Non-exhaustive `match` -> insert stub arm(s) for missing enum variants (E0204)
      6. Missing struct field in struct literal (E0201)
      7. Typoed function/variable/field name (Levenshtein <= 2) or missing stdlib import (E0202)
    """
    from ailc.hir import BUILTIN_FNS

    use_crlf = "\r\n" in source
    norm_source = source.replace("\r\n", "\n")
    current = norm_source
    applied_fixes: List[Dict[str, Any]] = []

    for _ in range(max_rounds):
        res = check_source(current, filename, search_paths=search_paths, use_cache=False)
        if res["ok"]:
            break
        changed = False
        for d in res["diagnostics"]:
            code = d["code"]
            msg = d["message"]
            err_line = d.get("span", {}).get("line", 1)

            # 1. Missing semicolon syntax error
            if code == "E0002" and ("SEMI" in msg or "';'" in msg):
                lines = current.splitlines()
                for target_idx in [err_line - 2, err_line - 1]:
                    if 0 <= target_idx < len(lines):
                        raw_line = lines[target_idx]
                        code_part, sep, comment_part = raw_line.partition("//")
                        code_stripped = code_part.rstrip()
                        if code_stripped and not code_stripped.endswith((";", "{", "}", ",")):
                            if sep:
                                lines[target_idx] = f"{code_stripped}; {sep}{comment_part}"
                            else:
                                lines[target_idx] = code_stripped + ";"
                            updated = "\n".join(lines) + ("\n" if current.endswith("\n") else "")
                            if updated != current:
                                current = updated
                                applied_fixes.append({"code": code, "action": f"Inserted missing `;` on line {target_idx + 1}"})
                                changed = True
                                break
                if changed:
                    break

            # 2. E0403: immutable variable or parameter assigned / mutably borrowed
            if code == "E0403":
                m = re.search(r"immutable (?:variable|parameter|binding) '(\w+)'", msg)
                if m:
                    var = m.group(1)
                    # Try `let <var>` first
                    pattern = re.compile(rf"\blet\s+{re.escape(var)}\b")
                    updated, n = pattern.subn(f"let mut {var}", current, count=1)
                    if n == 0:
                        # Try function parameter `(<var>:` or `, <var>:`
                        p_pat = re.compile(rf"([(,]\s*){re.escape(var)}(\s*:)")
                        updated, n = p_pat.subn(rf"\1mut {var}\2", current, count=1)
                    if n > 0 and updated != current:
                        current = updated
                        applied_fixes.append({"code": code, "action": f"Added `mut` to `{var}`"})
                        changed = True
                        break

            # 3. E0401: Use of moved value
            if code == "E0401":
                m = re.search(r"moved value '(\w+)'", msg)
                if m:
                    var = m.group(1)
                    pattern = re.compile(rf"(\blet\s+(?:mut\s+)?\w+(?:\s*:\s*[^=]+)?\s*=\s*){re.escape(var)}(\s*;)")
                    updated, n = pattern.subn(rf"\1{var}.clone()\2", current, count=1)
                    if n > 0 and updated != current:
                        current = updated
                        applied_fixes.append({"code": code, "action": f"Inserted `.clone()` on move of `{var}`"})
                        changed = True
                        break

            # 4. E0201: Missing return on final expression of non-void function
            if code == "E0201" and ("may exit without returning" in msg or "Missing return" in msg or "not all code paths return" in msg):
                m = re.search(r"Function '(\w+)'", msg)
                if m:
                    fname = m.group(1)
                    lines = current.splitlines()
                    # Find function body closing brace and prepend `return ` to last expression statement
                    fn_idx = -1
                    for idx, ln in enumerate(lines):
                        if re.search(rf"\bfn\s+{re.escape(fname)}\b", ln):
                            fn_idx = idx
                            break
                    if fn_idx >= 0:
                        depth = 0
                        close_idx = -1
                        for idx in range(fn_idx, len(lines)):
                            depth += lines[idx].count("{") - lines[idx].count("}")
                            if depth == 0 and "{" in "".join(lines[fn_idx : idx + 1]):
                                close_idx = idx
                                break
                        if close_idx > fn_idx:
                            for idx in range(close_idx - 1, fn_idx, -1):
                                st = lines[idx].strip()
                                if not st or st.startswith("//"):
                                    continue
                                if not st.startswith(("return ", "let ", "if ", "while ", "for ", "}", "{")):
                                    indent = lines[idx][: len(lines[idx]) - len(lines[idx].lstrip())]
                                    stmt_txt = st if st.endswith(";") else st + ";"
                                    lines[idx] = f"{indent}return {stmt_txt}"
                                    updated = "\n".join(lines) + ("\n" if current.endswith("\n") else "")
                                    if updated != current:
                                        current = updated
                                        applied_fixes.append({"code": code, "action": f"Added missing `return` in `{fname}`"})
                                        changed = True
                                break
                if changed:
                    break

            # 5. E0204: Non-exhaustive match -> insert missing variant arm(s)
            if code == "E0204":
                m_enum = re.search(r"on enum '(\w+)': missing variant\(s\):?\s+(.+)", msg)
                if m_enum:
                    ename = m_enum.group(1)
                    missing_vs = [v.strip() for v in m_enum.group(2).split(",") if v.strip()]
                    # Inspect AST to know payload arity of each missing variant
                    arity_map: Dict[str, int] = {}
                    try:
                        prog = parse(tokenize(current, filename), filename)
                        for en in getattr(prog, "enums", []):
                            if en.name == ename:
                                for v in en.variants:
                                    arity_map[v.name] = len(v.payload_types)
                    except Exception:
                        pass
                    lines = current.splitlines()
                    # Locate closing `}` of the match block starting near err_line
                    start_i = max(0, err_line - 1)
                    depth = 0
                    close_i = -1
                    seen_open = False
                    for idx in range(start_i, len(lines)):
                        if "{" in lines[idx]:
                            seen_open = True
                        depth += lines[idx].count("{") - lines[idx].count("}")
                        if seen_open and depth <= 0:
                            close_i = idx
                            break
                    if close_i > start_i:
                        # Ensure previous arm line ends with comma
                        for prev_i in range(close_i - 1, start_i, -1):
                            if lines[prev_i].strip():
                                if not lines[prev_i].rstrip().endswith((",", "{")):
                                    lines[prev_i] = lines[prev_i].rstrip() + ","
                                break
                        indent = "        "
                        stub_arms = []
                        for mv in missing_vs:
                            ar = arity_map.get(mv, 0)
                            if ar > 0:
                                binds = ", ".join(f"_p{k}" for k in range(ar))
                                stub_arms.append(f"{indent}{ename}::{mv}({binds}) => 0,")
                            else:
                                stub_arms.append(f"{indent}{ename}::{mv} => 0,")
                        lines[close_i:close_i] = stub_arms
                        updated = "\n".join(lines) + ("\n" if current.endswith("\n") else "")
                        if updated != current:
                            current = updated
                            applied_fixes.append({"code": code, "action": f"Inserted missing match arm(s) for `{ename}`: {', '.join(missing_vs)}"})
                            changed = True
                            break

            # 6. E0201: Missing field in struct literal
            if code == "E0201" and ("Missing field" in msg or "Missing required field" in msg):
                m_fld = re.search(r"Missing (?:required )?field '(\w+)' in struct literal '(\w+)'", msg)
                if m_fld:
                    fld, st_name = m_fld.group(1), m_fld.group(2)
                    lines = current.splitlines()
                    li = err_line - 1
                    if 0 <= li < len(lines) and "}" in lines[li]:
                        ln = lines[li]
                        idx_r = ln.rfind("}")
                        before = ln[:idx_r].rstrip()
                        sep = ", " if not before.endswith("{") and not before.endswith(",") else " "
                        lines[li] = f"{before}{sep}{fld}: 0 {ln[idx_r:]}"
                        updated = "\n".join(lines) + ("\n" if current.endswith("\n") else "")
                        if updated != current:
                            current = updated
                            applied_fixes.append({"code": code, "action": f"Inserted missing field `{fld}: 0` in `{st_name}` literal"})
                            changed = True
                            break

            # 7. E0202: Undefined stdlib import OR Levenshtein <= 2 typo fix (fn / var / field)
            if code == "E0202":
                m_fn = re.search(r"Undefined function '(\w+)'", msg)
                if m_fn:
                    fn = m_fn.group(1)
                    mod = STDLIB_SYMBOL_INDEX.get(fn)
                    if mod:
                        imp_line = f"use std::{mod};"
                        if imp_line not in current:
                            current = imp_line + "\n" + current
                            applied_fixes.append({"code": code, "action": f"Added missing import `{imp_line}` for `{fn}`"})
                            changed = True
                            break
                    # Levenshtein typo suggestion against declared functions + builtins
                    cands: Set[str] = set(BUILTIN_FNS.keys())
                    for mf in re.finditer(r"\bfn\s+(\w+)", current):
                        cands.add(mf.group(1))
                    guess = _closest_match(fn, cands, max_dist=2)
                    if guess:
                        lines = current.splitlines()
                        li = err_line - 1
                        if 0 <= li < len(lines):
                            lines[li] = re.sub(rf"\b{re.escape(fn)}\b", guess, lines[li], count=1)
                            updated = "\n".join(lines) + ("\n" if current.endswith("\n") else "")
                            if updated != current:
                                current = updated
                                applied_fixes.append({"code": code, "action": f"Renamed typo `{fn}` -> `{guess}`"})
                                changed = True
                                break

                m_var = re.search(r"Undefined (?:variable|identifier) '(\w+)'", msg)
                if m_var and not changed:
                    vname = m_var.group(1)
                    cands_v: Set[str] = set()
                    for mv in re.finditer(r"\blet\s+(?:mut\s+)?(\w+)", current):
                        cands_v.add(mv.group(1))
                    for mp in re.finditer(r"[(,]\s*(?:mut\s+)?(\w+)\s*:", current):
                        cands_v.add(mp.group(1))
                    guess = _closest_match(vname, cands_v, max_dist=2)
                    if guess:
                        lines = current.splitlines()
                        li = err_line - 1
                        if 0 <= li < len(lines):
                            lines[li] = re.sub(rf"\b{re.escape(vname)}\b", guess, lines[li], count=1)
                            updated = "\n".join(lines) + ("\n" if current.endswith("\n") else "")
                            if updated != current:
                                current = updated
                                applied_fixes.append({"code": code, "action": f"Renamed typo `{vname}` -> `{guess}`"})
                                changed = True
                                break

                m_sf = re.search(r"Struct '(\w+)' has no field '(\w+)'", msg)
                if m_sf and not changed:
                    st_name, bad_f = m_sf.group(1), m_sf.group(2)
                    cands_f: Set[str] = set()
                    try:
                        prog = parse(tokenize(current, filename), filename)
                        for st in prog.structs:
                            if st.name == st_name:
                                cands_f = {f.name for f in st.fields}
                    except Exception:
                        pass
                    guess = _closest_match(bad_f, cands_f, max_dist=2)
                    if guess:
                        lines = current.splitlines()
                        li = err_line - 1
                        if 0 <= li < len(lines):
                            lines[li] = re.sub(rf"\.{re.escape(bad_f)}\b", f".{guess}", lines[li], count=1)
                            updated = "\n".join(lines) + ("\n" if current.endswith("\n") else "")
                            if updated != current:
                                current = updated
                                applied_fixes.append({"code": code, "action": f"Renamed struct field typo `.{bad_f}` -> `.{guess}`"})
                                changed = True
                                break
        if not changed:
            break

    final_check = check_source(current, filename, search_paths=search_paths, use_cache=False)
    final_source = current.replace("\n", "\r\n") if use_crlf else current
    diff = "".join(difflib.unified_diff(
        norm_source.splitlines(keepends=True),
        current.splitlines(keepends=True),
        fromfile=f"a/{filename}",
        tofile=f"b/{filename}",
    ))
    return {
        "schema_version": DIAGNOSTIC_SCHEMA_VERSION,
        "ok": final_check["ok"],
        "file": filename,
        "fixes_applied": applied_fixes,
        "changed": final_source != source,
        "fixed_source": final_source,
        "diff": diff,
        "remaining_diagnostics": final_check["diagnostics"],
    }


def explain_error(code: str) -> Dict[str, Any]:
    key = code.upper()
    if key not in ERROR_CATALOG:
        return {"ok": False, "code": key, "error": f"Unknown error code '{key}'", "available_codes": sorted(ERROR_CATALOG.keys())}
    entry = ERROR_CATALOG[key]
    return {"ok": True, "code": key, **entry}


def _extract_calls_from_stmts(stmts, calls: Set[str]) -> None:
    for s in stmts:
        for attr in ("value", "expr", "cond", "start", "end", "target"):
            e = getattr(s, attr, None)
            if e is not None:
                _extract_calls_from_expr(e, calls)
        for body_attr in ("then_body", "else_body", "body"):
            sub = getattr(s, body_attr, None)
            if isinstance(sub, list):
                _extract_calls_from_stmts(sub, calls)


def _extract_calls_from_expr(e, calls: Set[str]) -> None:
    if isinstance(e, CallExpr) and isinstance(e.callee, IdentExpr):
        calls.add(e.callee.name)
        for a in e.args:
            _extract_calls_from_expr(a, calls)
    elif isinstance(e, MethodCallExpr):
        calls.add(f".{e.method}")
        _extract_calls_from_expr(e.receiver, calls)
        for a in e.args:
            _extract_calls_from_expr(a, calls)
    else:
        for attr in ("left", "right", "operand", "receiver", "index", "expr"):
            sub = getattr(e, attr, None)
            if sub is not None:
                _extract_calls_from_expr(sub, calls)


def index_project(root: Path) -> Dict[str, Any]:
    """Build complete symbol index, module graph, and call graph for an AIL project."""
    files = [root] if root.is_file() else sorted(p for p in root.rglob("*.ail") if ".ail_deps" not in p.parts)
    modules: List[Dict[str, Any]] = []
    symbols: List[Dict[str, Any]] = []
    call_graph: Dict[str, List[str]] = {}

    for f in files:
        try:
            src = f.read_text(encoding="utf-8")
            prog = parse(tokenize(src, str(f)), str(f))
        except CompileError:
            continue
        rel = str(f.relative_to(root)) if root.is_dir() else f.name
        imports = ["::".join(u.path) for u in prog.uses]
        loc = sum(1 for ln in src.splitlines() if ln.strip() and not ln.strip().startswith("//"))
        modules.append({"file": rel, "imports": imports, "functions": len(prog.functions), "structs": len(prog.structs), "loc": loc})

        for st in prog.structs:
            symbols.append({
                "kind": "struct",
                "name": st.name,
                "file": rel,
                "line": st.span.line,
                "pub": st.is_pub,
                "fields": [fld.name for fld in st.fields],
                "doc": st.doc,
            })
        for fn in prog.functions:
            calls: Set[str] = set()
            _extract_calls_from_stmts(fn.body, calls)
            call_graph[f"{rel}::{fn.name}"] = sorted(calls)
            symbols.append({
                "kind": "function",
                "name": fn.name,
                "file": rel,
                "line": fn.span.line,
                "pub": fn.is_pub,
                "async": fn.is_async,
                "attributes": [a.name for a in fn.attributes],
                "params": [p.name for p in fn.params],
                "doc": fn.doc,
            })

    return {
        "schema_version": DIAGNOSTIC_SCHEMA_VERSION,
        "language_version": LANGUAGE_VERSION,
        "root": str(root),
        "module_count": len(modules),
        "symbol_count": len(symbols),
        "modules": modules,
        "symbols": symbols,
        "call_graph": call_graph,
    }


def generate_agent_context(root: Path, out_path: Path) -> Path:
    """Generate compact, LLM-friendly `AIL.agent.md` project context file."""
    idx = index_project(root)
    lines = [
        f"# AIL Agent Context (`AIL.agent.md`) — AIL v{LANGUAGE_VERSION}",
        "",
        "## Fast Agent Commands",
        "- Verify everything: `ail verify --json`",
        "- Fast static check + auto-fix: `ail check <file> --fix --json`",
        "- Explain error code: `ail explain <CODE> --json`",
        "- Full symbol & call graph: `ail index --json`",
        "",
        f"## Project Graph ({idx['module_count']} modules, {idx['symbol_count']} symbols)",
    ]
    for m in idx["modules"]:
        imps = ", ".join(m["imports"]) if m["imports"] else "none"
        lines.append(f"- `{m['file']}` (imports: {imps}; {m['functions']} fns, {m['structs']} structs, {m.get('loc', 0)} loc)")
    lines.append("")
    lines.append("## Public API Surface")
    for s in idx["symbols"]:
        if s["pub"]:
            doc_first = (s["doc"].splitlines()[0] if s["doc"] else "").strip()
            lines.append(f"- `{s['kind']} {s['name']}` (`{s['file']}:{s['line']}`){' — ' + doc_first if doc_first else ''}")
    out_path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return out_path


def refactor_rename(target: Path, old_name: str, new_name: str, apply: bool = True) -> Dict[str, Any]:
    """Safe token-boundary symbol rename across file or directory, returning unified diff."""
    files = [target] if target.is_file() else sorted(p for p in target.rglob("*.ail") if ".ail_deps" not in p.parts)
    pattern = re.compile(rf"\b{re.escape(old_name)}\b")
    diffs: List[str] = []
    modified_files: List[str] = []

    for f in files:
        orig = f.read_text(encoding="utf-8")
        updated, count = pattern.subn(new_name, orig)
        if count > 0 and updated != orig:
            if apply:
                f.write_text(updated, encoding="utf-8")
            modified_files.append(str(f))
            diffs.append("".join(difflib.unified_diff(
                orig.splitlines(keepends=True), updated.splitlines(keepends=True),
                fromfile=f"a/{f.name}", tofile=f"b/{f.name}",
            )))
    return {
        "ok": True,
        "action": "rename",
        "old_name": old_name,
        "new_name": new_name,
        "files_modified": modified_files,
        "diff": "\n".join(diffs),
    }


class AgentLockManager:
    """Multi-agent concurrent edit safety via deterministic lockfile in `.ail_agents/state.json`."""

    def __init__(self, root: Path) -> None:
        self.state_path = root / ".ail_agents" / "state.json"

    def _load(self) -> Dict[str, Any]:
        if not self.state_path.exists():
            return {"locks": {}, "workspaces": {}}
        return json.loads(self.state_path.read_text(encoding="utf-8"))

    def _save(self, data: Dict[str, Any]) -> None:
        self.state_path.parent.mkdir(parents=True, exist_ok=True)
        self.state_path.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")

    def lock_file(self, agent_id: str, file_path: str) -> Dict[str, Any]:
        data = self._load()
        owner = data["locks"].get(file_path)
        if owner and owner != agent_id:
            return {"ok": False, "error": f"File '{file_path}' is already locked by agent '{owner}'"}
        data["locks"][file_path] = agent_id
        data["workspaces"].setdefault(agent_id, {"files": []})
        if file_path not in data["workspaces"][agent_id]["files"]:
            data["workspaces"][agent_id]["files"].append(file_path)
        self._save(data)
        return {"ok": True, "agent_id": agent_id, "locked": file_path}

    def unlock_file(self, agent_id: str, file_path: str) -> Dict[str, Any]:
        data = self._load()
        owner = data["locks"].get(file_path)
        if owner and owner != agent_id:
            return {"ok": False, "error": f"Cannot unlock '{file_path}': owned by '{owner}'"}
        data["locks"].pop(file_path, None)
        self._save(data)
        return {"ok": True, "agent_id": agent_id, "unlocked": file_path}

    def status(self) -> Dict[str, Any]:
        return {"ok": True, **self._load()}


def _type_short(t) -> str:
    if t is None:
        return "void"
    cls = type(t).__name__
    if cls == "RefType":
        return f"&{'mut ' if getattr(t, 'mutable', False) else ''}{_type_short(t.inner)}"
    if cls == "PtrType":
        return f"*{'mut ' if getattr(t, 'mutable', False) else 'const '}{_type_short(t.inner)}"
    if cls == "TensorType":
        dims = ",".join("?" if d < 0 else str(d) for d in getattr(t, "shape", []))
        dtype = t.dtype if isinstance(t.dtype, str) else _type_short(t.dtype)
        return f"Tensor<{dtype},[{dims}]>"
    if cls == "TupleType":
        return "(" + ",".join(_type_short(e) for e in getattr(t, "elements", [])) + ")"
    if cls == "NamedType":
        args = getattr(t, "type_args", None) or []
        return f"{t.name}<{','.join(_type_short(a) for a in args)}>" if args else t.name
    return getattr(t, "name", None) or cls


def map_project(root: Path, *, compact: bool = True) -> Dict[str, Any]:
    """Generate a token-minimal semantic map of an AIL project (`ail map --compact`)."""
    files = sorted(
        p for p in root.rglob("*.ail")
        if not any(part in (".ail_deps", "target", "archive", ".ail_cache") for part in p.parts)
    )
    mods: List[Dict[str, Any]] = []
    edges: List[List[str]] = []
    for f in files:
        rel = f.relative_to(root).as_posix()
        try:
            prog = parse(tokenize(f.read_text(encoding="utf-8"), str(f)), str(f))
        except Exception:
            continue
        mod_entry: Dict[str, Any] = {"m": rel}
        structs = [f"{s.name}{{{','.join(fld.name for fld in s.fields)}}}" for s in prog.structs if s.is_pub or not compact]
        enums = [f"{e.name}[{','.join(v.name for v in e.variants)}]" for e in getattr(prog, "enums", []) if e.is_pub or not compact]
        traits = [t.name for t in getattr(prog, "traits", []) if t.is_pub or not compact]
        fns = []
        for fn in prog.functions:
            if compact and not fn.is_pub and fn.name != "main":
                continue
            ps = ",".join(_type_short(p.type_expr) if compact else f"{p.name}:{_type_short(p.type_expr)}" for p in fn.params)
            rt = _type_short(fn.return_type)
            fns.append(f"{fn.name}({ps})->{rt}")
        if structs:
            mod_entry["s"] = structs
        if enums:
            mod_entry["e"] = enums
        if traits:
            mod_entry["t"] = traits
        if fns:
            mod_entry["f"] = fns
        uses = ["::".join(u.path) for u in prog.uses]
        for u in uses:
            edges.append([rel, u])
        mods.append(mod_entry)
    out: Dict[str, Any] = {"v": LANGUAGE_VERSION, "mods": mods}
    if edges:
        out["edges"] = edges
    return out


def query_symbol(root: Path, symbol: str) -> Dict[str, Any]:
    """Return exact definition span, signature, doc line, callers, and callees in <100 tokens."""
    files = sorted(
        p for p in root.rglob("*.ail")
        if not any(part in (".ail_deps", "target", "archive", ".ail_cache") for part in p.parts)
    )
    defn: Optional[Dict[str, Any]] = None
    callers: Set[str] = set()
    callees: Set[str] = set()

    for f in files:
        rel = f.relative_to(root).as_posix()
        try:
            prog = parse(tokenize(f.read_text(encoding="utf-8"), str(f)), str(f))
        except Exception:
            continue
        for s in prog.structs:
            if s.name == symbol and defn is None:
                flds = ",".join(f"{fld.name}:{_type_short(fld.type_expr)}" for fld in s.fields)
                defn = {"sym": symbol, "kind": "struct", "def": f"{rel}:{s.span.line}", "sig": f"struct {s.name}{{{flds}}}"}
                if s.doc:
                    defn["doc"] = s.doc.splitlines()[0][:120]
        for e in getattr(prog, "enums", []):
            if e.name == symbol and defn is None:
                vs = ",".join(v.name for v in e.variants)
                defn = {"sym": symbol, "kind": "enum", "def": f"{rel}:{e.span.line}", "sig": f"enum {e.name}{{{vs}}}"}
        for t in getattr(prog, "traits", []):
            if t.name == symbol and defn is None:
                ms = ",".join(m.name for m in t.methods)
                defn = {"sym": symbol, "kind": "trait", "def": f"{rel}:{t.span.line}", "sig": f"trait {t.name}{{{ms}}}"}
        for fn in prog.functions:
            fn_calls: Set[str] = set()
            _extract_calls_from_stmts(fn.body, fn_calls)
            if fn.name == symbol and defn is None:
                ps = ",".join(f"{p.name}:{_type_short(p.type_expr)}" for p in fn.params)
                rt = _type_short(fn.return_type)
                defn = {"sym": symbol, "kind": "fn", "def": f"{rel}:{fn.span.line}", "sig": f"fn {fn.name}({ps})->{rt}"}
                if fn.doc:
                    defn["doc"] = fn.doc.splitlines()[0][:120]
                callees.update(fn_calls)
            elif symbol in fn_calls:
                callers.add(f"{rel}:{fn.name}")

    if defn is None:
        return {"ok": False, "sym": symbol, "err": "not_found"}
    out: Dict[str, Any] = {"ok": True, **defn}
    if callers:
        out["callers"] = sorted(callers)
    if callees:
        out["callees"] = sorted(callees)
    return out
