"""
AIL Interactive REPL (`ail repl`).

Compiles and executes user statements/expressions natively in an incremental session.
"""
from __future__ import annotations

import os
import subprocess
import tempfile
from pathlib import Path
from typing import List

from ailc.api import CompileError
from ailc.pipeline import CompilerPipeline


def eval_snippet(history_stmts: List[str], line: str, pipeline: CompilerPipeline) -> str:
    """Compile and execute a REPL snippet with prior session state."""
    stmt = line.strip()
    is_stmt = (
        stmt.startswith("let ")
        or stmt.startswith("if ")
        or stmt.startswith("while ")
        or stmt.startswith("for ")
        or stmt.endswith(";")
    )
    body_lines = list(history_stmts)
    if is_stmt:
        body_lines.append(stmt if stmt.endswith(";") or stmt.endswith("}") else stmt + ";")
    else:
        body_lines.append(f"println({stmt});")

    src = "fn main() -> i64 {\n" + "\n".join("    " + l for l in body_lines) + "\n    return 0;\n}\n"
    with tempfile.TemporaryDirectory(prefix="ail_repl_") as td:
        exe = Path(td) / ("repl_eval.exe" if os.name == "nt" else "repl_eval")
        pipeline.compile_source(src, "<repl>", output_path=exe)
        res = subprocess.run([str(exe)], capture_output=True, text=True, timeout=10)
        if res.returncode != 0:
            raise RuntimeError(res.stderr.strip() or f"exit code {res.returncode}")
        return res.stdout


def run_repl() -> None:
    print("AIL 1.0.0 Interactive REPL (type :quit to exit, :reset to clear state)")
    pipe = CompilerPipeline()
    history: List[str] = []
    while True:
        try:
            line = input("ail> ")
        except EOFError:
            break
        s = line.strip()
        if not s:
            continue
        if s in (":quit", ":q", "exit"):
            break
        if s == ":reset":
            history.clear()
            print("Session reset.")
            continue
        try:
            out = eval_snippet(history, s, pipe)
            if s.startswith("let "):
                history.append(s if s.endswith(";") else s + ";")
            if out:
                print(out, end="")
        except (CompileError, RuntimeError) as e:
            print(f"error: {e}")
