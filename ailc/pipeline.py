"""
AIL Compiler End-to-End Pipeline Driver (Version 3.2.0)

Orchestrates all 8 stages:
  1. Lexer       (source -> tokens)
  2. Parser      (tokens -> AST + resolved imports with canonical dedup, pub visibility & collision checks)
  3. Macros      (AST + MacroRegistry -> expanded AST)
  4. HIR         (AST -> HIR with type & static tensor shape checking)
  5. MIR         (HIR -> MIR with ownership/borrow & data-race checks + PassRegistry)
  6. LIR         (MIR -> LIR with LP64 ABI layouts)
  7. Codegen     (LIR + BackendRegistry -> CodegenArtifact)
  8. Linker      (CodegenArtifact -> native binary / .so / .wasm / .cu)
"""
from __future__ import annotations

import hashlib
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, List, Optional, Set, Tuple

from ailc.api import LANGUAGE_VERSION,  BackendRegistry, CodegenArtifact, CompileError, Diagnostic, MacroRegistry, PassRegistry
from ailc.ast_nodes import Program
from ailc.codegen import default_backend_registry
from ailc.hir import HIRModule, lower_to_hir
from ailc.lexer import Token, tokenize
from ailc.linker import link_artifact, repo_root
from ailc.lir import LIRModule, lower_to_lir
from ailc.macros import default_macro_registry, expand_macros
from ailc.mir import MIRModule, default_pass_registry, lower_to_mir
from ailc.parser import parse


@dataclass
class CompileResult:
    tokens: List[Token]
    ast: Program
    hir: HIRModule
    mir: MIRModule
    lir: LIRModule
    artifact: CodegenArtifact
    output_path: Optional[Path] = None
    timings_ms: Dict[str, float] = field(default_factory=dict)



_CHECK_CACHE: Dict[str, Dict[str, Any]] = {}

