"""
AIL Compiler Stage 5: MIR Lowering, Ownership/Borrow Checker,
Concurrency Data-Race Checker & Optimization Pass Pipeline (Version 3.2.0)

Input:  HIRModule + PassRegistry
Output: Verified and optimized MIRModule
Invariants:
  - Memory safety errors raise CompileError with codes E0401..E0403.
  - Data-race errors raise CompileError with code E0501.
  - Optimization passes preserve exact program semantics, scoping, and expr_types.
"""
from __future__ import annotations

from dataclasses import dataclass, field
from typing import Dict, List, Optional, Set, Tuple

from ailc.api import CompileError, CompilerPass, Diagnostic, PassRegistry, Span
from ailc.ast_nodes import (
    ArrayLitExpr, AssignStmt, AwaitExpr, BinaryExpr, BoolLit, BreakStmt,
    CallExpr, CastExpr, ClosureExpr, ContinueStmt, Expr, ExprStmt, FieldAccessExpr,
    FloatLit, ForStmt, IdentExpr, IfExpr, IfStmt, IndexExpr, IntLit, LaunchExpr,
    LetStmt, LetTupleStmt, MatchExpr, MethodCallExpr, PathExpr, ReturnStmt, SpawnStmt,
    Stmt, StrLit, FStringExpr, StructLitExpr, TryExpr, TupleLitExpr, UnaryExpr, WhileStmt,
)
from ailc.hir import (
    HIREnum, HIRExternFn, HIRFn, HIRModule, HIRStruct, TY_BOOL, TY_F64, TY_I64, Ty,
)

INT64_MIN = -(1 << 63)
INT64_MAX = (1 << 63) - 1


def _c_trunc_div(a: int, b: int) -> Optional[int]:
    """Exact C11 truncating signed 64-bit integer division; returns None on UB."""
    if b == 0 or (a == INT64_MIN and b == -1):
        return None
    q = abs(a) // abs(b)
    return -q if (a < 0) ^ (b < 0) else q


def _c_trunc_mod(a: int, b: int) -> Optional[int]:
    """Exact C11 truncating signed 64-bit integer remainder (sign of dividend)."""
    q = _c_trunc_div(a, b)
    if q is None:
        return None
    return a - q * b


def _is_pure_expr(e: Expr) -> bool:
    """Return True only if evaluating `e` is guaranteed to have no side effects."""
    if isinstance(e, (IntLit, FloatLit, BoolLit, StrLit, IdentExpr, PathExpr)):
        return True
    if isinstance(e, FStringExpr):
        return all(_is_pure_expr(p) for p in e.parts if not isinstance(p, str))
    if isinstance(e, UnaryExpr):
        return _is_pure_expr(e.operand)
    if isinstance(e, BinaryExpr):
        # Division/modulo by non-constant could trap (SIGFPE); keep conservative
        if e.op in ("/", "%"):
            return isinstance(e.right, IntLit) and e.right.value != 0 and _is_pure_expr(e.left)
        return _is_pure_expr(e.left) and _is_pure_expr(e.right)
    if isinstance(e, CastExpr):
        return _is_pure_expr(e.expr)
    if isinstance(e, FieldAccessExpr):
        return _is_pure_expr(e.receiver)
    return False


def _root_ident(expr: Expr) -> Optional[IdentExpr]:
    """Extract the root IdentExpr of an lvalue (x, x.f, x[i], *x)."""
    cur = expr
    while True:
        if isinstance(cur, IdentExpr):
            return cur
        if isinstance(cur, FieldAccessExpr):
            cur = cur.receiver
            continue
        if isinstance(cur, IndexExpr):
            cur = cur.receiver
            continue
        if isinstance(cur, UnaryExpr) and cur.op == "*":
            cur = cur.operand
            continue
        return None



def _collect_expr_idents(expr: Optional[Expr], out: Set[str]) -> None:
    if expr is None:
        return
    if isinstance(expr, IdentExpr):
        out.add(expr.name)
    elif isinstance(expr, UnaryExpr):
        _collect_expr_idents(expr.operand, out)
    elif isinstance(expr, BinaryExpr):
        _collect_expr_idents(expr.left, out)
        _collect_expr_idents(expr.right, out)
    elif isinstance(expr, CallExpr):
        _collect_expr_idents(expr.callee, out)
        for a in expr.args:
            _collect_expr_idents(a, out)
    elif isinstance(expr, MethodCallExpr):
        _collect_expr_idents(expr.receiver, out)
        for a in expr.args:
            _collect_expr_idents(a, out)
    elif isinstance(expr, FieldAccessExpr):
        _collect_expr_idents(expr.receiver, out)
    elif isinstance(expr, IndexExpr):
        _collect_expr_idents(expr.receiver, out)
        _collect_expr_idents(expr.index, out)
    elif isinstance(expr, StructLitExpr):
        for _, fv in expr.fields:
            _collect_expr_idents(fv, out)
    elif isinstance(expr, ArrayLitExpr):
        for el in expr.elements:
            _collect_expr_idents(el, out)
    elif isinstance(expr, CastExpr):
        _collect_expr_idents(expr.expr, out)
    elif isinstance(expr, AwaitExpr):
        _collect_expr_idents(expr.expr, out)
    elif isinstance(expr, LaunchExpr):
        _collect_expr_idents(expr.grid_dim, out)
        _collect_expr_idents(expr.block_dim, out)
        for a in expr.args:
            _collect_expr_idents(a, out)
    elif isinstance(expr, TupleLitExpr):
        for el in expr.elements:
            _collect_expr_idents(el, out)
    elif isinstance(expr, TryExpr):
        _collect_expr_idents(expr.expr, out)
    elif isinstance(expr, IfExpr):
        _collect_expr_idents(expr.cond, out)
        for s in expr.then_stmts:
            _collect_stmt_idents(s, out)
        _collect_expr_idents(expr.then_expr, out)
        for s in expr.else_stmts:
            _collect_stmt_idents(s, out)
        _collect_expr_idents(expr.else_expr, out)
    elif isinstance(expr, MatchExpr):
        _collect_expr_idents(expr.scrutinee, out)
        for arm in expr.arms:
            for s in arm.body_stmts:
                _collect_stmt_idents(s, out)
            _collect_expr_idents(arm.body_expr, out)
    elif isinstance(expr, FStringExpr):
        for part in expr.parts:
            if not isinstance(part, str):
                _collect_expr_idents(part, out)
    elif isinstance(expr, ClosureExpr):
        for s in expr.body_stmts:
            _collect_stmt_idents(s, out)
        _collect_expr_idents(expr.body_expr, out)


def _collect_stmt_idents(stmt: Stmt, out: Set[str]) -> None:
    if isinstance(stmt, LetStmt):
        _collect_expr_idents(stmt.value, out)
    elif isinstance(stmt, LetTupleStmt):
        _collect_expr_idents(stmt.value, out)
    elif isinstance(stmt, AssignStmt):
        _collect_expr_idents(stmt.target, out)
        _collect_expr_idents(stmt.value, out)
    elif isinstance(stmt, ReturnStmt):
        _collect_expr_idents(stmt.value, out)
    elif isinstance(stmt, ExprStmt):
        _collect_expr_idents(stmt.expr, out)
    elif isinstance(stmt, IfStmt):
        _collect_expr_idents(stmt.cond, out)
        for s in stmt.then_body:
            _collect_stmt_idents(s, out)
        for s in stmt.else_body:
            _collect_stmt_idents(s, out)
    elif isinstance(stmt, WhileStmt):
        _collect_expr_idents(stmt.cond, out)
        for s in stmt.body:
            _collect_stmt_idents(s, out)
    elif isinstance(stmt, ForStmt):
        _collect_expr_idents(stmt.start, out)
        _collect_expr_idents(stmt.end, out)
        for s in stmt.body:
            _collect_stmt_idents(s, out)
    elif isinstance(stmt, SpawnStmt):
        for s in stmt.body:
            _collect_stmt_idents(s, out)


DROPPABLE_BUILTIN_KINDS = {
    "tensor", "tensor_f32", "vec_i64", "vec_f64", "vec_str", "map_i64", "string", "arena",
    "tape", "mutex_i64", "channel_i64",
}

COPY_HANDLE_KINDS = {"tape", "mutex_i64", "channel_i64"}


