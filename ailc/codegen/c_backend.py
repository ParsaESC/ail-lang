"""
AIL Codegen Backend: Strict C11 Native Backend (Version 3.2.0)

Lowers LIRModule into strict ISO C11 source code (no GNU statement expressions,
no rvalue address-taking, proper UTF-8 string escaping, topological structs,
real ArrayLitExpr lowering, concurrent scoped pthread joins, and explicit E0603
on unsupported constructs).
"""
from __future__ import annotations

from typing import Any, Dict, List, Optional, Tuple

from ailc.api import CodegenArtifact, CodegenBackend, CompileError, Diagnostic, Span
from ailc.ast_nodes import (
    ArrayLitExpr, AssignStmt, AwaitExpr, BinaryExpr, BoolLit, BreakStmt,
    CallExpr, CastExpr, ClosureExpr, ContinueStmt, Expr, ExprStmt, FieldAccessExpr,
    FloatLit, ForStmt, IdentExpr, IfExpr, IfStmt, IndexExpr, IntLit, LaunchExpr,
    LetStmt, LetTupleStmt, MatchExpr, MethodCallExpr, PathExpr, ReturnStmt, SpawnStmt,
    Stmt, StrLit, FStringExpr, StructLitExpr, TryExpr, TupleLitExpr, UnaryExpr, WhileStmt,
)
from ailc.hir import TY_BOOL, TY_F64, TY_I64, TY_STR, TY_VOID, Ty, ty_mangle
from ailc.lir import LIRModule
from ailc.mir import COPY_HANDLE_KINDS, MIRFunction, is_droppable_type

C_KEYWORDS = {
    "auto", "break", "case", "char", "const", "continue", "default", "do",
    "double", "else", "enum", "extern", "float", "for", "goto", "if",
    "inline", "int", "long", "register", "restrict", "return", "short",
    "signed", "sizeof", "static", "struct", "switch", "typedef", "union",
    "unsigned", "void", "volatile", "while", "_Bool", "_Complex", "_Imaginary",
}


def c_ident(name: str) -> str:
    """Mangle identifiers that collide with C11 keywords."""
    if name in C_KEYWORDS:
        return f"__ail_kw_{name}"
    return name


def c_type(ty: Ty) -> str:
    if ty.kind == "i32": return "int32_t"
    if ty.kind in ("i64", "usize"): return "int64_t"
    if ty.kind == "u64": return "uint64_t"
    if ty.kind == "f32": return "float"
    if ty.kind == "f64": return "double"
    if ty.kind == "bool": return "bool"
    if ty.kind == "str": return "const char*"
    if ty.kind == "void": return "void"
    if ty.kind == "tensor":
        return "AilTensorF32" if ty.dtype == "f32" else "AilTensor"
    if ty.kind == "tensor_f32": return "AilTensorF32"
    if ty.kind == "vec_i64": return "AilVecI64"
    if ty.kind == "vec_f64": return "AilVecF64"
    if ty.kind == "vec_str": return "AilVecStr"
    if ty.kind == "map_i64": return "AilMapI64"
    if ty.kind == "string": return "AilString"
    if ty.kind == "arena": return "AilArena"
    if ty.kind == "tape": return "AilTape*"
    if ty.kind == "mutex_i64": return "AilMutexI64*"
    if ty.kind == "channel_i64": return "AilChannelI64*"
    if ty.kind == "thread": return "pthread_t"
    if ty.kind == "struct": return f"struct {ty.name}"
    if ty.kind == "enum": return f"struct {ty.name}"
    if ty.kind in ("ref", "ptr"):
        inner = c_type(ty.inner) if ty.inner else "void"
        return f"{inner}*" if ty.mutable else f"const {inner}*"
    if ty.kind == "fn_ptr":
        return f"struct __ail_cl_{ty_mangle(ty)}"
    if ty.kind == "generic":
        return "int64_t"
    return "int64_t"


def c_closure_struct_name(ty: Ty) -> str:
    return f"__ail_cl_{ty_mangle(ty)}"


def c_decl(ty: Ty, name: str) -> str:
    """Format a C11 variable/parameter declaration, handling fat closure structs cleanly."""
    return f"{c_type(ty)} {name}"

def escape_c_str(s: str) -> str:
    """Emit a strict ISO C11 string literal using UTF-8 octal byte escapes for non-ASCII."""
    out = ['"']
    for b in s.encode("utf-8"):
        if b == 0x22:  # "
            out.append('\\"')
        elif b == 0x5C:  # \
            out.append('\\\\')
        elif b == 0x0A:
            out.append('\\n')
        elif b == 0x0D:
            out.append('\\r')
        elif b == 0x09:
            out.append('\\t')
        elif 0x20 <= b <= 0x7E:
            out.append(chr(b))
        else:
            out.append(f"\\{b:03o}")
    out.append('"')
    return "".join(out)


def _is_c_lvalue(expr: Expr) -> bool:
    return isinstance(expr, (IdentExpr, FieldAccessExpr))


BUILTIN_C_MAP = {
    "argc": "ail_argc",
    "argv": "ail_argv",
    "assert": "ail_assert",
    "panic": "ail_panic",
    "now_ns": "ail_now_ns",
    "now_ms": "ail_now_ms",
    "peak_rss_kb": "ail_peak_rss_kb",
    "arena_new": "ail_arena_new",
    "arena_alloc": "ail_arena_alloc",
    "arena_reset": "ail_arena_reset",
    "arena_free": "ail_arena_free",
    "vec_i64_new": "ail_vec_i64_new",
    "vec_i64_push": "ail_vec_i64_push",
    "vec_i64_get": "ail_vec_i64_get",
    "vec_i64_set": "ail_vec_i64_set",
    "vec_i64_len": "ail_vec_i64_len",
    "vec_i64_pop": "ail_vec_i64_pop",
    "vec_i64_clear": "ail_vec_i64_clear",
    "vec_i64_free": "ail_vec_i64_free",
    "vec_f64_new": "ail_vec_f64_new",
    "vec_f64_push": "ail_vec_f64_push",
    "vec_f64_get": "ail_vec_f64_get",
    "vec_f64_set": "ail_vec_f64_set",
    "vec_f64_len": "ail_vec_f64_len",
    "vec_f64_clear": "ail_vec_f64_clear",
    "vec_f64_free": "ail_vec_f64_free",
    "vec_str_new": "ail_vec_str_new",
    "vec_str_push": "ail_vec_str_push",
    "vec_str_get": "ail_vec_str_get",
    "vec_str_set": "ail_vec_str_set",
    "vec_str_len": "ail_vec_str_len",
    "vec_str_pop": "ail_vec_str_pop",
    "vec_str_clear": "ail_vec_str_clear",
    "vec_str_clone": "ail_vec_str_clone",
    "vec_str_free": "ail_vec_str_free",
    "map_i64_new": "ail_map_i64_new",
    "map_i64_set": "ail_map_i64_set",
    "map_i64_has": "ail_map_i64_has",
    "map_i64_get": "ail_map_i64_get",
    "map_i64_del": "ail_map_i64_del",
    "map_i64_len": "ail_map_i64_len",
    "map_i64_clear": "ail_map_i64_clear",
    "map_i64_clone": "ail_map_i64_clone",
    "map_i64_keys": "ail_map_i64_keys",
    "map_i64_free": "ail_map_i64_free",
    "str_len": "ail_str_len",
    "str_eq": "ail_str_eq",
    "str_concat": "ail_str_concat",
    "str_starts_with": "ail_str_starts_with",
    "str_find": "ail_str_find",
    "str_slice": "ail_str_slice",
    "str_split_lines": "ail_str_split_lines",
    "str_byte_at": "ail_str_byte_at",
    "str_is_i64": "ail_str_is_i64",
    "str_parse_i64": "ail_str_parse_i64",
    "str_hash": "ail_str_hash",
    "fs_read": "ail_fs_read_to_string",
    "fs_write": "ail_fs_write_string",
    "string_new": "ail_string_new",
    "string_from": "ail_string_from",
    "string_len": "ail_string_len",
    "string_is_empty": "ail_string_is_empty",
    "string_push_str": "ail_string_push_str",
    "string_as_str": "ail_string_as_str",
    "string_clone": "ail_string_clone",
    "string_clear": "ail_string_clear",
    "string_eq": "ail_string_eq",
    "string_free": "ail_string_free",
    "fs_read_to_string": "ail_fs_read_string",
    "fs_write_string": "ail_fs_write_string",
    "fs_exists": "ail_fs_exists",
    "fs_remove": "ail_fs_remove",
    "fs_list_dir": "ail_fs_list_dir",
    "env_args": "ail_env_args",
    "env_get": "ail_env_get",
    "env_has": "ail_env_has",
    "env_cwd": "ail_env_cwd",
    "proc_exit": "ail_proc_exit",
    "proc_run": "ail_proc_run",
    "time_monotonic_ms": "ail_time_monotonic_ms",
    "time_unix_ms": "ail_time_unix_ms",
    "time_sleep_ms": "ail_time_sleep_ms",
    "json_is_valid": "ail_json_is_valid",
    "json_escape": "ail_json_escape",
    "json_has_key": "ail_json_has_key",
    "json_get_str": "ail_json_get_str",
    "json_get_i64": "ail_json_get_i64",
    "net_tcp_listen": "ail_net_tcp_listen",
    "net_tcp_local_port": "ail_net_tcp_local_port",
    "net_tcp_accept": "ail_net_tcp_accept",
    "net_tcp_connect": "ail_net_tcp_connect",
    "net_tcp_send": "ail_net_tcp_send",
    "net_tcp_recv": "ail_net_tcp_recv",
    "net_tcp_close": "ail_net_tcp_close",
    "count_lines": "ail_count_lines",
    "count_words": "ail_count_words",
    "mutex_i64_new": "ail_mutex_i64_new",
    "mutex_i64_get": "ail_mutex_i64_get",
    "mutex_i64_add": "ail_mutex_i64_add",
    "mutex_i64_free": "ail_mutex_i64_free",
    "channel_i64_new": "ail_channel_i64_new",
    "channel_i64_send": "ail_channel_i64_send",
    "channel_i64_recv": "ail_channel_i64_recv",
    "channel_i64_close": "ail_channel_i64_close",
    "channel_i64_free": "ail_channel_i64_free",
    "http_serve": "ail_http_serve",
    "tensor_zeros": "ail_tensor_zeros",
    "tensor_ones": "ail_tensor_ones",
    "tensor_fill": "ail_tensor_fill",
    "tensor_randn": "ail_tensor_randn",
    "tape_new": "ail_tape_new",
    "ad_tape_new": "ail_tape_new",
    "tape_reset": "ail_tape_reset",
    "tape_free": "ail_tape_free",
    "ad_tape_free": "ail_tape_free",
    "ad_var": "ail_ad_var",
    "ad_matmul": "ail_ad_matmul",
    "ad_add": "ail_ad_add",
    "ad_sub": "ail_ad_sub",
    "ad_mul": "ail_ad_mul",
    "ad_sum": "ail_ad_sum",
    "ad_add_bias": "ail_ad_add_bias",
    "ad_tanh": "ail_ad_tanh",
    "ad_relu": "ail_ad_relu",
    "ad_sigmoid": "ail_ad_sigmoid",
    "ad_mse": "ail_ad_mse",
    "ad_backward": "ail_ad_backward",
    "ad_scalar": "ail_ad_scalar",
    "ad_value": "ail_ad_value",
    "ad_grad": "ail_ad_grad",
    "ad_sgd_step": "ail_ad_sgd_step",
    "ad_zero_grad": "ail_ad_zero_grad",
    "block_idx_x": "ail_block_idx_x",
    "block_dim_x": "ail_block_dim_x",
    "thread_idx_x": "ail_thread_idx_x",
    "alloc_count": "ail_alloc_count",
    "alloc_count_reset": "ail_alloc_count_reset",
    "alloc_live_count": "ail_alloc_live_count",
    "alloc_live_reset": "ail_alloc_live_reset",
    "tensor_f32_randn": "ail_tensor_f32_randn",
    "elementwise_fma_bench_f32": "ail_elementwise_fma_bench_f32",
    "bench_channel_ops": "ail_bench_channel_ops",
    "bench_actor_msgs": "ail_bench_actor_msgs",
    "parallel_map_reduce_f64": "ail_parallel_map_reduce_f64",
    "fft_1d_bench": "ail_fft_1d_bench",
    "json_count_objects": "ail_json_count_objects",
    "grad_scalar": "ail_grad_scalar",
    "jvp_scalar": "ail_jvp_scalar",
    "hessian_scalar": "ail_hessian_scalar",
    "abs": "fabs",
    "safetensors_load": "ail_safetensors_load",
    "safetensors_load_named": "ail_safetensors_load_named",
    "gguf_save_header": "ail_gguf_save_header",
    "gguf_verify_magic": "ail_gguf_verify_magic",
    "py_eval_f64": "ail_py_eval_f64",
    "py_exec": "ail_py_exec",
}


