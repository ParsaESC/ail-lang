"""
AIL Compiler AST Data Structures (Version 3.2.0).

Clean, immutable/dataclass AST representation produced by Stage 2 (Parser)
and consumed by Stage 3 (MacroExpander) and Stage 4 (HIR Lowering).
"""
from __future__ import annotations

from dataclasses import dataclass, field
from typing import Dict, List, Optional, Set, Tuple

from ailc.api import Span


# ── Types ──────────────────────────────────────────────────────────────

@dataclass
class TypeExpr:
    span: Span = field(default_factory=Span)


@dataclass
class NamedType(TypeExpr):
    name: str = ""
    type_args: List[TypeExpr] = field(default_factory=list)


@dataclass
class TensorType(TypeExpr):
    dtype: str = "f64"
    shape: List[int] = field(default_factory=list)  # static dims, -1 for dynamic/symbolic
    sym_dims: List[Optional[str]] = field(default_factory=list)  # symbolic dim names e.g. ["B", "M", "K"]


@dataclass
class TupleType(TypeExpr):
    elements: List[TypeExpr] = field(default_factory=list)


@dataclass
class FnPtrType(TypeExpr):
    params: List[TypeExpr] = field(default_factory=list)
    return_type: Optional[TypeExpr] = None


@dataclass
class RefType(TypeExpr):
    inner: TypeExpr = field(default_factory=TypeExpr)
    mutable: bool = False


@dataclass
class PtrType(TypeExpr):
    inner: TypeExpr = field(default_factory=TypeExpr)
    mutable: bool = False


# ── Attributes & Declarations ──────────────────────────────────────────

@dataclass
class Attribute:
    name: str
    args: List[str] = field(default_factory=list)
    expr_args: List[Any] = field(default_factory=list)
    raw_args: List[str] = field(default_factory=list)
    span: Span = field(default_factory=Span)


@dataclass
class Param:
    name: str
    type_expr: Optional[TypeExpr]
    is_mut: bool = False
    is_self: bool = False
    span: Span = field(default_factory=Span)


@dataclass
class UseDecl:
    path: List[str]
    span: Span = field(default_factory=Span)


@dataclass
class ExternFnDecl:
    abi: str
    name: str
    params: List[Param]
    return_type: Optional[TypeExpr]
    type_params: List[str] = field(default_factory=list)
    is_pub: bool = True
    doc: str = ""
    span: Span = field(default_factory=Span)


@dataclass
class StructField:
    name: str
    type_expr: TypeExpr
    span: Span = field(default_factory=Span)


@dataclass
class StructDecl:
    name: str
    type_params: List[str]
    fields: List[StructField]
    attributes: List[Attribute] = field(default_factory=list)
    is_pub: bool = False
    doc: str = ""
    span: Span = field(default_factory=Span)


@dataclass
class EnumVariant:
    name: str
    value: Optional[int] = None
    payload_types: List[TypeExpr] = field(default_factory=list)
    span: Span = field(default_factory=Span)


@dataclass
class EnumDecl:
    name: str
    variants: List[EnumVariant]
    type_params: List[str] = field(default_factory=list)
    attributes: List[Attribute] = field(default_factory=list)
    is_pub: bool = False
    doc: str = ""
    span: Span = field(default_factory=Span)


@dataclass
class TraitDecl:
    name: str
    type_params: List[str]
    methods: List["FnDecl"]
    is_pub: bool = False
    doc: str = ""
    span: Span = field(default_factory=Span)


@dataclass
class ConstDecl:
    name: str
    type_expr: Optional[TypeExpr]
    value: Expr
    is_pub: bool = False
    doc: str = ""
    span: Span = field(default_factory=Span)


@dataclass
class FnDecl:
    name: str
    type_params: List[str]
    params: List[Param]
    return_type: Optional[TypeExpr]
    body: List[Stmt]
    type_bounds: Dict[str, List[str]] = field(default_factory=dict)
    attributes: List[Attribute] = field(default_factory=list)
    is_pub: bool = False
    is_async: bool = False
    is_extern_export: bool = False
    doc: str = ""
    span: Span = field(default_factory=Span)


@dataclass
class ImplDecl:
    target_name: str
    type_params: List[str]
    methods: List[FnDecl]
    target_type_args: List[TypeExpr] = field(default_factory=list)
    trait_name: Optional[str] = None
    span: Span = field(default_factory=Span)


@dataclass
class Program:
    uses: List[UseDecl] = field(default_factory=list)
    externs: List[ExternFnDecl] = field(default_factory=list)
    structs: List[StructDecl] = field(default_factory=list)
    enums: List[EnumDecl] = field(default_factory=list)
    traits: List[TraitDecl] = field(default_factory=list)
    consts: List[ConstDecl] = field(default_factory=list)
    impls: List[ImplDecl] = field(default_factory=list)
    functions: List[FnDecl] = field(default_factory=list)
    filename: str = "<input>"
    # Visibility tracking populated by pipeline._resolve_imports:
    # maps symbol name -> defining file path for private imported symbols
    private_imported: Dict[str, str] = field(default_factory=dict)


# ── Statements ─────────────────────────────────────────────────────────

@dataclass
class Stmt:
    span: Span = field(default_factory=Span)


@dataclass
class LetStmt(Stmt):
    name: str = ""
    is_mut: bool = False
    type_expr: Optional[TypeExpr] = None
    value: Optional[Expr] = None