def is_droppable_type(
    ty: Ty,
    structs: Dict[str, HIRStruct],
    custom_drop_structs: Optional[Set[str]] = None,
    _seen: Optional[Set[str]] = None,
    tagged_enums: Optional[Dict[str, HIREnum]] = None,
) -> bool:
    if ty.kind in DROPPABLE_BUILTIN_KINDS:
        return True
    if ty.kind == "struct" and ty.name:
        if custom_drop_structs and ty.name in custom_drop_structs:
            return True
        if ty.name in structs:
            seen = set(_seen) if _seen else set()
            if ty.name in seen:
                return False
            seen.add(ty.name)
            return any(is_droppable_type(fty, structs, custom_drop_structs, seen, tagged_enums) for _, fty in structs[ty.name].fields)
    if ty.kind == "enum" and ty.name and tagged_enums and ty.name in tagged_enums:
        seen = set(_seen) if _seen else set()
        ekey = f"enum:{ty.name}"
        if ekey in seen:
            return False
        seen.add(ekey)
        hen = tagged_enums[ty.name]
        return any(
            is_droppable_type(pty, structs, custom_drop_structs, seen, tagged_enums)
            for _, _, ptys in hen.variants
            for pty in ptys
        )
    return False


# ── MIR Data Structures ────────────────────────────────────────────────

@dataclass
class MIRLocal:
    name: str
    ty: Ty
    is_mut: bool
    moved: bool = False
    immut_borrows: int = 0
    mut_borrowed: bool = False



# ── True Basic-Block CFG MIR (v3.3.0) ──────────────────────────────────

@dataclass(frozen=True)
class Place:
    local: str
    projections: Tuple[str, ...] = ()


@dataclass(frozen=True)
class Operand:
    kind: str  # "copy" | "move" | "const"
    value: object
    ty: Ty = TY_I64


@dataclass
class Rvalue:
    kind: str  # "use" | "binary" | "unary" | "call" | "aggregate" | "cast"
    operands: List[Operand] = field(default_factory=list)
    op: str = ""


@dataclass
class MIRInstr:
    kind: str  # "assign" | "eval" | "drop" | "nop"
    place: Optional[Place] = None
    rvalue: Optional[Rvalue] = None


@dataclass
class Terminator:
    kind: str  # "goto" | "branch" | "switch_int" | "return" | "unreachable"
    target: Optional[int] = None
    cond: Optional[Operand] = None
    then_bb: Optional[int] = None
    else_bb: Optional[int] = None
    switch_targets: List[Tuple[int, int]] = field(default_factory=list)
    otherwise: Optional[int] = None
    ret_val: Optional[Operand] = None


@dataclass
class BasicBlock:
    id: int
    stmts: List[MIRInstr] = field(default_factory=list)
    terminator: Terminator = field(default_factory=lambda: Terminator(kind="unreachable"))


@dataclass
class CFG:
    entry: int = 0
    blocks: Dict[int, BasicBlock] = field(default_factory=dict)

    def successors(self, bb_id: int) -> List[int]:
        bb = self.blocks.get(bb_id)
        if bb is None:
            return []
        t = bb.terminator
        if t.kind == "goto" and t.target is not None:
            return [t.target]
        if t.kind == "branch":
            out = []
            if t.then_bb is not None:
                out.append(t.then_bb)
            if t.else_bb is not None:
                out.append(t.else_bb)
            return out
        if t.kind == "switch_int":
            out = [tgt for _, tgt in t.switch_targets]
            if t.otherwise is not None:
                out.append(t.otherwise)
            return out
        return []

    def reachable_blocks(self) -> Set[int]:
        seen: Set[int] = set()
        stack = [self.entry] if self.entry in self.blocks else []
        while stack:
            cur = stack.pop()
            if cur in seen:
                continue
            seen.add(cur)
            for nxt in self.successors(cur):
                if nxt not in seen and nxt in self.blocks:
                    stack.append(nxt)
        return seen

    def dead_blocks(self) -> Set[int]:
        return set(self.blocks.keys()) - self.reachable_blocks()

    def verify(self) -> List[str]:
        errors: List[str] = []
        if self.entry not in self.blocks:
            errors.append("CFG missing entry block 0")
            return errors
        for bid, bb in self.blocks.items():
            for succ in self.successors(bid):
                if succ not in self.blocks:
                    errors.append(f"BasicBlock bb{bid} branches to missing target bb{succ}")
        return errors


class _CFGBuilder:
    def __init__(self, fn: MIRFunction) -> None:
        self.fn = fn
        self.blocks: Dict[int, BasicBlock] = {}
        self._next_id = 0
        self.cur_bb = self._new_bb()
        self.loop_stack: List[Tuple[int, int]] = []  # (continue_bb, break_bb)

    def _new_bb(self) -> int:
        bid = self._next_id
        self._next_id += 1
        self.blocks[bid] = BasicBlock(id=bid)
        return bid

    def _is_terminated(self, bid: int) -> bool:
        return self.blocks[bid].terminator.kind != "unreachable"

    def _expr_op(self, expr: Optional[Expr]) -> Operand:
        if expr is None:
            return Operand("const", None, TY_I64)
        ty = self.fn.expr_types.get(id(expr), TY_I64)
        if isinstance(expr, IntLit):
            return Operand("const", expr.value, ty)
        if isinstance(expr, FloatLit):
            return Operand("const", expr.value, ty)
        if isinstance(expr, BoolLit):
            return Operand("const", expr.value, ty)
        if isinstance(expr, IdentExpr):
            return Operand("copy" if ty.is_copy() else "move", Place(expr.name), ty)
        return Operand("copy", type(expr).__name__, ty)

    def _emit_stmts(self, stmts: List[Stmt]) -> None:
        for s in stmts:
            if self._is_terminated(self.cur_bb):
                # Dead statements after terminator go into an unreachable block
                self.cur_bb = self._new_bb()
            bb = self.blocks[self.cur_bb]
            if isinstance(s, LetStmt):
                bb.stmts.append(MIRInstr("assign", Place(s.name), Rvalue("use", [self._expr_op(s.value)])))
            elif isinstance(s, LetTupleStmt):
                op = self._expr_op(s.value)
                for nm in s.names:
                    bb.stmts.append(MIRInstr("assign", Place(nm), Rvalue("use", [op])))
            elif isinstance(s, AssignStmt):
                root = _root_ident(s.target)
                pl = Place(root.name) if root else Place("_")
                bb.stmts.append(MIRInstr("assign", pl, Rvalue("use", [self._expr_op(s.value)], op=s.op)))
            elif isinstance(s, ExprStmt):
                bb.stmts.append(MIRInstr("eval", None, Rvalue("use", [self._expr_op(s.expr)])))
            elif isinstance(s, ReturnStmt):
                bb.terminator = Terminator(kind="return", ret_val=self._expr_op(s.value) if s.value else None)
            elif isinstance(s, BreakStmt):
                if self.loop_stack:
                    bb.terminator = Terminator(kind="goto", target=self.loop_stack[-1][1])
            elif isinstance(s, ContinueStmt):
                if self.loop_stack:
                    bb.terminator = Terminator(kind="goto", target=self.loop_stack[-1][0])
            elif isinstance(s, IfStmt):
                then_bb = self._new_bb()
                else_bb = self._new_bb()
                merge_bb = self._new_bb()
                bb.terminator = Terminator(kind="branch", cond=self._expr_op(s.cond), then_bb=then_bb, else_bb=else_bb)
                self.cur_bb = then_bb
                self._emit_stmts(s.then_body)
                if not self._is_terminated(self.cur_bb):
                    self.blocks[self.cur_bb].terminator = Terminator(kind="goto", target=merge_bb)
                self.cur_bb = else_bb
                self._emit_stmts(s.else_body)
                if not self._is_terminated(self.cur_bb):
                    self.blocks[self.cur_bb].terminator = Terminator(kind="goto", target=merge_bb)
                self.cur_bb = merge_bb
            elif isinstance(s, WhileStmt):
                cond_bb = self._new_bb()
                body_bb = self._new_bb()
                exit_bb = self._new_bb()
                bb.terminator = Terminator(kind="goto", target=cond_bb)
                self.blocks[cond_bb].terminator = Terminator(kind="branch", cond=self._expr_op(s.cond), then_bb=body_bb, else_bb=exit_bb)
                self.loop_stack.append((cond_bb, exit_bb))
                self.cur_bb = body_bb
                self._emit_stmts(s.body)
                self.loop_stack.pop()
                if not self._is_terminated(self.cur_bb):
                    self.blocks[self.cur_bb].terminator = Terminator(kind="goto", target=cond_bb)
                self.cur_bb = exit_bb
            elif isinstance(s, ForStmt):
                cond_bb = self._new_bb()
                body_bb = self._new_bb()
                exit_bb = self._new_bb()
                bb.stmts.append(MIRInstr("assign", Place(s.var_name), Rvalue("use", [self._expr_op(s.start)])))
                bb.terminator = Terminator(kind="goto", target=cond_bb)
                self.blocks[cond_bb].terminator = Terminator(kind="branch", cond=self._expr_op(s.end), then_bb=body_bb, else_bb=exit_bb)
                self.loop_stack.append((cond_bb, exit_bb))
                self.cur_bb = body_bb
                self._emit_stmts(s.body)
                self.loop_stack.pop()
                if not self._is_terminated(self.cur_bb):
                    self.blocks[self.cur_bb].terminator = Terminator(kind="goto", target=cond_bb)
                self.cur_bb = exit_bb
            elif isinstance(s, SpawnStmt):
                bb.stmts.append(MIRInstr("eval", None, Rvalue("call", [], op="spawn")))

    def build(self) -> CFG:
        self._emit_stmts(self.fn.body)
        if not self._is_terminated(self.cur_bb):
            self.blocks[self.cur_bb].terminator = Terminator(kind="return", ret_val=None)
        return CFG(entry=0, blocks=self.blocks)


