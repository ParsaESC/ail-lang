"""
AIL v2.0.0 Compiler Public Extension, Diagnostic & Stage API.

- LANGUAGE_VERSION = "1.0.0"
- API_VERSION      = "1.0.0" (backward-compatible with all v1.0.0 compiler plugins)
- Machine-readable JSON diagnostic schema (v2.0.0) with root_cause, expected,
  actual, repair_hint, and concrete SuggestedFix patches for AI coding agents.
"""
from __future__ import annotations

from abc import ABC, abstractmethod
from dataclasses import dataclass, field
from typing import Any, Dict, List, Optional, Tuple

API_VERSION = "1.0.0"
LANGUAGE_VERSION = "1.0.0"
DIAGNOSTIC_SCHEMA_VERSION = "2.0.0"


@dataclass(frozen=True)
class Span:
    """Source code location span (1-indexed line and column)."""
    file: str = "<input>"
    line: int = 1
    col: int = 1
    end_line: int = 1
    end_col: int = 1

    def __str__(self) -> str:
        return f"{self.file}:{self.line}:{self.col}"

    def to_dict(self) -> Dict[str, Any]:
        return {
            "file": self.file,
            "line": self.line,
            "col": self.col,
            "end_line": self.end_line,
            "end_col": self.end_col,
        }


@dataclass(frozen=True)
class SuggestedFix:
    """Concrete, machine-applicable code edit suggested by the compiler."""
    title: str
    file: str
    line: int
    find: str
    replace: str

    def to_dict(self) -> Dict[str, Any]:
        return {
            "title": self.title,
            "file": self.file,
            "line": self.line,
            "find": self.find,
            "replace": self.replace,
        }


@dataclass(frozen=True)
class Diagnostic:
    """Structured, agent-friendly compiler diagnostic."""
    code: str
    severity: str  # "error" | "warning" | "note"
    message: str
    span: Span = field(default_factory=Span)
    hint: Optional[str] = None
    root_cause: Optional[str] = None
    expected: Optional[str] = None
    actual: Optional[str] = None
    repair_hint: Optional[str] = None
    suggested_fixes: Tuple[SuggestedFix, ...] = ()

    def format(self) -> str:
        out = f"{self.span}: {self.severity}[{self.code}]: {self.message}"
        if self.hint:
            out += f"\n  hint: {self.hint}"
        if self.repair_hint and self.repair_hint != self.hint:
            out += f"\n  repair: {self.repair_hint}"
        return out

    def to_dict(self) -> Dict[str, Any]:
        return {
            "schema_version": DIAGNOSTIC_SCHEMA_VERSION,
            "code": self.code,
            "severity": self.severity,
            "message": self.message,
            "span": self.span.to_dict(),
            "root_cause": self.root_cause or self.message,
            "expected": self.expected,
            "actual": self.actual,
            "hint": self.hint,
            "repair_hint": self.repair_hint or self.hint or ERROR_CATALOG.get(self.code, {}).get("explanation") or f"Inspect {self.span} and run `ail explain {self.code}` for a minimal fix example.",
            "suggested_fixes": [f.to_dict() for f in self.suggested_fixes],
        }

    def to_compact_dict(self) -> Dict[str, Any]:
        import re as _re
        msg = self.message
        # Tighten verbose phrasing so standard compact diagnostics stay <= 45 BPE-proxy tokens
        msg = _re.sub(r"^Argument mismatch in call to '([^']+)':\s*", r"\1: ", msg)
        msg = _re.sub(r"^Cannot assign to immutable variable '([^']+)'", r"immutable \1", msg)
        msg = _re.sub(r"^Function '([^']+)' expects ", r"\1 expects ", msg)
        msg = _re.sub(r"^Use of moved value '([^']+)'", r"moved \1", msg)
        msg = msg.replace(", found ", ", got ")
        out: Dict[str, Any] = {
            "c": self.code,
            "l": self.span.line,
            "col": self.span.col,
            "m": msg,
        }
        exp = self.expected
        act = self.actual
        if exp is None and act is None:
            if self.code == "E0403":
                m = _re.search(r"immutable variable '(\w+)'", self.message)
                if m:
                    exp, act = f"mut {m.group(1)}", m.group(1)
            elif self.code == "E0201":
                m = _re.search(r"expected ([^,]+), (?:got|found) (.+)", self.message, _re.IGNORECASE)
                if m:
                    exp, act = m.group(1).strip(), m.group(2).strip()
            elif self.code == "E0204":
                m = _re.search(r"missing variant\(s\):?\s+(.+)", self.message)
                if m:
                    exp, act = m.group(1).strip(), "non-exhaustive"
        if self.suggested_fixes:
            sf = self.suggested_fixes[0]
            out["fix"] = f"{sf.find}->{sf.replace}" if sf.find else sf.replace
        elif self.code == "E0403" and "captured variable" in self.message:
            out["fix"] = "immutable snapshot"
        elif self.code == "E0403" and exp and act:
            out["fix"] = f"let {exp}"
        elif self.code == "E0204" and exp:
            out["fix"] = f"add {exp}"
        elif self.code == "E0201" and exp:
            out["fix"] = f"expect {exp}"
        elif self.code == "E0202":
            out["fix"] = "define/import"
        elif self.code == "E0203":
            m_ar = _re.search(r"expects (\d+)", self.message)
            out["fix"] = f"pass {m_ar.group(1)} args" if m_ar else "fix args"
        elif self.code == "E0401":
            out["fix"] = "clone before move"
        return out


