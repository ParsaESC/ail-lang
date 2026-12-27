"""AIL v3.3.0 IR-Level Forward-Mode Automatic Differentiation (@diff).

Transforms any `@diff`-annotated scalar `f64` function:
    @diff
    fn f(x: f64) -> f64 { ... }
into exact dual-number derivative functions at compile time:
  - For 1-parameter `f(x: f64) -> f64`: synthesizes `f_grad(x: f64) -> f64`
    (exact df/dx) and `f_d0(x: f64) -> f64`.
  - For N-parameter `f(x0: f64, ..., xk: f64) -> f64`: synthesizes
    `f_d0(...) -> f64`, `f_d1(...) -> f64`, ..., `f_d{N-1}(...) -> f64`
    (exact partial derivatives df/dx_i).

Supported constructs:
  - `+`, `-`, `*`, `/`, unary `-`
  - Built-in elementary math: `sin`, `cos`, `exp`, `log`, `sqrt`, `tanh`, `abs`, `pow`
  - Local bindings (`let` / `let mut`), reassignments (`=`), `if`/`else`, `while`, `for`, `return`
  - All synthesized functions go through full HIR typechecking, MIR CFG/borrow checking,
    and C11/LLVM native codegen — achieving exact machine-precision derivatives with
    zero runtime tape overhead.
"""

from __future__ import annotations

from typing import Dict, List, Optional, Tuple

from .ast_nodes import (
    AssignStmt,
    BinaryExpr,
    CallExpr,
    Expr,
    ExprStmt,
    FloatLit,
    FnDecl,
    ForStmt,
    IdentExpr,
    IfExpr,
    IfStmt,
    IntLit,
    LetStmt,
    NamedType,
    Param,
    ReturnStmt,
    Stmt,
    UnaryExpr,
    WhileStmt,
)