def build_cfg(fn: MIRFunction) -> CFG:
    return _CFGBuilder(fn).build()


@dataclass
class MIRFunction:
    name: str
    params: List[Tuple[str, Ty, bool]]
    return_type: Ty
    body: List[Stmt]
    locals_map: Dict[str, MIRLocal] = field(default_factory=dict)
    expr_types: Dict[int, Ty] = field(default_factory=dict)
    is_kernel: bool = False
    is_test: bool = False
    is_bench: bool = False
    is_prop: bool = False
    prop_iters: int = 50
    preconditions: List[Tuple[Expr, str]] = field(default_factory=list)
    postconditions: List[Tuple[Expr, str]] = field(default_factory=list)
    is_async: bool = False
    is_extern_export: bool = False
    is_pub: bool = False
    doc: str = ""
    span: Span = field(default_factory=Span)
    cfg: Optional[CFG] = None


@dataclass
class MIRModule:
    filename: str
    uses: List[List[str]]
    externs: List[HIRExternFn]
    structs: Dict[str, HIRStruct]
    functions: List[MIRFunction]
    enums: Dict[str, Dict[str, int]] = field(default_factory=dict)
    tagged_enums: Dict[str, HIREnum] = field(default_factory=dict)
    consts: Dict[str, Tuple[Ty, Expr]] = field(default_factory=dict)
    pass_stats: Dict[str, int] = field(default_factory=dict)


# ── Ownership, Borrow & Data-Race Checker ──────────────────────────────

