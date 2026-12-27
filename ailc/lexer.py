"""
AIL Compiler Stage 1: Lexer (Version 3.2.0)

Input:  source text (str) and filename (str)
Output: List[Token] terminating with Token(EOF)
Invariants:
  - Every token carries an exact 1-indexed Span.
  - Doc comments (///) are preserved as DOC_COMMENT tokens for ail doc.
  - Lexical errors (unknown escapes, malformed exponents/radices, bad char literals)
    raise CompileError with code E0001.
"""
from __future__ import annotations

from dataclasses import dataclass
from typing import List

from ailc.api import CompileError, Diagnostic, Span

KEYWORDS = {
    "fn", "let", "mut", "struct", "impl", "enum", "use", "pub", "extern",
    "return", "if", "else", "while", "for", "in", "break", "continue",
    "true", "false", "async", "await", "spawn", "as", "launch", "const", "trait", "match", "loop",
}

MULTI_CHAR_OPS = {
    "<<<": "LAUNCH_L",
    ">>>": "LAUNCH_R",
    "..=": "DOTDOTEQ",
    "->": "ARROW",
    "=>": "FATARROW",
    "::": "COLONCOLON",
    "..": "DOTDOT",
    "==": "EQEQ",
    "!=": "NEQ",
    "<=": "LE",
    ">=": "GE",
    "&&": "ANDAND",
    "||": "OROR",
    "<<": "SHL",
    ">>": "SHR",
    "+=": "PLUSEQ",
    "-=": "MINUSEQ",
    "*=": "STAREQ",
    "/=": "SLASHEQ",
    "%=": "PERCENTEQ",
    "|=": "PIPEEQ",
    "&=": "AMPEQ",
    "^=": "CARETEQ",
}

SINGLE_CHAR_OPS = {
    "(": "LPAREN",
    ")": "RPAREN",
    "{": "LBRACE",
    "}": "RBRACE",
    "[": "LBRACKET",
    "]": "RBRACKET",
    ",": "COMMA",
    ":": "COLON",
    ";": "SEMI",
    ".": "DOT",
    "+": "PLUS",
    "-": "MINUS",
    "*": "STAR",
    "/": "SLASH",
    "%": "PERCENT",
    "=": "EQ",
    "<": "LT",
    ">": "GT",
    "!": "BANG",
    "&": "AMP",
    "|": "PIPE",
    "^": "CARET",
    "~": "TILDE",
    "@": "AT",
    "?": "QUESTION",
}

_ESCAPE_MAP = {
    "n": "\n",
    "t": "\t",
    "r": "\r",
    '"': '"',
    "'": "'",
    "\\": "\\",
    "0": "\0",
}


@dataclass(frozen=True)
class Token:
    kind: str
    value: str
    span: Span