class _DualDiffTransformer:
    """Forward-mode (tangent/dual number) AST transformer for a single partial derivative."""

    def __init__(self, target_param: str, all_params: List[str], span):
        self.target_param = target_param
        self.all_params = set(all_params)
        self.span = span
        self._tmp_id = 0
        # Tracks which variables have an active tangent binding `__ad_d_<name>`
        self.diff_vars: set = set(all_params)

    def _fresh(self, prefix: str) -> str:
        self._tmp_id += 1
        return f"__ad_{prefix}_{self._tmp_id}"

    def _dname(self, name: str) -> str:
        return f"__ad_d_{name}"

    def _f64_ty(self) -> NamedType:
        return NamedType(name="f64", span=self.span)

    def _flit(self, v: float) -> FloatLit:
        return FloatLit(value=v, span=self.span)

    def _id(self, name: str) -> Ident:
        return IdentExpr(name=name, span=self.span)

    def _bin(self, op: str, left: Expr, right: Expr) -> BinaryExpr:
        return BinaryExpr(op=op, left=left, right=right, span=self.span)

    def _un(self, op: str, operand: Expr) -> UnaryExpr:
        return UnaryExpr(op=op, operand=operand, span=self.span)

    def _call(self, name: str, args: List[Expr]) -> CallExpr:
        return CallExpr(callee=self._id(name), args=args, span=self.span)

    def _is_zero(self, e: Expr) -> bool:
        return isinstance(e, FloatLit) and e.value == 0.0

    def _is_one(self, e: Expr) -> bool:
        return isinstance(e, FloatLit) and e.value == 1.0

    def _add(self, a: Expr, b: Expr) -> Expr:
        if self._is_zero(a):
            return b
        if self._is_zero(b):
            return a
        return self._bin("+", a, b)

    def _sub(self, a: Expr, b: Expr) -> Expr:
        if self._is_zero(b):
            return a
        if self._is_zero(a):
            return self._un("-", b)
        return self._bin("-", a, b)

    def _mul(self, a: Expr, b: Expr) -> Expr:
        if self._is_zero(a) or self._is_zero(b):
            return self._flit(0.0)
        if self._is_one(a):
            return b
        if self._is_one(b):
            return a
        return self._bin("*", a, b)

    def _emit_tmp(self, expr: Expr, stmts: List[Stmt], prefix: str = "v") -> Expr:
        if isinstance(expr, (FloatLit, IntLit, IdentExpr)):
            return expr
        name = self._fresh(prefix)
        stmts.append(LetStmt(name=name, is_mut=False, type_expr=self._f64_ty(), value=expr, span=self.span))
        return self._id(name)

    def diff_expr(self, expr: Expr, stmts: List[Stmt]) -> Tuple[Expr, Expr]:
        """Return (primal_expr, tangent_expr), appending any needed temp lets to `stmts`."""
        if isinstance(expr, FloatLit):
            return expr, self._flit(0.0)
        if isinstance(expr, IntLit):
            return expr, self._flit(0.0)
        if isinstance(expr, IdentExpr):
            if expr.name in self.diff_vars:
                return expr, self._id(self._dname(expr.name))
            return expr, self._flit(0.0)
        if isinstance(expr, UnaryExpr):
            v, dv = self.diff_expr(expr.operand, stmts)
            if expr.op == "-":
                return self._un("-", v), self._flit(0.0) if self._is_zero(dv) else self._un("-", dv)
            return UnaryExpr(op=expr.op, operand=v, span=expr.span), self._flit(0.0)
        if isinstance(expr, BinaryExpr):
            va, da = self.diff_expr(expr.left, stmts)
            vb, db = self.diff_expr(expr.right, stmts)
            if expr.op == "+":
                return self._bin("+", va, vb), self._add(da, db)
            if expr.op == "-":
                return self._bin("-", va, vb), self._sub(da, db)
            if expr.op == "*":
                va_t = self._emit_tmp(va, stmts, "a")
                vb_t = self._emit_tmp(vb, stmts, "b")
                # d(a*b) = da*b + a*db
                t1 = self._mul(da, vb_t)
                t2 = self._mul(va_t, db)
                return self._bin("*", va_t, vb_t), self._add(t1, t2)
            if expr.op == "/":
                va_t = self._emit_tmp(va, stmts, "num")
                vb_t = self._emit_tmp(vb, stmts, "den")
                # d(a/b) = (da*b - a*db) / (b*b)
                num_d = self._sub(self._mul(da, vb_t), self._mul(va_t, db))
                if self._is_zero(num_d):
                    return self._bin("/", va_t, vb_t), self._flit(0.0)
                den_sq = self._bin("*", vb_t, vb_t)
                return self._bin("/", va_t, vb_t), self._bin("/", num_d, den_sq)
            # Comparisons / logical ops: primal only, zero tangent
            return self._bin(expr.op, va, vb), self._flit(0.0)
        if isinstance(expr, CallExpr) and isinstance(expr.callee, IdentExpr):
            cname = expr.callee.name
            if len(expr.args) == 1:
                va, da = self.diff_expr(expr.args[0], stmts)
                va_t = self._emit_tmp(va, stmts, "arg")
                da_t = self._emit_tmp(da, stmts, "darg")
                if cname == "sin":
                    return self._call("sin", [va_t]), self._mul(self._call("cos", [va_t]), da_t)
                if cname == "cos":
                    return self._call("cos", [va_t]), self._mul(self._un("-", self._call("sin", [va_t])), da_t)
                if cname == "exp":
                    ev = self._emit_tmp(self._call("exp", [va_t]), stmts, "exp")
                    return ev, self._mul(ev, da_t)
                if cname == "log":
                    return self._call("log", [va_t]), self._bin("/", da_t, va_t)
                if cname == "sqrt":
                    sv = self._emit_tmp(self._call("sqrt", [va_t]), stmts, "sqrt")
                    return sv, self._bin("/", da_t, self._bin("*", self._flit(2.0), sv))
                if cname == "tanh":
                    tv = self._emit_tmp(self._call("tanh", [va_t]), stmts, "tanh")
                    sech2 = self._bin("-", self._flit(1.0), self._bin("*", tv, tv))
                    return tv, self._mul(sech2, da_t)
                if cname in ("abs", "fabs"):
                    # d|u| = (u >= 0 ? du : -du)
                    dres = IfExpr(
                        cond=self._bin(">=", va_t, self._flit(0.0)),
                        then_expr=da_t,
                        else_expr=self._un("-", da_t),
                        span=self.span,
                    )
                    return self._call("fabs", [va_t]), dres
            if cname == "pow" and len(expr.args) == 2:
                va, da = self.diff_expr(expr.args[0], stmts)
                vb, db = self.diff_expr(expr.args[1], stmts)
                va_t = self._emit_tmp(va, stmts, "base")
                vb_t = self._emit_tmp(vb, stmts, "expn")
                pv = self._emit_tmp(self._call("pow", [va_t, vb_t]), stmts, "pow")
                if self._is_zero(db):
                    # Constant exponent: b * a^(b-1) * da (safe for negative bases with int exponents)
                    d_pow = self._mul(
                        self._mul(vb_t, self._call("pow", [va_t, self._bin("-", vb_t, self._flit(1.0))])),
                        da,
                    )
                    return pv, d_pow
                # General: a^b * (db * log(a) + b * da / a)
                term1 = self._mul(db, self._call("log", [va_t]))
                term2 = self._bin("/", self._mul(vb_t, da), va_t)
                return pv, self._mul(pv, self._add(term1, term2))
        if isinstance(expr, IfExpr):
            cond_v, _ = self.diff_expr(expr.cond, stmts)
            # Evaluate both branches into temporaries inside if/else statements
            v_name = self._fresh("ifv")
            d_name = self._fresh("ifd")
            stmts.append(LetStmt(name=v_name, is_mut=True, type_expr=self._f64_ty(), value=self._flit(0.0), span=self.span))
            stmts.append(LetStmt(name=d_name, is_mut=True, type_expr=self._f64_ty(), value=self._flit(0.0), span=self.span))
            then_s: List[Stmt] = []
            tv, td = self.diff_expr(expr.then_expr, then_s)
            then_s.append(AssignStmt(target=self._id(v_name), op="=", value=tv, span=self.span))
            then_s.append(AssignStmt(target=self._id(d_name), op="=", value=td, span=self.span))
            else_s: List[Stmt] = []
            ev, ed = self.diff_expr(expr.else_expr, else_s)
            else_s.append(AssignStmt(target=self._id(v_name), op="=", value=ev, span=self.span))
            else_s.append(AssignStmt(target=self._id(d_name), op="=", value=ed, span=self.span))
            stmts.append(IfStmt(cond=cond_v, then_body=then_s, else_body=else_s, span=self.span))
            return self._id(v_name), self._id(d_name)
        return expr, self._flit(0.0)

    def diff_stmts(self, body: List[Stmt]) -> List[Stmt]:
        out: List[Stmt] = []
        for s in body:
            if isinstance(s, LetStmt):
                # Only attach tangent variable if type is f64 or untyped float expression
                is_f64 = (
                    (isinstance(s.type_expr, NamedType) and s.type_expr.name == "f64")
                    or s.type_expr is None
                )
                if is_f64:
                    v, dv = self.diff_expr(s.value, out)
                    out.append(LetStmt(name=s.name, is_mut=s.is_mut, type_expr=s.type_expr or self._f64_ty(), value=v, span=s.span))
                    out.append(LetStmt(name=self._dname(s.name), is_mut=s.is_mut, type_expr=self._f64_ty(), value=dv, span=s.span))
                    self.diff_vars.add(s.name)
                else:
                    out.append(s)
            elif isinstance(s, AssignStmt):
                tname = s.target.name if isinstance(s.target, IdentExpr) else None
                if tname is not None and tname in self.diff_vars:
                    if s.op in ("+=", "-=", "*=", "/="):
                        rhs_expr: Expr = self._bin(s.op[0], self._id(tname), s.value)
                    else:
                        rhs_expr = s.value
                    v, dv = self.diff_expr(rhs_expr, out)
                    # Materialize both primal and tangent before mutating tname so self-referential
                    # updates (e.g. x = x * x or x *= x) read the pre-assignment values.
                    v_tmp = self._emit_tmp(v, out, "av")
                    dv_tmp = self._emit_tmp(dv, out, "ad")
                    out.append(AssignStmt(target=self._id(tname), op="=", value=v_tmp, span=s.span))
                    out.append(AssignStmt(target=self._id(self._dname(tname)), op="=", value=dv_tmp, span=s.span))
                else:
                    out.append(s)
            elif isinstance(s, ReturnStmt):
                if s.value is not None:
                    _, dv = self.diff_expr(s.value, out)
                    out.append(ReturnStmt(value=dv, span=s.span))
                else:
                    out.append(ReturnStmt(value=self._flit(0.0), span=s.span))
            elif isinstance(s, IfStmt):
                cond_v, _ = self.diff_expr(s.cond, out)
                saved = set(self.diff_vars)
                then_b = self.diff_stmts(s.then_body)
                self.diff_vars = set(saved)
                else_b = self.diff_stmts(s.else_body)
                self.diff_vars = saved
                out.append(IfStmt(cond=cond_v, then_body=then_b, else_body=else_b, span=s.span))
            elif isinstance(s, WhileStmt):
                saved = set(self.diff_vars)
                body_b = self.diff_stmts(s.body)
                self.diff_vars = saved
                out.append(WhileStmt(cond=s.cond, body=body_b, span=s.span))
            elif isinstance(s, ForStmt):
                saved = set(self.diff_vars)
                body_b = self.diff_stmts(s.body)
                self.diff_vars = saved
                out.append(ForStmt(var_name=s.var_name, start=s.start, end=s.end, body=body_b, inclusive=s.inclusive, span=s.span))
            else:
                out.append(s)
        return out


