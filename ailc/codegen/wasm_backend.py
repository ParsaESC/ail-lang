"""
AIL Codegen Backend: WebAssembly 1.0 Binary Backend (Version 1.0.0)

Emits spec-compliant WebAssembly 1.0 (.wasm) binary modules directly from LIR,
executable in Node.js, browsers, Wasmtime, or Wasmer without external toolchains.
"""
from __future__ import annotations

import struct
from typing import Any, Dict, List, Optional, Tuple

from ailc.api import CodegenArtifact, CodegenBackend, CompileError, Diagnostic, Span
from ailc.ast_nodes import (
    AssignStmt, BinaryExpr, BoolLit, BreakStmt, CallExpr, CastExpr,
    ContinueStmt, Expr, ExprStmt, FloatLit, ForStmt, IdentExpr, IfStmt,
    IntLit, LetStmt, ReturnStmt, Stmt, UnaryExpr, WhileStmt,
)
from ailc.hir import TY_BOOL, TY_F64, TY_I64, Ty
from ailc.lir import LIRModule
from ailc.mir import MIRFunction

WASM_I32 = 0x7F
WASM_I64 = 0x7E
WASM_F32 = 0x7D
WASM_F64 = 0x7C


def uleb128(val: int) -> bytes:
    out = bytearray()
    while True:
        byte = val & 0x7F
        val >>= 7
        if val != 0:
            byte |= 0x80
        out.append(byte)
        if val == 0:
            break
    return bytes(out)


def sleb128(val: int) -> bytes:
    out = bytearray()
    while True:
        byte = val & 0x7F
        val >>= 7
        done = (val == 0 and (byte & 0x40) == 0) or (val == -1 and (byte & 0x40) != 0)
        if not done:
            byte |= 0x80
        out.append(byte)
        if done:
            break
    return bytes(out)


def section(sec_id: int, payload: bytes) -> bytes:
    return bytes([sec_id]) + uleb128(len(payload)) + payload


def wasm_valtype(ty: Ty) -> Optional[int]:
    if ty.kind == "void":
        return None
    if ty.kind in ("f64",):
        return WASM_F64
    if ty.kind in ("f32",):
        return WASM_F32
    if ty.kind in ("bool", "i32"):
        return WASM_I32
    return WASM_I64