def tokenize(source: str, filename: str = "<input>") -> List[Token]:
    """Tokenize AIL source code into a list of Tokens ending in EOF."""
    if source.startswith("\ufeff"):
        source = source[1:]
    tokens: List[Token] = []
    i = 0
    n = len(source)
    line = 1
    col = 1

    while i < n:
        ch = source[i]

        # Whitespace
        if ch in (" ", "\t", "\r"):
            i += 1
            col += 1
            continue
        if ch == "\n":
            i += 1
            line += 1
            col = 1
            continue

        # Comments
        if ch == "/" and i + 1 < n and source[i + 1] == "/":
            start_col = col
            is_doc = (i + 2 < n and source[i + 2] == "/")
            j = i + (3 if is_doc else 2)
            while j < n and source[j] != "\n":
                j += 1
            if is_doc:
                text = source[i + 3 : j].strip()
                tokens.append(Token("DOC_COMMENT", text, Span(filename, line, start_col, line, start_col + (j - i))))
            col += (j - i)
            i = j
            continue

        if ch == "/" and i + 1 < n and source[i + 1] == "*":
            start_line, start_col = line, col
            i += 2
            col += 2
            closed = False
            while i + 1 < n:
                if source[i] == "*" and source[i + 1] == "/":
                    i += 2
                    col += 2
                    closed = True
                    break
                if source[i] == "\n":
                    line += 1
                    col = 1
                else:
                    col += 1
                i += 1
            if not closed:
                raise CompileError([
                    Diagnostic("E0001", "error", "Unterminated block comment", Span(filename, start_line, start_col))
                ])
            continue

        # Interpolated string literal f"..."
        if ch == "f" and i + 1 < n and source[i + 1] == '"':
            start_line, start_col = line, col
            i += 2
            col += 2
            chars: List[str] = []
            closed = False
            while i < n:
                c = source[i]
                if c == '"':
                    i += 1
                    col += 1
                    closed = True
                    break
                if c == "\\":
                    if i + 1 >= n:
                        break
                    nxt = source[i + 1]
                    esc = {"n": "\n", "r": "\r", "t": "\t", '"': '"', "\\": "\\", "0": "\0"}.get(nxt, nxt)
                    chars.append(esc)
                    i += 2
                    col += 2
                else:
                    chars.append(c)
                    if c == "\n":
                        line += 1
                        col = 1
                    else:
                        col += 1
                    i += 1
            if not closed:
                raise CompileError([
                    Diagnostic("E0001", "error", "Unterminated interpolated string literal", Span(filename, start_line, start_col))
                ])
            tokens.append(Token("FSTRING", "".join(chars), Span(filename, start_line, start_col, line, col)))
            continue

        # String literal
        if ch == '"':
            start_line, start_col = line, col
            i += 1
            col += 1
            chars: List[str] = []
            closed = False
            while i < n:
                c = source[i]
                if c == '"':
                    i += 1
                    col += 1
                    closed = True
                    break
                if c == "\\":
                    esc_line, esc_col = line, col
                    i += 1
                    col += 1
                    if i >= n:
                        break
                    esc = source[i]
                    if esc not in _ESCAPE_MAP:
                        raise CompileError([
                            Diagnostic("E0001", "error", f"Unknown escape sequence '\\{esc}' in string literal", Span(filename, esc_line, esc_col))
                        ])
                    chars.append(_ESCAPE_MAP[esc])
                    i += 1
                    col += 1
                elif c == "\n":
                    chars.append("\n")
                    i += 1
                    line += 1
                    col = 1
                else:
                    chars.append(c)
                    i += 1
                    col += 1
            if not closed:
                raise CompileError([
                    Diagnostic("E0001", "error", "Unterminated string literal", Span(filename, start_line, start_col))
                ])
            tokens.append(Token("STRING", "".join(chars), Span(filename, start_line, start_col, line, col)))
            continue

        # Char literal ('a', '\n', etc.)
        if ch == "'":
            start_line, start_col = line, col
            i += 1
            col += 1
            if i >= n or source[i] == "'":
                raise CompileError([
                    Diagnostic("E0001", "error", "Empty or unterminated character literal", Span(filename, start_line, start_col))
                ])
            if source[i] == "\\":
                esc_line, esc_col = line, col
                i += 1
                col += 1
                if i >= n:
                    raise CompileError([
                        Diagnostic("E0001", "error", "Unterminated character literal", Span(filename, start_line, start_col))
                    ])
                esc = source[i]
                if esc not in _ESCAPE_MAP:
                    raise CompileError([
                        Diagnostic("E0001", "error", f"Unknown escape sequence '\\{esc}' in character literal", Span(filename, esc_line, esc_col))
                    ])
                char_val = _ESCAPE_MAP[esc]
                i += 1
                col += 1
            elif source[i] == "\n":
                raise CompileError([
                    Diagnostic("E0001", "error", "Unterminated character literal", Span(filename, start_line, start_col))
                ])
            else:
                char_val = source[i]
                i += 1
                col += 1
            if i >= n or source[i] != "'":
                raise CompileError([
                    Diagnostic("E0001", "error", "Character literal must contain exactly one character", Span(filename, start_line, start_col))
                ])
            i += 1
            col += 1
            tokens.append(Token("CHAR", str(ord(char_val)), Span(filename, start_line, start_col, line, col)))
            continue

        # Numbers (hex/bin/oct int, decimal int, or float)
        if ch.isdigit():
            start_col = col
            j = i
            is_float = False
            if ch == "0" and j + 1 < n and source[j + 1] in ("x", "X", "b", "B", "o", "O"):
                prefix = source[j + 1].lower()
                j += 2
                valid_digits = (
                    "0123456789abcdefABCDEF" if prefix == "x"
                    else ("01" if prefix == "b" else "01234567")
                )
                digit_count = 0
                while j < n and (source[j] in valid_digits or source[j] == "_"):
                    if source[j] != "_":
                        digit_count += 1
                    j += 1
                if digit_count == 0 or (j < n and (source[j].isalnum())):
                    raise CompileError([
                        Diagnostic("E0001", "error", f"Malformed base-{16 if prefix=='x' else (2 if prefix=='b' else 8)} integer literal '{source[i:j+1]}'", Span(filename, line, start_col))
                    ])
                lexeme = source[i:j].replace("_", "")
                tokens.append(Token("INT", lexeme, Span(filename, line, start_col, line, start_col + (j - i))))
                col += (j - i)
                i = j
                continue

            while j < n and (source[j].isdigit() or source[j] == "_"):
                j += 1
            if j < n and source[j] == "." and j + 1 < n and source[j + 1].isdigit():
                is_float = True
                j += 1
                while j < n and (source[j].isdigit() or source[j] == "_"):
                    j += 1
            if j < n and source[j] in ("e", "E"):
                is_float = True
                j += 1
                if j < n and source[j] in ("+", "-"):
                    j += 1
                exp_digits = 0
                while j < n and (source[j].isdigit() or source[j] == "_"):
                    if source[j] != "_":
                        exp_digits += 1
                    j += 1
                if exp_digits == 0:
                    raise CompileError([
                        Diagnostic("E0001", "error", f"Malformed float exponent in literal '{source[i:j]}'", Span(filename, line, start_col))
                    ])
            lexeme = source[i:j].replace("_", "")
            kind = "FLOAT" if is_float else "INT"
            tokens.append(Token(kind, lexeme, Span(filename, line, start_col, line, start_col + (j - i))))
            col += (j - i)
            i = j
            continue

        # Identifiers and keywords
        if ch.isalpha() or ch == "_":
            start_col = col
            j = i
            while j < n and (source[j].isalnum() or source[j] == "_"):
                j += 1
            word = source[i:j]
            kind = word.upper() if word in KEYWORDS else "IDENT"
            tokens.append(Token(kind, word, Span(filename, line, start_col, line, start_col + (j - i))))
            col += (j - i)
            i = j
            continue

        # 3-char and 2-char operators
        matched = False
        for length in (3, 2):
            if i + length <= n:
                sub = source[i : i + length]
                if sub in MULTI_CHAR_OPS:
                    tokens.append(Token(MULTI_CHAR_OPS[sub], sub, Span(filename, line, col, line, col + length)))
                    i += length
                    col += length
                    matched = True
                    break
        if matched:
            continue

        # Single-char operators
        if ch in SINGLE_CHAR_OPS:
            tokens.append(Token(SINGLE_CHAR_OPS[ch], ch, Span(filename, line, col, line, col + 1)))
            i += 1
            col += 1
            continue

        raise CompileError([
            Diagnostic("E0001", "error", f"Unexpected character '{ch}'", Span(filename, line, col))
        ])

    tokens.append(Token("EOF", "", Span(filename, line, col, line, col)))
    return tokens