class SafetyChecker:
    """
    Static ownership, borrowing, and concurrency data-race verifier.
    Checks:
      - E0401: Use of moved value (for non-Copy owned types like Tensor, Vec, Struct, Arena)
      - E0402: Aliasing mutable borrow conflict (&mut with active & or &mut)
      - E0403: Mutation / &mut borrow of immutable binding (including fields, indices, derefs)
      - E0501: Data race — unsynchronized mutable capture in `spawn` block
    """

    MUTATING_METHODS = {"push", "push_str", "pop", "set", "clear", "reset", "insert", "remove", "append", "del"}

    def __init__(self, fn: MIRFunction, structs: Optional[Dict[str, HIRStruct]] = None) -> None:
        self.fn = fn
        self.structs: Dict[str, HIRStruct] = structs or {}
        self.diagnostics: List[Diagnostic] = []
        self.locals: Dict[str, MIRLocal] = {}
        # Track active borrow bindings: borrow_var -> (owner_var, is_mut)
        self.active_borrows: Dict[str, Tuple[str, bool]] = {}
        self.used_borrows: Set[str] = set()
        self.capturing_closure_locals: Set[str] = set()

    def _err(self, code: str, msg: str, span: Span, hint: Optional[str] = None) -> None:
        self.diagnostics.append(Diagnostic(code, "error", msg, span, hint))

    def _clone_locals(self) -> Dict[str, MIRLocal]:
        return {
            k: MIRLocal(v.name, v.ty, v.is_mut, v.moved, v.immut_borrows, v.mut_borrowed)
            for k, v in self.locals.items()
        }

    def _release_scope_borrows(self, outer_borrow_names: Set[str]) -> None:
        """Expire lexical borrows introduced inside a nested scope."""
        expired = [b for b in self.active_borrows if b not in outer_borrow_names]
        for b in expired:
            owner, is_mut = self.active_borrows.pop(b)
            self.used_borrows.discard(b)
            loc = self.locals.get(owner)
            if loc is not None:
                if is_mut:
                    loc.mut_borrowed = False
                else:
                    loc.immut_borrows = max(0, loc.immut_borrows - 1)

    def check(self) -> List[Diagnostic]:
        self.captured_vars: Set[str] = set()
        for cname, cty in getattr(self.fn, "_captures", []):
            self.locals[cname] = MIRLocal(name=cname, ty=cty, is_mut=False)
            self.captured_vars.add(cname)
        for pname, pty, pmut in self.fn.params:
            self.locals[pname] = MIRLocal(name=pname, ty=pty, is_mut=pmut)
        self._check_stmts(self.fn.body, in_spawn=False, outer_vars=set())
        self.fn.locals_map = dict(self.locals)
        return self.diagnostics

    def _expire_unused_borrows(self, future_uses: Set[str]) -> None:
        """Non-Lexical Lifetimes (NLL): expire active borrows after their last use."""
        expired = [
            b for b in list(self.active_borrows.keys())
            if b in self.used_borrows and b not in future_uses
        ]
        for b in expired:
            owner, is_mut = self.active_borrows.pop(b)
            self.used_borrows.discard(b)
            loc = self.locals.get(owner)
            if loc is not None:
                if is_mut:
                    loc.mut_borrowed = False
                else:
                    loc.immut_borrows = max(0, loc.immut_borrows - 1)

    def _check_stmts(
        self,
        stmts: List[Stmt],
        in_spawn: bool,
        outer_vars: Set[str],
        future_uses: Optional[Set[str]] = None,
    ) -> None:
        # Precompute suffix identifier sets for NLL last-use borrow expiry
        n = len(stmts)
        stmt_idents: List[Set[str]] = []
        for s in stmts:
            ids: Set[str] = set()
            _collect_stmt_idents(s, ids)
            stmt_idents.append(ids)
        suffix_uses: List[Set[str]] = [set(future_uses) if future_uses else set() for _ in range(n + 1)]
        for i in range(n - 1, -1, -1):
            suffix_uses[i] = suffix_uses[i + 1] | stmt_idents[i]

        for i, stmt in enumerate(stmts):
            # Expire any borrow whose last use was strictly before statement `i`
            self._expire_unused_borrows(suffix_uses[i])
            self._check_stmt(stmt, in_spawn, outer_vars, future_uses=suffix_uses[i + 1])
            for used_id in stmt_idents[i]:
                if used_id in self.active_borrows:
                    self.used_borrows.add(used_id)

    def _check_stmt(self, stmt: Stmt, in_spawn: bool, outer_vars: Set[str], future_uses: Optional[Set[str]] = None) -> None:
        if isinstance(stmt, LetTupleStmt):
            self._check_expr(stmt.value, in_spawn, outer_vars, is_move_context=True)
            vty = self.fn.expr_types.get(id(stmt.value), TY_I64)
            if vty.kind == "struct" and vty.name in self.structs:
                for nm, (_, fty) in zip(stmt.names, self.structs[vty.name].fields):
                    self.locals[nm] = MIRLocal(name=nm, ty=fty, is_mut=stmt.is_mut)
            else:
                for nm in stmt.names:
                    self.locals[nm] = MIRLocal(name=nm, ty=TY_I64, is_mut=stmt.is_mut)
            return

        if isinstance(stmt, LetStmt):
            if stmt.value is not None:
                self._check_expr(stmt.value, in_spawn, outer_vars, is_move_context=True)
                vty = self.fn.expr_types.get(id(stmt.value), TY_I64)
            else:
                vty = TY_I64
            self.locals[stmt.name] = MIRLocal(name=stmt.name, ty=vty, is_mut=stmt.is_mut)
            # Track named borrows: let r = &x; or let r = &mut x;
            if isinstance(stmt.value, UnaryExpr) and stmt.value.op in ("&", "&mut"):
                root = _root_ident(stmt.value.operand)
                if root is not None:
                    self.active_borrows[stmt.name] = (root.name, stmt.value.op == "&mut")
            if isinstance(stmt.value, ClosureExpr) and getattr(stmt.value, "_captures", []):
                self.capturing_closure_locals.add(stmt.name)
            elif isinstance(stmt.value, IdentExpr) and stmt.value.name in self.capturing_closure_locals:
                self.capturing_closure_locals.add(stmt.name)
            return

        if isinstance(stmt, AssignStmt):
            self._check_expr(stmt.value, in_spawn, outer_vars, is_move_context=True)
            root = _root_ident(stmt.target)
            is_deref_mut = isinstance(stmt.target, UnaryExpr) and stmt.target.op == "*"
            if root is not None:
                name = root.name
                loc = self.locals.get(name)
                if loc is not None:
                    # Compound assignment reads the target first — reject if moved!
                    if stmt.op != "=" and loc.moved:
                        self._err(
                            "E0401",
                            f"Use of moved value '{name}' in compound assignment '{stmt.op}'",
                            stmt.span,
                            hint="Reassign with `=` before reading or mutating",
                        )
                    # Determine mutability: if target is *ptr, require ptr's inner ref/ptr to be mutable;
                    # if target is x.f or x[i] on a &mut T ref, allow mutation; otherwise require loc.is_mut.
                    allows_mut = loc.is_mut
                    if is_deref_mut and loc.ty.kind in ("ref", "ptr"):
                        allows_mut = loc.ty.mutable
                    elif isinstance(stmt.target, (FieldAccessExpr, IndexExpr)) and loc.ty.kind in ("ref", "ptr"):
                        allows_mut = loc.ty.mutable
                    if not allows_mut:
                        if name in getattr(self, "captured_vars", set()):
                            self._err(
                                "E0403",
                                f"Cannot assign to captured variable '{name}' inside closure",
                                stmt.span,
                                hint="Capturing closures take immutable Copy snapshots and cannot mutate outer bindings",
                            )
                        else:
                            self._err(
                                "E0403",
                                f"Cannot assign to immutable variable '{name}'",
                                stmt.span,
                                hint=f"Declare with `let mut {name}` to allow mutation",
                            )
                    if in_spawn and name in outer_vars:
                        self._err(
                            "E0501",
                            f"Data race detected: cannot mutate outer variable '{name}' inside `spawn` block without synchronization",
                            stmt.span,
                            hint="Wrap shared mutable state in `MutexI64` (mutex_i64_new / mutex_i64_add)",
                        )
                    if loc.immut_borrows > 0 or loc.mut_borrowed:
                        self._err(
                            "E0402",
                            f"Cannot assign to '{name}' while it is borrowed",
                            stmt.span,
                        )
                    # Full reassignment to bare variable restores ownership if previously moved
                    if isinstance(stmt.target, IdentExpr) and stmt.op == "=":
                        loc.moved = False
                # Also check index expressions on target (e.g. arr[idx] = val)
                if isinstance(stmt.target, IndexExpr):
                    self._check_expr(stmt.target.index, in_spawn, outer_vars, is_move_context=False)
            else:
                self._check_expr(stmt.target, in_spawn, outer_vars, is_move_context=False)
            return

        if isinstance(stmt, ReturnStmt):
            if stmt.value is not None:
                self._check_expr(stmt.value, in_spawn, outer_vars, is_move_context=True)
                if (isinstance(stmt.value, ClosureExpr) and getattr(stmt.value, "_captures", [])) or (
                    isinstance(stmt.value, IdentExpr) and stmt.value.name in self.capturing_closure_locals
                ):
                    self._err(
                        "E0603",
                        "Capturing closure cannot escape defining function scope via return",
                        stmt.span,
                        hint="Pass capturing closures down to callees (e.g. vec_map/apply) or return a non-capturing closure",
                    )
            return

        if isinstance(stmt, ExprStmt):
            self._check_expr(stmt.expr, in_spawn, outer_vars, is_move_context=False)
            return

        if isinstance(stmt, IfStmt):
            self._check_expr(stmt.cond, in_spawn, outer_vars, is_move_context=False)
            outer_names = set(self.locals.keys())
            outer_borrows = set(self.active_borrows.keys())
            saved = self._clone_locals()
            self._check_stmts(stmt.then_body, in_spawn, outer_vars, future_uses=future_uses)
            then_moved = {k for k, v in self.locals.items() if k in outer_names and v.moved}
            self._release_scope_borrows(outer_borrows)

            self.locals = saved
            self._check_stmts(stmt.else_body, in_spawn, outer_vars, future_uses=future_uses)
            else_moved = {k for k, v in self.locals.items() if k in outer_names and v.moved}
            self._release_scope_borrows(outer_borrows)

            # Remove else-branch-only locals so they do not leak into outer scope
            self.locals = {k: v for k, v in self.locals.items() if k in outer_names}
            for k in (then_moved | else_moved):
                if k in self.locals:
                    self.locals[k].moved = True
            return

        if isinstance(stmt, WhileStmt):
            self._check_expr(stmt.cond, in_spawn, outer_vars, is_move_context=False)
            outer_names = set(self.locals.keys())
            outer_borrows = set(self.active_borrows.keys())
            pre_moved = {k for k, v in self.locals.items() if v.moved}
            # Run body once, then verify loop-carried moves (iteration 2 check)
            self._check_stmts(stmt.body, in_spawn, outer_vars)
            self._release_scope_borrows(outer_borrows)
            newly_moved = {k for k, v in self.locals.items() if k in outer_names and v.moved and k not in pre_moved}
            if newly_moved:
                # Re-checking body detects use-after-move on the second loop iteration
                saved_diags_len = len(self.diagnostics)
                self._check_stmts(stmt.body, in_spawn, outer_vars)
                self._release_scope_borrows(outer_borrows)
                # Deduplicate identical errors at the same span
                seen_keys = set()
                deduped = []
                for d in self.diagnostics:
                    dk = (d.code, d.message, d.span.line, d.span.col)
                    if dk not in seen_keys:
                        seen_keys.add(dk)
                        deduped.append(d)
                self.diagnostics = deduped
            self.locals = {k: v for k, v in self.locals.items() if k in outer_names}
            return

        if isinstance(stmt, ForStmt):
            self._check_expr(stmt.start, in_spawn, outer_vars, is_move_context=False)
            self._check_expr(stmt.end, in_spawn, outer_vars, is_move_context=False)
            outer_names = set(self.locals.keys())
            outer_borrows = set(self.active_borrows.keys())
            shadowed_prev = self.locals.get(stmt.var_name)
            pre_moved = {k for k, v in self.locals.items() if v.moved}
            self.locals[stmt.var_name] = MIRLocal(name=stmt.var_name, ty=TY_I64, is_mut=False)
            self._check_stmts(stmt.body, in_spawn, outer_vars)
            self._release_scope_borrows(outer_borrows)
            newly_moved = {k for k, v in self.locals.items() if k in outer_names and v.moved and k not in pre_moved}
            if newly_moved:
                self._check_stmts(stmt.body, in_spawn, outer_vars)
                self._release_scope_borrows(outer_borrows)
                seen_keys = set()
                deduped = []
                for d in self.diagnostics:
                    dk = (d.code, d.message, d.span.line, d.span.col)
                    if dk not in seen_keys:
                        seen_keys.add(dk)
                        deduped.append(d)
                self.diagnostics = deduped
            # Restore outer scope & any shadowed variable
            self.locals = {k: v for k, v in self.locals.items() if k in outer_names}
            if shadowed_prev is not None:
                self.locals[stmt.var_name] = shadowed_prev
            return

        if isinstance(stmt, SpawnStmt):
            captured_outer = set(self.locals.keys())
            outer_borrows = set(self.active_borrows.keys())
            # Send/Sync check on captured outer variables
            body_refs: Set[str] = set()
            for bs in stmt.body:
                _collect_stmt_idents(bs, body_refs)
            for ref_name in sorted(body_refs & captured_outer):
                loc = self.locals.get(ref_name)
                if loc is not None and not loc.ty.is_send(self.structs):
                    self._err(
                        "E0501",
                        f"Thread safety error: variable '{ref_name}' of type '{loc.ty}' is not Send and cannot be captured in `spawn` block",
                        stmt.span,
                        hint="Use Send/Sync types such as scalars, immutable value structs, MutexI64, or ChannelI64",
                    )
            self._check_stmts(stmt.body, in_spawn=True, outer_vars=captured_outer)
            self._release_scope_borrows(outer_borrows)
            self.locals = {k: v for k, v in self.locals.items() if k in captured_outer}
            return

    def _check_expr(self, expr: Expr, in_spawn: bool, outer_vars: Set[str], is_move_context: bool) -> None:
        if isinstance(expr, ClosureExpr):
            def _capturable(t: Ty, seen: Set[str]) -> bool:
                if t.kind == "ref":
                    return not t.mutable
                if t.is_copy() or t.kind == "enum":
                    return True
                if t.kind == "struct" and t.name in self.structs and t.name not in seen:
                    seen.add(t.name)
                    return all(_capturable(ft, seen) for _, ft in self.structs[t.name].fields)
                return False
            for cname, cty in getattr(expr, "_captures", []):
                loc = self.locals.get(cname)
                if loc is not None and loc.moved:
                    self._err(
                        "E0401",
                        f"Cannot capture moved value '{cname}' in closure",
                        expr.span,
                        hint="Clone or keep value live before capturing",
                    )
                    continue
                if (cty.kind == "ref" and cty.mutable) or (loc is not None and loc.mut_borrowed):
                    self._err(
                        "E0402",
                        f"Cannot capture mutable borrow '{cname}' in closure",
                        expr.span,
                        hint="Capture an immutable scalar or value copy instead of `&mut`",
                    )
                    continue
                if not _capturable(cty, set()):
                    self._err(
                        "E0603",
                        f"Cannot capture non-Copy heap resource '{cname}' of type '{cty}' in closure",
                        expr.span,
                        hint="Closures capture scalars and Copy/value structs by value",
                    )
            return

        if isinstance(expr, IdentExpr):
            loc = self.locals.get(expr.name)
            if loc is None:
                return
            if loc.moved:
                self._err(
                    "E0401",
                    f"Use of moved value '{expr.name}' (type {loc.ty})",
                    expr.span,
                    hint="Borrow with `&` or explicitly call `.clone()` before moving",
                )
                return
            if is_move_context and not loc.ty.is_copy():
                loc.moved = True
            return

        if isinstance(expr, UnaryExpr):
            if expr.op in ("&", "&mut"):
                root = _root_ident(expr.operand)
                if root is not None:
                    name = root.name
                    loc = self.locals.get(name)
                    if loc is not None:
                        if loc.moved:
                            self._err("E0401", f"Cannot borrow moved value '{name}'", expr.span)
                            return
                        if expr.op == "&mut":
                            if not loc.is_mut:
                                if name in getattr(self, "captured_vars", set()):
                                    self._err(
                                        "E0403",
                                        f"Cannot mutably borrow captured variable '{name}' inside closure",
                                        expr.span,
                                        hint="Capturing closures take immutable Copy snapshots and cannot mutate outer bindings",
                                    )
                                else:
                                    self._err(
                                        "E0403",
                                        f"Cannot borrow immutable variable '{name}' as mutable",
                                        expr.span,
                                        hint=f"Declare with `let mut {name}`",
                                    )
                            if in_spawn and name in outer_vars:
                                self._err(
                                    "E0501",
                                    f"Data race detected: cannot mutably borrow outer variable '{name}' inside `spawn` block",
                                    expr.span,
                                )
                            if loc.mut_borrowed or loc.immut_borrows > 0:
                                self._err(
                                    "E0402",
                                    f"Cannot borrow '{name}' as mutable because it is already borrowed",
                                    expr.span,
                                    hint="Only one `&mut` borrow OR multiple `&` borrows may be active at a time",
                                )
                            loc.mut_borrowed = True
                        else:
                            if loc.mut_borrowed:
                                self._err(
                                    "E0402",
                                    f"Cannot borrow '{name}' as immutable because it is also borrowed as mutable",
                                    expr.span,
                                )
                            loc.immut_borrows += 1
                    return
            self._check_expr(expr.operand, in_spawn, outer_vars, is_move_context=False)
            return

        if isinstance(expr, BinaryExpr):
            self._check_expr(expr.left, in_spawn, outer_vars, is_move_context=False)
            self._check_expr(expr.right, in_spawn, outer_vars, is_move_context=False)
            return

        if isinstance(expr, CallExpr):
            callee_name = expr.callee.name if isinstance(expr.callee, IdentExpr) else ""
            free_fns = {
                "tensor_free", "tensor_f32_free", "vec_i64_free", "vec_f64_free",
                "vec_str_free", "map_i64_free", "string_free", "arena_free",
            }
            if callee_name in free_fns and expr.args:
                a0 = expr.args[0]
                if isinstance(a0, UnaryExpr) and a0.op in ("&", "&mut"):
                    target_ident = _root_ident(a0.operand)
                else:
                    target_ident = _root_ident(a0)
                if target_ident is not None:
                    loc = self.locals.get(target_ident.name)
                    if loc is not None:
                        if loc.moved:
                            self._err("E0401", f"Double free / use of moved value '{target_ident.name}' (type {loc.ty})", expr.span)
                        else:
                            loc.moved = True
                return
            borrowing_builtins = {
                "tensor_get", "tensor_set", "tensor_add", "tensor_sub", "tensor_mul",
                "tensor_fma", "tensor_fma_relu", "tensor_relu", "tensor_tanh", "tensor_sigmoid",
                "tensor_matmul", "tensor_transpose", "tensor_sum", "tensor_mean",
                "tensor_print", "tensor_clone", "ad_var",
                "print", "println",
                "vec_sum", "vec_min", "vec_max", "vec_map", "vec_filter", "vec_fold",
                "string_len", "string_is_empty", "string_as_str", "string_clone", "string_eq",
            }
            move_args = callee_name not in borrowing_builtins
            for a in expr.args:
                if isinstance(a, UnaryExpr) and a.op in ("&", "&mut"):
                    root = _root_ident(a.operand)
                    loc = self.locals.get(root.name) if root is not None else None
                    self._check_expr(a, in_spawn, outer_vars, is_move_context=False)
                    if loc is not None:
                        if a.op == "&mut":
                            loc.mut_borrowed = False
                        else:
                            loc.immut_borrows = max(0, loc.immut_borrows - 1)
                else:
                    self._check_expr(a, in_spawn, outer_vars, is_move_context=move_args)
            return

        if isinstance(expr, MethodCallExpr):
            self._check_expr(expr.receiver, in_spawn, outer_vars, is_move_context=False)
            if expr.method in self.MUTATING_METHODS and isinstance(expr.receiver, IdentExpr):
                loc = self.locals.get(expr.receiver.name)
                if loc is not None and loc.ty.kind in ("string", "vec_i64", "vec_f64", "vec_str", "map_i64") and not loc.is_mut:
                    self._err(
                        "E0403",
                        f"Cannot call mutating method '.{expr.method}()' on immutable {loc.ty} '{expr.receiver.name}'",
                        expr.span,
                        hint=f"Declare with `let mut {expr.receiver.name}`",
                    )
            if in_spawn and expr.method in self.MUTATING_METHODS:
                root = _root_ident(expr.receiver)
                if root is not None and root.name in outer_vars:
                    self._err(
                        "E0501",
                        f"Data race detected: cannot call mutating method '.{expr.method}()' on outer variable '{root.name}' inside `spawn` block",
                        expr.span,
                    )
            for a in expr.args:
                self._check_expr(a, in_spawn, outer_vars, is_move_context=False)
            return

        if isinstance(expr, FieldAccessExpr):
            self._check_expr(expr.receiver, in_spawn, outer_vars, is_move_context=False)
            return

        if isinstance(expr, IndexExpr):
            self._check_expr(expr.receiver, in_spawn, outer_vars, is_move_context=False)
            self._check_expr(expr.index, in_spawn, outer_vars, is_move_context=False)
            return

        if isinstance(expr, TupleLitExpr):
            for el in expr.elements:
                self._check_expr(el, in_spawn, outer_vars, is_move_context=True)
            return

        if isinstance(expr, TryExpr):
            self._check_expr(expr.expr, in_spawn, outer_vars, is_move_context=True)
            return

        if isinstance(expr, IfExpr):
            self._check_expr(expr.cond, in_spawn, outer_vars, is_move_context=False)
            outer_names = set(self.locals.keys())
            saved = self._clone_locals()
            self._check_stmts(expr.then_stmts, in_spawn, outer_vars)
            if expr.then_expr is not None:
                self._check_expr(expr.then_expr, in_spawn, outer_vars, is_move_context=True)
            then_moved = {k for k, v in self.locals.items() if k in outer_names and v.moved}
            self.locals = saved
            self._check_stmts(expr.else_stmts, in_spawn, outer_vars)
            if expr.else_expr is not None:
                self._check_expr(expr.else_expr, in_spawn, outer_vars, is_move_context=True)
            else_moved = {k for k, v in self.locals.items() if k in outer_names and v.moved}
            self.locals = {k: v for k, v in self.locals.items() if k in outer_names}
            for k in (then_moved | else_moved):
                if k in self.locals:
                    self.locals[k].moved = True
            return

        if isinstance(expr, MatchExpr):
            self._check_expr(expr.scrutinee, in_spawn, outer_vars, is_move_context=False)
            outer_names = set(self.locals.keys())
            saved = self._clone_locals()
            all_moved: Set[str] = set()
            for arm in expr.arms:
                self.locals = {
                    k: MIRLocal(v.name, v.ty, v.is_mut, v.moved, v.immut_borrows, v.mut_borrowed)
                    for k, v in saved.items()
                }
                ptys = getattr(arm.pattern, "_payload_types", [])
                for bname, bty in zip(arm.pattern.bindings, ptys):
                    if bname != "_":
                        self.locals[bname] = MIRLocal(name=bname, ty=bty, is_mut=False)
                self._check_stmts(arm.body_stmts, in_spawn, outer_vars)
                if arm.body_expr is not None:
                    self._check_expr(arm.body_expr, in_spawn, outer_vars, is_move_context=True)
                all_moved |= {k for k, v in self.locals.items() if k in outer_names and v.moved}
            self.locals = {k: v for k, v in saved.items() if k in outer_names}
            for k in all_moved:
                if k in self.locals:
                    self.locals[k].moved = True
            return

        if isinstance(expr, StructLitExpr):
            for _, fexpr in expr.fields:
                self._check_expr(fexpr, in_spawn, outer_vars, is_move_context=True)
            return

        if isinstance(expr, ArrayLitExpr):
            for elem in expr.elements:
                self._check_expr(elem, in_spawn, outer_vars, is_move_context=True)
            return

        if isinstance(expr, CastExpr):
            self._check_expr(expr.expr, in_spawn, outer_vars, is_move_context=False)
            return

        if isinstance(expr, AwaitExpr):
            self._check_expr(expr.expr, in_spawn, outer_vars, is_move_context=False)
            return

        if isinstance(expr, LaunchExpr):
            self._check_expr(expr.grid_dim, in_spawn, outer_vars, is_move_context=False)
            self._check_expr(expr.block_dim, in_spawn, outer_vars, is_move_context=False)
            for a in expr.args:
                self._check_expr(a, in_spawn, outer_vars, is_move_context=False)
            return

        if isinstance(expr, FStringExpr):
            for part in expr.parts:
                if not isinstance(part, str):
                    self._check_expr(part, in_spawn, outer_vars, is_move_context=False)
            return