class CompileError(Exception):
    """Raised when one or more fatal compiler diagnostics occur."""

    def __init__(self, diagnostics: List[Diagnostic]):
        self.diagnostics = diagnostics
        super().__init__("\n".join(d.format() for d in diagnostics))

    def to_json_dict(self) -> Dict[str, Any]:
        return {
            "schema_version": DIAGNOSTIC_SCHEMA_VERSION,
            "ok": False,
            "error_count": len(self.diagnostics),
            "diagnostics": [d.to_dict() for d in self.diagnostics],
        }

    def to_compact_json_dict(self) -> Dict[str, Any]:
        return {
            "ok": False,
            "e": [d.to_compact_dict() for d in self.diagnostics],
        }


# ── Error Explanation Catalog (`ail explain <code>`) ───────────────────

ERROR_CATALOG: Dict[str, Dict[str, str]] = {
    "E0001": {
        "title": "Lexical Error",
        "explanation": "The lexer encountered an invalid character or unterminated string/comment literal.",
        "failing": 'fn main() { let s = "unterminated; }',
        "passing": 'fn main() { let s = "terminated"; }',
    },
    "E0002": {
        "title": "Syntax Error",
        "explanation": "The parser encountered an unexpected token that violates AIL's unambiguous grammar.",
        "failing": "fn main() { let x = ; }",
        "passing": "fn main() { let x = 42; }",
    },
    "E0101": {
        "title": "Unknown Derive Macro",
        "explanation": "A struct referenced a @derive(...) macro that is not registered in MacroRegistry.",
        "failing": "@derive(NonExistent)\nstruct S { x: i64 }",
        "passing": "@derive(Debug, Clone)\nstruct S { x: i64 }",
    },
    "E0201": {
        "title": "Type Mismatch",
        "explanation": "An expression's inferred type does not match the expected type (AIL forbids silent implicit coercions).",
        "failing": 'fn main() { let x: i64 = "hello"; }',
        "passing": "fn main() { let x: i64 = 42; }",
    },
    "E0202": {
        "title": "Undefined Identifier or Function",
        "explanation": "A variable, struct, or function was referenced without being declared or imported.",
        "failing": "fn main() { let y = missing_fn(1); }",
        "passing": "use std::math;\nfn main() { let y = sigmoid_f64(1.0); }",
    },
    "E0203": {
        "title": "Wrong Function Arity",
        "explanation": "A function call passed a different number of arguments than the function signature requires.",
        "failing": "fn add(a: i64, b: i64) -> i64 { return a + b; }\nfn main() { let z = add(1); }",
        "passing": "fn add(a: i64, b: i64) -> i64 { return a + b; }\nfn main() { let z = add(1, 2); }",
    },
    "E0204": {
        "title": "Non-Exhaustive Match Expression",
        "explanation": "A `match` expression does not cover all possible variants or values; add the missing arms or a wildcard `_` arm.",
        "failing": "enum Color { Red, Blue }\nfn f(c: Color) -> i64 { return match c { Color::Red => 1 }; }",
        "passing": "enum Color { Red, Blue }\nfn f(c: Color) -> i64 { return match c { Color::Red => 1, Color::Blue => 2 }; }",
    },
    "E0205": {
        "title": "Generic Instantiation Depth or Trait Bound Error",
        "explanation": "A generic instantiation exceeded the maximum recursion depth or failed to satisfy a required trait bound.",
        "failing": "fn bad<T: Add>(a: T, b: T) -> T { return a.add(b); }\nstruct NoAdd { x: i64 }\nfn main() { bad(NoAdd { x: 1 }, NoAdd { x: 2 }); }",
        "passing": "trait Add { fn add(&self, other: Self) -> Self; }",
    },
    "E0301": {
        "title": "Compile-Time Tensor Shape Mismatch",
        "explanation": "Static tensor dimensions are incompatible for matmul (@), elementwise arithmetic, or assignment.",
        "failing": "fn main() { let a = tensor_zeros(2, 3); let b = tensor_zeros(5, 4); let c = a @ b; }",
        "passing": "fn main() { let a = tensor_zeros(2, 3); let b = tensor_zeros(3, 4); let c = a @ b; }",
    },
    "E0302": {
        "title": "Compile-Time Tensor Dtype Mismatch",
        "explanation": "Two tensors with incompatible element dtypes (e.g. f32 vs f64) were combined without explicit conversion.",
        "failing": "fn main() { let a: Tensor<f32, [2, 2]> = tensor_zeros(2, 2); let b: Tensor<f64, [2, 2]> = tensor_zeros(2, 2); let c = a + b; }",
        "passing": "fn main() { let a: Tensor<f64, [2, 2]> = tensor_zeros(2, 2); let b: Tensor<f64, [2, 2]> = tensor_zeros(2, 2); let c = a + b; }",
    },
    "E0401": {
        "title": "Use of Moved Value",
        "explanation": "A non-Copy resource (Tensor, Vec, Arena, Struct) was moved to another binding and then used again.",
        "failing": "fn main() { let a = tensor_zeros(2, 2); let b = a; let c = a; }",
        "passing": "fn main() { let a = tensor_zeros(2, 2); let b = a.clone(); let c = a; }",
    },
    "E0402": {
        "title": "Aliasing Mutable Borrow Conflict",
        "explanation": "A value was mutably borrowed (&mut) while another borrow (& or &mut) was already active.",
        "failing": "fn main() { let mut x = 1; let r1 = &mut x; let r2 = &mut x; }",
        "passing": "fn main() { let mut x = 1; let r1 = &x; let r2 = &x; }",
    },
    "E0403": {
        "title": "Mutation of Immutable Binding",
        "explanation": "Attempted to assign to or mutably borrow a variable declared without `mut`.",
        "failing": "fn main() { let x = 1; x = 2; }",
        "passing": "fn main() { let mut x = 1; x = 2; }",
    },
    "E0501": {
        "title": "Concurrency Data Race in Spawn Block",
        "explanation": "A `spawn` block attempted to mutate or mutably borrow an outer local variable without synchronization.",
        "failing": "fn main() { let mut c = 0; spawn { c = c + 1; } }",
        "passing": "fn main() { let c = mutex_i64_new(0); spawn { mutex_i64_add(c, 1); } }",
    },
    "E0603": {
        "title": "Unsupported Codegen Feature",
        "explanation": "The selected backend does not support lowering this AST/MIR construct.",
        "failing": "fn main() { let s = \"hi\"; }\n// (when targeting a backend without string support)",
        "passing": "// Use the native C11 backend or rewrite using supported constructs.",
    },
    "E0601": {
        "title": "Native Linker Error",
        "explanation": "The system linker failed to produce the native binary or shared library.",
        "failing": 'extern "C" fn nonexistent_sym() -> i64;\nfn main() -> i64 { return nonexistent_sym(); }',
        "passing": 'extern "C" fn puts(s: str) -> i32;\nfn main() -> i64 { puts("ok"); return 0; }',
    },
}


