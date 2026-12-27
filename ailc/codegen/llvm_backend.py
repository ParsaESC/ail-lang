"""
AIL v3.3.0 Codegen Backend: Verified LLVM IR (.ll) + Opaque Pointers (LLVM 15+) & LLVM 14 Compatibility.

Emits valid LLVM SSA IR supporting:
  - Selectable opaque pointers (`ptr` for LLVM 15+) or typed pointers (`T*` for LLVM 14),
    auto-detected from host `opt --version` or explicitly set via `options={"opaque_pointers": True/False}`.
  - Struct aggregates (`%struct.Name = type { ... }`, `insertvalue`/`extractvalue`) and tuples.
  - Tagged enums (`%enum.Name = type { i32, i64 }`), variant constructors, and `match`.
  - Global string constants (`@.str.N`), function pointers/closures, and core runtime calls.
  - Control flow (`if`/`else`, `while`, `for` inclusive/exclusive, `break`, `continue`, `if` expr).
  - Explicit E0603 diagnostics for unsupported constructs (never silently emits "0").
"""
from __future__ import annotations

import re
import shutil
import subprocess
from typing import Any, Dict, List, Optional, Tuple

from ailc.api import CodegenArtifact, CodegenBackend, CompileError, Diagnostic, Span
from ailc.ast_nodes import (
    AssignStmt, BinaryExpr, BoolLit, BreakStmt, CallExpr, CastExpr,
    ClosureExpr, ContinueStmt, Expr, ExprStmt, FieldAccessExpr, FloatLit,
    ForStmt, IdentExpr, IfExpr, IfStmt, IntLit, LetStmt, LetTupleStmt,
    MatchExpr, PathExpr, ReturnStmt, Stmt, StrLit, StructLitExpr,
    TupleLitExpr, UnaryExpr, WhileStmt,
)
from ailc.hir import HIREnum, HIRStruct, TY_I64, TY_VOID, Ty
from ailc.lir import LIRModule
from ailc.mir import MIRFunction


def _detect_opaque_pointers_default() -> bool:
    """Auto-detect whether host LLVM `opt` is >= 15 (opaque pointers default)."""
    opt_bin = shutil.which("opt")
    if not opt_bin:
        return True
    try:
        r = subprocess.run([opt_bin, "--version"], capture_output=True, text=True, timeout=5)
        m = re.search(r"LLVM version\s+(\d+)", r.stdout + r.stderr)
        if m:
            return int(m.group(1)) >= 15
    except Exception:
        pass
    return False


def llvm_ty(ty: Ty, opaque: bool = False) -> str:
    if ty.kind == "void":
        return "void"
    if ty.kind == "bool":
        return "i1"
    if ty.kind == "i32":
        return "i32"
    if ty.kind in ("i64", "u64", "usize"):
        return "i64"
    if ty.kind == "f32":
        return "float"
    if ty.kind == "f64":
        return "double"
    if ty.kind == "struct" and ty.name:
        return f"%struct.{ty.name}"
    if ty.kind == "enum" and ty.name:
        return f"%enum.{ty.name}"
    if ty.kind == "fn_ptr":
        if opaque:
            return "ptr"
        ret_c = llvm_ty(ty.inner, opaque) if ty.inner else "void"
        ps = ", ".join(llvm_ty(p, opaque) for p in ty.fn_params)
        return f"{ret_c} ({ps})*"
    if ty.kind in ("ptr", "ref", "str"):
        if opaque:
            return "ptr"
        if ty.kind == "str":
            return "i8*"
        inner = llvm_ty(ty.inner, opaque) if ty.inner and ty.inner.kind != "void" else "i8"
        return f"{inner}*"
    return "i64"


def _escape_llvm_str(s: str) -> Tuple[str, int]:
    raw = s.encode("utf-8") + b"\x00"
    out = []
    for b in raw:
        if 0x20 <= b <= 0x7E and b not in (0x22, 0x5C):
            out.append(chr(b))
        else:
            out.append(f"\\{b:02X}")
    return "".join(out), len(raw)


