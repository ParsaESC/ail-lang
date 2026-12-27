"""
AIL Source Code Formatter (`ail fmt`).

Enforces canonical 4-space indentation, clean spacing around braces and keywords,
and normalized trailing newlines without altering semantics.
"""
from __future__ import annotations

from typing import List


def format_source(source: str) -> str:
    """Format AIL source text into canonical style."""
    lines = source.replace("\r\n", "\n").split("\n")
    out: List[str] = []
    indent = 0
    prev_blank = False

    for raw in lines:
        stripped = raw.strip()
        if not stripped:
            if not prev_blank and out:
                out.append("")
                prev_blank = True
            continue
        prev_blank = False

        # Dedent before closing brace
        leading_closes = 0
        for ch in stripped:
            if ch == "}":
                leading_closes += 1
            else:
                break
        cur_indent = max(0, indent - leading_closes)
        out.append(("    " * cur_indent) + stripped)

        # Count net braces outside strings and line comments
        in_str = False
        esc = False
        opens = 0
        closes = 0
        i = 0
        while i < len(stripped):
            c = stripped[i]
            if in_str:
                if esc:
                    esc = False
                elif c == "\\":
                    esc = True
                elif c == '"':
                    in_str = False
            else:
                if c == "/" and i + 1 < len(stripped) and stripped[i + 1] == "/":
                    break
                if c == '"':
                    in_str = True
                elif c == "{":
                    opens += 1
                elif c == "}":
                    closes += 1
            i += 1
        indent = max(0, indent + opens - closes)

    while out and out[-1] == "":
        out.pop()
    return "\n".join(out) + "\n"