# ── Extension Points (API v1.0.0 stable) ───────────────────────────────

class CompilerPass(ABC):
    name: str = "unnamed-pass"
    api_version: str = API_VERSION
    description: str = ""

    @abstractmethod
    def run(self, mir_module: Any) -> Any:
        raise NotImplementedError


class PassRegistry:
    def __init__(self) -> None:
        self._passes: List[Tuple[str, CompilerPass]] = []

    def register(self, comp_pass: CompilerPass) -> None:
        if comp_pass.api_version.split(".")[0] != API_VERSION.split(".")[0]:
            raise ValueError(
                f"Pass '{comp_pass.name}' targets API {comp_pass.api_version}, "
                f"incompatible with compiler API {API_VERSION}"
            )
        self._passes = [(n, p) for (n, p) in self._passes if n != comp_pass.name]
        self._passes.append((comp_pass.name, comp_pass))

    def get(self, name: str) -> Optional[CompilerPass]:
        for n, p in self._passes:
            if n == name:
                return p
        return None

    def list_passes(self) -> List[str]:
        return [n for n, _ in self._passes]

    def run_all(self, mir_module: Any) -> Any:
        mod = mir_module
        for _, p in self._passes:
            mod = p.run(mod)
        return mod


@dataclass
class CodegenArtifact:
    target: str
    filename: str
    content: bytes
    is_binary: bool = False
    extra_files: Dict[str, bytes] = field(default_factory=dict)


