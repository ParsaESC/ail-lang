"""AIL Programming Language Compiler (ailc) — Modular, Extensible Compiler Package."""

from ailc.api import (
    API_VERSION,
    LANGUAGE_VERSION,
    Span,
    Diagnostic,
    CompileError,
    CompilerPass,
    PassRegistry,
    CodegenBackend,
    BackendRegistry,
    DeriveMacro,
    MacroRegistry,
)

__version__ = LANGUAGE_VERSION
__all__ = [
    "API_VERSION",
    "LANGUAGE_VERSION",
    "Span",
    "Diagnostic",
    "CompileError",
    "CompilerPass",
    "PassRegistry",
    "CodegenBackend",
    "BackendRegistry",
    "DeriveMacro",
    "MacroRegistry",
]