class WasmBackend(CodegenBackend):
    name = "wasm"
    target_triple = "wasm32-unknown-unknown"
    file_extension = ".wasm"

    def emit(self, lir_module: LIRModule, options: Optional[Dict[str, Any]] = None) -> CodegenArtifact:
        # Filter numeric/scalar functions suitable for pure WASM module exports
        fns = [fn for fn in lir_module.functions if not fn.is_kernel]
        fn_indices = {fn.name: i for i, fn in enumerate(fns)}

        # 1. Type Section (id = 1)
        type_entries: List[bytes] = []
        for fn in fns:
            p_types = [wasm_valtype(pty) or WASM_I64 for _, pty, _ in fn.params]
            r_type = wasm_valtype(fn.return_type)
            r_list = [r_type] if r_type is not None else []
            entry = b"\x60" + uleb128(len(p_types)) + bytes(p_types) + uleb128(len(r_list)) + bytes(r_list)
            type_entries.append(entry)
        type_sec = section(1, uleb128(len(type_entries)) + b"".join(type_entries))

        # 2. Function Section (id = 3)
        func_sec = section(3, uleb128(len(fns)) + b"".join(uleb128(i) for i in range(len(fns))))

        # 3. Export Section (id = 7) — export all pub or top-level functions
        exports: List[bytes] = []
        for idx, fn in enumerate(fns):
            name_b = fn.name.encode("utf-8")
            exports.append(uleb128(len(name_b)) + name_b + b"\x00" + uleb128(idx))
        export_sec = section(7, uleb128(len(exports)) + b"".join(exports))

        # 4. Code Section (id = 10)
        bodies: List[bytes] = []
        for fn in fns:
            bodies.append(self._emit_fn_body(fn, fn_indices))
        code_sec = section(10, uleb128(len(bodies)) + b"".join(bodies))

        wasm_bytes = b"\x00asm\x01\x00\x00\x00" + type_sec + func_sec + export_sec + code_sec
        return CodegenArtifact(target="wasm", filename="output.wasm", content=wasm_bytes, is_binary=True)

    def _emit_fn_body(self, fn: MIRFunction, fn_indices: Dict[str, int]) -> bytes:
        local_map: Dict[str, Tuple[int, int]] = {}  # name -> (idx, wasm_type)
        idx = 0
        for pname, pty, _ in fn.params:
            local_map[pname] = (idx, wasm_valtype(pty) or WASM_I64)
            idx += 1

        extra_locals: List[int] = []

        def ensure_local(name: str, wty: int) -> int:
            nonlocal idx
            if name in local_map:
                return local_map[name][0]
            lid = idx
            idx += 1
            local_map[name] = (lid, wty)
            extra_locals.append(wty)
            return lid

        # Pre-register let & for locals
        self._collect_locals(fn.body, fn, ensure_local)

        code = bytearray()
        self._emit_stmts(fn.body, fn, local_map, fn_indices, code)
        # Ensure implicit return value if function returns non-void and doesn't end in return
        r_type = wasm_valtype(fn.return_type)
        if r_type is not None and (not fn.body or not isinstance(fn.body[-1], ReturnStmt)):
            if r_type == WASM_F64:
                code.extend(b"\x44" + struct.pack("<d", 0.0))
            elif r_type == WASM_I32:
                code.extend(b"\x41" + sleb128(0))
            else:
                code.extend(b"\x42" + sleb128(0))
        code.append(0x0B)  # end

        # Local declarations
        local_decls = bytearray()
        local_decls.extend(uleb128(len(extra_locals)))
        for wty in extra_locals:
            local_decls.extend(uleb128(1) + bytes([wty]))

        full_body = bytes(local_decls) + bytes(code)
        return uleb128(len(full_body)) + full_body

    def _collect_locals(self, stmts: List[Stmt], fn: MIRFunction, ensure_local) -> None:
        for s in stmts:
            if isinstance(s, LetStmt):
                loc = fn.locals_map.get(s.name)
                ty = loc.ty if loc else fn.expr_types.get(id(s.value), TY_I64)
                wty = wasm_valtype(ty)
                ensure_local(s.name, wty or WASM_I64)
            elif isinstance(s, ForStmt):
                ensure_local(s.var_name, WASM_I64)
                self._collect_locals(s.body, fn, ensure_local)
            elif isinstance(s, IfStmt):
                self._collect_locals(s.then_body, fn, ensure_local)
                self._collect_locals(s.else_body, fn, ensure_local)
            elif isinstance(s, WhileStmt):
                self._collect_locals(s.body, fn, ensure_local)

    def _emit_stmts(self, stmts: List[Stmt], fn: MIRFunction, local_map: Dict[str, Tuple[int, int]], fn_indices: Dict[str, int], code: bytearray) -> None:
        for s in stmts:
            if isinstance(s, LetStmt):
                lid, wty = local_map[s.name]
                if s.value is not None:
                    self._emit_expr(s.value, fn, local_map, fn_indices, code, expected=wty)
                else:
                    code.extend(b"\x42" + sleb128(0))
                code.extend(b"\x21" + uleb128(lid))  # local.set
            elif isinstance(s, AssignStmt) and isinstance(s.target, IdentExpr):
                lid, wty = local_map[s.target.name]
                if s.op == "=":
                    self._emit_expr(s.value, fn, local_map, fn_indices, code, expected=wty)
                else:
                    code.extend(b"\x20" + uleb128(lid))
                    self._emit_expr(s.value, fn, local_map, fn_indices, code, expected=wty)
                    base_op = s.op[0]
                    self._emit_binop(base_op, wty, code)
                code.extend(b"\x21" + uleb128(lid))
            elif isinstance(s, ReturnStmt):
                r_type = wasm_valtype(fn.return_type)
                if s.value is not None and r_type is not None:
                    self._emit_expr(s.value, fn, local_map, fn_indices, code, expected=r_type)
                code.append(0x0F)  # return
            elif isinstance(s, ExprStmt):
                self._emit_expr(s.expr, fn, local_map, fn_indices, code)
                ety = fn.expr_types.get(id(s.expr), TY_I64)
                if wasm_valtype(ety) is not None:
                    code.append(0x1A)  # drop
            elif isinstance(s, IfStmt):
                self._emit_expr(s.cond, fn, local_map, fn_indices, code, expected=WASM_I32)
                code.extend(b"\x04\x40")  # if (void)
                self._emit_stmts(s.then_body, fn, local_map, fn_indices, code)
                if s.else_body:
                    code.append(0x05)  # else
                    self._emit_stmts(s.else_body, fn, local_map, fn_indices, code)
                code.append(0x0B)  # end
            elif isinstance(s, WhileStmt):
                code.extend(b"\x02\x40")  # block (break target)
                code.extend(b"\x03\x40")  # loop (continue target)
                self._emit_expr(s.cond, fn, local_map, fn_indices, code, expected=WASM_I32)
                code.append(0x45)  # i32.eqz
                code.extend(b"\x0D" + uleb128(1))  # br_if 1 (break)
                self._emit_stmts(s.body, fn, local_map, fn_indices, code)
                code.extend(b"\x0C" + uleb128(0))  # br 0 (loop)
                code.append(0x0B)  # end loop
                code.append(0x0B)  # end block
            elif isinstance(s, ForStmt):
                lid, _ = local_map[s.var_name]
                self._emit_expr(s.start, fn, local_map, fn_indices, code, expected=WASM_I64)
                code.extend(b"\x21" + uleb128(lid))
                code.extend(b"\x02\x40")  # block
                code.extend(b"\x03\x40")  # loop
                code.extend(b"\x20" + uleb128(lid))
                self._emit_expr(s.end, fn, local_map, fn_indices, code, expected=WASM_I64)
                code.append(0x55 if getattr(s, "inclusive", False) else 0x59)  # i64.gt_s (..=) or i64.ge_s (..)
                code.extend(b"\x0D" + uleb128(1))  # br_if 1
                self._emit_stmts(s.body, fn, local_map, fn_indices, code)
                code.extend(b"\x20" + uleb128(lid))
                code.extend(b"\x42" + sleb128(1))
                code.append(0x7C)  # i64.add
                code.extend(b"\x21" + uleb128(lid))
                code.extend(b"\x0C" + uleb128(0))  # br 0
                code.append(0x0B)
                code.append(0x0B)
            elif isinstance(s, BreakStmt):
                code.extend(b"\x0C" + uleb128(1))
            elif isinstance(s, ContinueStmt):
                code.extend(b"\x0C" + uleb128(0))
            else:
                raise CompileError([
                    Diagnostic(
                        "E0603", "error",
                        f"WASM backend does not support statement '{type(s).__name__}'",
                        getattr(s, "span", Span("<wasm>", 1, 1)),
                    )
                ])

    def _emit_expr(self, expr: Expr, fn: MIRFunction, local_map: Dict[str, Tuple[int, int]], fn_indices: Dict[str, int], code: bytearray, expected: Optional[int] = None) -> int:
        if isinstance(expr, IntLit):
            if expected == WASM_I32:
                code.extend(b"\x41" + sleb128(expr.value))
                return WASM_I32
            if expected == WASM_F64:
                code.extend(b"\x44" + struct.pack("<d", float(expr.value)))
                return WASM_F64
            code.extend(b"\x42" + sleb128(expr.value))
            return WASM_I64
        if isinstance(expr, FloatLit):
            code.extend(b"\x44" + struct.pack("<d", float(expr.value)))
            return WASM_F64
        if isinstance(expr, BoolLit):
            code.extend(b"\x41" + sleb128(1 if expr.value else 0))
            return WASM_I32
        if isinstance(expr, IdentExpr):
            lid, wty = local_map[expr.name]
            code.extend(b"\x20" + uleb128(lid))
            return wty
        if isinstance(expr, UnaryExpr):
            if expr.op == "-":
                et = fn.expr_types.get(id(expr.operand), TY_I64)
                wty = wasm_valtype(et) or WASM_I64
                if wty == WASM_F64:
                    self._emit_expr(expr.operand, fn, local_map, fn_indices, code, expected=WASM_F64)
                    code.append(0x9A)  # f64.neg
                    return WASM_F64
                code.extend(b"\x42" + sleb128(0))
                self._emit_expr(expr.operand, fn, local_map, fn_indices, code, expected=WASM_I64)
                code.append(0x7D)  # i64.sub
                return WASM_I64
            if expr.op == "!":
                self._emit_expr(expr.operand, fn, local_map, fn_indices, code, expected=WASM_I32)
                code.append(0x45)  # i32.eqz
                return WASM_I32
        if isinstance(expr, CastExpr):
            src_ty = self._emit_expr(expr.expr, fn, local_map, fn_indices, code)
            dst_ty = wasm_valtype(fn.expr_types.get(id(expr), TY_I64)) or WASM_I64
            if src_ty == WASM_I64 and dst_ty == WASM_F64:
                code.append(0xB9)  # f64.convert_i64_s
            elif src_ty == WASM_F64 and dst_ty == WASM_I64:
                code.append(0xB0)  # i64.trunc_f64_s
            elif src_ty == WASM_I32 and dst_ty == WASM_I64:
                code.append(0xAC)  # i64.extend_i32_s
            elif src_ty == WASM_I64 and dst_ty == WASM_I32:
                code.append(0xA7)  # i32.wrap_i64
            return dst_ty
        if isinstance(expr, BinaryExpr):
            lt = fn.expr_types.get(id(expr.left), TY_I64)
            rt = fn.expr_types.get(id(expr.right), TY_I64)
            op_wty = WASM_F64 if (lt.is_float() or rt.is_float()) else WASM_I64
            if expr.op in ("&&", "||"):
                op_wty = WASM_I32
            self._emit_expr(expr.left, fn, local_map, fn_indices, code, expected=op_wty)
            self._emit_expr(expr.right, fn, local_map, fn_indices, code, expected=op_wty)
            return self._emit_binop(expr.op, op_wty, code)
        if isinstance(expr, CallExpr) and isinstance(expr.callee, IdentExpr):
            cname = expr.callee.name
            if cname in fn_indices:
                for a in expr.args:
                    self._emit_expr(a, fn, local_map, fn_indices, code)
                code.extend(b"\x10" + uleb128(fn_indices[cname]))
                return wasm_valtype(fn.expr_types.get(id(expr), TY_I64)) or WASM_I64
        raise CompileError([
            Diagnostic(
                "E0603", "error",
                f"WASM backend does not support expression '{type(expr).__name__}'",
                getattr(expr, "span", Span("<wasm>", 1, 1)),
            )
        ])

    def _emit_binop(self, op: str, wty: int, code: bytearray) -> int:
        if wty == WASM_F64:
            f64_ops = {
                "+": (0xA0, WASM_F64), "-": (0xA1, WASM_F64), "*": (0xA2, WASM_F64), "/": (0xA3, WASM_F64),
                "==": (0x61, WASM_I32), "!=": (0x62, WASM_I32), "<": (0x63, WASM_I32),
                ">": (0x64, WASM_I32), "<=": (0x65, WASM_I32), ">=": (0x66, WASM_I32),
            }
            opc, res = f64_ops[op]
            code.append(opc)
            return res
        if wty == WASM_I32:
            i32_ops = {"&&": (0x71, WASM_I32), "||": (0x72, WASM_I32), "==": (0x46, WASM_I32), "!=": (0x47, WASM_I32)}
            opc, res = i32_ops.get(op, (0x6A, WASM_I32))
            code.append(opc)
            return res
        i64_ops = {
            "+": (0x7C, WASM_I64), "-": (0x7D, WASM_I64), "*": (0x7E, WASM_I64),
            "/": (0x7F, WASM_I64), "%": (0x81, WASM_I64),
            "&": (0x83, WASM_I64), "|": (0x84, WASM_I64), "^": (0x85, WASM_I64),
            "<<": (0x86, WASM_I64), ">>": (0x87, WASM_I64),
            "==": (0x51, WASM_I32), "!=": (0x52, WASM_I32), "<": (0x53, WASM_I32),
            ">": (0x55, WASM_I32), "<=": (0x57, WASM_I32), ">=": (0x59, WASM_I32),
        }
        opc, res = i64_ops[op]
        code.append(opc)
        return res