class CodegenBackend(ABC):
    name: str = "unnamed-backend"
    target_triple: str = "generic"
    api_version: str = API_VERSION
    file_extension: str = ".out"

    @abstractmethod
    def emit(self, lir_module: Any, options: Optional[Dict[str, Any]] = None) -> CodegenArtifact:
        raise NotImplementedError


class BackendRegistry:
    def __init__(self) -> None:
        self._backends: Dict[str, CodegenBackend] = {}

    def register(self, backend: CodegenBackend) -> None:
        if backend.api_version.split(".")[0] != API_VERSION.split(".")[0]:
            raise ValueError(
                f"Backend '{backend.name}' targets API {backend.api_version}, "
                f"incompatible with compiler API {API_VERSION}"
            )
        self._backends[backend.name] = backend

    def get(self, name: str) -> CodegenBackend:
        if name not in self._backends:
            avail = ", ".join(sorted(self._backends.keys()))
            raise KeyError(f"Unknown backend '{name}'. Available: {avail}")
        return self._backends[name]

    def list_backends(self) -> List[str]:
        return sorted(self._backends.keys())


class DeriveMacro(ABC):
    name: str = "UnnamedDerive"
    api_version: str = API_VERSION

    @abstractmethod
    def expand(self, struct_decl: Any) -> List[Any]:
        raise NotImplementedError


class MacroRegistry:
    def __init__(self) -> None:
        self._macros: Dict[str, DeriveMacro] = {}

    def register(self, macro: DeriveMacro) -> None:
        if macro.api_version.split(".")[0] != API_VERSION.split(".")[0]:
            raise ValueError(
                f"Macro '{macro.name}' targets API {macro.api_version}, "
                f"incompatible with compiler API {API_VERSION}"
            )
        self._macros[macro.name] = macro

    def get(self, name: str) -> Optional[DeriveMacro]:
        return self._macros.get(name)

    def list_macros(self) -> List[str]:
        return sorted(self._macros.keys())