class CompilerPipeline:
    """Configurable, extensible AIL compiler pipeline."""

    def __init__(
        self,
        *,
        macro_registry: Optional[MacroRegistry] = None,
        pass_registry: Optional[PassRegistry] = None,
        backend_registry: Optional[BackendRegistry] = None,
        search_paths: Optional[List[Path]] = None,
    ) -> None:
        self.macros = macro_registry or default_macro_registry()
        self.passes = pass_registry or default_pass_registry()
        self.backends = backend_registry or default_backend_registry()
        self.search_paths: List[Path] = [repo_root() / "stdlib", repo_root() / "frameworks"]
        if search_paths:
            self.search_paths.extend(search_paths)

    def _resolve_imports(self, prog: Program, seen_files: Set[str]) -> None:
        """Load imported AIL modules, deduplicating by canonical file path and enforcing pub visibility & collision checks."""
        extra_uses = list(prog.uses)
        # Track symbols already defined in the root/current program with their origin file
        sym_origin: Dict[str, str] = {}
        for f in prog.functions:
            sym_origin[f.name] = prog.filename
        for s in prog.structs:
            sym_origin[s.name] = prog.filename
        for e in prog.enums:
            sym_origin[e.name] = prog.filename
        for c in prog.consts:
            sym_origin[c.name] = prog.filename

        existing_externs = {e.name for e in prog.externs}

        for u in extra_uses:
            candidates: List[Path] = []
            if u.path[0] == "std" and len(u.path) >= 2:
                rel = Path(*u.path[1:]).with_suffix(".ail")
                candidates.append(repo_root() / "stdlib" / rel)
                candidates.append(repo_root() / "stdlib" / f"{u.path[1]}.ail")
            if u.path[0] == "frameworks" and len(u.path) >= 2:
                candidates.append(repo_root() / "frameworks" / u.path[1] / "src" / "lib.ail")
                candidates.append(repo_root() / "frameworks" / u.path[1] / "src" / "main.ail")
            for sp in self.search_paths:
                candidates.append(sp / Path(*u.path).with_suffix(".ail"))
                candidates.append(sp / f"{u.path[-1]}.ail")
                candidates.append(sp / "/".join(u.path) / "lib.ail")
                candidates.append(sp / u.path[0] / "src" / "lib.ail")
                candidates.append(sp / u.path[0] / "src" / "main.ail")

            for cand in candidates:
                if cand.exists() and cand.is_file():
                    canon = str(cand.resolve())
                    if canon in seen_files:
                        break
                    seen_files.add(canon)
                    sub_src = cand.read_text(encoding="utf-8")
                    sub_tokens = tokenize(sub_src, canon)
                    sub_ast = parse(sub_tokens, canon)
                    self._resolve_imports(sub_ast, seen_files)

                    for ex in sub_ast.externs:
                        if ex.name not in existing_externs:
                            prog.externs.append(ex)
                            existing_externs.add(ex.name)

                    for st in sub_ast.structs:
                        if st.name in sym_origin and sym_origin[st.name] != canon:
                            if st.is_pub:
                                raise CompileError([Diagnostic(
                                    "E0202", "error",
                                    f"Duplicate struct '{st.name}' imported from '{canon}' (already defined in '{sym_origin[st.name]}')",
                                    u.span,
                                )])
                            continue
                        if st.name not in sym_origin:
                            prog.structs.append(st)
                            sym_origin[st.name] = canon
                            if not st.is_pub:
                                prog.private_imported[st.name] = canon

                    for en in sub_ast.enums:
                        if en.name in sym_origin and sym_origin[en.name] != canon:
                            if en.is_pub:
                                raise CompileError([Diagnostic(
                                    "E0202", "error",
                                    f"Duplicate enum '{en.name}' imported from '{canon}' (already defined in '{sym_origin[en.name]}')",
                                    u.span,
                                )])
                            continue
                        if en.name not in sym_origin:
                            prog.enums.append(en)
                            sym_origin[en.name] = canon
                            if not en.is_pub:
                                prog.private_imported[en.name] = canon

                    for c in sub_ast.consts:
                        if c.name in sym_origin and sym_origin[c.name] != canon:
                            if c.is_pub:
                                raise CompileError([Diagnostic(
                                    "E0202", "error",
                                    f"Duplicate const '{c.name}' imported from '{canon}' (already defined in '{sym_origin[c.name]}')",
                                    u.span,
                                )])
                            continue
                        if c.name not in sym_origin:
                            prog.consts.append(c)
                            sym_origin[c.name] = canon
                            if not c.is_pub:
                                prog.private_imported[c.name] = canon

                    for imp in sub_ast.impls:
                        prog.impls.append(imp)

                    for fn in sub_ast.functions:
                        if fn.name == "main":
                            continue
                        if fn.name in sym_origin and sym_origin[fn.name] != canon:
                            if fn.is_pub:
                                raise CompileError([Diagnostic(
                                    "E0202", "error",
                                    f"Duplicate function '{fn.name}' imported from '{canon}' (already defined in '{sym_origin[fn.name]}')",
                                    u.span,
                                )])
                            continue
                        if fn.name not in sym_origin:
                            prog.functions.append(fn)
                            sym_origin[fn.name] = canon
                            if not fn.is_pub:
                                prog.private_imported[fn.name] = canon

                    for k, v in sub_ast.private_imported.items():
                        prog.private_imported.setdefault(k, v)
                    break


    @staticmethod
    def _file_fingerprint(path_str: str) -> Tuple[int, int, str]:
        try:
            p = Path(path_str)
            st = p.stat()
            data = p.read_bytes()
            return (st.st_mtime_ns, st.st_size, hashlib.sha256(data).hexdigest())
        except OSError:
            return (-1, -1, "")

    def _compute_check_key(self, source: str, filename: str, *, release: bool = False) -> str:
        h = hashlib.sha256()
        h.update(f"ail-{LANGUAGE_VERSION}-check:{int(release)}:".encode("utf-8"))
        h.update(filename.encode("utf-8", errors="replace"))
        h.update(b":")
        h.update(source.encode("utf-8", errors="replace"))
        for sp in self.search_paths:
            h.update(b"|sp:")
            h.update(str(sp).encode("utf-8", errors="replace"))
        return h.hexdigest()

    def check_source(
        self,
        source: str,
        filename: str = "<input>",
        *,
        use_cache: bool = True,
        release: bool = False,
    ) -> Dict[str, Any]:
        """Fast static check path: skips LIR, codegen, and linking completely.
        Uses SHA-256 incremental caching validated against all transitive imported
        dependencies' (mtime_ns, size, sha256) so edits to any imported module
        invalidate the cache immediately. Never leaks raw Python tracebacks.
        """
        t0 = time.perf_counter()
        cache_key = self._compute_check_key(source, filename, release=release) if use_cache else None
        if cache_key and cache_key in _CHECK_CACHE:
            cached = _CHECK_CACHE[cache_key]
            deps = cached.get("deps", {})
            if all(self._file_fingerprint(dp) == fp for dp, fp in deps.items()):
                dt_ms = (time.perf_counter() - t0) * 1000.0
                if cached["ok"]:
                    return {"ok": True, "cached": True, "check_ms": round(dt_ms, 3), "pass_stats": cached["pass_stats"]}
                raise CompileError(cached["diagnostics"])
            _CHECK_CACHE.pop(cache_key, None)

        seen_files: Set[str] = set()
        root_canon = ""
        if filename and filename != "<input>" and Path(filename).exists():
            root_canon = str(Path(filename).resolve())
            seen_files.add(root_canon)

        try:
            tokens = tokenize(source, filename)
            ast = parse(tokens, filename)
            self._resolve_imports(ast, seen_files=seen_files)
            ast = expand_macros(ast, self.macros)
            hir = lower_to_hir(ast)
            mir = lower_to_mir(hir, self.passes)
            dt_ms = (time.perf_counter() - t0) * 1000.0
            if cache_key:
                if len(_CHECK_CACHE) > 512:
                    _CHECK_CACHE.clear()
                deps_fp = {dp: self._file_fingerprint(dp) for dp in sorted(seen_files) if dp != root_canon}
                _CHECK_CACHE[cache_key] = {"ok": True, "pass_stats": dict(mir.pass_stats), "deps": deps_fp}
            return {"ok": True, "cached": False, "check_ms": round(dt_ms, 3), "pass_stats": mir.pass_stats}
        except CompileError as e:
            if cache_key:
                if len(_CHECK_CACHE) > 512:
                    _CHECK_CACHE.clear()
                deps_fp = {dp: self._file_fingerprint(dp) for dp in sorted(seen_files) if dp != root_canon}
                _CHECK_CACHE[cache_key] = {"ok": False, "diagnostics": list(e.diagnostics), "deps": deps_fp}
            raise
        except Exception as exc:
            # Never leak an unhandled Python traceback on arbitrary/fuzz inputs
            from ailc.api import Diagnostic, Span
            raise CompileError([Diagnostic("E0002", "error", f"Internal frontend error: {exc}", Span(filename, 1, 1))])

    def compile_source(
        self,
        source: str,
        filename: str = "<input>",
        *,
        target: str = "native",
        mode: str = "exe",
        output_path: Optional[Path] = None,
        release: bool = False,
        debug: bool = False,
        shared: bool = False,
        extra_c_files: Optional[List[str]] = None,
        codegen_options: Optional[Dict[str, Any]] = None,
    ) -> CompileResult:
        if mode == "build":
            mode = "exe"
        if mode not in ("exe", "test", "bench", "lib"):
            from ailc.api import Diagnostic, Span
            raise CompileError([Diagnostic("E0603", "error", f"Unknown compile mode '{mode}' (expected exe, test, bench, or lib)", Span(filename, 1, 1))])
        timings: Dict[str, float] = {}

        t0 = time.perf_counter()
        tokens = tokenize(source, filename)
        timings["lex"] = (time.perf_counter() - t0) * 1000.0

        t0 = time.perf_counter()
        ast = parse(tokens, filename)
        seen_files: Set[str] = set()
        if filename and filename != "<input>" and Path(filename).exists():
            seen_files.add(str(Path(filename).resolve()))
        self._resolve_imports(ast, seen_files=seen_files)
        timings["parse"] = (time.perf_counter() - t0) * 1000.0

        t0 = time.perf_counter()
        ast = expand_macros(ast, self.macros)
        timings["macros"] = (time.perf_counter() - t0) * 1000.0

        t0 = time.perf_counter()
        hir = lower_to_hir(ast)
        timings["hir"] = (time.perf_counter() - t0) * 1000.0

        t0 = time.perf_counter()
        mir = lower_to_mir(hir, self.passes)
        timings["mir"] = (time.perf_counter() - t0) * 1000.0

        t0 = time.perf_counter()
        lir = lower_to_lir(mir)
        timings["lir"] = (time.perf_counter() - t0) * 1000.0

        t0 = time.perf_counter()
        backend = self.backends.get(target)
        opts = dict(codegen_options or {})
        opts["mode"] = mode
        opts["release"] = bool(release or opts.get("release", False))
        artifact = backend.emit(lir, opts)
        timings["codegen"] = (time.perf_counter() - t0) * 1000.0

        out_p: Optional[Path] = None
        if output_path is not None:
            t0 = time.perf_counter()
            out_p = link_artifact(
                artifact,
                output_path,
                release=release,
                debug=debug,
                shared=shared,
                extra_c_files=extra_c_files,
            )
            timings["link"] = (time.perf_counter() - t0) * 1000.0

        return CompileResult(
            tokens=tokens, ast=ast, hir=hir, mir=mir, lir=lir,
            artifact=artifact, output_path=out_p, timings_ms=timings,
        )