# ── Built-in MIR Optimization Passes ───────────────────────────────────

class ConstantFoldingPass(CompilerPass):
    """Folds constant arithmetic, boolean, and comparison expressions with exact C11 semantics."""
    name = "constant-folding"
    description = "Evaluate constant integer, float, and boolean expressions at compile time"

    def run(self, mir_module: MIRModule) -> MIRModule:
        folded = 0

        for fn in mir_module.functions:
            et = fn.expr_types

            def record(new_node: Expr, old_node: Expr, fallback: Ty) -> Expr:
                et[id(new_node)] = et.get(id(old_node), fallback)
                return new_node

            def fold_expr(e: Expr) -> Expr:
                nonlocal folded
                if isinstance(e, UnaryExpr):
                    op = fold_expr(e.operand)
                    if e.op == "-" and isinstance(op, IntLit) and op.value != INT64_MIN:
                        folded += 1
                        return record(IntLit(value=-op.value, span=e.span), e, TY_I64)
                    if e.op == "-" and isinstance(op, FloatLit):
                        folded += 1
                        return record(FloatLit(value=-op.value, span=e.span), e, TY_F64)
                    if e.op == "!" and isinstance(op, BoolLit):
                        folded += 1
                        return record(BoolLit(value=not op.value, span=e.span), e, TY_BOOL)
                    e.operand = op
                    return e
                if isinstance(e, BinaryExpr):
                    l = fold_expr(e.left)
                    r = fold_expr(e.right)
                    if isinstance(l, IntLit) and isinstance(r, IntLit):
                        if e.op == "+":
                            v = l.value + r.value
                            if INT64_MIN <= v <= INT64_MAX:
                                folded += 1; return record(IntLit(value=v, span=e.span), e, TY_I64)
                        if e.op == "-":
                            v = l.value - r.value
                            if INT64_MIN <= v <= INT64_MAX:
                                folded += 1; return record(IntLit(value=v, span=e.span), e, TY_I64)
                        if e.op == "*":
                            v = l.value * r.value
                            if INT64_MIN <= v <= INT64_MAX:
                                folded += 1; return record(IntLit(value=v, span=e.span), e, TY_I64)
                        if e.op == "/":
                            q = _c_trunc_div(l.value, r.value)
                            if q is not None:
                                folded += 1; return record(IntLit(value=q, span=e.span), e, TY_I64)
                        if e.op == "%":
                            rem = _c_trunc_mod(l.value, r.value)
                            if rem is not None:
                                folded += 1; return record(IntLit(value=rem, span=e.span), e, TY_I64)
                        if e.op == "==": folded += 1; return record(BoolLit(value=l.value == r.value, span=e.span), e, TY_BOOL)
                        if e.op == "!=": folded += 1; return record(BoolLit(value=l.value != r.value, span=e.span), e, TY_BOOL)
                        if e.op == "<":  folded += 1; return record(BoolLit(value=l.value < r.value, span=e.span), e, TY_BOOL)
                        if e.op == "<=": folded += 1; return record(BoolLit(value=l.value <= r.value, span=e.span), e, TY_BOOL)
                        if e.op == ">":  folded += 1; return record(BoolLit(value=l.value > r.value, span=e.span), e, TY_BOOL)
                        if e.op == ">=": folded += 1; return record(BoolLit(value=l.value >= r.value, span=e.span), e, TY_BOOL)
                    if isinstance(l, FloatLit) and isinstance(r, FloatLit):
                        if e.op == "+": folded += 1; return record(FloatLit(value=l.value + r.value, span=e.span), e, TY_F64)
                        if e.op == "-": folded += 1; return record(FloatLit(value=l.value - r.value, span=e.span), e, TY_F64)
                        if e.op == "*": folded += 1; return record(FloatLit(value=l.value * r.value, span=e.span), e, TY_F64)
                        if e.op == "/" and r.value != 0.0: folded += 1; return record(FloatLit(value=l.value / r.value, span=e.span), e, TY_F64)
                        if e.op == "==": folded += 1; return record(BoolLit(value=l.value == r.value, span=e.span), e, TY_BOOL)
                        if e.op == "!=": folded += 1; return record(BoolLit(value=l.value != r.value, span=e.span), e, TY_BOOL)
                        if e.op == "<":  folded += 1; return record(BoolLit(value=l.value < r.value, span=e.span), e, TY_BOOL)
                        if e.op == "<=": folded += 1; return record(BoolLit(value=l.value <= r.value, span=e.span), e, TY_BOOL)
                        if e.op == ">":  folded += 1; return record(BoolLit(value=l.value > r.value, span=e.span), e, TY_BOOL)
                        if e.op == ">=": folded += 1; return record(BoolLit(value=l.value >= r.value, span=e.span), e, TY_BOOL)
                    if isinstance(l, BoolLit) and isinstance(r, BoolLit):
                        if e.op == "&&": folded += 1; return record(BoolLit(value=(l.value and r.value), span=e.span), e, TY_BOOL)
                        if e.op == "||": folded += 1; return record(BoolLit(value=(l.value or r.value), span=e.span), e, TY_BOOL)
                        if e.op == "==": folded += 1; return record(BoolLit(value=(l.value == r.value), span=e.span), e, TY_BOOL)
                        if e.op == "!=": folded += 1; return record(BoolLit(value=(l.value != r.value), span=e.span), e, TY_BOOL)
                    e.left = l
                    e.right = r
                    return e
                if isinstance(e, CallExpr):
                    e.args = [fold_expr(a) for a in e.args]
                elif isinstance(e, MethodCallExpr):
                    e.receiver = fold_expr(e.receiver)
                    e.args = [fold_expr(a) for a in e.args]
                elif isinstance(e, StructLitExpr):
                    e.fields = [(k, fold_expr(v)) for k, v in e.fields]
                elif isinstance(e, ArrayLitExpr):
                    e.elements = [fold_expr(el) for el in e.elements]
                elif isinstance(e, IndexExpr):
                    e.receiver = fold_expr(e.receiver)
                    e.index = fold_expr(e.index)
                elif isinstance(e, FieldAccessExpr):
                    e.receiver = fold_expr(e.receiver)
                elif isinstance(e, CastExpr):
                    e.expr = fold_expr(e.expr)
                elif isinstance(e, AwaitExpr):
                    e.expr = fold_expr(e.expr)
                elif isinstance(e, LaunchExpr):
                    e.grid_dim = fold_expr(e.grid_dim)
                    e.block_dim = fold_expr(e.block_dim)
                    e.args = [fold_expr(a) for a in e.args]
                elif isinstance(e, FStringExpr):
                    e.parts = [part if isinstance(part, str) else fold_expr(part) for part in e.parts]
                return e

            def fold_stmts(stmts: List[Stmt]) -> List[Stmt]:
                for s in stmts:
                    if isinstance(s, LetStmt) and s.value:
                        s.value = fold_expr(s.value)
                    elif isinstance(s, AssignStmt):
                        s.target = fold_expr(s.target)
                        s.value = fold_expr(s.value)
                    elif isinstance(s, ReturnStmt) and s.value:
                        s.value = fold_expr(s.value)
                    elif isinstance(s, ExprStmt):
                        s.expr = fold_expr(s.expr)
                    elif isinstance(s, IfStmt):
                        s.cond = fold_expr(s.cond)
                        s.then_body = fold_stmts(s.then_body)
                        s.else_body = fold_stmts(s.else_body)
                    elif isinstance(s, WhileStmt):
                        s.cond = fold_expr(s.cond)
                        s.body = fold_stmts(s.body)
                    elif isinstance(s, ForStmt):
                        s.start = fold_expr(s.start)
                        s.end = fold_expr(s.end)
                        s.body = fold_stmts(s.body)
                    elif isinstance(s, SpawnStmt):
                        s.body = fold_stmts(s.body)
                return stmts

            fn.body = fold_stmts(fn.body)
        mir_module.pass_stats[self.name] = folded
        return mir_module


