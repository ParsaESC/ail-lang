"""
AIL Documentation Generator (`ail doc`).

Extracts `///` doc comments, public functions, structs, and extern signatures
from AIL source files and emits both Markdown and styled HTML API documentation.
"""
from __future__ import annotations

import html
from pathlib import Path
from typing import List

from ailc.ast_nodes import NamedType, PtrType, RefType, TensorType, TypeExpr
from ailc.lexer import tokenize
from ailc.parser import parse


def _fmt_type(te: TypeExpr | None) -> str:
    if te is None:
        return "void"
    if isinstance(te, TensorType):
        dims = ", ".join("?" if d < 0 else str(d) for d in te.shape)
        return f"Tensor<{te.dtype}, [{dims}]>"
    if isinstance(te, RefType):
        return f"&{'mut ' if te.mutable else ''}{_fmt_type(te.inner)}"
    if isinstance(te, PtrType):
        return f"*{'mut ' if te.mutable else ''}{_fmt_type(te.inner)}"
    if isinstance(te, NamedType):
        if te.type_args:
            return f"{te.name}<{', '.join(_fmt_type(a) for a in te.type_args)}>"
        return te.name
    return "any"


def generate_docs(source_files: List[Path], out_dir: Path, title: str = "AIL API Documentation") -> Path:
    """Generate Markdown and HTML documentation for the given AIL source files."""
    out_dir.mkdir(parents=True, exist_ok=True)
    md_lines: List[str] = [f"# {title}", ""]
    html_sections: List[str] = []

    for sf in sorted(source_files):
        src = sf.read_text(encoding="utf-8")
        prog = parse(tokenize(src, str(sf)), str(sf))
        mod_name = sf.stem

        md_lines.append(f"## Module `{mod_name}`")
        md_lines.append("")
        sec = [f"<section><h2>Module <code>{html.escape(mod_name)}</code></h2>"]

        for st in prog.structs:
            fields_str = ", ".join(f"{f.name}: {_fmt_type(f.type_expr)}" for f in st.fields)
            sig = f"struct {st.name} {{ {fields_str} }}"
            md_lines.append(f"### `{sig}`")
            if st.doc:
                md_lines.append(st.doc)
            md_lines.append("")
            sec.append(f"<div class='item'><code>{html.escape(sig)}</code><p>{html.escape(st.doc)}</p></div>")

        for fn in prog.functions:
            params_str = ", ".join(
                ("&mut self" if (p.is_self and p.is_mut) else "&self" if p.is_self else f"{p.name}: {_fmt_type(p.type_expr)}")
                for p in fn.params
            )
            ret_str = _fmt_type(fn.return_type)
            sig = f"fn {fn.name}({params_str}) -> {ret_str}"
            md_lines.append(f"### `{sig}`")
            if fn.doc:
                md_lines.append(fn.doc)
            md_lines.append("")
            sec.append(f"<div class='item'><code>{html.escape(sig)}</code><p>{html.escape(fn.doc)}</p></div>")

        sec.append("</section>")
        html_sections.append("\n".join(sec))

    (out_dir / "api.md").write_text("\n".join(md_lines) + "\n", encoding="utf-8")
    index_html = f"""<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>{html.escape(title)}</title>
<style>
  body {{ font-family: system-ui, -apple-system, sans-serif; max-width: 920px; margin: 2rem auto; padding: 0 1.2rem; color: #1a1d21; line-height: 1.6; }}
  h1 {{ border-bottom: 2px solid #2563eb; padding-bottom: 0.4rem; }}
  h2 {{ margin-top: 2rem; color: #1e3a8a; }}
  .item {{ background: #f8fafc; border-left: 3px solid #2563eb; padding: 0.75rem 1rem; margin: 0.75rem 0; border-radius: 4px; }}
  code {{ font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.92rem; }}
</style>
</head>
<body>
<h1>{html.escape(title)}</h1>
{"".join(html_sections)}
</body>
</html>
"""
    index_path = out_dir / "index.html"
    index_path.write_text(index_html, encoding="utf-8")
    return index_path