def synthesize_forward_autodiff(fn: FnDecl) -> List[FnDecl]:
    """Given a `@diff` scalar `f64` function, synthesize exact forward-mode derivative FnDecls."""
    if not fn.params:
        return []
    # Check that all parameters and return type are f64
    for p in fn.params:
        if not (isinstance(p.type_expr, NamedType) and p.type_expr.name == "f64"):
            return []
    if not (isinstance(fn.return_type, NamedType) and fn.return_type.name == "f64"):
        return []

    param_names = [p.name for p in fn.params]
    synthesized: List[FnDecl] = []

    def _build_one(new_name: str, target_param: str) -> FnDecl:
        tr = _DualDiffTransformer(target_param, param_names, fn.span)
        prelude: List[Stmt] = []
        for pname in param_names:
            seed = 1.0 if pname == target_param else 0.0
            prelude.append(
                LetStmt(
                    name=f"__ad_d_{pname}",
                    is_mut=True,
                    type_expr=NamedType(name="f64", span=fn.span),
                    value=FloatLit(value=seed, span=fn.span),
                    span=fn.span,
                )
            )
        diff_body = prelude + tr.diff_stmts(fn.body)
        return FnDecl(
            name=new_name,
            type_params=[],
            params=[Param(name=p.name, type_expr=p.type_expr, is_mut=p.is_mut, span=p.span) for p in fn.params],
            return_type=NamedType(name="f64", span=fn.span),
            body=diff_body,
            is_pub=fn.is_pub,
            doc=f"Compiler-synthesized exact forward-mode derivative of `{fn.name}` w.r.t. `{target_param}`.",
            span=fn.span,
        )

    if len(fn.params) == 1:
        synthesized.append(_build_one(f"{fn.name}_grad", param_names[0]))
    for idx, pname in enumerate(param_names):
        synthesized.append(_build_one(f"{fn.name}_d{idx}", pname))

    return synthesized