class AlgebraicSimplificationPass(CompilerPass):
    """Eliminates pure algebraic identities: x + 0 -> x, x * 1 -> x, x - 0 -> x, pure(x) * 0 -> 0."""
    name = "algebraic-simplification"
    description = "Simplify algebraic identity operations on integers and floats"

    def run(self, mir_module: MIRModule) -> MIRModule:
        simplified = 0

        for fn in mir_module.functions:
            et = fn.expr_types

            def simp_expr(e: Expr) -> Expr:
                nonlocal simplified
                if isinstance(e, BinaryExpr):
                    l = simp_expr(e.left)
                    r = simp_expr(e.right)
                    if e.op == "+" and isinstance(r, IntLit) and r.value == 0:
                        simplified += 1; return l
                    if e.op == "+" and isinstance(l, IntLit) and l.value == 0:
                        simplified += 1; return r
                    if e.op == "-" and isinstance(r, IntLit) and r.value == 0:
                        simplified += 1; return l
                    if e.op == "*" and isinstance(r, IntLit) and r.value == 1:
                        simplified += 1; return l
                    if e.op == "*" and isinstance(l, IntLit) and l.value == 1:
                        simplified += 1; return r
                    if e.op == "*" and isinstance(r, IntLit) and r.value == 0 and _is_pure_expr(l):
                        simplified += 1
                        z = IntLit(value=0, span=e.span)
                        et[id(z)] = et.get(id(e), TY_I64)
                        return z
                    if e.op == "*" and isinstance(l, IntLit) and l.value == 0 and _is_pure_expr(r):
                        simplified += 1
                        z = IntLit(value=0, span=e.span)
                        et[id(z)] = et.get(id(e), TY_I64)
                        return z
                    e.left = l
                    e.right = r
                    return e
                if isinstance(e, UnaryExpr):
                    e.operand = simp_expr(e.operand)
                elif isinstance(e, CallExpr):
                    e.args = [simp_expr(a) for a in e.args]
                elif isinstance(e, MethodCallExpr):
                    e.receiver = simp_expr(e.receiver)
                    e.args = [simp_expr(a) for a in e.args]
                elif isinstance(e, CastExpr):
                    e.expr = simp_expr(e.expr)
                elif isinstance(e, IndexExpr):
                    e.receiver = simp_expr(e.receiver)
                    e.index = simp_expr(e.index)
                elif isinstance(e, StructLitExpr):
                    e.fields = [(k, simp_expr(v)) for k, v in e.fields]
                elif isinstance(e, ArrayLitExpr):
                    e.elements = [simp_expr(el) for el in e.elements]
                elif isinstance(e, FStringExpr):
                    e.parts = [part if isinstance(part, str) else simp_expr(part) for part in e.parts]
                return e

            def simp_stmts(stmts: List[Stmt]) -> List[Stmt]:
                for s in stmts:
                    if isinstance(s, LetStmt) and s.value:
                        s.value = simp_expr(s.value)
                    elif isinstance(s, AssignStmt):
                        s.value = simp_expr(s.value)
                    elif isinstance(s, ReturnStmt) and s.value:
                        s.value = simp_expr(s.value)
                    elif isinstance(s, ExprStmt):
                        s.expr = simp_expr(s.expr)
                    elif isinstance(s, IfStmt):
                        s.cond = simp_expr(s.cond)
                        s.then_body = simp_stmts(s.then_body)
                        s.else_body = simp_stmts(s.else_body)
                    elif isinstance(s, WhileStmt):
                        s.cond = simp_expr(s.cond)
                        s.body = simp_stmts(s.body)
                    elif isinstance(s, ForStmt):
                        s.start = simp_expr(s.start)
                        s.end = simp_expr(s.end)
                        s.body = simp_stmts(s.body)
                    elif isinstance(s, SpawnStmt):
                        s.body = simp_stmts(s.body)
                return stmts

            fn.body = simp_stmts(fn.body)
        mir_module.pass_stats[self.name] = simplified
        return mir_module