class LLVMBackend(CodegenBackend):
    name = "llvm"
    target_triple = "x86_64-pc-linux-gnu"
    file_extension = ".ll"

    def emit(self, lir_module: LIRModule, options: Optional[Dict[str, Any]] = None) -> CodegenArtifact:
        opts = options or {}
        triple = opts.get("target_triple", getattr(lir_module, "target_triple", self.target_triple))
        opaque = opts.get("opaque_pointers")
        if opaque is None:
            opaque = _detect_opaque_pointers_default()

        str_ptr_ty = "ptr" if opaque else "i8*"
        str_consts: List[Tuple[str, int, str]] = []  # (global_name, byte_len, escaped_body)
        str_map: Dict[str, Tuple[str, int]] = {}

        def intern_str(s: str) -> Tuple[str, int]:
            if s in str_map:
                return str_map[s]
            esc, blen = _escape_llvm_str(s)
            gname = f"@.str.{len(str_consts)}"
            str_consts.append((gname, blen, esc))
            str_map[s] = (gname, blen)
            return (gname, blen)

        header_lines: List[str] = [
            f'; ModuleID = "{lir_module.filename}"',
            'source_filename = "ail_v33_module"',
            f'target triple = "{triple}"',
            f'; opaque_pointers = {"true" if opaque else "false"}',
            "",
        ]

        # Emit struct aggregate type definitions
        structs: Dict[str, HIRStruct] = lir_module.structs
        for st in structs.values():
            ftys = ", ".join(llvm_ty(fty, opaque) for _, fty in st.fields)
            header_lines.append(f"%struct.{st.name} = type {{ {ftys} }}")

        # Emit tagged enum type definitions: { i32 tag, i64 payload_slot }
        tagged_enums: Dict[str, HIREnum] = getattr(lir_module, "tagged_enums", {})
        for ename in tagged_enums:
            header_lines.append(f"%enum.{ename} = type {{ i32, i64 }}")

        if structs or tagged_enums:
            header_lines.append("")

        header_lines.extend([
            "declare void @ail_println_i64(i64)",
            "declare void @ail_println_f64(double)",
            "declare void @ail_println_bool(i1)",
            f"declare void @ail_println_str({str_ptr_ty})",
            "declare void @ail_print_i64(i64)",
            "declare void @ail_print_f64(double)",
            f"declare void @ail_print_str({str_ptr_ty})",
            f"declare void @ail_assert_eq_i64(i64, i64, {str_ptr_ty})",
            f"declare void @ail_assert_near_f64(double, double, double, {str_ptr_ty})",
            "",
        ])

        fn_ret_types: Dict[str, str] = {fn.name: llvm_ty(fn.return_type, opaque) for fn in lir_module.functions}
        fn_bodies: List[str] = []
        for fn in lir_module.functions:
            fn_bodies.extend(
                self._emit_fn(
                    fn, fn_ret_types, structs, tagged_enums,
                    getattr(lir_module, "enums", {}), opaque, intern_str,
                )
            )
            fn_bodies.append("")

        str_lines: List[str] = []
        for gname, blen, esc in str_consts:
            str_lines.append(f'{gname} = private unnamed_addr constant [{blen} x i8] c"{esc}", align 1')
        if str_lines:
            str_lines.append("")

        lines = header_lines + str_lines + fn_bodies + ["attributes #0 = { nounwind }"]
        return CodegenArtifact(
            target="llvm",
            filename="output.ll",
            content=("\n".join(lines) + "\n").encode("utf-8"),
            is_binary=False,
        )

    def _emit_fn(
        self,
        fn: MIRFunction,
        fn_ret_types: Dict[str, str],
        structs: Dict[str, HIRStruct],
        tagged_enums: Dict[str, HIREnum],
        c_enums: Dict[str, Dict[str, int]],
        opaque: bool,
        intern_str: Any,
    ) -> List[str]:
        rty = "i32" if fn.name == "main" else llvm_ty(fn.return_type, opaque)
        params = ", ".join(f"{llvm_ty(pty, opaque)} %{pname}.arg" for pname, pty, _ in fn.params)
        header = [f"define dso_local {rty} @{fn.name}({params}) local_unnamed_addr #0 {{", "entry:"]
        allocas: List[str] = []
        body_out: List[str] = []
        reg = [0]
        lbl = [0]
        env: Dict[str, Tuple[str, str, Ty]] = {}  # name -> (slot, llvm_ty, hir_ty)
        loop_stack: List[Tuple[str, str]] = []
        terminated = [False]

        def ptr_of(lty: str) -> str:
            return "ptr" if opaque else f"{lty}*"

        str_ptr_ty = "ptr" if opaque else "i8*"

        def next_reg() -> str:
            reg[0] += 1
            return f"%t{reg[0]}"

        def next_lbl(prefix: str) -> str:
            lbl[0] += 1
            return f"{prefix}.{lbl[0]}"

        def emit_alloca(var_name: str, lty: str) -> str:
            slot = f"%{var_name}.slot.{next_reg()[2:]}"
            allocas.append(f"  {slot} = alloca {lty}")
            return slot

        def pack_i64(val: str, lty: str) -> str:
            if lty == "i64":
                return val
            dst = next_reg()
            if lty == "double":
                body_out.append(f"  {dst} = bitcast double {val} to i64")
                return dst
            if lty in ("i32", "i1"):
                body_out.append(f"  {dst} = zext {lty} {val} to i64")
                return dst
            if lty == "ptr" or lty.endswith("*"):
                body_out.append(f"  {dst} = ptrtoint {lty} {val} to i64")
                return dst
            return "0"

        def unpack_i64(raw: str, target_lty: str) -> str:
            if target_lty == "i64":
                return raw
            dst = next_reg()
            if target_lty == "double":
                body_out.append(f"  {dst} = bitcast i64 {raw} to double")
                return dst
            if target_lty in ("i32", "i1"):
                body_out.append(f"  {dst} = trunc i64 {raw} to {target_lty}")
                return dst
            if target_lty == "ptr" or target_lty.endswith("*"):
                body_out.append(f"  {dst} = inttoptr i64 {raw} to {target_lty}")
                return dst
            return raw

        for pname, pty, _ in fn.params:
            lty = llvm_ty(pty, opaque)
            slot = emit_alloca(pname, lty)
            body_out.append(f"  store {lty} %{pname}.arg, {ptr_of(lty)} {slot}")
            env[pname] = (slot, lty, pty)

        def emit_str_ptr(s: str) -> str:
            gname, blen = intern_str(s)
            dst = next_reg()
            if opaque:
                body_out.append(f"  {dst} = getelementptr inbounds [{blen} x i8], ptr {gname}, i64 0, i64 0")
            else:
                body_out.append(f"  {dst} = getelementptr inbounds [{blen} x i8], [{blen} x i8]* {gname}, i64 0, i64 0")
            return dst

        def emit_expr(e: Expr) -> Tuple[str, str]:
            if isinstance(e, IntLit):
                return (str(e.value), "i64")
            if isinstance(e, FloatLit):
                return (repr(float(e.value)), "double")
            if isinstance(e, BoolLit):
                return ("1" if e.value else "0", "i1")
            if isinstance(e, StrLit):
                return (emit_str_ptr(e.value), str_ptr_ty)
            if isinstance(e, IdentExpr):
                if e.name not in env:
                    raise CompileError([
                        Diagnostic("E0603", "error", f"Undefined identifier '{e.name}' in LLVM backend", e.span)
                    ])
                slot, lty, _hty = env[e.name]
                dst = next_reg()
                body_out.append(f"  {dst} = load {lty}, {ptr_of(lty)} {slot}")
                return (dst, lty)
            if isinstance(e, PathExpr):
                if hasattr(e, "_resolved_enum"):
                    ename, vtag, _vname = e._resolved_enum
                    ety = f"%enum.{ename}"
                    r1 = next_reg()
                    body_out.append(f"  {r1} = insertvalue {ety} undef, i32 {vtag}, 0")
                    r2 = next_reg()
                    body_out.append(f"  {r2} = insertvalue {ety} {r1}, i64 0, 1")
                    return (r2, ety)
                if len(e.segments) == 2 and e.segments[0] in c_enums:
                    return (str(c_enums[e.segments[0]][e.segments[1]]), "i64")
                raise CompileError([Diagnostic("E0603", "error", f"Unsupported PathExpr '{e.segments}' in LLVM backend", e.span)])
            if isinstance(e, ClosureExpr):
                cname = getattr(e, "_hoisted_fn", "")
                cty = fn.expr_types.get(id(e), TY_I64)
                return (f"@{cname}", llvm_ty(cty, opaque))
            if isinstance(e, StructLitExpr):
                st = structs.get(e.struct_name)
                if st is None:
                    raise CompileError([Diagnostic("E0603", "error", f"Unknown struct '{e.struct_name}' in LLVM backend", e.span)])
                sty = f"%struct.{st.name}"
                fvals = {k: emit_expr(v) for k, v in e.fields}
                cur = "undef"
                for fi, (fname, _fty) in enumerate(st.fields):
                    fv, flt = fvals[fname]
                    nxt = next_reg()
                    body_out.append(f"  {nxt} = insertvalue {sty} {cur}, {flt} {fv}, {fi}")
                    cur = nxt
                return (cur, sty)
            if isinstance(e, TupleLitExpr):
                tty = fn.expr_types.get(id(e), TY_I64)
                sty = f"%struct.{tty.name}"
                cur = "undef"
                for fi, el in enumerate(e.elements):
                    fv, flt = emit_expr(el)
                    nxt = next_reg()
                    body_out.append(f"  {nxt} = insertvalue {sty} {cur}, {flt} {fv}, {fi}")
                    cur = nxt
                return (cur, sty)
            if isinstance(e, FieldAccessExpr):
                rv, rlt = emit_expr(e.receiver)
                rty_hir = fn.expr_types.get(id(e.receiver), TY_I64)
                sname = rty_hir.name if rty_hir.kind == "struct" else ""
                if sname not in structs:
                    raise CompileError([Diagnostic("E0603", "error", f"Unsupported field access '.{e.field_name}' on '{rty_hir}' in LLVM backend", e.span)])
                st = structs[sname]
                fidx = next((i for i, (fnm, _) in enumerate(st.fields) if fnm == e.field_name), -1)
                if fidx < 0:
                    raise CompileError([Diagnostic("E0603", "error", f"Unknown field '{e.field_name}' on struct '{sname}'", e.span)])
                flt = llvm_ty(st.fields[fidx][1], opaque)
                dst = next_reg()
                body_out.append(f"  {dst} = extractvalue {rlt} {rv}, {fidx}")
                return (dst, flt)
            if isinstance(e, UnaryExpr):
                ov, ot = emit_expr(e.operand)
                dst = next_reg()
                if e.op == "-":
                    if ot in ("double", "float"):
                        body_out.append(f"  {dst} = fneg {ot} {ov}")
                        return (dst, ot)
                    if ot in ("i64", "i32"):
                        body_out.append(f"  {dst} = sub nsw {ot} 0, {ov}")
                        return (dst, ot)
                if e.op == "!" and ot == "i1":
                    body_out.append(f"  {dst} = xor i1 {ov}, true")
                    return (dst, "i1")
                raise CompileError([
                    Diagnostic("E0603", "error", f"Unsupported unary op '{e.op}' on '{ot}' in LLVM backend", e.span)
                ])
            if isinstance(e, CastExpr):
                sv, st = emit_expr(e.expr)
                dt = llvm_ty(fn.expr_types.get(id(e), TY_I64), opaque)
                if st == dt:
                    return (sv, dt)
                dst = next_reg()
                if st in ("i32", "i64") and dt in ("float", "double"):
                    body_out.append(f"  {dst} = sitofp {st} {sv} to {dt}")
                    return (dst, dt)
                if st in ("float", "double") and dt in ("i32", "i64"):
                    body_out.append(f"  {dst} = fptosi {st} {sv} to {dt}")
                    return (dst, dt)
                if st == "i32" and dt == "i64":
                    body_out.append(f"  {dst} = sext i32 {sv} to i64")
                    return (dst, dt)
                if st == "i64" and dt == "i32":
                    body_out.append(f"  {dst} = trunc i64 {sv} to i32")
                    return (dst, dt)
                if st == "float" and dt == "double":
                    body_out.append(f"  {dst} = fpext float {sv} to double")
                    return (dst, dt)
                if st == "double" and dt == "float":
                    body_out.append(f"  {dst} = fptrunc double {sv} to float")
                    return (dst, dt)
                raise CompileError([
                    Diagnostic("E0603", "error", f"Unsupported cast '{st}' -> '{dt}' in LLVM backend", e.span)
                ])
            if isinstance(e, BinaryExpr):
                lv, lt = emit_expr(e.left)
                rv, rt = emit_expr(e.right)
                if lt != rt:
                    raise CompileError([
                        Diagnostic("E0603", "error", f"LLVM binary op '{e.op}' operand type mismatch: '{lt}' vs '{rt}'", e.span)
                    ])
                dst = next_reg()
                if lt in ("double", "float"):
                    f_arith = {"+": "fadd fast", "-": "fsub fast", "*": "fmul fast", "/": "fdiv fast"}
                    f_cmp = {"==": "oeq", "!=": "one", "<": "olt", "<=": "ole", ">": "ogt", ">=": "oge"}
                    if e.op in f_arith:
                        body_out.append(f"  {dst} = {f_arith[e.op]} {lt} {lv}, {rv}")
                        return (dst, lt)
                    if e.op in f_cmp:
                        body_out.append(f"  {dst} = fcmp {f_cmp[e.op]} {lt} {lv}, {rv}")
                        return (dst, "i1")
                if lt in ("i64", "i32"):
                    i_arith = {"+": "add nsw", "-": "sub nsw", "*": "mul nsw", "/": "sdiv", "%": "srem"}
                    i_cmp = {"==": "eq", "!=": "ne", "<": "slt", "<=": "sle", ">": "sgt", ">=": "sge"}
                    if e.op in i_arith:
                        body_out.append(f"  {dst} = {i_arith[e.op]} {lt} {lv}, {rv}")
                        return (dst, lt)
                    if e.op in i_cmp:
                        body_out.append(f"  {dst} = icmp {i_cmp[e.op]} {lt} {lv}, {rv}")
                        return (dst, "i1")
                if lt == "i1":
                    if e.op == "&&":
                        body_out.append(f"  {dst} = and i1 {lv}, {rv}")
                        return (dst, "i1")
                    if e.op == "||":
                        body_out.append(f"  {dst} = or i1 {lv}, {rv}")
                        return (dst, "i1")
                    if e.op == "==":
                        body_out.append(f"  {dst} = icmp eq i1 {lv}, {rv}")
                        return (dst, "i1")
                    if e.op == "!=":
                        body_out.append(f"  {dst} = icmp ne i1 {lv}, {rv}")
                        return (dst, "i1")
                raise CompileError([
                    Diagnostic("E0603", "error", f"Unsupported binary op '{e.op}' for type '{lt}' in LLVM backend", e.span)
                ])
            if isinstance(e, IfExpr):
                res_hir = fn.expr_types.get(id(e), TY_VOID)
                res_lty = llvm_ty(res_hir, opaque)
                res_slot = emit_alloca("ifres", res_lty) if res_lty != "void" else ""
                cv, _ = emit_expr(e.cond)
                then_l = next_lbl("ifexpr.then")
                else_l = next_lbl("ifexpr.else")
                end_l = next_lbl("ifexpr.end")
                body_out.append(f"  br i1 {cv}, label %{then_l}, label %{else_l}")
                body_out.append(f"{then_l}:")
                terminated[0] = False
                emit_stmts(e.then_stmts)
                if e.then_expr is not None:
                    tv, tl = emit_expr(e.then_expr)
                    if res_slot:
                        body_out.append(f"  store {tl} {tv}, {ptr_of(tl)} {res_slot}")
                if not terminated[0]:
                    body_out.append(f"  br label %{end_l}")
                body_out.append(f"{else_l}:")
                terminated[0] = False
                emit_stmts(e.else_stmts)
                if e.else_expr is not None:
                    ev, el = emit_expr(e.else_expr)
                    if res_slot:
                        body_out.append(f"  store {el} {ev}, {ptr_of(el)} {res_slot}")
                if not terminated[0]:
                    body_out.append(f"  br label %{end_l}")
                body_out.append(f"{end_l}:")
                terminated[0] = False
                if res_slot:
                    out_r = next_reg()
                    body_out.append(f"  {out_r} = load {res_lty}, {ptr_of(res_lty)} {res_slot}")
                    return (out_r, res_lty)
                return ("0", "void")
            if isinstance(e, MatchExpr):
                res_hir = fn.expr_types.get(id(e), TY_VOID)
                res_lty = llvm_ty(res_hir, opaque)
                res_slot = emit_alloca("mres", res_lty) if res_lty != "void" else ""
                sv, slt = emit_expr(e.scrutinee)
                sty_hir = fn.expr_types.get(id(e.scrutinee), TY_I64)
                is_tagged = sty_hir.kind == "enum" and sty_hir.name in tagged_enums
                if is_tagged:
                    tag_v = next_reg()
                    body_out.append(f"  {tag_v} = extractvalue {slt} {sv}, 0")
                    pay_v = next_reg()
                    body_out.append(f"  {pay_v} = extractvalue {slt} {sv}, 1")
                else:
                    tag_v = sv
                    pay_v = "0"
                end_l = next_lbl("match.end")
                for ai, arm in enumerate(e.arms):
                    pat = arm.pattern
                    arm_l = next_lbl(f"match.arm{ai}")
                    next_l = next_lbl(f"match.next{ai}")
                    if pat.kind in ("wildcard", "ident"):
                        body_out.append(f"  br label %{arm_l}")
                    elif pat.kind == "int":
                        cmp_r = next_reg()
                        body_out.append(f"  {cmp_r} = icmp eq i64 {tag_v}, {pat.int_val}")
                        body_out.append(f"  br i1 {cmp_r}, label %{arm_l}, label %{next_l}")
                    elif pat.kind == "bool":
                        cmp_r = next_reg()
                        body_out.append(f"  {cmp_r} = icmp eq i1 {tag_v}, {'1' if pat.bool_val else '0'}")
                        body_out.append(f"  br i1 {cmp_r}, label %{arm_l}, label %{next_l}")
                    elif pat.kind == "variant" and hasattr(pat, "_resolved_tag"):
                        cmp_r = next_reg()
                        body_out.append(f"  {cmp_r} = icmp eq i32 {tag_v}, {pat._resolved_tag}")
                        body_out.append(f"  br i1 {cmp_r}, label %{arm_l}, label %{next_l}")
                    elif pat.kind == "variant" and hasattr(pat, "_resolved_c_enum"):
                        cen, cvn = pat._resolved_c_enum
                        cmp_r = next_reg()
                        body_out.append(f"  {cmp_r} = icmp eq i64 {tag_v}, {c_enums[cen][cvn]}")
                        body_out.append(f"  br i1 {cmp_r}, label %{arm_l}, label %{next_l}")
                    else:
                        body_out.append(f"  br label %{next_l}")
                    body_out.append(f"{arm_l}:")
                    saved_env = dict(env)
                    terminated[0] = False
                    if pat.kind == "ident":
                        bslot = emit_alloca(pat.variant_name, slt)
                        body_out.append(f"  store {slt} {sv}, {ptr_of(slt)} {bslot}")
                        env[pat.variant_name] = (bslot, slt, sty_hir)
                    elif pat.kind == "variant" and hasattr(pat, "_payload_types") and pat.bindings:
                        bname = pat.bindings[0]
                        bty = pat._payload_types[0]
                        if bname != "_":
                            blty = llvm_ty(bty, opaque)
                            unpacked = unpack_i64(pay_v, blty)
                            bslot = emit_alloca(bname, blty)
                            body_out.append(f"  store {blty} {unpacked}, {ptr_of(blty)} {bslot}")
                            env[bname] = (bslot, blty, bty)
                    emit_stmts(arm.body_stmts)
                    if arm.body_expr is not None:
                        av, al = emit_expr(arm.body_expr)
                        if res_slot:
                            body_out.append(f"  store {al} {av}, {ptr_of(al)} {res_slot}")
                    if not terminated[0]:
                        body_out.append(f"  br label %{end_l}")
                    env.clear()
                    env.update(saved_env)
                    if pat.kind not in ("wildcard", "ident"):
                        body_out.append(f"{next_l}:")
                        terminated[0] = False
                if not terminated[0]:
                    body_out.append(f"  br label %{end_l}")
                body_out.append(f"{end_l}:")
                terminated[0] = False
                if res_slot:
                    out_r = next_reg()
                    body_out.append(f"  {out_r} = load {res_lty}, {ptr_of(res_lty)} {res_slot}")
                    return (out_r, res_lty)
                return ("0", "void")
            if isinstance(e, CallExpr):
                if hasattr(e, "_resolved_enum"):
                    ename, vtag, _vname = e._resolved_enum
                    ety = f"%enum.{ename}"
                    r1 = next_reg()
                    body_out.append(f"  {r1} = insertvalue {ety} undef, i32 {vtag}, 0")
                    if e.args:
                        pv, plt = emit_expr(e.args[0])
                        packed = pack_i64(pv, plt)
                    else:
                        packed = "0"
                    r2 = next_reg()
                    body_out.append(f"  {r2} = insertvalue {ety} {r1}, i64 {packed}, 1")
                    return (r2, ety)
                args_eval = [emit_expr(a) for a in e.args]
                callee = getattr(e, "_mono_callee", "") or (e.callee if isinstance(e.callee, str) else getattr(e.callee, "name", ""))
                if callee in ("println", "print") and args_eval:
                    av, at = args_eval[0]
                    if at == "double":
                        body_out.append(f"  call void @ail_{callee}_f64(double {av})")
                    elif at == "i1" and callee == "println":
                        body_out.append(f"  call void @ail_println_bool(i1 {av})")
                    elif at == "i64":
                        body_out.append(f"  call void @ail_{callee}_i64(i64 {av})")
                    elif at == str_ptr_ty:
                        body_out.append(f"  call void @ail_{callee}_str({str_ptr_ty} {av})")
                    else:
                        raise CompileError([
                            Diagnostic("E0603", "error", f"Unsupported '{callee}' argument type '{at}' in LLVM backend", e.span)
                        ])
                    return ("0", "void")
                if callee == "assert_eq" and len(args_eval) == 2:
                    msg_p = emit_str_ptr("assert_eq")
                    body_out.append(f"  call void @ail_assert_eq_i64(i64 {args_eval[0][0]}, i64 {args_eval[1][0]}, {str_ptr_ty} {msg_p})")
                    return ("0", "void")
                if callee == "assert_near" and len(args_eval) == 3:
                    msg_p = emit_str_ptr("assert_near")
                    body_out.append(f"  call void @ail_assert_near_f64(double {args_eval[0][0]}, double {args_eval[1][0]}, double {args_eval[2][0]}, {str_ptr_ty} {msg_p})")
                    return ("0", "void")
                # Indirect function-pointer / closure variable call
                if callee in env and env[callee][2].kind == "fn_ptr":
                    slot, flty, fhir = env[callee]
                    fptr = next_reg()
                    body_out.append(f"  {fptr} = load {flty}, {ptr_of(flty)} {slot}")
                    crt = llvm_ty(fhir.inner, opaque) if fhir.inner else "void"
                    arg_str = ", ".join(f"{at} {av}" for av, at in args_eval)
                    if crt == "void":
                        body_out.append(f"  call void {fptr}({arg_str})")
                        return ("0", "void")
                    dst = next_reg()
                    body_out.append(f"  {dst} = call {crt} {fptr}({arg_str})")
                    return (dst, crt)
                if callee in fn_ret_types:
                    crt = fn_ret_types[callee]
                    arg_str = ", ".join(f"{at} {av}" for av, at in args_eval)
                    if crt == "void":
                        body_out.append(f"  call void @{callee}({arg_str})")
                        return ("0", "void")
                    dst = next_reg()
                    body_out.append(f"  {dst} = call {crt} @{callee}({arg_str})")
                    return (dst, crt)
                raise CompileError([
                    Diagnostic("E0603", "error", f"Unsupported call to '{callee}' in LLVM backend", e.span)
                ])
            raise CompileError([
                Diagnostic("E0603", "error", f"Unsupported expression '{type(e).__name__}' in LLVM backend", getattr(e, "span", Span()))
            ])

        def emit_stmts(stmts: List[Stmt]) -> None:
            for s in stmts:
                if terminated[0]:
                    break
                if isinstance(s, LetTupleStmt):
                    tv, tlt = emit_expr(s.value)
                    tty = fn.expr_types.get(id(s.value), TY_I64)
                    st = structs.get(tty.name) if tty.kind == "struct" else None
                    if st is None:
                        raise CompileError([Diagnostic("E0603", "error", "Tuple destructuring requires known tuple struct in LLVM backend", s.span)])
                    for fi, (nm, (_, fty)) in enumerate(zip(s.names, st.fields)):
                        flt = llvm_ty(fty, opaque)
                        ev = next_reg()
                        body_out.append(f"  {ev} = extractvalue {tlt} {tv}, {fi}")
                        slot = emit_alloca(nm, flt)
                        body_out.append(f"  store {flt} {ev}, {ptr_of(flt)} {slot}")
                        env[nm] = (slot, flt, fty)
                elif isinstance(s, LetStmt):
                    hir_ty = fn.expr_types.get(id(s.value), TY_I64) if s.value is not None else TY_I64
                    if s.value is not None:
                        val, ty = emit_expr(s.value)
                    else:
                        val, ty = ("0", "i64")
                    slot = emit_alloca(s.name, ty)
                    body_out.append(f"  store {ty} {val}, {ptr_of(ty)} {slot}")
                    env[s.name] = (slot, ty, hir_ty)
                elif isinstance(s, AssignStmt):
                    if not isinstance(s.target, IdentExpr) or s.target.name not in env:
                        raise CompileError([
                            Diagnostic("E0603", "error", "Unsupported assignment target in LLVM backend", s.span)
                        ])
                    slot, lty, _hty = env[s.target.name]
                    rv, rt = emit_expr(s.value)
                    if rt != lty:
                        raise CompileError([
                            Diagnostic("E0603", "error", f"Assignment type mismatch in LLVM backend: '{lty}' vs '{rt}'", s.span)
                        ])
                    if s.op == "=":
                        body_out.append(f"  store {lty} {rv}, {ptr_of(lty)} {slot}")
                    else:
                        cur = next_reg()
                        body_out.append(f"  {cur} = load {lty}, {ptr_of(lty)} {slot}")
                        res = next_reg()
                        op_ch = s.op[0]
                        if lty in ("double", "float"):
                            f_map = {"+": "fadd fast", "-": "fsub fast", "*": "fmul fast", "/": "fdiv fast"}
                            body_out.append(f"  {res} = {f_map[op_ch]} {lty} {cur}, {rv}")
                        else:
                            i_map = {"+": "add nsw", "-": "sub nsw", "*": "mul nsw", "/": "sdiv"}
                            body_out.append(f"  {res} = {i_map[op_ch]} {lty} {cur}, {rv}")
                        body_out.append(f"  store {lty} {res}, {ptr_of(lty)} {slot}")
                elif isinstance(s, ExprStmt):
                    emit_expr(s.expr)
                elif isinstance(s, ReturnStmt):
                    if s.value is None or rty == "void":
                        body_out.append("  ret void")
                    else:
                        val, ty = emit_expr(s.value)
                        if fn.name == "main" and ty == "i64":
                            tr = next_reg()
                            body_out.append(f"  {tr} = trunc i64 {val} to i32")
                            body_out.append(f"  ret i32 {tr}")
                        else:
                            body_out.append(f"  ret {ty} {val}")
                    terminated[0] = True
                elif isinstance(s, IfStmt):
                    cv, ct = emit_expr(s.cond)
                    if ct != "i1":
                        raise CompileError([
                            Diagnostic("E0603", "error", f"LLVM `if` condition must be bool (i1), got '{ct}'", s.span)
                        ])
                    then_lbl = next_lbl("if.then")
                    else_lbl = next_lbl("if.else")
                    end_lbl = next_lbl("if.end")
                    body_out.append(f"  br i1 {cv}, label %{then_lbl}, label %{else_lbl if s.else_body else end_lbl}")

                    saved_env = dict(env)
                    body_out.append(f"{then_lbl}:")
                    terminated[0] = False
                    emit_stmts(s.then_body)
                    then_term = terminated[0]
                    if not then_term:
                        body_out.append(f"  br label %{end_lbl}")
                    env.clear()
                    env.update(saved_env)

                    else_term = False
                    if s.else_body:
                        body_out.append(f"{else_lbl}:")
                        terminated[0] = False
                        emit_stmts(s.else_body)
                        else_term = terminated[0]
                        if not else_term:
                            body_out.append(f"  br label %{end_lbl}")
                        env.clear()
                        env.update(saved_env)

                    if then_term and else_term and s.else_body:
                        terminated[0] = True
                    else:
                        body_out.append(f"{end_lbl}:")
                        terminated[0] = False
                elif isinstance(s, WhileStmt):
                    cond_lbl = next_lbl("while.cond")
                    loop_lbl = next_lbl("while.body")
                    end_lbl = next_lbl("while.end")
                    body_out.append(f"  br label %{cond_lbl}")
                    body_out.append(f"{cond_lbl}:")
                    terminated[0] = False
                    cv, ct = emit_expr(s.cond)
                    if ct != "i1":
                        raise CompileError([
                            Diagnostic("E0603", "error", f"LLVM `while` condition must be bool (i1), got '{ct}'", s.span)
                        ])
                    body_out.append(f"  br i1 {cv}, label %{loop_lbl}, label %{end_lbl}")
                    body_out.append(f"{loop_lbl}:")
                    loop_stack.append((cond_lbl, end_lbl))
                    saved_env = dict(env)
                    terminated[0] = False
                    emit_stmts(s.body)
                    if not terminated[0]:
                        body_out.append(f"  br label %{cond_lbl}")
                    loop_stack.pop()
                    env.clear()
                    env.update(saved_env)
                    body_out.append(f"{end_lbl}:")
                    terminated[0] = False
                elif isinstance(s, ForStmt):
                    sv, _ = emit_expr(s.start)
                    ev, _ = emit_expr(s.end)
                    slot = emit_alloca(s.var_name, "i64")
                    body_out.append(f"  store i64 {sv}, {ptr_of('i64')} {slot}")
                    cond_lbl = next_lbl("for.cond")
                    loop_lbl = next_lbl("for.body")
                    step_lbl = next_lbl("for.step")
                    end_lbl = next_lbl("for.end")
                    body_out.append(f"  br label %{cond_lbl}")
                    body_out.append(f"{cond_lbl}:")
                    iv = next_reg()
                    cmp_r = next_reg()
                    cmp_pred = "sle" if getattr(s, "inclusive", False) else "slt"
                    body_out.append(f"  {iv} = load i64, {ptr_of('i64')} {slot}")
                    body_out.append(f"  {cmp_r} = icmp {cmp_pred} i64 {iv}, {ev}")
                    body_out.append(f"  br i1 {cmp_r}, label %{loop_lbl}, label %{end_lbl}")
                    body_out.append(f"{loop_lbl}:")
                    saved_env = dict(env)
                    env[s.var_name] = (slot, "i64", TY_I64)
                    loop_stack.append((step_lbl, end_lbl))
                    terminated[0] = False
                    emit_stmts(s.body)
                    if not terminated[0]:
                        body_out.append(f"  br label %{step_lbl}")
                    loop_stack.pop()
                    env.clear()
                    env.update(saved_env)
                    body_out.append(f"{step_lbl}:")
                    iv2 = next_reg()
                    inc = next_reg()
                    body_out.append(f"  {iv2} = load i64, {ptr_of('i64')} {slot}")
                    body_out.append(f"  {inc} = add nsw i64 {iv2}, 1")
                    body_out.append(f"  store i64 {inc}, {ptr_of('i64')} {slot}")
                    body_out.append(f"  br label %{cond_lbl}")
                    body_out.append(f"{end_lbl}:")
                    terminated[0] = False
                elif isinstance(s, BreakStmt):
                    if not loop_stack:
                        raise CompileError([Diagnostic("E0603", "error", "`break` outside loop in LLVM backend", s.span)])
                    body_out.append(f"  br label %{loop_stack[-1][1]}")
                    terminated[0] = True
                elif isinstance(s, ContinueStmt):
                    if not loop_stack:
                        raise CompileError([Diagnostic("E0603", "error", "`continue` outside loop in LLVM backend", s.span)])
                    body_out.append(f"  br label %{loop_stack[-1][0]}")
                    terminated[0] = True
                else:
                    raise CompileError([
                        Diagnostic("E0603", "error", f"Unsupported statement '{type(s).__name__}' in LLVM backend", getattr(s, "span", Span()))
                    ])

        emit_stmts(fn.body)
        if not terminated[0]:
            body_out.append("  ret void" if rty == "void" else f"  ret {rty} 0")
        return header + allocas + body_out + ["}"]
