"""
AIL Static Linter (`ail lint`).

Checks:
  - W0001: Function name is not snake_case
  - W0002: Struct name is not PascalCase
  - W0003: Variable declared `mut` is never mutated
  - W0004: Unused local variable (unless prefixed with `_`)
"""
from __future__ import annotations

import re
from typing import List, Set

from ailc.api import Diagnostic
from ailc.ast_nodes import (
    ArrayLitExpr, AssignStmt, AwaitExpr, BinaryExpr, CallExpr, CastExpr,
    ClosureExpr, Expr, ExprStmt, FieldAccessExpr, ForStmt, FStringExpr,
    IdentExpr, IfExpr, IfStmt, IndexExpr, LaunchExpr, LetStmt, LetTupleStmt,
    MatchExpr, MethodCallExpr, Program, ReturnStmt, SpawnStmt, Stmt,
    StructLitExpr, TryExpr, TupleLitExpr, UnaryExpr, WhileStmt,
)
from ailc.lexer import tokenize
from ailc.parser import parse

SNAKE_RE = re.compile(r"^_?[a-z][a-z0-9_]*$")
PASCAL_RE = re.compile(r"^[A-Z][A-Za-z0-9]*$")


def _collect_reads(expr: Expr, reads: Set[str]) -> None:
    if isinstance(expr, IdentExpr):
        reads.add(expr.name)
    elif isinstance(expr, UnaryExpr):
        _collect_reads(expr.operand, reads)
    elif isinstance(expr, BinaryExpr):
        _collect_reads(expr.left, reads)
        _collect_reads(expr.right, reads)
    elif isinstance(expr, CallExpr):
        _collect_reads(expr.callee, reads)
        for a in expr.args:
            _collect_reads(a, reads)
    elif isinstance(expr, MethodCallExpr):
        _collect_reads(expr.receiver, reads)
        for a in expr.args:
            _collect_reads(a, reads)
    elif isinstance(expr, FieldAccessExpr):
        _collect_reads(expr.receiver, reads)
    elif isinstance(expr, IndexExpr):
        _collect_reads(expr.receiver, reads)
        _collect_reads(expr.index, reads)
    elif isinstance(expr, StructLitExpr):
        for _, v in expr.fields:
            _collect_reads(v, reads)
    elif isinstance(expr, CastExpr):
        _collect_reads(expr.expr, reads)
    elif isinstance(expr, AwaitExpr):
        _collect_reads(expr.expr, reads)
    elif isinstance(expr, LaunchExpr):
        _collect_reads(expr.grid_dim, reads)
        _collect_reads(expr.block_dim, reads)
        for a in expr.args:
            _collect_reads(a, reads)
    elif isinstance(expr, (ArrayLitExpr, TupleLitExpr)):
        for el in expr.elements:
            _collect_reads(el, reads)
    elif isinstance(expr, TryExpr):
        _collect_reads(expr.expr, reads)
    elif isinstance(expr, FStringExpr):
        for p in expr.parts:
            if not isinstance(p, str):
                _collect_reads(p, reads)
    elif isinstance(expr, IfExpr):
        _collect_reads(expr.cond, reads)
        if expr.then_expr is not None:
            _collect_reads(expr.then_expr, reads)
        if expr.else_expr is not None:
            _collect_reads(expr.else_expr, reads)
    elif isinstance(expr, MatchExpr):
        _collect_reads(expr.scrutinee, reads)
        for arm in expr.arms:
            if arm.body_expr is not None:
                _collect_reads(arm.body_expr, reads)
    elif isinstance(expr, ClosureExpr):
        if expr.body_expr is not None:
            _collect_reads(expr.body_expr, reads)


def _walk_stmts(stmts: List[Stmt], declared: dict, reads: Set[str], mutated: Set[str]) -> None:
    for s in stmts:
        if isinstance(s, LetStmt):
            if s.value:
                _collect_reads(s.value, reads)
            declared[s.name] = (s.is_mut, s.span)
        elif isinstance(s, LetTupleStmt):
            _collect_reads(s.value, reads)
            for nm in s.names:
                declared[nm] = (s.is_mut, s.span)
        elif isinstance(s, AssignStmt):
            if isinstance(s.target, IdentExpr):
                mutated.add(s.target.name)
            else:
                _collect_reads(s.target, reads)
            _collect_reads(s.value, reads)
        elif isinstance(s, ReturnStmt) and s.value:
            _collect_reads(s.value, reads)
        elif isinstance(s, ExprStmt):
            _collect_reads(s.expr, reads)
            # Check for &mut x passed to call or method mutating x
            if isinstance(s.expr, CallExpr):
                for a in s.expr.args:
                    if isinstance(a, UnaryExpr) and a.op == "&mut" and isinstance(a.operand, IdentExpr):
                        mutated.add(a.operand.name)
            elif isinstance(s.expr, MethodCallExpr) and isinstance(s.expr.receiver, IdentExpr):
                mutated.add(s.expr.receiver.name)
        elif isinstance(s, IfStmt):
            _collect_reads(s.cond, reads)
            _walk_stmts(s.then_body, declared, reads, mutated)
            _walk_stmts(s.else_body, declared, reads, mutated)
        elif isinstance(s, WhileStmt):
            _collect_reads(s.cond, reads)
            _walk_stmts(s.body, declared, reads, mutated)
        elif isinstance(s, ForStmt):
            _collect_reads(s.start, reads)
            _collect_reads(s.end, reads)
            _walk_stmts(s.body, declared, reads, mutated)
        elif isinstance(s, SpawnStmt):
            _walk_stmts(s.body, declared, reads, mutated)


def lint_program(prog: Program) -> List[Diagnostic]:
    warnings: List[Diagnostic] = []

    for st in prog.structs:
        if not PASCAL_RE.match(st.name):
            warnings.append(Diagnostic("W0002", "warning", f"Struct '{st.name}' should use PascalCase", st.span))

    for fn in prog.functions:
        if not SNAKE_RE.match(fn.name):
            warnings.append(Diagnostic("W0001", "warning", f"Function '{fn.name}' should use snake_case", fn.span))
        declared = {}
        reads: Set[str] = set()
        mutated: Set[str] = set()
        _walk_stmts(fn.body, declared, reads, mutated)
        for vname, (is_mut, vspan) in declared.items():
            if vname.startswith("_"):
                continue
            if vname not in reads and vname not in mutated:
                warnings.append(Diagnostic("W0004", "warning", f"Unused variable '{vname}' in function '{fn.name}'", vspan))
            elif is_mut and vname not in mutated:
                warnings.append(Diagnostic("W0003", "warning", f"Variable '{vname}' is declared `mut` but never mutated", vspan))
    return warnings


def lint_source(source: str, filename: str = "<input>") -> List[Diagnostic]:
    tokens = tokenize(source, filename)
    prog = parse(tokens, filename)
    return lint_program(prog)