class DeadCodeEliminationPass(CompilerPass):
    """Eliminates unreachable statements after return/break/continue and constant if branches while preserving scoping."""
    name = "dead-code-elimination"
    description = "Prune unreachable statements and statically dead branches"

    def run(self, mir_module: MIRModule) -> MIRModule:
        removed = 0

        def dce_stmts(stmts: List[Stmt]) -> List[Stmt]:
            nonlocal removed
            out: List[Stmt] = []
            for idx, s in enumerate(stmts):
                if isinstance(s, IfStmt) and isinstance(s.cond, BoolLit):
                    chosen = dce_stmts(s.then_body if s.cond.value else s.else_body)
                    # Only flatten into enclosing scope if chosen has no LetStmt (preserves C/LLVM block scoping)
                    has_let = any(isinstance(cs, LetStmt) for cs in chosen)
                    if not has_let:
                        removed += 1
                        out.extend(chosen)
                        if chosen and isinstance(chosen[-1], (ReturnStmt, BreakStmt, ContinueStmt)):
                            removed += len(stmts) - idx - 1
                            break
                        continue
                    else:
                        # Keep scoped inside a single-branch IfStmt with empty dead branch
                        removed += 1
                        if s.cond.value:
                            s.then_body = chosen
                            s.else_body = []
                        else:
                            s.cond = BoolLit(value=True, span=s.cond.span)
                            s.then_body = chosen
                            s.else_body = []
                        out.append(s)
                        continue
                if isinstance(s, IfStmt):
                    s.then_body = dce_stmts(s.then_body)
                    s.else_body = dce_stmts(s.else_body)
                elif isinstance(s, WhileStmt):
                    s.body = dce_stmts(s.body)
                elif isinstance(s, ForStmt):
                    s.body = dce_stmts(s.body)
                elif isinstance(s, SpawnStmt):
                    s.body = dce_stmts(s.body)
                out.append(s)
                if isinstance(s, (ReturnStmt, BreakStmt, ContinueStmt)):
                    removed += len(stmts) - idx - 1
                    break
            return out

        for fn in mir_module.functions:
            fn.body = dce_stmts(fn.body)
        mir_module.pass_stats[self.name] = removed
        return mir_module