@dataclass
class LetTupleStmt(Stmt):
    names: List[str] = field(default_factory=list)
    is_mut: bool = False
    value: Expr = field(default_factory=lambda: Expr())


@dataclass
class AssignStmt(Stmt):
    target: Expr = field(default_factory=lambda: Expr())
    op: str = "="
    value: Expr = field(default_factory=lambda: Expr())


@dataclass
class ReturnStmt(Stmt):
    value: Optional[Expr] = None


@dataclass
class ExprStmt(Stmt):
    expr: Expr = field(default_factory=lambda: Expr())


@dataclass
class IfStmt(Stmt):
    cond: Expr = field(default_factory=lambda: Expr())
    then_body: List[Stmt] = field(default_factory=list)
    else_body: List[Stmt] = field(default_factory=list)


@dataclass
class WhileStmt(Stmt):
    cond: Expr = field(default_factory=lambda: Expr())
    body: List[Stmt] = field(default_factory=list)


@dataclass
class ForStmt(Stmt):
    var_name: str = ""
    start: Expr = field(default_factory=lambda: Expr())
    end: Expr = field(default_factory=lambda: Expr())
    body: List[Stmt] = field(default_factory=list)
    inclusive: bool = False


@dataclass
class SpawnStmt(Stmt):
    body: List[Stmt] = field(default_factory=list)


@dataclass
class BreakStmt(Stmt):
    pass


@dataclass
class ContinueStmt(Stmt):
    pass


# ── Expressions ────────────────────────────────────────────────────────

@dataclass
class Expr:
    span: Span = field(default_factory=Span)


@dataclass
class IntLit(Expr):
    value: int = 0


@dataclass
class FloatLit(Expr):
    value: float = 0.0


@dataclass
class BoolLit(Expr):
    value: bool = False


@dataclass
class StrLit(Expr):
    value: str = ""


@dataclass
class FStringExpr(Expr):
    parts: List[Any] = field(default_factory=list)  # List[Union[str, Expr]]


@dataclass
class IdentExpr(Expr):
    name: str = ""


@dataclass
class PathExpr(Expr):
    segments: List[str] = field(default_factory=list)


@dataclass
class UnaryExpr(Expr):
    op: str = ""  # "-", "!", "~", "&", "&mut", "*"
    operand: Expr = field(default_factory=Expr)


@dataclass
class BinaryExpr(Expr):
    op: str = ""
    left: Expr = field(default_factory=Expr)
    right: Expr = field(default_factory=Expr)


@dataclass
class CallExpr(Expr):
    callee: Expr = field(default_factory=Expr)
    args: List[Expr] = field(default_factory=list)
    type_args: List[TypeExpr] = field(default_factory=list)


@dataclass
class MethodCallExpr(Expr):
    receiver: Expr = field(default_factory=Expr)
    method: str = ""
    args: List[Expr] = field(default_factory=list)


@dataclass
class FieldAccessExpr(Expr):
    receiver: Expr = field(default_factory=Expr)
    field_name: str = ""


@dataclass
class IndexExpr(Expr):
    receiver: Expr = field(default_factory=Expr)
    index: Expr = field(default_factory=Expr)


@dataclass
class StructLitExpr(Expr):
    struct_name: str = ""
    fields: List[Tuple[str, Expr]] = field(default_factory=list)


@dataclass
class ArrayLitExpr(Expr):
    elements: List[Expr] = field(default_factory=list)


@dataclass
class AwaitExpr(Expr):
    expr: Expr = field(default_factory=Expr)


@dataclass
class CastExpr(Expr):
    expr: Expr = field(default_factory=Expr)
    target_type: TypeExpr = field(default_factory=TypeExpr)


@dataclass
class LaunchExpr(Expr):
    kernel_name: str = ""
    grid_dim: Expr = field(default_factory=Expr)
    block_dim: Expr = field(default_factory=Expr)
    args: List[Expr] = field(default_factory=list)


@dataclass
class TupleLitExpr(Expr):
    elements: List[Expr] = field(default_factory=list)


@dataclass
class MatchPattern:
    kind: str = "wildcard"  # "wildcard" | "int" | "bool" | "variant" | "ident"
    int_val: int = 0
    bool_val: bool = False
    enum_name: str = ""
    variant_name: str = ""
    bindings: List[str] = field(default_factory=list)
    span: Span = field(default_factory=Span)


@dataclass
class MatchArm:
    pattern: MatchPattern = field(default_factory=MatchPattern)
    body_stmts: List[Stmt] = field(default_factory=list)
    body_expr: Optional[Expr] = None
    span: Span = field(default_factory=Span)


@dataclass
class MatchExpr(Expr):
    scrutinee: Expr = field(default_factory=Expr)
    arms: List[MatchArm] = field(default_factory=list)


@dataclass
class IfExpr(Expr):
    cond: Expr = field(default_factory=Expr)
    then_stmts: List[Stmt] = field(default_factory=list)
    then_expr: Optional[Expr] = None
    else_stmts: List[Stmt] = field(default_factory=list)
    else_expr: Optional[Expr] = None


@dataclass
class TryExpr(Expr):
    expr: Expr = field(default_factory=Expr)


@dataclass
class ClosureExpr(Expr):
    params: List[Param] = field(default_factory=list)
    return_type: Optional[TypeExpr] = None
    body_stmts: List[Stmt] = field(default_factory=list)
    body_expr: Optional[Expr] = None