class CBackend(CodegenBackend):
    name = "native"
    target_triple = "x86_64-unknown-linux-gnu"
    file_extension = ".c"

    def _c_fn_name(self, name: str) -> str:
        if name == "main":
            return "__ail_main"
        if name in self._user_fn_names:
            return f"__ail_fn_{name}"
        return name

    def emit(self, lir_module: LIRModule, options: Optional[Dict[str, Any]] = None) -> CodegenArtifact:
        opts = options or {}
        mode = opts.get("mode", "exe")  # "exe" | "test" | "bench" | "lib"
        self._release = bool(opts.get("release", False))
        self._user_fn_names: Set[str] = {
            fn.name for fn in lir_module.functions
            if not fn.is_extern_export and fn.name != "main"
        }
        out: List[str] = []
        out.append("/* Generated by AIL Compiler (ailc 3.3.0) — Strict ISO C11 Native Backend (RAII + TaskGroup) */")
        out.append('#include "ail_runtime.h"')
        out.append("")

        # 1. Extern C declarations (skip functions already declared in standard headers)
        std_headers = {"sqrt", "exp", "log", "sin", "cos", "tanh", "fabs", "pow", "puts", "printf", "strlen", "malloc", "free"}
        for ex in lir_module.externs:
            if ex.name in std_headers:
                continue
            plist = ", ".join(c_decl(t, c_ident(n)) for n, t in ex.params) or "void"
            out.append(f"extern {c_type(ex.return_type)} {ex.name}({plist});")
        if lir_module.externs:
            out.append("")

        # 1b. Enum & Const definitions
        self._enums = getattr(lir_module, "enums", {})
        self._consts = getattr(lir_module, "consts", {})
        for ename, variants in self._enums.items():
            for vname, vval in variants.items():
                out.append(f"static const int64_t __ail_enum_{ename}_{vname} = {vval}LL;")
        if self._enums:
            out.append("")
        for cname, (cty, cexpr) in self._consts.items():
            cpre: List[str] = []
            dummy_fn = MIRFunction("__const__", [], TY_VOID, [], {}, {}, False, False, False, False, "", Span())
            cval = self._emit_expr(cexpr, dummy_fn, {}, cpre, [0])
            out.append(f"static const {c_type(cty)} {c_ident(cname)} = {cval};")
        if self._consts:
            out.append("")

        # 2. Struct definitions (already topologically sorted by lir.py)
        self._tagged_enums = getattr(lir_module, "tagged_enums", {})
        for st in lir_module.structs.values():
            out.append(f"struct {st.name} {{")
            for fname, fty in st.fields:
                out.append(f"    {c_decl(fty, c_ident(fname))};")
            out.append("};")
            out.append("")

        # 2b. Tagged Enum (ADT) definitions
        for ename, hen in self._tagged_enums.items():
            out.append(f"struct {ename} {{")
            out.append("    int32_t tag;")
            out.append("    union {")
            has_any_payload = False
            for vname, _vtag, ptys in hen.variants:
                if ptys:
                    has_any_payload = True
                    fields_c = " ".join(f"{c_decl(pt, f'_{pi}')};" for pi, pt in enumerate(ptys))
                    out.append(f"        struct {{ {fields_c} }} {c_ident(vname)};")
            if not has_any_payload:
                out.append("        int __unit;")
            out.append("    } data;")
            out.append("};")
            out.append("")

        # 3. Kernel arg structs & strict-C11 launch helpers (replaces GNU statement expressions)
        kernels = {fn.name: fn for fn in lir_module.functions if fn.is_kernel}
        for kname, kfn in kernels.items():
            out.append("typedef struct {")
            for pname, pty, _ in kfn.params:
                out.append(f"    {c_type(pty)} {c_ident(pname)};")
            out.append(f"}} __ail_kargs_{kname};")
            out.append(f"static void __ail_kentry_{kname}(void* __raw);")
            kparams = ", ".join(
                ["int64_t __grid", "int64_t __block"]
                + [f"{c_type(pty)} {c_ident(pname)}" for pname, pty, _ in kfn.params]
            )
            out.append(f"static inline void __ail_launch_{kname}({kparams}) {{")
            inits = ", ".join(f".{c_ident(pname)} = {c_ident(pname)}" for pname, _, _ in kfn.params)
            out.append(f"    __ail_kargs_{kname} __ka = {{ {inits} }};")
            out.append(f"    ail_launch_kernel_1d(__grid, __block, __ail_kentry_{kname}, &__ka);")
            out.append("}")
            out.append("")

        # 4. Spawn helper functions collector
        spawn_helpers: List[str] = []
        spawn_counter = [0]
        tmp_counter = [0]

        # 4b. Identify droppable structs and custom Drop hooks
        self._structs = lir_module.structs
        self._custom_drop_structs = {
            fn.name[:-6]
            for fn in lir_module.functions
            if fn.name.endswith("__drop") and fn.name[:-6] in lir_module.structs
        }
        droppable_struct_names = [
            st.name for st in lir_module.structs.values()
            if is_droppable_type(Ty("struct", name=st.name), lir_module.structs, self._custom_drop_structs, tagged_enums=self._tagged_enums)
        ]
        droppable_enum_names = [
            ename for ename in self._tagged_enums
            if is_droppable_type(Ty("enum", name=ename), lir_module.structs, self._custom_drop_structs, tagged_enums=self._tagged_enums)
        ]

        # 4b. Collect and emit fat closure handle structs (`struct __ail_cl_<mangle>`) & env structs
        fn_ptr_types: Dict[str, Ty] = {}
        def _reg_ty(t: Optional[Ty]) -> None:
            if t is None:
                return
            if t.kind == "fn_ptr":
                m = ty_mangle(t)
                if m not in fn_ptr_types:
                    fn_ptr_types[m] = t
                for pt in t.fn_params:
                    _reg_ty(pt)
                _reg_ty(t.inner)
            elif t.kind in ("ref", "ptr") and t.inner:
                _reg_ty(t.inner)
        for st in lir_module.structs.values():
            for _, ft in st.fields:
                _reg_ty(ft)
        for hen in self._tagged_enums.values():
            for _, _, ptys in hen.variants:
                for pt in ptys:
                    _reg_ty(pt)
        for fn in lir_module.functions:
            for _, pty, _ in fn.params:
                _reg_ty(pty)
            _reg_ty(fn.return_type)
            for et in fn.expr_types.values():
                _reg_ty(et)
            for _, cty in getattr(fn, "_captures", []):
                _reg_ty(cty)
        for m, fpty in fn_ptr_types.items():
            ret_c = c_type(fpty.inner) if fpty.inner else "void"
            p_parts = ["void*"] + [c_type(pt) for pt in fpty.fn_params]
            out.append(f"struct __ail_cl_{m} {{ {ret_c} (*fn)({', '.join(p_parts)}); void* env; }};")
        for fn in lir_module.functions:
            caps = getattr(fn, "_captures", [])
            if getattr(fn, "_is_closure", False) and caps:
                cid = getattr(fn, "_closure_id", 0)
                fields_c = " ".join(f"{c_decl(cty, c_ident(cnm))};" for cnm, cty in caps)
                out.append(f"struct __ail_env_{cid} {{ {fields_c} }};")
        if fn_ptr_types:
            out.append("")

        self._fn_by_name = {fn.name: fn for fn in lir_module.functions}
        self._needed_trampolines: Dict[str, MIRFunction] = {}

        # 5. Forward declarations of user functions
        for fn in lir_module.functions:
            c_name = self._c_fn_name(fn.name)
            if getattr(fn, "_is_closure", False):
                p_list = ["void* __ail_env_ptr"] + [c_decl(pty, c_ident(pname)) for pname, pty, _ in fn.params]
                plist = ", ".join(p_list)
            else:
                plist = ", ".join(c_decl(pty, c_ident(pname)) for pname, pty, _ in fn.params) or "void"
            prefix = "" if fn.is_extern_export else "static "
            out.append(f"{prefix}{c_type(fn.return_type)} {c_name}({plist});")
        for sname in droppable_struct_names:
            out.append(f"static void __ail_drop_{sname}(struct {sname}* __self);")
        for ename in droppable_enum_names:
            out.append(f"static void __ail_drop_enum_{ename}(struct {ename}* __self);")
        out.append("")

        # 5b. Emit deterministic RAII struct drop helpers
        for sname in droppable_struct_names:
            st = lir_module.structs[sname]
            out.append(f"static void __ail_drop_{sname}(struct {sname}* __self) {{")
            out.append("    if (!__self) return;")
            if sname in self._custom_drop_structs:
                out.append(f"    {self._c_fn_name(sname + '__drop')}(__self);")
            for fname, fty in reversed(st.fields):
                if is_droppable_type(fty, lir_module.structs, self._custom_drop_structs, tagged_enums=self._tagged_enums):
                    out.append(f"    {self._drop_call(f'__self->{c_ident(fname)}', fty)}")
            out.append("}")
            out.append("")

        for ename in droppable_enum_names:
            hen = self._tagged_enums[ename]
            out.append(f"static void __ail_drop_enum_{ename}(struct {ename}* __self) {{")
            out.append("    if (!__self) return;")
            out.append("    switch (__self->tag) {")
            for vname, vtag, ptys in hen.variants:
                drop_lines = []
                for pi, pt in reversed(list(enumerate(ptys))):
                    if is_droppable_type(pt, lir_module.structs, self._custom_drop_structs, tagged_enums=self._tagged_enums):
                        drop_lines.append(self._drop_call(f"__self->data.{c_ident(vname)}._{pi}", pt))
                if drop_lines:
                    out.append(f"        case {vtag}: {{")
                    for dl in drop_lines:
                        out.append(f"            {dl}")
                    out.append("            break;")
                    out.append("        }")
            out.append("        default: break;")
            out.append("    }")
            out.append("}")
            out.append("")

        # 6. Emit function bodies
        fn_defs: List[str] = []
        for fn in lir_module.functions:
            c_name = self._c_fn_name(fn.name)
            is_cl = getattr(fn, "_is_closure", False)
            caps = getattr(fn, "_captures", [])
            if is_cl:
                p_list = ["void* __ail_env_ptr"] + [c_decl(pty, c_ident(pname)) for pname, pty, _ in fn.params]
                plist = ", ".join(p_list)
            else:
                plist = ", ".join(c_decl(pty, c_ident(pname)) for pname, pty, _ in fn.params) or "void"
            prefix = "" if fn.is_extern_export else "static "
            has_spawns = self._has_spawn(fn.body)
            lines: List[str] = [f"{prefix}{c_type(fn.return_type)} {c_name}({plist}) {{"]
            if is_cl:
                if caps:
                    cid = getattr(fn, "_closure_id", 0)
                    lines.append(f"    const struct __ail_env_{cid}* __ail_env = (const struct __ail_env_{cid}*)__ail_env_ptr;")
                    for cnm, cty in caps:
                        ci = c_ident(cnm)
                        lines.append(f"    {c_decl(cty, ci)} = __ail_env->{ci}; (void){ci};")
                else:
                    lines.append("    (void)__ail_env_ptr;")
            if has_spawns:
                lines.append("    AilTaskGroup __ail_tg = ail_task_group_new();")
            param_drops: List[Tuple[str, Ty, str]] = []
            for pname, pty, _ in fn.params:
                if (
                    is_droppable_type(pty, lir_module.structs, self._custom_drop_structs, tagged_enums=self._tagged_enums)
                    and pty.kind not in COPY_HANDLE_KINDS
                    and pty.kind not in ("ref", "ptr")
                ):
                    flag = f"__ail_live_{c_ident(pname)}_{tmp_counter[0]}"
                    tmp_counter[0] += 1
                    lines.append(f"    bool {flag} = true;")
                    param_drops.append((pname, pty, flag))
            drop_scopes: List[List[Tuple[str, Ty, str]]] = [param_drops]
            if (not self._release) and getattr(fn, "preconditions", None):
                for pre_expr, pre_txt in fn.preconditions:
                    pre_stmts: List[str] = []
                    pre_td: List[Tuple[str, Ty]] = []
                    cond_c = self._emit_expr(pre_expr, fn, kernels, pre_stmts, tmp_counter, pre_td)
                    self._emit_pre(pre_stmts, lines, "    ")
                    fn_file = escape_c_str(fn.span.file if fn.span else "")
                    fn_line = pre_expr.span.line if getattr(pre_expr, "span", None) else (fn.span.line if fn.span else 0)
                    lines.append(
                        f'    if (!({cond_c})) ail_contract_fail("pre", {escape_c_str(fn.name)}, {escape_c_str(pre_txt)}, {fn_file}, {fn_line});'
                    )
                    self._emit_temp_drops(pre_td, lines, "    ")
            self._emit_stmts(
                fn.body, fn, kernels, spawn_helpers, spawn_counter, tmp_counter, lines,
                indent=1, in_scope={pname for pname, _, _ in fn.params}, has_spawns=has_spawns,
                drop_scopes=drop_scopes, loop_depth_stack=[],
            )
            if has_spawns:
                lines.append("    ail_task_group_join_all(&__ail_tg);")
            # Emit scope-exit drops for function scope (unless body ends in an unconditional return)
            ends_with_ret = bool(fn.body) and isinstance(fn.body[-1], ReturnStmt)
            if not ends_with_ret:
                self._emit_scope_drops(drop_scopes[-1], lines, "    ")
            lines.append("}")
            lines.append("")
            fn_defs.append("\n".join(lines))

            if fn.is_kernel:
                klines = [f"static void __ail_kentry_{fn.name}(void* __raw) {{"]
                klines.append(f"    __ail_kargs_{fn.name}* __a = (__ail_kargs_{fn.name}*)__raw;")
                call_args = ", ".join(f"__a->{c_ident(pname)}" for pname, _, _ in fn.params)
                klines.append(f"    {self._c_fn_name(fn.name)}({call_args});")
                klines.append("}")
                klines.append("")
                fn_defs.append("\n".join(klines))

        if spawn_helpers:
            out.extend(spawn_helpers)
            out.append("")
        if self._needed_trampolines:
            for tname, tfn in self._needed_trampolines.items():
                p_list = ["void* __ail_env_ptr"] + [c_decl(pty, c_ident(pname)) for pname, pty, _ in tfn.params]
                a_list = [c_ident(pname) for pname, _, _ in tfn.params]
                ret_kw = "" if tfn.return_type.kind == "void" else "return "
                out.append(f"static inline {c_type(tfn.return_type)} __ail_tramp_{tname}({', '.join(p_list)}) {{ (void)__ail_env_ptr; {ret_kw}{self._c_fn_name(tname)}({', '.join(a_list)}); }}")
            out.append("")
        out.extend(fn_defs)

        # 7. Entry point (main / test runner / bench runner)
        if mode == "exe":
            has_main = any(fn.name == "main" for fn in lir_module.functions)
            if has_main:
                main_fn = next(fn for fn in lir_module.functions if fn.name == "main")
                out.append("int main(int argc, char** argv) {")
                out.append("    ail_init_args(argc, argv);")
                if main_fn.return_type.kind == "void":
                    out.append("    __ail_main();")
                    out.append("    return 0;")
                else:
                    out.append("    return (int)__ail_main();")
                out.append("}")
        elif mode == "test":
            test_fns = [fn for fn in lir_module.functions if fn.is_test]
            prop_fns = [fn for fn in lir_module.functions if getattr(fn, "is_prop", False)]
            total_cases = len(test_fns) + len(prop_fns)
            out.append("static uint64_t __ail_prop_next(uint64_t* st) {")
            out.append("    uint64_t z = (*st += 0x9e3779b97f4a7c15ULL);")
            out.append("    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ULL;")
            out.append("    z = (z ^ (z >> 27)) * 0x94d049bb133111ebULL;")
            out.append("    return z ^ (z >> 31);")
            out.append("}")
            out.append("int main(int argc, char** argv) {")
            out.append("    ail_init_args(argc, argv);")
            out.append('    const char* __seed_env = getenv("AIL_TEST_SEED");')
            out.append("    int64_t __prop_seed = (__seed_env && __seed_env[0]) ? strtoll(__seed_env, NULL, 10) : 20261220LL;")
            out.append("    static const int64_t __edges[8] = {0, 1, -1, 2, -2, 7, -7, 42};")
            out.append(f'    printf("Running %d AIL tests...\\n", {total_cases});')
            for tfn in test_fns:
                out.append(f'    printf("  test {tfn.name} ... "); fflush(stdout);')
                out.append(f"    {self._c_fn_name(tfn.name)}();")
                out.append('    printf("ok\\n");')
            for pfn in prop_fns:
                iters = getattr(pfn, "prop_iters", 50)
                arity = len(pfn.params)
                out.append(f'    printf("  prop {pfn.name} ({iters} iters) ... "); fflush(stdout);')
                out.append("    {")
                out.append(f"        uint64_t __st = (uint64_t)__prop_seed ^ 0x{__import__('zlib').crc32(pfn.name.encode('utf-8')) & 0xffffffff:08x}ULL;")
                out.append(f"        for (int64_t __it = 0; __it < {iters}; ++__it) {{")
                call_args = []
                out.append(f"            int64_t __raw_args[{max(1, arity)}] = {{0}};")
                for pi, (pname, pty, _) in enumerate(pfn.params):
                    out.append(f"            int64_t __v{pi} = (__it < 8) ? __edges[(__it + {pi}) & 7] : ((int64_t)(__ail_prop_next(&__st) % 2001ULL) - 1000LL);")
                    out.append(f"            __raw_args[{pi}] = __v{pi};")
                    if pty.kind == "bool":
                        call_args.append(f"((__v{pi} & 1) != 0)")
                    elif pty.kind in ("f64", "f32"):
                        call_args.append(f"((double)__v{pi} * 0.5)")
                    else:
                        call_args.append(f"__v{pi}")
                out.append(f"            if (!{self._c_fn_name(pfn.name)}({', '.join(call_args)})) {{")
                out.append(f"                ail_prop_fail_i64({escape_c_str(pfn.name)}, __prop_seed, __it, __raw_args, {arity});")
                out.append("            }")
                out.append("        }")
                out.append("    }")
                out.append('    printf("ok\\n");')
            out.append(f'    printf("test result: ok. {total_cases} passed; 0 failed\\n");')
            out.append("    return 0;")
            out.append("}")
        elif mode == "bench":
            bench_fns = [fn for fn in lir_module.functions if fn.is_bench]
            out.append("int main(int argc, char** argv) {")
            out.append("    ail_init_args(argc, argv);")
            for bfn in bench_fns:
                out.append("    {")
                out.append("        int64_t __t0 = ail_now_ns();")
                out.append(f"        {self._c_fn_name(bfn.name)}();")
                out.append("        int64_t __t1 = ail_now_ns();")
                out.append(f'        printf("bench {bfn.name}: %.3f ms (peak RSS: %lld KB)\\n", (double)(__t1 - __t0) / 1e6, (long long)ail_peak_rss_kb());')
                out.append("    }")
            out.append("    return 0;")
            out.append("}")

        code = "\n".join(out) + "\n"
        return CodegenArtifact(target="native", filename="output.c", content=code.encode("utf-8"), is_binary=False)

    def _has_spawn(self, stmts: List[Stmt]) -> bool:
        for s in stmts:
            if isinstance(s, SpawnStmt):
                return True
            if isinstance(s, IfStmt) and (self._has_spawn(s.then_body) or self._has_spawn(s.else_body)):
                return True
            if isinstance(s, (WhileStmt, ForStmt)) and self._has_spawn(s.body):
                return True
        return False

    def _next_tmp(self, tmp_counter: List[int]) -> str:
        tmp_counter[0] += 1
        return f"__ail_tmp_{tmp_counter[0]}"

    def _collect_referenced_vars(self, stmts: List[Stmt], bound: Optional[set] = None) -> set:
        """Collect all IdentExpr names referenced in `stmts` that are not locally bound inside `stmts`."""
        local_bound = set(bound) if bound is not None else set()
        refs: set = set()

        def walk_expr(e: Optional[Expr], bnd: Optional[set] = None) -> None:
            if e is None:
                return
            eff_bound = bnd if bnd is not None else local_bound
            if isinstance(e, IdentExpr):
                if e.name not in eff_bound:
                    refs.add(e.name)
            elif isinstance(e, UnaryExpr):
                walk_expr(e.operand, eff_bound)
            elif isinstance(e, BinaryExpr):
                walk_expr(e.left, eff_bound)
                walk_expr(e.right, eff_bound)
            elif isinstance(e, CallExpr):
                walk_expr(e.callee, eff_bound)
                for a in e.args:
                    walk_expr(a, eff_bound)
            elif isinstance(e, MethodCallExpr):
                walk_expr(e.receiver, eff_bound)
                for a in e.args:
                    walk_expr(a, eff_bound)
            elif isinstance(e, FieldAccessExpr):
                walk_expr(e.receiver, eff_bound)
            elif isinstance(e, IndexExpr):
                walk_expr(e.receiver, eff_bound)
                walk_expr(e.index, eff_bound)
            elif isinstance(e, StructLitExpr):
                for _, fv in e.fields:
                    walk_expr(fv, eff_bound)
            elif isinstance(e, ArrayLitExpr):
                for el in e.elements:
                    walk_expr(el, eff_bound)
            elif isinstance(e, CastExpr):
                walk_expr(e.expr, eff_bound)
            elif isinstance(e, AwaitExpr):
                walk_expr(e.expr, eff_bound)
            elif isinstance(e, LaunchExpr):
                walk_expr(e.grid_dim, eff_bound)
                walk_expr(e.block_dim, eff_bound)
                for a in e.args:
                    walk_expr(a, eff_bound)
            elif isinstance(e, FStringExpr):
                for part in e.parts:
                    if not isinstance(part, str):
                        walk_expr(part, eff_bound)
            elif isinstance(e, TupleLitExpr):
                for el in e.elements:
                    walk_expr(el, eff_bound)
            elif isinstance(e, TryExpr):
                walk_expr(e.expr, eff_bound)
            elif isinstance(e, IfExpr):
                walk_expr(e.cond, eff_bound)
                walk_stmts(e.then_stmts, eff_bound)
                walk_expr(e.then_expr, eff_bound)
                walk_stmts(e.else_stmts, eff_bound)
                walk_expr(e.else_expr, eff_bound)
            elif isinstance(e, MatchExpr):
                walk_expr(e.scrutinee, eff_bound)
                for arm in e.arms:
                    ab = set(eff_bound)
                    if arm.pattern.kind == "ident" and arm.pattern.variant_name:
                        ab.add(arm.pattern.variant_name)
                    elif arm.pattern.kind == "variant":
                        for b in arm.pattern.bindings:
                            if b != "_":
                                ab.add(b)
                    walk_stmts(arm.body_stmts, ab)
                    walk_expr(arm.body_expr, ab)
            elif isinstance(e, ClosureExpr):
                cb = set(eff_bound) | {p.name for p in e.params}
                walk_stmts(e.body_stmts, cb)
                walk_expr(e.body_expr, cb)

        def walk_stmts(ss: List[Stmt], bnd: set) -> None:
            cur_bound = set(bnd)
            for st in ss:
                if isinstance(st, LetStmt):
                    walk_expr(st.value, cur_bound)
                    cur_bound.add(st.name)
                elif isinstance(st, LetTupleStmt):
                    walk_expr(st.value, cur_bound)
                    for nm in st.names:
                        cur_bound.add(nm)
                elif isinstance(st, AssignStmt):
                    walk_expr(st.target, cur_bound)
                    walk_expr(st.value, cur_bound)
                elif isinstance(st, ReturnStmt):
                    walk_expr(st.value, cur_bound)
                elif isinstance(st, ExprStmt):
                    walk_expr(st.expr, cur_bound)
                elif isinstance(st, IfStmt):
                    walk_expr(st.cond, cur_bound)
                    walk_stmts(st.then_body, cur_bound)
                    walk_stmts(st.else_body, cur_bound)
                elif isinstance(st, WhileStmt):
                    walk_expr(st.cond, cur_bound)
                    walk_stmts(st.body, cur_bound)
                elif isinstance(st, ForStmt):
                    walk_expr(st.start, cur_bound)
                    walk_expr(st.end, cur_bound)
                    nb = set(cur_bound)
                    nb.add(st.var_name)
                    walk_stmts(st.body, nb)
                elif isinstance(st, SpawnStmt):
                    walk_stmts(st.body, cur_bound)

        walk_stmts(stmts, local_bound)
        return refs

    def _emit_pre(self, pre: List[str], lines: List[str], pad: str) -> None:
        for p in pre:
            for pline in p.splitlines():
                lines.append(f"{pad}{pline}")



    def _drop_call(self, var_c: str, ty: Ty) -> str:
        if ty.kind == "tensor":
            if ty.dtype == "f32":
                return f"ail_tensor_f32_free(&({var_c}));"
            return f"ail_tensor_free(&({var_c}));"
        if ty.kind == "tensor_f32":
            return f"ail_tensor_f32_free(&({var_c}));"
        if ty.kind == "vec_i64":
            return f"ail_vec_i64_free(&({var_c}));"
        if ty.kind == "vec_f64":
            return f"ail_vec_f64_free(&({var_c}));"
        if ty.kind == "vec_str":
            return f"ail_vec_str_free(&({var_c}));"
        if ty.kind == "map_i64":
            return f"ail_map_i64_free(&({var_c}));"
        if ty.kind == "string":
            return f"ail_string_free(&({var_c}));"
        if ty.kind == "arena":
            return f"ail_arena_free(&({var_c}));"
        if ty.kind == "tape":
            return f"ail_tape_free({var_c});"
        if ty.kind == "mutex_i64":
            return f"ail_mutex_i64_free({var_c});"
        if ty.kind == "channel_i64":
            return f"ail_channel_i64_free({var_c});"
        if ty.kind == "struct":
            return f"__ail_drop_{ty.name}(&({var_c}));"
        if ty.kind == "enum":
            return f"__ail_drop_enum_{ty.name}(&({var_c}));"
        return ""

    def _emit_scope_drops(self, scope_entries: List[Tuple[str, Ty, str]], lines: List[str], pad: str) -> None:
        for vname, vty, flag in reversed(scope_entries):
            dc = self._drop_call(c_ident(vname), vty)
            if dc:
                lines.append(f"{pad}if ({flag}) {{ {dc} {flag} = false; }}")

    def _emit_temp_drops(self, temp_drops: List[Tuple[str, Ty]], lines: List[str], pad: str) -> None:
        for tname, tty in reversed(temp_drops):
            dc = self._drop_call(tname, tty)
            if dc:
                lines.append(f"{pad}{dc}")

    def _find_drop_entry(
        self, name: str, drop_scopes: Optional[List[List[Tuple[str, Ty, str]]]]
    ) -> Optional[Tuple[str, Ty, str]]:
        if not drop_scopes:
            return None
        for sc in reversed(drop_scopes):
            for entry in reversed(sc):
                if entry[0] == name:
                    return entry
        return None

    def _mark_moved_expr(
        self,
        expr: Optional[Expr],
        drop_scopes: Optional[List[List[Tuple[str, Ty, str]]]],
        is_move_ctx: bool,
        lines: List[str],
        pad: str,
    ) -> None:
        if expr is None or not drop_scopes:
            return
        if isinstance(expr, IdentExpr) and is_move_ctx:
            entry = self._find_drop_entry(expr.name, drop_scopes)
            if entry is not None and entry[1].kind not in COPY_HANDLE_KINDS:
                lines.append(f"{pad}{entry[2]} = false;")
            return
        if isinstance(expr, StructLitExpr):
            for _, fv in expr.fields:
                self._mark_moved_expr(fv, drop_scopes, True, lines, pad)
            return
        if isinstance(expr, (TupleLitExpr, ArrayLitExpr)):
            for el in expr.elements:
                self._mark_moved_expr(el, drop_scopes, True, lines, pad)
            return
        if isinstance(expr, TryExpr):
            self._mark_moved_expr(expr.expr, drop_scopes, True, lines, pad)
            return
        if isinstance(expr, FStringExpr):
            for part in expr.parts:
                if not isinstance(part, str):
                    self._mark_moved_expr(part, drop_scopes, False, lines, pad)
            return
        if isinstance(expr, CallExpr):
            cname = expr.callee.name if isinstance(expr.callee, IdentExpr) else ""
            free_fns = {
                "tensor_free", "tensor_f32_free", "vec_i64_free", "vec_f64_free", "vec_str_free", "map_i64_free", "string_free",
                "arena_free", "tape_free", "ad_tape_free", "mutex_i64_free", "channel_i64_free",
            }
            if cname in free_fns and expr.args:
                a0 = expr.args[0]
                target_name = None
                if isinstance(a0, IdentExpr):
                    target_name = a0.name
                elif isinstance(a0, UnaryExpr) and a0.op in ("&", "&mut") and isinstance(a0.operand, IdentExpr):
                    target_name = a0.operand.name
                if target_name is not None:
                    entry = self._find_drop_entry(target_name, drop_scopes)
                    if entry is not None:
                        lines.append(f"{pad}{entry[2]} = false;")
                return
            borrowing_builtins = {
                "tensor_get", "tensor_set", "tensor_add", "tensor_sub", "tensor_mul",
                "tensor_fma", "tensor_fma_relu", "tensor_relu", "tensor_tanh", "tensor_sigmoid",
                "tensor_matmul", "tensor_transpose", "tensor_sum", "tensor_mean",
                "tensor_print", "tensor_clone", "tensor_free", "ad_var",
                "tensor_f32_sum", "tensor_f32_matmul", "tensor_f32_free",
                "scaled_dot_product_attention", "lora_forward", "moe_top1_forward",
                "safetensors_save", "print", "println",
                "vec_map", "vec_filter", "vec_fold",
                "vec_i64_len", "vec_i64_get", "vec_f64_len", "vec_f64_get", "vec_str_len", "vec_str_get", "vec_str_clone", "map_i64_len", "map_i64_has", "map_i64_get", "map_i64_clone", "map_i64_keys", "string_len", "string_is_empty", "string_as_str", "string_clone", "string_eq",
            }
            move_args = cname not in borrowing_builtins
            for a in expr.args:
                if isinstance(a, UnaryExpr) and a.op in ("&", "&mut"):
                    continue
                self._mark_moved_expr(a, drop_scopes, move_args, lines, pad)
            return
        if isinstance(expr, MethodCallExpr):
            if expr.method == "free" and isinstance(expr.receiver, IdentExpr):
                entry = self._find_drop_entry(expr.receiver.name, drop_scopes)
                if entry is not None:
                    lines.append(f"{pad}{entry[2]} = false;")
            for a in expr.args:
                self._mark_moved_expr(a, drop_scopes, False, lines, pad)

    def _is_owned_handle_init(self, expr: Optional[Expr]) -> bool:
        if isinstance(expr, CallExpr) and isinstance(expr.callee, IdentExpr):
            return expr.callee.name in ("mutex_i64_new", "tape_new", "ad_tape_new", "channel_i64_new")
        return False

    def _emit_stmts(
        self,
        stmts: List[Stmt],
        fn: MIRFunction,
        kernels: Dict[str, MIRFunction],
        spawn_helpers: List[str],
        spawn_counter: List[int],
        tmp_counter: List[int],
        lines: List[str],
        indent: int,
        in_scope: Optional[set] = None,
        has_spawns: bool = False,
        drop_scopes: Optional[List[List[Tuple[str, Ty, str]]]] = None,
        loop_depth_stack: Optional[List[int]] = None,
    ) -> None:
        scope = set(in_scope) if in_scope is not None else set()
        if drop_scopes is None:
            drop_scopes = [[]]
        if loop_depth_stack is None:
            loop_depth_stack = []
        pad = "    " * indent
        structs = getattr(self, "_structs", {})
        custom_drops = getattr(self, "_custom_drop_structs", set())
        for si, s in enumerate(stmts):
            pre: List[str] = []
            temp_drops: List[Tuple[str, Ty]] = []
            if isinstance(s, LetTupleStmt):
                val_ty = fn.expr_types.get(id(s.value), TY_I64)
                val_c = self._emit_expr(s.value, fn, kernels, pre, tmp_counter, temp_drops)
                self._emit_pre(pre, lines, pad)
                tup_tmp = self._next_tmp(tmp_counter)
                lines.append(f"{pad}{c_type(val_ty)} {tup_tmp} = {val_c};")
                self._mark_moved_expr(s.value, drop_scopes, True, lines, pad)
                self._emit_temp_drops(temp_drops, lines, pad)
                if val_ty.kind == "struct" and val_ty.name in structs:
                    for nm, (fname, fty) in zip(s.names, structs[val_ty.name].fields):
                        lines.append(f"{pad}{c_decl(fty, c_ident(nm))} = {tup_tmp}.{fname};")
                        scope.add(nm)
                        if is_droppable_type(fty, structs, custom_drops, tagged_enums=getattr(self, '_tagged_enums', {})) and fty.kind not in ("ref", "ptr") and fty.kind not in COPY_HANDLE_KINDS:
                            flag = f"__ail_live_{c_ident(nm)}_{tmp_counter[0]}"
                            tmp_counter[0] += 1
                            lines.append(f"{pad}bool {flag} = true;")
                            drop_scopes[-1].append((nm, fty, flag))
            elif isinstance(s, LetStmt):
                loc = fn.locals_map.get(s.name)
                ty = loc.ty if loc else fn.expr_types.get(id(s.value), TY_I64)
                val_c = self._emit_expr(s.value, fn, kernels, pre, tmp_counter, temp_drops) if s.value is not None else "0"
                self._emit_pre(pre, lines, pad)
                lines.append(f"{pad}{c_decl(ty, c_ident(s.name))} = {val_c};")
                self._mark_moved_expr(s.value, drop_scopes, True, lines, pad)
                self._emit_temp_drops(temp_drops, lines, pad)
                scope.add(s.name)
                if is_droppable_type(ty, structs, custom_drops, tagged_enums=getattr(self, '_tagged_enums', {})) and ty.kind not in ("ref", "ptr"):
                    if ty.kind not in COPY_HANDLE_KINDS or self._is_owned_handle_init(s.value):
                        flag = f"__ail_live_{c_ident(s.name)}_{tmp_counter[0]}"
                        tmp_counter[0] += 1
                        lines.append(f"{pad}bool {flag} = true;")
                        drop_scopes[-1].append((s.name, ty, flag))
            elif isinstance(s, AssignStmt):
                target_entry = (
                    self._find_drop_entry(s.target.name, drop_scopes)
                    if isinstance(s.target, IdentExpr) and s.op == "="
                    else None
                )
                if target_entry is not None:
                    rhs = self._emit_expr(s.value, fn, kernels, pre, tmp_counter, temp_drops)
                    self._emit_pre(pre, lines, pad)
                    tmp_v = self._next_tmp(tmp_counter)
                    lines.append(f"{pad}{c_type(target_entry[1])} {tmp_v} = {rhs};")
                    self._mark_moved_expr(s.value, drop_scopes, True, lines, pad)
                    self._emit_temp_drops(temp_drops, lines, pad)
                    dc = self._drop_call(c_ident(s.target.name), target_entry[1])
                    if dc:
                        lines.append(f"{pad}if ({target_entry[2]}) {{ {dc} }}")
                    lines.append(f"{pad}{c_ident(s.target.name)} = {tmp_v};")
                    lines.append(f"{pad}{target_entry[2]} = true;")
                else:
                    lhs = self._emit_expr(s.target, fn, kernels, pre, tmp_counter, temp_drops)
                    rhs = self._emit_expr(s.value, fn, kernels, pre, tmp_counter, temp_drops)
                    self._emit_pre(pre, lines, pad)
                    lines.append(f"{pad}{lhs} {s.op} {rhs};")
                    self._mark_moved_expr(s.value, drop_scopes, True, lines, pad)
                    self._emit_temp_drops(temp_drops, lines, pad)
            elif isinstance(s, ReturnStmt):
                if s.value is None or fn.return_type.kind == "void":
                    if s.value is not None:
                        val_c = self._emit_expr(s.value, fn, kernels, pre, tmp_counter, temp_drops)
                        self._emit_pre(pre, lines, pad)
                        lines.append(f"{pad}{val_c};")
                        self._mark_moved_expr(s.value, drop_scopes, True, lines, pad)
                        self._emit_temp_drops(temp_drops, lines, pad)
                    if has_spawns:
                        lines.append(f"{pad}ail_task_group_join_all(&__ail_tg);")
                    for sc in reversed(drop_scopes):
                        self._emit_scope_drops(sc, lines, pad)
                    lines.append(f"{pad}return;")
                else:
                    val_c = self._emit_expr(s.value, fn, kernels, pre, tmp_counter, temp_drops)
                    self._emit_pre(pre, lines, pad)
                    has_post = (not self._release) and bool(getattr(fn, "postconditions", None))
                    need_tmp = has_spawns or bool(temp_drops) or any(bool(sc) for sc in drop_scopes) or has_post
                    if need_tmp:
                        ret_tmp = self._next_tmp(tmp_counter)
                        lines.append(f"{pad}{c_type(fn.return_type)} {ret_tmp} = {val_c};")
                        if has_post:
                            lines.append(f"{pad}{{")
                            lines.append(f"{pad}    {c_type(fn.return_type)} result = {ret_tmp};")
                            for post_expr, post_txt in fn.postconditions:
                                p_pre: List[str] = []
                                p_td: List[Tuple[str, Ty]] = []
                                pcond_c = self._emit_expr(post_expr, fn, kernels, p_pre, tmp_counter, p_td)
                                self._emit_pre(p_pre, lines, pad + "    ")
                                fn_file = escape_c_str(fn.span.file if fn.span else "")
                                fn_line = post_expr.span.line if getattr(post_expr, "span", None) else (fn.span.line if fn.span else 0)
                                lines.append(
                                    f'{pad}    if (!({pcond_c})) ail_contract_fail("post", {escape_c_str(fn.name)}, {escape_c_str(post_txt)}, {fn_file}, {fn_line});'
                                )
                                self._emit_temp_drops(p_td, lines, pad + "    ")
                            lines.append(f"{pad}}}")
                        # If returning a local handle or non-Copy variable directly, transfer ownership out
                        if isinstance(s.value, IdentExpr):
                            rentry = self._find_drop_entry(s.value.name, drop_scopes)
                            if rentry is not None:
                                lines.append(f"{pad}{rentry[2]} = false;")
                        else:
                            self._mark_moved_expr(s.value, drop_scopes, True, lines, pad)
                        self._emit_temp_drops(temp_drops, lines, pad)
                        if has_spawns:
                            lines.append(f"{pad}ail_task_group_join_all(&__ail_tg);")
                        for sc in reversed(drop_scopes):
                            self._emit_scope_drops(sc, lines, pad)
                        lines.append(f"{pad}return {ret_tmp};")
                    else:
                        lines.append(f"{pad}return {val_c};")
            elif isinstance(s, ExprStmt):
                val_c = self._emit_expr(s.expr, fn, kernels, pre, tmp_counter, temp_drops)
                self._emit_pre(pre, lines, pad)
                lines.append(f"{pad}{val_c};")
                self._mark_moved_expr(s.expr, drop_scopes, False, lines, pad)
                self._emit_temp_drops(temp_drops, lines, pad)
            elif isinstance(s, IfStmt):
                cond = self._emit_expr(s.cond, fn, kernels, pre, tmp_counter, temp_drops)
                self._emit_pre(pre, lines, pad)
                if temp_drops:
                    cond_tmp = self._next_tmp(tmp_counter)
                    lines.append(f"{pad}bool {cond_tmp} = (bool)({cond});")
                    self._emit_temp_drops(temp_drops, lines, pad)
                    cond = cond_tmp
                lines.append(f"{pad}if ({cond}) {{")
                drop_scopes.append([])
                self._emit_stmts(s.then_body, fn, kernels, spawn_helpers, spawn_counter, tmp_counter, lines, indent + 1, in_scope=scope, has_spawns=has_spawns, drop_scopes=drop_scopes, loop_depth_stack=loop_depth_stack)
                then_sc = drop_scopes.pop()
                if not (s.then_body and isinstance(s.then_body[-1], (ReturnStmt, BreakStmt, ContinueStmt))):
                    self._emit_scope_drops(then_sc, lines, pad + "    ")
                if s.else_body:
                    lines.append(f"{pad}}} else {{")
                    drop_scopes.append([])
                    self._emit_stmts(s.else_body, fn, kernels, spawn_helpers, spawn_counter, tmp_counter, lines, indent + 1, in_scope=scope, has_spawns=has_spawns, drop_scopes=drop_scopes, loop_depth_stack=loop_depth_stack)
                    else_sc = drop_scopes.pop()
                    if not (s.else_body and isinstance(s.else_body[-1], (ReturnStmt, BreakStmt, ContinueStmt))):
                        self._emit_scope_drops(else_sc, lines, pad + "    ")
                lines.append(f"{pad}}}")
            elif isinstance(s, WhileStmt):
                cond = self._emit_expr(s.cond, fn, kernels, pre, tmp_counter, temp_drops)
                if pre or temp_drops:
                    lines.append(f"{pad}while (1) {{")
                    self._emit_pre(pre, lines, pad + "    ")
                    cond_tmp = self._next_tmp(tmp_counter)
                    lines.append(f"{pad}    bool {cond_tmp} = (bool)({cond});")
                    self._emit_temp_drops(temp_drops, lines, pad + "    ")
                    lines.append(f"{pad}    if (!({cond_tmp})) break;")
                    drop_scopes.append([])
                    loop_depth_stack.append(len(drop_scopes) - 1)
                    self._emit_stmts(s.body, fn, kernels, spawn_helpers, spawn_counter, tmp_counter, lines, indent + 1, in_scope=scope, has_spawns=has_spawns, drop_scopes=drop_scopes, loop_depth_stack=loop_depth_stack)
                    loop_depth_stack.pop()
                    w_sc = drop_scopes.pop()
                    if not (s.body and isinstance(s.body[-1], (ReturnStmt, BreakStmt, ContinueStmt))):
                        self._emit_scope_drops(w_sc, lines, pad + "    ")
                    lines.append(f"{pad}}}")
                else:
                    lines.append(f"{pad}while ({cond}) {{")
                    drop_scopes.append([])
                    loop_depth_stack.append(len(drop_scopes) - 1)
                    self._emit_stmts(s.body, fn, kernels, spawn_helpers, spawn_counter, tmp_counter, lines, indent + 1, in_scope=scope, has_spawns=has_spawns, drop_scopes=drop_scopes, loop_depth_stack=loop_depth_stack)
                    loop_depth_stack.pop()
                    w_sc = drop_scopes.pop()
                    if not (s.body and isinstance(s.body[-1], (ReturnStmt, BreakStmt, ContinueStmt))):
                        self._emit_scope_drops(w_sc, lines, pad + "    ")
                    lines.append(f"{pad}}}")
            elif isinstance(s, ForStmt):
                st_c = self._emit_expr(s.start, fn, kernels, pre, tmp_counter, temp_drops)
                en_c = self._emit_expr(s.end, fn, kernels, pre, tmp_counter, temp_drops)
                self._emit_pre(pre, lines, pad)
                vname = c_ident(s.var_name)
                if temp_drops:
                    st_tmp = self._next_tmp(tmp_counter)
                    en_tmp = self._next_tmp(tmp_counter)
                    lines.append(f"{pad}int64_t {st_tmp} = (int64_t)({st_c}); int64_t {en_tmp} = (int64_t)({en_c});")
                    self._emit_temp_drops(temp_drops, lines, pad)
                    st_c, en_c = st_tmp, en_tmp
                cmp_op = "<=" if getattr(s, "inclusive", False) else "<"
                lines.append(f"{pad}for (int64_t {vname} = {st_c}; {vname} {cmp_op} {en_c}; {vname}++) {{")
                loop_scope = set(scope)
                loop_scope.add(s.var_name)
                drop_scopes.append([])
                loop_depth_stack.append(len(drop_scopes) - 1)
                self._emit_stmts(s.body, fn, kernels, spawn_helpers, spawn_counter, tmp_counter, lines, indent + 1, in_scope=loop_scope, has_spawns=has_spawns, drop_scopes=drop_scopes, loop_depth_stack=loop_depth_stack)
                loop_depth_stack.pop()
                f_sc = drop_scopes.pop()
                if not (s.body and isinstance(s.body[-1], (ReturnStmt, BreakStmt, ContinueStmt))):
                    self._emit_scope_drops(f_sc, lines, pad + "    ")
                lines.append(f"{pad}}}")
            elif isinstance(s, SpawnStmt):
                idx = spawn_counter[0]
                spawn_counter[0] += 1
                referenced = self._collect_referenced_vars(s.body)
                cap_vars = []
                captured_names = set()
                for name, loc in fn.locals_map.items():
                    if name not in scope:
                        continue
                    captured_names.add(name)
                    if loc.ty.is_copy():
                        cap_vars.append((name, loc.ty))
                    elif name in referenced:
                        if loc.ty.kind == "struct" and not loc.is_mut:
                            cap_vars.append((name, loc.ty))
                        else:
                            raise CompileError([Diagnostic(
                                "E0603", "error",
                                f"Cannot capture non-Copy variable '{name}' of type '{loc.ty}' in spawn block",
                                s.span,
                                hint="Use a Copy type, an immutable value struct, or a thread-safe MutexI64/ChannelI64",
                            )])
                for name in sorted(referenced):
                    if name in scope and name not in captured_names:
                        cap_vars.append((name, TY_I64))
                sname = f"__ail_spawn_env_{idx}"
                fname = f"__ail_spawn_fn_{idx}"
                hlines = ["typedef struct {"]
                if cap_vars:
                    for cn, cty in cap_vars:
                        hlines.append(f"    {c_type(cty)} {c_ident(cn)};")
                else:
                    hlines.append("    int __dummy;")
                hlines.append(f"}} {sname};")
                hlines.append(f"static void* {fname}(void* __raw) {{")
                hlines.append(f"    {sname}* __env = ({sname}*)__raw;")
                for cn, cty in cap_vars:
                    ci = c_ident(cn)
                    hlines.append(f"    {c_type(cty)} {ci} = __env->{ci}; (void){ci};")
                spawn_drop_scopes: List[List[Tuple[str, Ty, str]]] = [[]]
                self._emit_stmts(s.body, fn, kernels, spawn_helpers, spawn_counter, tmp_counter, hlines, indent=1, in_scope={cn for cn, _ in cap_vars}, has_spawns=False, drop_scopes=spawn_drop_scopes, loop_depth_stack=[])
                self._emit_scope_drops(spawn_drop_scopes[0], hlines, "    ")
                hlines.append("    free(__env);")
                hlines.append("    return NULL;")
                hlines.append("}")
                spawn_helpers.append("\n".join(hlines))

                lines.append(f"{pad}{{")
                lines.append(f"{pad}    {sname}* __env = ({sname}*)malloc(sizeof({sname}));")
                for cn, _ in cap_vars:
                    ci = c_ident(cn)
                    lines.append(f"{pad}    __env->{ci} = {ci};")
                lines.append(f"{pad}    ail_task_group_spawn(&__ail_tg, {fname}, __env);")
                lines.append(f"{pad}}}")
                # Only join at end of consecutive top-level spawns (outside loops, join after consecutive spawns;
                # inside loops, defer join to loop/function exit so loops can spawn 200+ concurrent tasks!)
                next_is_spawn = (si + 1 < len(stmts)) and isinstance(stmts[si + 1], SpawnStmt)
                if not next_is_spawn and not loop_depth_stack:
                    lines.append(f"{pad}ail_task_group_join_all(&__ail_tg);")
            elif isinstance(s, BreakStmt):
                if loop_depth_stack:
                    target_depth = loop_depth_stack[-1]
                    for sc in reversed(drop_scopes[target_depth:]):
                        self._emit_scope_drops(sc, lines, pad)
                lines.append(f"{pad}break;")
            elif isinstance(s, ContinueStmt):
                if loop_depth_stack:
                    target_depth = loop_depth_stack[-1]
                    for sc in reversed(drop_scopes[target_depth:]):
                        self._emit_scope_drops(sc, lines, pad)
                lines.append(f"{pad}continue;")

    def _addr_of(
        self,
        expr: Expr,
        c_val: str,
        ty: Ty,
        pre: List[str],
        tmp_counter: List[int],
        temp_drops: Optional[List[Tuple[str, Ty]]] = None,
    ) -> str:
        """Return a valid C11 pointer expression to `expr`, hoisting rvalues into a named temp."""
        if ty.kind in ("ref", "ptr") or (isinstance(expr, UnaryExpr) and expr.op in ("&", "&mut")):
            return c_val
        if _is_c_lvalue(expr):
            return f"&({c_val})"
        tmp = self._next_tmp(tmp_counter)
        pre.append(f"{c_type(ty)} {tmp} = {c_val};")
        structs = getattr(self, "_structs", {})
        custom_drops = getattr(self, "_custom_drop_structs", set())
        if temp_drops is not None and is_droppable_type(ty, structs, custom_drops, tagged_enums=getattr(self, '_tagged_enums', {})) and ty.kind not in COPY_HANDLE_KINDS:
            temp_drops.append((tmp, ty))
        return f"&{tmp}"

    def _emit_expr(
        self,
        expr: Expr,
        fn: MIRFunction,
        kernels: Dict[str, MIRFunction],
        pre: List[str],
        tmp_counter: List[int],
        temp_drops: Optional[List[Tuple[str, Ty]]] = None,
    ) -> str:
        if isinstance(expr, IntLit):
            if expr.value == -(1 << 63):
                return "(-9223372036854775807LL - 1LL)"
            return f"{expr.value}LL"
        if isinstance(expr, FloatLit):
            return repr(float(expr.value))
        if isinstance(expr, BoolLit):
            return "true" if expr.value else "false"
        if isinstance(expr, StrLit):
            return escape_c_str(expr.value)
        if isinstance(expr, FStringExpr):
            if not expr.parts:
                return '""'
            c_parts: List[str] = []
            for part in expr.parts:
                if isinstance(part, str):
                    c_parts.append(escape_c_str(part))
                else:
                    ec = self._emit_expr(part, fn, kernels, pre, tmp_counter, temp_drops)
                    pty = fn.expr_types.get(id(part), TY_I64)
                    if pty.kind == "str":
                        c_parts.append(ec)
                    elif pty.kind == "string" or (pty.kind == "ref" and pty.inner is not None and pty.inner.kind == "string"):
                        sp = self._addr_of(part, ec, pty, pre, tmp_counter, temp_drops)
                        c_parts.append(f"ail_string_as_str({sp})")
                    elif pty.kind == "bool":
                        c_parts.append(f"ail_fmt_bool({ec})")
                    elif pty.kind in ("f64", "f32"):
                        c_parts.append(f"ail_fmt_f64((double)({ec}))")
                    else:
                        c_parts.append(f"ail_fmt_i64((int64_t)({ec}))")
            return f"ail_str_join_n({len(c_parts)}, {', '.join(c_parts)})"
        if isinstance(expr, IdentExpr):
            ety = fn.expr_types.get(id(expr))
            if expr.name in self._user_fn_names and ety is not None and ety.kind == "fn_ptr":
                tfn = self._fn_by_name.get(expr.name)
                if tfn is not None and not getattr(tfn, "_is_closure", False):
                    self._needed_trampolines[expr.name] = tfn
                    return f"((struct {c_closure_struct_name(ety)}){{ .fn = __ail_tramp_{expr.name}, .env = NULL }})"
                return f"((struct {c_closure_struct_name(ety)}){{ .fn = {self._c_fn_name(expr.name)}, .env = NULL }})"
            if expr.name in self._user_fn_names and (ety is None or ety.kind == "any"):
                return self._c_fn_name(expr.name)
            return c_ident(expr.name)
        if isinstance(expr, PathExpr):
            if hasattr(expr, "_resolved_enum"):
                ename, vtag, _vname = expr._resolved_enum
                return f"((struct {ename}){{ .tag = {vtag} }})"
            if len(expr.segments) == 2 and expr.segments[0] in getattr(self, '_enums', {}):
                return f'__ail_enum_{expr.segments[0]}_{expr.segments[1]}'
            return self._c_fn_name(f"{expr.segments[-2]}__{expr.segments[-1]}")
        if isinstance(expr, TupleLitExpr):
            tty = fn.expr_types.get(id(expr), TY_I64)
            inits = ", ".join(
                f"._{i} = {self._emit_expr(el, fn, kernels, pre, tmp_counter, temp_drops)}"
                for i, el in enumerate(expr.elements)
            )
            return f"((struct {tty.name}){{ {inits} }})"
        if isinstance(expr, ClosureExpr):
            hfn = getattr(expr, "_hoisted_fn", "NULL")
            cl_ty = getattr(expr, "_closure_ty", fn.expr_types.get(id(expr)))
            caps = getattr(expr, "_captures", [])
            cid = getattr(expr, "_closure_id", 0)
            cl_struct = c_closure_struct_name(cl_ty) if (cl_ty and cl_ty.kind == "fn_ptr") else "__ail_cl_fn_i64_ret_i64"
            if caps:
                env_var = self._next_tmp(tmp_counter)
                inits = ", ".join(f".{c_ident(cnm)} = {c_ident(cnm)}" for cnm, _ in caps)
                pre.append(f"struct __ail_env_{cid} {env_var} = {{ {inits} }};")
                return f"((struct {cl_struct}){{ .fn = {self._c_fn_name(hfn)}, .env = &{env_var} }})"
            return f"((struct {cl_struct}){{ .fn = {self._c_fn_name(hfn)}, .env = NULL }})"
        if isinstance(expr, IfExpr):
            rty = fn.expr_types.get(id(expr), TY_VOID)
            cond_c = self._emit_expr(expr.cond, fn, kernels, pre, tmp_counter, temp_drops)
            is_void = (rty.kind == "void")
            res_tmp = self._next_tmp(tmp_counter)
            if not is_void:
                pre.append(f"{c_decl(rty, res_tmp)} = {{0}};")
            blk = [f"if ({cond_c}) {{"]
            t_lines: List[str] = []
            self._emit_stmts(expr.then_stmts, fn, kernels, [], [0], tmp_counter, t_lines, indent=1, has_spawns=False)
            blk.extend(t_lines)
            if expr.then_expr is not None:
                t_pre: List[str] = []
                t_val = self._emit_expr(expr.then_expr, fn, kernels, t_pre, tmp_counter, temp_drops)
                for tp in t_pre:
                    for tl in tp.splitlines():
                        blk.append(f"    {tl}")
                if not is_void:
                    blk.append(f"    {res_tmp} = {t_val};")
                else:
                    blk.append(f"    {t_val};")
            blk.append("} else {")
            e_lines: List[str] = []
            self._emit_stmts(expr.else_stmts, fn, kernels, [], [0], tmp_counter, e_lines, indent=1, has_spawns=False)
            blk.extend(e_lines)
            if expr.else_expr is not None:
                e_pre: List[str] = []
                e_val = self._emit_expr(expr.else_expr, fn, kernels, e_pre, tmp_counter, temp_drops)
                for ep in e_pre:
                    for el in ep.splitlines():
                        blk.append(f"    {el}")
                if not is_void:
                    blk.append(f"    {res_tmp} = {e_val};")
                else:
                    blk.append(f"    {e_val};")
            blk.append("}")
            pre.append("\n".join(blk))
            return "(void)0" if is_void else res_tmp
        if isinstance(expr, MatchExpr):
            rty = fn.expr_types.get(id(expr), TY_VOID)
            sty = fn.expr_types.get(id(expr.scrutinee), TY_I64)
            sc_val = self._emit_expr(expr.scrutinee, fn, kernels, pre, tmp_counter, temp_drops)
            sc_tmp = self._next_tmp(tmp_counter)
            pre.append(f"{c_decl(sty, sc_tmp)} = {sc_val};")
            is_void = (rty.kind == "void")
            res_tmp = self._next_tmp(tmp_counter)
            if not is_void:
                pre.append(f"{c_decl(rty, res_tmp)} = {{0}};")
            blk: List[str] = []
            for ai, arm in enumerate(expr.arms):
                pat = arm.pattern
                kw = "if" if ai == 0 else "else if"
                if pat.kind in ("wildcard", "ident"):
                    hdr = "else {" if ai > 0 else "if (1) {"
                elif pat.kind == "int":
                    hdr = f"{kw} ({sc_tmp} == {pat.int_val}LL) {{"
                elif pat.kind == "bool":
                    hdr = f"{kw} ({sc_tmp} == {'true' if pat.bool_val else 'false'}) {{"
                elif pat.kind == "variant":
                    if hasattr(pat, "_resolved_tag"):
                        hdr = f"{kw} ({sc_tmp}.tag == {pat._resolved_tag}) {{"
                    elif hasattr(pat, "_resolved_c_enum"):
                        cen, cvn = pat._resolved_c_enum
                        hdr = f"{kw} ({sc_tmp} == __ail_enum_{cen}_{cvn}) {{"
                    else:
                        hdr = f"{kw} (0) {{"
                else:
                    hdr = f"{kw} (0) {{"
                blk.append(hdr)
                if pat.kind == "ident":
                    blk.append(f"    {c_decl(sty, c_ident(pat.variant_name))} = {sc_tmp}; (void){c_ident(pat.variant_name)};")
                elif pat.kind == "variant" and hasattr(pat, "_payload_types"):
                    for bi, (bname, bty) in enumerate(zip(pat.bindings, pat._payload_types)):
                        if bname != "_":
                            blk.append(f"    {c_decl(bty, c_ident(bname))} = {sc_tmp}.data.{c_ident(pat.variant_name)}._{bi}; (void){c_ident(bname)};")
                a_lines: List[str] = []
                self._emit_stmts(arm.body_stmts, fn, kernels, [], [0], tmp_counter, a_lines, indent=1, has_spawns=False)
                blk.extend(a_lines)
                if arm.body_expr is not None:
                    a_pre: List[str] = []
                    a_val = self._emit_expr(arm.body_expr, fn, kernels, a_pre, tmp_counter, temp_drops)
                    for ap in a_pre:
                        for al in ap.splitlines():
                            blk.append(f"    {al}")
                    if not is_void:
                        blk.append(f"    {res_tmp} = {a_val};")
                    else:
                        blk.append(f"    {a_val};")
                blk.append("}")
            pre.append("\n".join(blk))
            return "(void)0" if is_void else res_tmp
        if isinstance(expr, TryExpr):
            info = getattr(expr, "_try_info", None)
            inner_ty = fn.expr_types.get(id(expr.expr), TY_I64)
            inner_c = self._emit_expr(expr.expr, fn, kernels, pre, tmp_counter, temp_drops)
            t_tmp = self._next_tmp(tmp_counter)
            pre.append(f"{c_decl(inner_ty, t_tmp)} = {inner_c};")
            if info:
                kind, _in_en, _ok_tag, err_tag, ret_en, ret_err_tag = info
                if kind == "result":
                    pre.append(f"if ({t_tmp}.tag == {err_tag}) {{ return ((struct {ret_en}){{ .tag = {ret_err_tag}, .data.Err = {{ ._0 = {t_tmp}.data.Err._0 }} }}); }}")
                    return f"{t_tmp}.data.Ok._0"
                else:
                    pre.append(f"if ({t_tmp}.tag == {err_tag}) {{ return ((struct {ret_en}){{ .tag = {ret_err_tag} }}); }}")
                    return f"{t_tmp}.data.Some._0"
            return t_tmp
        if isinstance(expr, ArrayLitExpr):
            arr_ty = fn.expr_types.get(id(expr), Ty("vec_f64"))
            tmp = self._next_tmp(tmp_counter)
            if arr_ty.kind == "vec_i64":
                pre.append(f"AilVecI64 {tmp} = ail_vec_i64_new();")
                for el in expr.elements:
                    el_c = self._emit_expr(el, fn, kernels, pre, tmp_counter, temp_drops)
                    pre.append(f"ail_vec_i64_push(&{tmp}, (int64_t)({el_c}));")
            elif arr_ty.kind == "vec_str":
                pre.append(f"AilVecStr {tmp} = ail_vec_str_new();")
                for el in expr.elements:
                    el_c = self._emit_expr(el, fn, kernels, pre, tmp_counter, temp_drops)
                    pre.append(f"ail_vec_str_push(&{tmp}, {el_c});")
            else:
                pre.append(f"AilVecF64 {tmp} = ail_vec_f64_new();")
                for el in expr.elements:
                    el_c = self._emit_expr(el, fn, kernels, pre, tmp_counter, temp_drops)
                    pre.append(f"ail_vec_f64_push(&{tmp}, (double)({el_c}));")
            return tmp
        if isinstance(expr, UnaryExpr):
            inner = self._emit_expr(expr.operand, fn, kernels, pre, tmp_counter, temp_drops)
            if expr.op in ("&", "&mut"):
                op_ty = fn.expr_types.get(id(expr.operand), TY_I64)
                return self._addr_of(expr.operand, inner, op_ty, pre, tmp_counter, temp_drops)
            return f"({expr.op}({inner}))"
        if isinstance(expr, CastExpr):
            target_ty = fn.expr_types.get(id(expr), TY_I64)
            return f"(({c_type(target_ty)})({self._emit_expr(expr.expr, fn, kernels, pre, tmp_counter, temp_drops)}))"
        if isinstance(expr, AwaitExpr):
            return self._emit_expr(expr.expr, fn, kernels, pre, tmp_counter, temp_drops)
        if isinstance(expr, BinaryExpr):
            if expr.op in ("&&", "||"):
                lc = self._emit_expr(expr.left, fn, kernels, pre, tmp_counter, temp_drops)
                rhs_pre: List[str] = []
                rhs_drops: List[Tuple[str, Ty]] = []
                rc = self._emit_expr(expr.right, fn, kernels, rhs_pre, tmp_counter, rhs_drops)
                if rhs_pre or rhs_drops:
                    res_tmp = self._next_tmp(tmp_counter)
                    pre.append(f"bool {res_tmp} = (bool)({lc});")
                    guard = res_tmp if expr.op == "&&" else f"!{res_tmp}"
                    blk = [f"if ({guard}) {{"]
                    for rp in rhs_pre:
                        for rline in rp.splitlines():
                            blk.append(f"    {rline}")
                    blk.append(f"    {res_tmp} = (bool)({rc});")
                    for tn, tt in reversed(rhs_drops):
                        dc = self._drop_call(tn, tt)
                        if dc:
                            blk.append(f"    {dc}")
                    blk.append("}")
                    pre.append("\n".join(blk))
                    return res_tmp
                return f"({lc} {expr.op} {rc})"
            lt = fn.expr_types.get(id(expr.left), TY_I64)
            rt = fn.expr_types.get(id(expr.right), TY_I64)
            lc = self._emit_expr(expr.left, fn, kernels, pre, tmp_counter, temp_drops)
            rc = self._emit_expr(expr.right, fn, kernels, pre, tmp_counter, temp_drops)
            if lt.kind == "tensor" and rt.kind == "tensor":
                lp = self._addr_of(expr.left, lc, lt, pre, tmp_counter, temp_drops)
                rp = self._addr_of(expr.right, rc, rt, pre, tmp_counter, temp_drops)
                if expr.op == "@":
                    return f"ail_tensor_matmul({lp}, {rp})"
                if expr.op == "+":
                    return f"ail_tensor_add({lp}, {rp})"
                if expr.op == "-":
                    return f"ail_tensor_sub({lp}, {rp})"
                if expr.op == "*":
                    return f"ail_tensor_mul({lp}, {rp})"
            if expr.op == "==" and lt.kind == "str" and rt.kind == "str":
                return f"ail_str_eq({lc}, {rc})"
            if expr.op == "!=" and lt.kind == "str" and rt.kind == "str":
                return f"(!ail_str_eq({lc}, {rc}))"
            return f"({lc} {expr.op} {rc})"
        if isinstance(expr, FieldAccessExpr):
            rty = fn.expr_types.get(id(expr.receiver), TY_I64)
            rc = self._emit_expr(expr.receiver, fn, kernels, pre, tmp_counter, temp_drops)
            op = "->" if rty.kind in ("ref", "ptr") else "."
            return f"({rc}{op}{c_ident(expr.field_name)})"
        if isinstance(expr, IndexExpr):
            rty = fn.expr_types.get(id(expr.receiver), TY_I64)
            rc = self._emit_expr(expr.receiver, fn, kernels, pre, tmp_counter, temp_drops)
            ic = self._emit_expr(expr.index, fn, kernels, pre, tmp_counter, temp_drops)
            if rty.kind == "vec_i64":
                rp = self._addr_of(expr.receiver, rc, rty, pre, tmp_counter, temp_drops)
                return f"ail_vec_i64_get({rp}, {ic})"
            if rty.kind == "vec_f64":
                rp = self._addr_of(expr.receiver, rc, rty, pre, tmp_counter, temp_drops)
                return f"ail_vec_f64_get({rp}, {ic})"
            if rty.kind == "vec_str":
                rp = self._addr_of(expr.receiver, rc, rty, pre, tmp_counter, temp_drops)
                return f"ail_vec_str_get({rp}, {ic})"
            return f"({rc}[{ic}])"
        if isinstance(expr, StructLitExpr):
            inits = ", ".join(
                f".{c_ident(k)} = {self._emit_expr(v, fn, kernels, pre, tmp_counter, temp_drops)}"
                for k, v in expr.fields
            )
            return f"((struct {expr.struct_name}){{ {inits} }})" if inits else f"((struct {expr.struct_name}){{ 0 }})"
        if isinstance(expr, LaunchExpr):
            grid_c = self._emit_expr(expr.grid_dim, fn, kernels, pre, tmp_counter, temp_drops)
            block_c = self._emit_expr(expr.block_dim, fn, kernels, pre, tmp_counter, temp_drops)
            a_list = [grid_c, block_c] + [self._emit_expr(a, fn, kernels, pre, tmp_counter, temp_drops) for a in expr.args]
            return f"__ail_launch_{expr.kernel_name}({', '.join(a_list)})"
        if isinstance(expr, MethodCallExpr):
            rty = fn.expr_types.get(id(expr.receiver), TY_I64)
            rc = self._emit_expr(expr.receiver, fn, kernels, pre, tmp_counter, temp_drops)
            args_c = [self._emit_expr(a, fn, kernels, pre, tmp_counter, temp_drops) for a in expr.args]
            base = rty.inner if rty.kind in ("ref", "ptr") and rty.inner else rty
            recv_ptr = self._addr_of(expr.receiver, rc, rty, pre, tmp_counter, temp_drops)
            all_args = ", ".join([recv_ptr] + args_c)
            if base.kind == "struct":
                return f"{self._c_fn_name(base.name + '__' + expr.method)}({all_args})"
            if base.kind == "tensor":
                return f"ail_tensor_{expr.method}({all_args})"
            if base.kind in ("vec_i64", "vec_f64") and expr.method in ("map", "filter") and len(args_c) == 1:
                cl_ty = fn.expr_types.get(id(expr.args[0]))
                cl_tmp = self._next_tmp(tmp_counter)
                pre.append(f"{c_decl(cl_ty, cl_tmp)} = {args_c[0]};")
                return f"ail_{base.kind}_{expr.method}({recv_ptr}, {cl_tmp}.fn, {cl_tmp}.env)"
            if base.kind in ("vec_i64", "vec_f64") and expr.method == "fold" and len(args_c) == 2:
                cl_ty = fn.expr_types.get(id(expr.args[1]))
                cl_tmp = self._next_tmp(tmp_counter)
                pre.append(f"{c_decl(cl_ty, cl_tmp)} = {args_c[1]};")
                return f"ail_{base.kind}_fold({recv_ptr}, {args_c[0]}, {cl_tmp}.fn, {cl_tmp}.env)"
            if base.kind == "vec_i64":
                return f"ail_vec_i64_{expr.method}({all_args})"
            if base.kind == "vec_f64":
                return f"ail_vec_f64_{expr.method}({all_args})"
            if base.kind == "vec_str":
                return f"ail_vec_str_{expr.method}({all_args})"
            if base.kind == "map_i64":
                return f"ail_map_i64_{expr.method}({all_args})"
            if base.kind == "string":
                if expr.method == "eq" and len(expr.args) == 1:
                    aty = fn.expr_types.get(id(expr.args[0]))
                    if aty is not None and aty.kind == "str":
                        return f"ail_string_eq_str({recv_ptr}, {args_c[0]})"
                    ap = self._addr_of(expr.args[0], args_c[0], aty if aty is not None else Ty("string"), pre, tmp_counter, temp_drops)
                    return f"ail_string_eq({recv_ptr}, {ap})"
                return f"ail_string_{expr.method}({all_args})"
            raise CompileError([
                Diagnostic("E0603", "error", f"Unsupported method call '.{expr.method}()' on type '{base}' in C backend", expr.span)
            ])
        if isinstance(expr, CallExpr):
            args_c = [self._emit_expr(a, fn, kernels, pre, tmp_counter, temp_drops) for a in expr.args]
            if hasattr(expr, "_resolved_enum"):
                ename, vtag, vname = expr._resolved_enum
                if args_c:
                    inits = ", ".join(f"._{i} = {ac}" for i, ac in enumerate(args_c))
                    return f"((struct {ename}){{ .tag = {vtag}, .data.{c_ident(vname)} = {{ {inits} }} }})"
                return f"((struct {ename}){{ .tag = {vtag} }})"
            if hasattr(expr, "_mono_callee"):
                return f"{self._c_fn_name(expr._mono_callee)}({', '.join(args_c)})"
            cname = ""
            if isinstance(expr.callee, IdentExpr):
                cname = expr.callee.name
            elif isinstance(expr.callee, PathExpr):
                cname = f"{expr.callee.segments[-2]}__{expr.callee.segments[-1]}"
                if expr.callee.segments[-1] in BUILTIN_C_MAP:
                    cname = expr.callee.segments[-1]

            if cname in ("print", "println") and len(expr.args) == 1:
                aty = fn.expr_types.get(id(expr.args[0]), TY_STR)
                if aty.kind == "str":
                    return f"ail_{cname}_str({args_c[0]})"
                if aty.is_float():
                    return f"ail_{cname}_f64({args_c[0]})"
                if aty.kind == "bool":
                    return f"ail_{cname}_bool({args_c[0]})"
                return f"ail_{cname}_i64((int64_t)({args_c[0]}))"

            if cname in ("min", "max") and len(args_c) == 2:
                a0_ty = fn.expr_types.get(id(expr.args[0]), TY_I64)
                a1_ty = fn.expr_types.get(id(expr.args[1]), TY_I64)
                if a0_ty.is_float() or a1_ty.is_float():
                    return f"ail_{cname}_f64((double)({args_c[0]}), (double)({args_c[1]}))"
                return f"ail_{cname}_i64((int64_t)({args_c[0]}), (int64_t)({args_c[1]}))"
            if cname == "clamp" and len(args_c) == 3:
                a0_ty = fn.expr_types.get(id(expr.args[0]), TY_I64)
                if a0_ty.is_float():
                    return f"ail_clamp_f64((double)({args_c[0]}), (double)({args_c[1]}), (double)({args_c[2]}))"
                return f"ail_clamp_i64((int64_t)({args_c[0]}), (int64_t)({args_c[1]}), (int64_t)({args_c[2]}))"
            if cname in ("vec_sum", "vec_min", "vec_max") and len(args_c) == 1:
                a0_ty = fn.expr_types.get(id(expr.args[0]), Ty("vec_i64"))
                base0 = a0_ty.inner if a0_ty.kind in ("ref", "ptr") and a0_ty.inner else a0_ty
                p0 = self._addr_of(expr.args[0], args_c[0], a0_ty, pre, tmp_counter, temp_drops)
                op = cname.split("_", 1)[1]
                return f"ail_{base0.kind}_{op}({p0})"
            if cname == "ad_var" and len(args_c) == 3:
                a1_ty = fn.expr_types.get(id(expr.args[1]))
                if a1_ty is not None and a1_ty.kind in ("ref", "ptr"):
                    return f"ail_ad_var({args_c[0]}, *({args_c[1]}), {args_c[2]})"
                return f"ail_ad_var({args_c[0]}, {args_c[1]}, {args_c[2]})"
            if cname == "http_serve" and len(expr.args) == 3 and isinstance(expr.args[2], IdentExpr) and expr.args[2].name in self._user_fn_names:
                return f"ail_http_serve({args_c[0]}, {args_c[1]}, {self._c_fn_name(expr.args[2].name)})"
            if cname in ("grad_scalar", "jvp_scalar", "hessian_scalar") and expr.args:
                if isinstance(expr.args[0], IdentExpr) and expr.args[0].name in self._user_fn_names:
                    fn_sym = self._c_fn_name(expr.args[0].name)
                    c_builtin = BUILTIN_C_MAP[cname]
                    return f"{c_builtin}({', '.join([fn_sym] + args_c[1:])})"
            if cname in ("vec_map", "vec_filter") and len(args_c) == 2:
                a0_ty = fn.expr_types.get(id(expr.args[0]), Ty("vec_i64"))
                base0 = a0_ty.inner if a0_ty.kind in ("ref", "ptr") and a0_ty.inner else a0_ty
                p0 = self._addr_of(expr.args[0], args_c[0], a0_ty, pre, tmp_counter, temp_drops)
                cl_ty = fn.expr_types.get(id(expr.args[1]))
                cl_tmp = self._next_tmp(tmp_counter)
                pre.append(f"{c_decl(cl_ty, cl_tmp)} = {args_c[1]};")
                op = cname.split("_", 1)[1]
                return f"ail_{base0.kind}_{op}({p0}, {cl_tmp}.fn, {cl_tmp}.env)"
            if cname == "vec_fold" and len(args_c) == 3:
                a0_ty = fn.expr_types.get(id(expr.args[0]), Ty("vec_i64"))
                base0 = a0_ty.inner if a0_ty.kind in ("ref", "ptr") and a0_ty.inner else a0_ty
                p0 = self._addr_of(expr.args[0], args_c[0], a0_ty, pre, tmp_counter, temp_drops)
                cl_ty = fn.expr_types.get(id(expr.args[2]))
                cl_tmp = self._next_tmp(tmp_counter)
                pre.append(f"{c_decl(cl_ty, cl_tmp)} = {args_c[2]};")
                return f"ail_{base0.kind}_fold({p0}, {args_c[1]}, {cl_tmp}.fn, {cl_tmp}.env)"

            if cname == "assert" and len(args_c) == 1:
                return f'ail_assert((bool)({args_c[0]}), "assertion failed")'
            if cname == "assert_eq" and len(args_c) == 2:
                return f'ail_assert_eq_i64((int64_t)({args_c[0]}), (int64_t)({args_c[1]}), "assert_eq")'
            if cname == "assert_near" and len(args_c) == 3:
                return f'ail_assert_near_f64((double)({args_c[0]}), (double)({args_c[1]}), (double)({args_c[2]}), "assert_near")'

            tensor_ptr_fns = {
                "tensor_get": "ail_tensor_get",
                "tensor_set": "ail_tensor_set",
                "tensor_sum": "ail_tensor_sum",
                "tensor_mean": "ail_tensor_mean",
                "tensor_print": "ail_tensor_print",
                "tensor_free": "ail_tensor_free",
                "tensor_clone": "ail_tensor_clone",
                "tensor_transpose": "ail_tensor_transpose",
                "tensor_relu": "ail_tensor_relu",
                "tensor_tanh": "ail_tensor_tanh",
                "tensor_sigmoid": "ail_tensor_sigmoid",
            }
            if cname in tensor_ptr_fns and args_c:
                t0_ty = fn.expr_types.get(id(expr.args[0]), Ty("tensor", dtype="f64"))
                p0 = self._addr_of(expr.args[0], args_c[0], t0_ty, pre, tmp_counter, temp_drops)
                return f"{tensor_ptr_fns[cname]}({', '.join([p0] + args_c[1:])})"

            tensor_bin_fns = {
                "tensor_add": "ail_tensor_add",
                "tensor_sub": "ail_tensor_sub",
                "tensor_mul": "ail_tensor_mul",
                "tensor_matmul": "ail_tensor_matmul",
            }
            if cname in tensor_bin_fns and len(args_c) == 2:
                t0_ty = fn.expr_types.get(id(expr.args[0]), Ty("tensor", dtype="f64"))
                t1_ty = fn.expr_types.get(id(expr.args[1]), Ty("tensor", dtype="f64"))
                p0 = self._addr_of(expr.args[0], args_c[0], t0_ty, pre, tmp_counter, temp_drops)
                p1 = self._addr_of(expr.args[1], args_c[1], t1_ty, pre, tmp_counter, temp_drops)
                return f"{tensor_bin_fns[cname]}({p0}, {p1})"

            if cname in ("tensor_f32_sum", "tensor_f32_free") and len(args_c) == 1:
                p0 = self._addr_of(expr.args[0], args_c[0], Ty("tensor_f32"), pre, tmp_counter, temp_drops)
                return f"ail_{cname}({p0})"
            if cname == "tensor_f32_matmul" and len(args_c) == 2:
                p0 = self._addr_of(expr.args[0], args_c[0], Ty("tensor_f32"), pre, tmp_counter, temp_drops)
                p1 = self._addr_of(expr.args[1], args_c[1], Ty("tensor_f32"), pre, tmp_counter, temp_drops)
                return f"ail_tensor_f32_matmul({p0}, {p1})"
            if cname in ("tensor_fma", "tensor_fma_relu", "scaled_dot_product_attention") and len(args_c) == 3:
                p0 = self._addr_of(expr.args[0], args_c[0], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                p1 = self._addr_of(expr.args[1], args_c[1], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                p2 = self._addr_of(expr.args[2], args_c[2], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                return f"ail_{cname}({p0}, {p1}, {p2})"
            if cname == "lora_forward" and len(args_c) == 5:
                p0 = self._addr_of(expr.args[0], args_c[0], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                p1 = self._addr_of(expr.args[1], args_c[1], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                p2 = self._addr_of(expr.args[2], args_c[2], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                p3 = self._addr_of(expr.args[3], args_c[3], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                return f"ail_lora_forward({p0}, {p1}, {p2}, {p3}, {args_c[4]})"
            if cname == "moe_top1_forward" and len(args_c) == 4:
                p0 = self._addr_of(expr.args[0], args_c[0], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                p1 = self._addr_of(expr.args[1], args_c[1], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                p2 = self._addr_of(expr.args[2], args_c[2], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                p3 = self._addr_of(expr.args[3], args_c[3], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                return f"ail_moe_top1_forward({p0}, {p1}, {p2}, {p3})"
            if cname == "safetensors_save" and len(args_c) == 3:
                p2 = self._addr_of(expr.args[2], args_c[2], Ty("tensor", dtype="f64"), pre, tmp_counter, temp_drops)
                return f"ail_safetensors_save({args_c[0]}, {args_c[1]}, {p2})"
            # Calling a fn_ptr local/param variable via fat closure handle `{ .fn, .env }`
            if isinstance(expr.callee, IdentExpr):
                callee_local_ty = fn.locals_map.get(cname).ty if hasattr(fn, "locals_map") and cname in fn.locals_map else None
                if callee_local_ty is None:
                    for _pn, _pt, _ in fn.params:
                        if _pn == cname:
                            callee_local_ty = _pt
                            break
                if callee_local_ty is not None and callee_local_ty.kind == "fn_ptr":
                    ci = c_ident(cname)
                    all_cl_args = [f"{ci}.env"] + args_c
                    return f"{ci}.fn({', '.join(all_cl_args)})"
            mapped = BUILTIN_C_MAP.get(cname, self._c_fn_name(cname))
            return f"{mapped}({', '.join(args_c)})"

        raise CompileError([
            Diagnostic("E0603", "error", f"Unsupported expression '{type(expr).__name__}' in C11 backend", getattr(expr, "span", Span()))
        ])