class TensorFusionPass(CompilerPass):
    """
    Semantically exact tensor op fusion:
      - tensor_add(tensor_mul(a, b), c) -> tensor_fma(a, b, c)  [preserves negative values]
      - tensor_relu(tensor_add(tensor_mul(a, b), c)) -> tensor_fma_relu(a, b, c)
      - tensor_relu(tensor_fma(a, b, c)) -> tensor_fma_relu(a, b, c)
    """
    name = "tensor-fusion"
    description = "Fuse chained elementwise tensor operations while preserving exact math"

    def run(self, mir_module: MIRModule) -> MIRModule:
        fused = 0

        for fn in mir_module.functions:
            et = fn.expr_types

            def fuse_expr(e: Expr) -> Expr:
                nonlocal fused
                if isinstance(e, CallExpr):
                    e.args = [fuse_expr(a) for a in e.args]
                    if isinstance(e.callee, IdentExpr):
                        # tensor_add(tensor_mul(a, b), c) -> tensor_fma(a, b, c)
                        if e.callee.name == "tensor_add" and len(e.args) == 2:
                            lhs = e.args[0]
                            if (
                                isinstance(lhs, CallExpr)
                                and isinstance(lhs.callee, IdentExpr)
                                and lhs.callee.name == "tensor_mul"
                                and len(lhs.args) == 2
                            ):
                                new_call = CallExpr(
                                    callee=IdentExpr(name="tensor_fma", span=e.span),
                                    args=[lhs.args[0], lhs.args[1], e.args[1]],
                                    span=e.span,
                                )
                                if id(e) in et:
                                    et[id(new_call)] = et[id(e)]
                                fused += 1
                                return new_call
                        # tensor_relu(tensor_fma(a, b, c)) -> tensor_fma_relu(a, b, c)
                        if e.callee.name == "tensor_relu" and len(e.args) == 1:
                            inner = e.args[0]
                            if (
                                isinstance(inner, CallExpr)
                                and isinstance(inner.callee, IdentExpr)
                                and inner.callee.name == "tensor_fma"
                                and len(inner.args) == 3
                            ):
                                new_call = CallExpr(
                                    callee=IdentExpr(name="tensor_fma_relu", span=e.span),
                                    args=list(inner.args),
                                    span=e.span,
                                )
                                if id(e) in et:
                                    et[id(new_call)] = et[id(e)]
                                fused += 1
                                return new_call
                elif isinstance(e, MethodCallExpr):
                    e.receiver = fuse_expr(e.receiver)
                    e.args = [fuse_expr(a) for a in e.args]
                    # (tensor_fma(a, b, c)).relu() -> tensor_fma_relu(a, b, c)
                    if e.method == "relu" and not e.args and isinstance(e.receiver, CallExpr):
                        inner = e.receiver
                        if (
                            isinstance(inner.callee, IdentExpr)
                            and inner.callee.name == "tensor_fma"
                            and len(inner.args) == 3
                        ):
                            new_call = CallExpr(
                                callee=IdentExpr(name="tensor_fma_relu", span=e.span),
                                args=list(inner.args),
                                span=e.span,
                            )
                            if id(e) in et:
                                et[id(new_call)] = et[id(e)]
                            fused += 1
                            return new_call
                return e

            def fuse_stmts(stmts: List[Stmt]) -> List[Stmt]:
                for s in stmts:
                    if isinstance(s, LetStmt) and s.value:
                        s.value = fuse_expr(s.value)
                    elif isinstance(s, AssignStmt):
                        s.value = fuse_expr(s.value)
                    elif isinstance(s, ReturnStmt) and s.value:
                        s.value = fuse_expr(s.value)
                    elif isinstance(s, ExprStmt):
                        s.expr = fuse_expr(s.expr)
                    elif isinstance(s, IfStmt):
                        s.then_body = fuse_stmts(s.then_body)
                        s.else_body = fuse_stmts(s.else_body)
                    elif isinstance(s, WhileStmt):
                        s.body = fuse_stmts(s.body)
                    elif isinstance(s, ForStmt):
                        s.body = fuse_stmts(s.body)
                    elif isinstance(s, SpawnStmt):
                        s.body = fuse_stmts(s.body)
                return stmts

            fn.body = fuse_stmts(fn.body)
        mir_module.pass_stats[self.name] = fused
        return mir_module


def default_pass_registry() -> PassRegistry:
    reg = PassRegistry()
    reg.register(ConstantFoldingPass())
    reg.register(AlgebraicSimplificationPass())
    reg.register(DeadCodeEliminationPass())
    reg.register(TensorFusionPass())
    return reg


def lower_to_mir(hir_module: HIRModule, pass_registry: Optional[PassRegistry] = None) -> MIRModule:
    """Lower HIRModule to MIRModule, run ownership/borrow & data-race checks, and run MIR passes."""
    mir_fns: List[MIRFunction] = []
    all_diags: List[Diagnostic] = []

    for hfn in hir_module.functions:
        mfn = MIRFunction(
            name=hfn.name,
            params=hfn.params,
            return_type=hfn.return_type,
            body=hfn.body,
            expr_types=hfn.expr_types,
            is_kernel=hfn.is_kernel,
            is_test=hfn.is_test,
            is_bench=hfn.is_bench,
            is_prop=hfn.is_prop,
            prop_iters=hfn.prop_iters,
            preconditions=hfn.preconditions,
            postconditions=hfn.postconditions,
            is_async=hfn.is_async,
            is_extern_export=hfn.is_extern_export,
            is_pub=hfn.is_pub,
            doc=hfn.doc,
            span=hfn.span,
        )
        mfn._is_closure = getattr(hfn, "_is_closure", False)
        mfn._closure_id = getattr(hfn, "_closure_id", None)
        mfn._captures = getattr(hfn, "_captures", [])
        diags = SafetyChecker(mfn, structs=hir_module.structs).check()
        all_diags.extend(diags)
        mir_fns.append(mfn)

    if all_diags:
        raise CompileError(all_diags)

    mir_mod = MIRModule(
        filename=hir_module.filename,
        uses=hir_module.uses,
        externs=hir_module.externs,
        structs=hir_module.structs,
        functions=mir_fns,
        enums=dict(hir_module.enums),
        tagged_enums=dict(getattr(hir_module, 'tagged_enums', {})),
        consts=dict(hir_module.consts),
    )
    if pass_registry is not None:
        mir_mod = pass_registry.run_all(mir_mod)
    total_blocks = 0
    total_dead = 0
    for fn in mir_mod.functions:
        fn.cfg = build_cfg(fn)
        total_blocks += len(fn.cfg.blocks)
        total_dead += len(fn.cfg.dead_blocks())
    mir_mod.pass_stats["cfg_blocks"] = total_blocks
    mir_mod.pass_stats["cfg_dead_blocks"] = total_dead
    return mir_mod
