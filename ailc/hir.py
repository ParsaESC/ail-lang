"""
AIL Compiler Stage 4: HIR Lowering, Type Checker & Static Tensor Shape Checker (Version 1.0.0)

Input:  Expanded ast_nodes.Program
Output: HIRModule with resolved types, methods, and verified static tensor shapes
Invariants:
  - Every HIR expression carries a concrete Type.
  - All static Tensor<dtype, [dims...]> shapes are verified on matmul (@),
    elementwise ops (+, -, *), transpose, assignments, and returns.
  - Type errors raise CompileError with codes E0201..E0205.
  - Tensor shape/dtype errors raise CompileError with codes E0301..E0302.
"""
from __future__ import annotations
from .autodiff import synthesize_forward_autodiff

import copy
from dataclasses import dataclass, field
from typing import Dict, List, Optional, Set, Tuple

from ailc.api import CompileError, Diagnostic, Span
from ailc.ast_nodes import (
    ArrayLitExpr, AssignStmt, AwaitExpr, BinaryExpr, BoolLit, BreakStmt,
    CallExpr, CastExpr, ClosureExpr, ContinueStmt, EnumDecl, EnumVariant, Expr, ExprStmt, ExternFnDecl,
    FieldAccessExpr, FloatLit, FnDecl, FnPtrType, ForStmt, IdentExpr, IfExpr, IfStmt, ImplDecl,
    IndexExpr, IntLit, LaunchExpr, LetStmt, LetTupleStmt, MatchArm, MatchExpr, MatchPattern,
    MethodCallExpr, NamedType, Param, PathExpr, Program, PtrType, RefType, ReturnStmt,
    SpawnStmt, Stmt, StrLit, FStringExpr, StructDecl, StructLitExpr, TensorType, TraitDecl, TryExpr,
    TupleLitExpr, TupleType, TypeExpr, UnaryExpr, WhileStmt,
)


# ── HIR Types ──────────────────────────────────────────────────────────

@dataclass(frozen=True)
class Ty:
    kind: str  # "i32","i64","u64","f32","f64","bool","str","void","tensor","struct","ref","ptr","vec_i64","vec_f64","arena","tape","mutex_i64","thread","generic","any"
    name: str = ""
    dtype: str = ""
    shape: Tuple[int, ...] = ()
    sym_dims: Tuple[Optional[str], ...] = ()
    inner: Optional[Ty] = None
    fn_params: Tuple["Ty", ...] = ()
    mutable: bool = False

    def is_copy(self) -> bool:
        """Primitive scalars, refs, and raw pointers are Copy; Tensor/Vec/Arena/Struct are Move."""
        return self.kind in ("i32", "i64", "u64", "usize", "f32", "f64", "bool", "str", "void", "ref", "ptr", "thread", "tape", "mutex_i64", "channel_i64", "fn_ptr")

    def is_send(self, structs: Optional[Dict[str, "HIRStruct"]] = None, _seen: Optional[set] = None) -> bool:
        """Return True if a value of this type can be safely transferred/shared into a `spawn` thread."""
        if self.kind in ("ptr", "tape", "arena"):
            return False
        if self.kind == "ref":
            if self.mutable:
                return False
            return self.inner.is_sync(structs, _seen) if self.inner else False
        if self.kind == "struct" and structs and self.name in structs:
            seen = set(_seen) if _seen else set()
            if self.name in seen:
                return True
            seen.add(self.name)
            return all(fty.is_send(structs, seen) for _, fty in structs[self.name].fields)
        return True

    def is_sync(self, structs: Optional[Dict[str, "HIRStruct"]] = None, _seen: Optional[set] = None) -> bool:
        """Return True if &T can be safely shared across threads."""
        if self.kind in ("ptr", "tape", "arena"):
            return False
        if self.kind == "ref":
            return not self.mutable and (self.inner.is_sync(structs, _seen) if self.inner else False)
        if self.kind == "struct" and structs and self.name in structs:
            seen = set(_seen) if _seen else set()
            if self.name in seen:
                return True
            seen.add(self.name)
            return all(fty.is_sync(structs, seen) for _, fty in structs[self.name].fields)
        return True

    def is_numeric(self) -> bool:
        return self.kind in ("i32", "i64", "u64", "usize", "f32", "f64")

    def is_float(self) -> bool:
        return self.kind in ("f32", "f64")

    def is_int(self) -> bool:
        return self.kind in ("i32", "i64", "u64", "usize")

    def __str__(self) -> str:
        if self.kind == "tensor":
            parts = []
            for idx, d in enumerate(self.shape):
                if d >= 0:
                    parts.append(str(d))
                elif idx < len(self.sym_dims) and self.sym_dims[idx]:
                    parts.append(self.sym_dims[idx])
                else:
                    parts.append("?")
            return f"Tensor<{self.dtype}, [{', '.join(parts)}]>"
        if self.kind == "enum":
            return self.name
        if self.kind == "fn_ptr":
            ps = ", ".join(str(p) for p in self.fn_params)
            return f"fn({ps}) -> {self.inner or TY_VOID}"
        if self.kind == "ref":
            return f"&{'mut ' if self.mutable else ''}{self.inner}"
        if self.kind == "ptr":
            return f"*{'mut ' if self.mutable else ''}{self.inner}"
        if self.kind == "struct":
            return self.name
        if self.kind == "generic":
            return self.name
        return self.kind


TY_I32 = Ty("i32")
TY_I64 = Ty("i64")
TY_U64 = Ty("u64")
TY_F32 = Ty("f32")
TY_F64 = Ty("f64")
TY_BOOL = Ty("bool")
TY_STR = Ty("str")
TY_VOID = Ty("void")
TY_VEC_I64 = Ty("vec_i64")
TY_VEC_F64 = Ty("vec_f64")
TY_VEC_STR = Ty("vec_str")
TY_MAP_I64 = Ty("map_i64")
TY_STRING = Ty("string")
TY_ARENA = Ty("arena")
TY_TAPE = Ty("tape")
TY_MUTEX_I64 = Ty("mutex_i64")
TY_CHANNEL_I64 = Ty("channel_i64")
TY_THREAD = Ty("thread")
TY_ANY = Ty("any")


def ty_mangle(ty: Ty) -> str:
    if ty.kind in ("struct", "enum"):
        return ty.name
    if ty.kind == "tensor":
        sh = "_".join(str(d) if d >= 0 else "dyn" for d in ty.shape)
        return f"Tensor_{ty.dtype}_{sh}"
    if ty.kind == "ref":
        return f"{'mutref' if ty.mutable else 'ref'}_{ty_mangle(ty.inner) if ty.inner else 'void'}"
    if ty.kind == "ptr":
        return f"{'mutptr' if ty.mutable else 'ptr'}_{ty_mangle(ty.inner) if ty.inner else 'void'}"
    if ty.kind == "fn_ptr":
        ps = "_".join(ty_mangle(p) for p in ty.fn_params)
        return f"fn_{ps}_ret_{ty_mangle(ty.inner) if ty.inner else 'void'}"
    return ty.kind


def ty_tensor(dtype: str, shape: Tuple[int, ...], sym_dims: Tuple[Optional[str], ...] = ()) -> Ty:
    if not sym_dims:
        sym_dims = tuple(None for _ in shape)
    return Ty("tensor", dtype=dtype, shape=shape, sym_dims=sym_dims)


def ty_enum(name: str) -> Ty:
    return Ty("enum", name=name)


def ty_fn_ptr(params: Tuple[Ty, ...], ret: Ty) -> Ty:
    return Ty("fn_ptr", inner=ret, fn_params=params)


def ty_ref(inner: Ty, mutable: bool = False) -> Ty:
    return Ty("ref", inner=inner, mutable=mutable)


def ty_ptr(inner: Ty, mutable: bool = False) -> Ty:
    return Ty("ptr", inner=inner, mutable=mutable)


def ty_struct(name: str) -> Ty:
    return Ty("struct", name=name)


# ── Built-in Function Signatures ───────────────────────────────────────

BUILTIN_FNS: Dict[str, Tuple[List[Ty], Ty]] = {
    # IO
    "print": ([TY_ANY], TY_VOID),
    "println": ([TY_ANY], TY_VOID),
    "argc": ([], TY_I64),
    "argv": ([TY_I64], TY_STR),
    # Assertions & panic
    "assert": ([TY_BOOL, TY_STR], TY_VOID),
    "assert_eq": ([TY_I64, TY_I64], TY_VOID),
    "assert_near": ([TY_F64, TY_F64, TY_F64], TY_VOID),
    "panic": ([TY_STR], TY_VOID),
    # Timing & profiling
    "now_ns": ([], TY_I64),
    "now_ms": ([], TY_F64),
    "peak_rss_kb": ([], TY_I64),
    # Math
    "sqrt": ([TY_F64], TY_F64),
    "exp": ([TY_F64], TY_F64),
    "log": ([TY_F64], TY_F64),
    "sin": ([TY_F64], TY_F64),
    "cos": ([TY_F64], TY_F64),
    "tanh": ([TY_F64], TY_F64),
    "fabs": ([TY_F64], TY_F64),
    "abs": ([TY_F64], TY_F64),
    "pow": ([TY_F64, TY_F64], TY_F64),
    "min": ([TY_ANY, TY_ANY], TY_ANY),
    "max": ([TY_ANY, TY_ANY], TY_ANY),
    "clamp": ([TY_ANY, TY_ANY, TY_ANY], TY_ANY),
    "vec_sum": ([TY_ANY], TY_ANY),
    "vec_min": ([TY_ANY], TY_ANY),
    "vec_max": ([TY_ANY], TY_ANY),
    "vec_map": ([TY_ANY, TY_ANY], TY_ANY),
    "vec_filter": ([TY_ANY, TY_ANY], TY_ANY),
    "vec_fold": ([TY_ANY, TY_ANY, TY_ANY], TY_ANY),
    # Arena
    "arena_new": ([TY_I64], TY_ARENA),
    "arena_alloc": ([ty_ref(TY_ARENA, True), TY_I64], ty_ptr(TY_I64, True)),
    "arena_reset": ([ty_ref(TY_ARENA, True)], TY_VOID),
    "arena_free": ([ty_ref(TY_ARENA, True)], TY_VOID),
    # Vec<i64> / Vec<f64>
    "vec_i64_new": ([], TY_VEC_I64),
    "vec_i64_push": ([ty_ref(TY_VEC_I64, True), TY_I64], TY_VOID),
    "vec_i64_get": ([ty_ref(TY_VEC_I64, False), TY_I64], TY_I64),
    "vec_i64_set": ([ty_ref(TY_VEC_I64, True), TY_I64, TY_I64], TY_VOID),
    "vec_i64_len": ([ty_ref(TY_VEC_I64, False)], TY_I64),
    "vec_i64_pop": ([ty_ref(TY_VEC_I64, True)], TY_I64),
    "vec_i64_clear": ([ty_ref(TY_VEC_I64, True)], TY_VOID),
    "vec_i64_free": ([ty_ref(TY_VEC_I64, True)], TY_VOID),
    "vec_f64_new": ([], TY_VEC_F64),
    "vec_f64_push": ([ty_ref(TY_VEC_F64, True), TY_F64], TY_VOID),
    "vec_f64_get": ([ty_ref(TY_VEC_F64, False), TY_I64], TY_F64),
    "vec_f64_set": ([ty_ref(TY_VEC_F64, True), TY_I64, TY_F64], TY_VOID),
    "vec_f64_len": ([ty_ref(TY_VEC_F64, False)], TY_I64),
    "vec_f64_clear": ([ty_ref(TY_VEC_F64, True)], TY_VOID),
    "vec_f64_free": ([ty_ref(TY_VEC_F64, True)], TY_VOID),
    # Vec<str> (owned heap string copies)
    "vec_str_new": ([], TY_VEC_STR),
    "vec_str_push": ([ty_ref(TY_VEC_STR, True), TY_STR], TY_VOID),
    "vec_str_get": ([ty_ref(TY_VEC_STR, False), TY_I64], TY_STR),
    "vec_str_set": ([ty_ref(TY_VEC_STR, True), TY_I64, TY_STR], TY_VOID),
    "vec_str_len": ([ty_ref(TY_VEC_STR, False)], TY_I64),
    "vec_str_pop": ([ty_ref(TY_VEC_STR, True)], TY_STR),
    "vec_str_clear": ([ty_ref(TY_VEC_STR, True)], TY_VOID),
    "vec_str_clone": ([ty_ref(TY_VEC_STR, False)], TY_VEC_STR),
    "vec_str_free": ([ty_ref(TY_VEC_STR, True)], TY_VOID),
    # MapI64 (owned HashMap<str, i64>)
    "map_i64_new": ([], TY_MAP_I64),
    "map_i64_set": ([ty_ref(TY_MAP_I64, True), TY_STR, TY_I64], TY_BOOL),
    "map_i64_has": ([ty_ref(TY_MAP_I64, False), TY_STR], TY_BOOL),
    "map_i64_get": ([ty_ref(TY_MAP_I64, False), TY_STR], TY_I64),
    "map_i64_del": ([ty_ref(TY_MAP_I64, True), TY_STR], TY_BOOL),
    "map_i64_len": ([ty_ref(TY_MAP_I64, False)], TY_I64),
    "map_i64_clear": ([ty_ref(TY_MAP_I64, True)], TY_VOID),
    "map_i64_clone": ([ty_ref(TY_MAP_I64, False)], TY_MAP_I64),
    "map_i64_keys": ([ty_ref(TY_MAP_I64, False)], TY_VEC_STR),
    "map_i64_free": ([ty_ref(TY_MAP_I64, True)], TY_VOID),
    # Strings & FS
    "str_len": ([TY_STR], TY_I64),
    "str_eq": ([TY_STR, TY_STR], TY_BOOL),
    "str_concat": ([TY_STR, TY_STR], TY_STR),
    "str_starts_with": ([TY_STR, TY_STR], TY_BOOL),
    "str_find": ([TY_STR, TY_STR], TY_I64),
    "str_slice": ([TY_STR, TY_I64, TY_I64], TY_STR),
    "str_split_lines": ([TY_STR], TY_VEC_STR),
    "str_byte_at": ([TY_STR, TY_I64], TY_I64),
    "str_is_i64": ([TY_STR], TY_BOOL),
    "str_parse_i64": ([TY_STR], TY_I64),
    "str_hash": ([TY_STR], TY_I64),
    "fs_read": ([TY_STR], TY_STR),
    "fs_write": ([TY_STR, TY_STR], TY_BOOL),
    # Owned RAII String
    "string_new": ([TY_STR], TY_STRING),
    "string_from": ([TY_STR], TY_STRING),
    "string_len": ([ty_ref(TY_STRING, False)], TY_I64),
    "string_is_empty": ([ty_ref(TY_STRING, False)], TY_BOOL),
    "string_push_str": ([ty_ref(TY_STRING, True), TY_STR], TY_VOID),
    "string_as_str": ([ty_ref(TY_STRING, False)], TY_STR),
    "string_clone": ([ty_ref(TY_STRING, False)], TY_STRING),
    "string_clear": ([ty_ref(TY_STRING, True)], TY_VOID),
    "string_eq": ([ty_ref(TY_STRING, False), ty_ref(TY_STRING, False)], TY_BOOL),
    "string_free": ([ty_ref(TY_STRING, True)], TY_VOID),
    # Core Stdlib: std::fs, std::env, std::process, std::time
    "fs_read_to_string": ([TY_STR], TY_STRING),
    "fs_write_string": ([TY_STR, TY_STR], TY_BOOL),
    "fs_exists": ([TY_STR], TY_BOOL),
    "fs_remove": ([TY_STR], TY_BOOL),
    "fs_list_dir": ([TY_STR], TY_VEC_STR),
    "env_args": ([], TY_VEC_STR),
    "env_get": ([TY_STR], TY_STRING),
    "env_has": ([TY_STR], TY_BOOL),
    "env_cwd": ([], TY_STRING),
    "proc_exit": ([TY_I64], TY_VOID),
    "proc_run": ([TY_STR], TY_I64),
    "time_monotonic_ms": ([], TY_I64),
    "time_unix_ms": ([], TY_I64),
    "time_sleep_ms": ([TY_I64], TY_VOID),
    # Bounded JSON (std::json)
    "json_is_valid": ([TY_STR], TY_BOOL),
    "json_escape": ([TY_STR], TY_STRING),
    "json_has_key": ([TY_STR, TY_STR], TY_BOOL),
    "json_get_str": ([TY_STR, TY_STR], TY_STRING),
    "json_get_i64": ([TY_STR, TY_STR], TY_I64),
    # Cross-Platform TCP (std::net)
    "net_tcp_listen": ([TY_STR, TY_I64], TY_I64),
    "net_tcp_local_port": ([TY_I64], TY_I64),
    "net_tcp_accept": ([TY_I64, TY_I64], TY_I64),
    "net_tcp_connect": ([TY_STR, TY_I64, TY_I64], TY_I64),
    "net_tcp_send": ([TY_I64, TY_STR], TY_I64),
    "net_tcp_recv": ([TY_I64, TY_I64, TY_I64], TY_STRING),
    "net_tcp_close": ([TY_I64], TY_VOID),
    "count_lines": ([TY_STR], TY_I64),
    "count_words": ([TY_STR], TY_I64),
    # Sync
    "mutex_i64_new": ([TY_I64], TY_MUTEX_I64),
    "mutex_i64_get": ([TY_MUTEX_I64], TY_I64),
    "mutex_i64_add": ([TY_MUTEX_I64, TY_I64], TY_VOID),
    "mutex_i64_free": ([TY_MUTEX_I64], TY_VOID),
    "channel_i64_new": ([TY_I64], TY_CHANNEL_I64),
    "channel_i64_send": ([TY_CHANNEL_I64, TY_I64], TY_BOOL),
    "channel_i64_recv": ([TY_CHANNEL_I64], TY_I64),
    "channel_i64_close": ([TY_CHANNEL_I64], TY_VOID),
    "channel_i64_free": ([TY_CHANNEL_I64], TY_VOID),
    # Networking / HTTP
    "http_serve": ([TY_I64, TY_I64, TY_ANY], TY_I64),
    # Tensor
    "tensor_zeros": ([TY_I64, TY_I64], ty_tensor("f64", (-1, -1))),
    "tensor_ones": ([TY_I64, TY_I64], ty_tensor("f64", (-1, -1))),
    "tensor_fill": ([TY_I64, TY_I64, TY_F64], ty_tensor("f64", (-1, -1))),
    "tensor_randn": ([TY_I64, TY_I64, TY_I64], ty_tensor("f64", (-1, -1))),
    "tensor_get": ([TY_ANY, TY_I64, TY_I64], TY_F64),
    "tensor_set": ([TY_ANY, TY_I64, TY_I64, TY_F64], TY_VOID),
    "tensor_matmul": ([TY_ANY, TY_ANY], ty_tensor("f64", (-1, -1))),
    "tensor_add": ([TY_ANY, TY_ANY], ty_tensor("f64", (-1, -1))),
    "tensor_sub": ([TY_ANY, TY_ANY], ty_tensor("f64", (-1, -1))),
    "tensor_mul": ([TY_ANY, TY_ANY], ty_tensor("f64", (-1, -1))),
    "tensor_transpose": ([TY_ANY], ty_tensor("f64", (-1, -1))),
    "tensor_sum": ([TY_ANY], TY_F64),
    "tensor_mean": ([TY_ANY], TY_F64),
    "tensor_print": ([TY_ANY], TY_VOID),
    "tensor_free": ([TY_ANY], TY_VOID),
    "tensor_clone": ([TY_ANY], ty_tensor("f64", (-1, -1))),
    # Autodiff
    "tape_new": ([], TY_TAPE),
    "ad_tape_new": ([], TY_TAPE),
    "ad_tape_free": ([TY_TAPE], TY_VOID),
    "tape_reset": ([TY_TAPE], TY_VOID),
    "tape_free": ([TY_TAPE], TY_VOID),
    "ad_var": ([TY_TAPE, TY_ANY, TY_BOOL], TY_I64),
    "ad_matmul": ([TY_TAPE, TY_I64, TY_I64], TY_I64),
    "ad_add": ([TY_TAPE, TY_I64, TY_I64], TY_I64),
    "ad_sub": ([TY_TAPE, TY_I64, TY_I64], TY_I64),
    "ad_mul": ([TY_TAPE, TY_I64, TY_I64], TY_I64),
    "ad_sum": ([TY_TAPE, TY_I64], TY_I64),
    "ad_add_bias": ([TY_TAPE, TY_I64, TY_I64], TY_I64),
    "ad_tanh": ([TY_TAPE, TY_I64], TY_I64),
    "ad_relu": ([TY_TAPE, TY_I64], TY_I64),
    "ad_sigmoid": ([TY_TAPE, TY_I64], TY_I64),
    "ad_mse": ([TY_TAPE, TY_I64, TY_I64], TY_I64),
    "ad_backward": ([TY_TAPE, TY_I64], TY_VOID),
    "ad_scalar": ([TY_TAPE, TY_I64], TY_F64),
    "ad_value": ([TY_TAPE, TY_I64], ty_tensor("f64", (-1, -1))),
    "ad_grad": ([TY_TAPE, TY_I64], ty_tensor("f64", (-1, -1))),
    "ad_sgd_step": ([TY_TAPE, TY_I64, TY_F64], TY_VOID),
    "ad_zero_grad": ([TY_TAPE], TY_VOID),
    # GPU / SIMT intrinsics
    "block_idx_x": ([], TY_I64),
    "block_dim_x": ([], TY_I64),
    "thread_idx_x": ([], TY_I64),
    # v2.0.0 High-Performance & AI-Native Builtins
    "alloc_count": ([], TY_I64),
    "alloc_count_reset": ([], TY_VOID),
    "alloc_live_count": ([], TY_I64),
    "alloc_live_reset": ([], TY_VOID),
    "tensor_f32_randn": ([TY_I64, TY_I64, TY_I64], ty_tensor("f32", (-1, -1))),
    "tensor_f32_matmul": ([TY_ANY, TY_ANY], ty_tensor("f32", (-1, -1))),
    "tensor_f32_sum": ([TY_ANY], TY_F64),
    "tensor_f32_free": ([TY_ANY], TY_VOID),
    "tensor_fma": ([TY_ANY, TY_ANY, TY_ANY], ty_tensor("f64", (-1, -1))),
    "tensor_fma_relu": ([TY_ANY, TY_ANY, TY_ANY], ty_tensor("f64", (-1, -1))),
    "tensor_relu": ([TY_ANY], ty_tensor("f64", (-1, -1))),
    "tensor_tanh": ([TY_ANY], ty_tensor("f64", (-1, -1))),
    "tensor_sigmoid": ([TY_ANY], ty_tensor("f64", (-1, -1))),
    "elementwise_fma_bench_f32": ([TY_I64], TY_F64),
    "bench_channel_ops": ([TY_I64], TY_I64),
    "bench_actor_msgs": ([TY_I64], TY_I64),
    "parallel_map_reduce_f64": ([TY_I64], TY_F64),
    "fft_1d_bench": ([TY_I64], TY_F64),
    "json_count_objects": ([TY_STR, TY_I64], TY_I64),
    "grad_scalar": ([TY_ANY, TY_F64], TY_F64),
    "jvp_scalar": ([TY_ANY, TY_F64, TY_F64], TY_F64),
    "hessian_scalar": ([TY_ANY, TY_F64], TY_F64),
    "scaled_dot_product_attention": ([TY_ANY, TY_ANY, TY_ANY], ty_tensor("f64", (-1, -1))),
    "lora_forward": ([TY_ANY, TY_ANY, TY_ANY, TY_ANY, TY_F64], ty_tensor("f64", (-1, -1))),
    "moe_top1_forward": ([TY_ANY, TY_ANY, TY_ANY, TY_ANY], ty_tensor("f64", (-1, -1))),
    "safetensors_save": ([TY_STR, TY_STR, TY_ANY], TY_BOOL),
    "safetensors_load": ([TY_STR], ty_tensor("f64", (-1, -1))),
    "safetensors_load_named": ([TY_STR, TY_STR], ty_tensor("f64", (-1, -1))),
    "gguf_save_header": ([TY_STR, TY_STR, TY_I64], TY_BOOL),
    "gguf_verify_magic": ([TY_STR], TY_BOOL),
    # Python interop
    "py_eval_f64": ([TY_STR], TY_F64),
    "py_exec": ([TY_STR], TY_I64),
}


# ── HIR Data Structures ────────────────────────────────────────────────

@dataclass
class HIRStruct:
    name: str
    fields: List[Tuple[str, Ty]]
    doc: str = ""
    span: Span = field(default_factory=Span)


@dataclass
class HIREnum:
    name: str
    variants: List[Tuple[str, int, List[Ty]]]  # (variant_name, tag_index, payload_types)
    doc: str = ""
    span: Span = field(default_factory=Span)


@dataclass
class HIRFn:
    name: str
    params: List[Tuple[str, Ty, bool]]  # (name, ty, is_mut)
    return_type: Ty
    body: List[Stmt]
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
    expr_types: Dict[int, Ty] = field(default_factory=dict)  # id(expr) -> Ty
    span: Span = field(default_factory=Span)


@dataclass
class HIRExternFn:
    abi: str
    name: str
    params: List[Tuple[str, Ty]]
    return_type: Ty
    span: Span = field(default_factory=Span)


@dataclass
class HIRModule:
    filename: str
    uses: List[List[str]]
    externs: List[HIRExternFn]
    structs: Dict[str, HIRStruct]
    functions: List[HIRFn]
    enums: Dict[str, Dict[str, int]] = field(default_factory=dict)
    tagged_enums: Dict[str, HIREnum] = field(default_factory=dict)
    consts: Dict[str, Tuple[Ty, Expr]] = field(default_factory=dict)
    traits: Dict[str, TraitDecl] = field(default_factory=dict)
    trait_impls: Set[Tuple[str, str]] = field(default_factory=set)


# ── Type Resolver & Checker ────────────────────────────────────────────

def resolve_type_expr(
    te: Optional[TypeExpr],
    structs: Dict[str, HIRStruct],
    type_params: Optional[Dict[str, Ty]] = None,
    diagnostics: Optional[List[Diagnostic]] = None,
    enums: Optional[Dict[str, Dict[str, int]]] = None,
    builder: Optional["HIRBuilder"] = None,
) -> Ty:
    if te is None:
        return TY_VOID
    if isinstance(te, TensorType):
        sdims = tuple(te.sym_dims) if te.sym_dims else tuple(None for _ in te.shape)
        return ty_tensor(te.dtype, tuple(te.shape), sdims)
    if isinstance(te, TupleType):
        elem_tys = [resolve_type_expr(e, structs, type_params, diagnostics, enums, builder) for e in te.elements]
        if builder is not None:
            return builder._get_or_create_tuple_struct(elem_tys, te.span)
        return TY_ANY
    if isinstance(te, FnPtrType):
        ptys = tuple(resolve_type_expr(p, structs, type_params, diagnostics, enums, builder) for p in te.params)
        rty = resolve_type_expr(te.return_type, structs, type_params, diagnostics, enums, builder)
        return ty_fn_ptr(ptys, rty)
    if isinstance(te, RefType):
        return ty_ref(resolve_type_expr(te.inner, structs, type_params, diagnostics, enums, builder), mutable=te.mutable)
    if isinstance(te, PtrType):
        return ty_ptr(resolve_type_expr(te.inner, structs, type_params, diagnostics, enums, builder), mutable=te.mutable)
    if isinstance(te, NamedType):
        n = te.name
        if type_params and n in type_params:
            return type_params[n]
        prim = {
            "i32": TY_I32, "i64": TY_I64, "u64": TY_U64, "usize": TY_I64,
            "f32": TY_F32, "f64": TY_F64, "bool": TY_BOOL, "str": TY_STR,
            "void": TY_VOID, "VecI64": TY_VEC_I64, "VecF64": TY_VEC_F64, "VecStr": TY_VEC_STR, "MapI64": TY_MAP_I64, "String": TY_STRING,
            "Arena": TY_ARENA, "Tape": TY_TAPE, "Tensor": ty_tensor("f64", ()), "MutexI64": TY_MUTEX_I64,
            "ChannelI64": TY_CHANNEL_I64,
            "Thread": TY_THREAD,
        }
        if n in prim:
            return prim[n]
        if n == "Vec" and te.type_args:
            inner = resolve_type_expr(te.type_args[0], structs, type_params, diagnostics, enums, builder)
            if inner.is_float():
                return TY_VEC_F64
            return TY_VEC_I64
        if builder is not None and n in builder.generic_structs and te.type_args:
            concrete_args = [resolve_type_expr(a, structs, type_params, diagnostics, enums, builder) for a in te.type_args]
            if any(a.kind == "generic" for a in concrete_args):
                return Ty("generic", name=n)
            return builder._mono_struct(n, concrete_args, te.span)
        if builder is not None and n in builder.generic_enums and te.type_args:
            concrete_args = [resolve_type_expr(a, structs, type_params, diagnostics, enums, builder) for a in te.type_args]
            if any(a.kind == "generic" for a in concrete_args):
                return Ty("generic", name=n)
            return builder._mono_enum(n, concrete_args, te.span)
        if builder is not None and n in builder.tagged_enums:
            return ty_enum(n)
        if n in structs:
            return ty_struct(n)
        if enums and n in enums:
            return TY_I64
        if diagnostics is not None:
            diagnostics.append(Diagnostic("E0202", "error", f"Unknown type '{n}'", te.span, hint="Define the struct/enum or add it as a generic type parameter"))
        return TY_ANY
    return TY_ANY


def types_compatible(expected: Ty, actual: Ty) -> bool:
    if expected.kind == "any" or actual.kind == "any":
        return True
    if expected.kind == "generic" or actual.kind == "generic":
        return True
    if expected.kind == actual.kind:
        if expected.kind in ("struct", "enum"):
            return expected.name == actual.name
        if expected.kind == "fn_ptr":
            if len(expected.fn_params) != len(actual.fn_params):
                return False
            if not all(types_compatible(ep, ap) for ep, ap in zip(expected.fn_params, actual.fn_params)):
                return False
            return types_compatible(expected.inner or TY_VOID, actual.inner or TY_VOID)
        if expected.kind == "tensor":
            if expected.dtype and actual.dtype and expected.dtype != actual.dtype:
                return False
            if not expected.shape or not actual.shape:
                return True
            if len(expected.shape) != len(actual.shape):
                return False
            for idx, (ed, ad) in enumerate(zip(expected.shape, actual.shape)):
                if ed >= 0 and ad >= 0 and ed != ad:
                    return False
                es = expected.sym_dims[idx] if idx < len(expected.sym_dims) else None
                as_ = actual.sym_dims[idx] if idx < len(actual.sym_dims) else None
                if es and as_ and es != as_:
                    return False
            return True
        if expected.kind in ("ref", "ptr"):
            if expected.mutable and not actual.mutable:
                return False
            return types_compatible(expected.inner or TY_ANY, actual.inner or TY_ANY)
        return True
    # Allow integer widening i32 <-> i64 / u64 in literals and simple casts
    if expected.is_int() and actual.is_int():
        return True
    if expected.is_float() and actual.is_float():
        return True
    return False


class HIRBuilder:
    MAX_MONO_DEPTH = 32

    def __init__(self, program: Program) -> None:
        self.program = program
        self.diagnostics: List[Diagnostic] = []
        self.structs: Dict[str, HIRStruct] = {}
        self.enums: Dict[str, Dict[str, int]] = {}
        self.tagged_enums: Dict[str, HIREnum] = {}
        self.generic_structs: Dict[str, StructDecl] = {}
        self.generic_enums: Dict[str, EnumDecl] = {}
        self.generic_impls: List[ImplDecl] = []
        self.traits: Dict[str, TraitDecl] = {}
        self.trait_impls: Set[Tuple[str, str]] = set()
        self.consts: Dict[str, Tuple[Ty, Expr]] = {}
        self.private_imported: Dict[str, str] = dict(getattr(program, "private_imported", {}))
        self.current_file: str = program.filename
        self.externs: Dict[str, HIRExternFn] = {}
        self.fn_sigs: Dict[str, Tuple[List[Ty], Ty]] = {}
        self.methods: Dict[Tuple[str, str], FnDecl] = {}
        self.hir_functions: List[HIRFn] = []
        self.generic_fns: Dict[str, FnDecl] = {}
        self._mono_fns: Dict[str, HIRFn] = {}
        self._mono_depth: int = 0
        self._closure_counter: int = 0
        self._current_ret_ty: Ty = TY_VOID

    def _err(self, code: str, msg: str, span: Span, hint: Optional[str] = None) -> None:
        self.diagnostics.append(Diagnostic(code, "error", msg, span, hint))

    def _check_vis(self, sym: str, span: Span) -> None:
        if sym in self.private_imported:
            origin = self.private_imported[sym]
            if self.current_file != origin:
                self._err("E0202", f"Symbol '{sym}' is private to module '{origin}' (add 'pub' to export it)", span)

    def _rt(self, te: Optional[TypeExpr], tmap: Optional[Dict[str, Ty]] = None) -> Ty:
        return resolve_type_expr(te, self.structs, tmap, self.diagnostics, self.enums, builder=self)

    def _get_or_create_tuple_struct(self, elem_tys: List[Ty], span: Span) -> Ty:
        mangled = "__ail_tup_" + "_".join(ty_mangle(t) for t in elem_tys)
        if mangled not in self.structs:
            fields = [(f"_{i}", t) for i, t in enumerate(elem_tys)]
            self.structs[mangled] = HIRStruct(name=mangled, fields=fields, span=span)
        return ty_struct(mangled)

    def _mono_struct(self, base_name: str, type_args: List[Ty], span: Span) -> Ty:
        st_decl = self.generic_structs[base_name]
        if len(type_args) != len(st_decl.type_params):
            self._err("E0201", f"Generic struct '{base_name}' expects {len(st_decl.type_params)} type arguments, got {len(type_args)}", span)
            return TY_ANY
        mangled = f"{base_name}__{'__'.join(ty_mangle(t) for t in type_args)}"
        if mangled in self.structs:
            return ty_struct(mangled)
        if self._mono_depth >= self.MAX_MONO_DEPTH:
            self._err("E0205", f"Generic instantiation recursion depth exceeded ({self.MAX_MONO_DEPTH}) while instantiating '{mangled}'", span)
            return TY_ANY
        self._mono_depth += 1
        try:
            self.structs[mangled] = HIRStruct(name=mangled, fields=[], doc=st_decl.doc, span=st_decl.span)
            tmap = dict(zip(st_decl.type_params, type_args))
            tmap["Self"] = ty_struct(mangled)
            fields = [(f.name, self._rt(f.type_expr, tmap)) for f in st_decl.fields]
            self.structs[mangled] = HIRStruct(name=mangled, fields=fields, doc=st_decl.doc, span=st_decl.span)
            # Monomorphize any generic impl blocks for base_name
            for imp in self.generic_impls:
                if imp.target_name == base_name:
                    imp_tmap = dict(zip(imp.type_params, type_args)) if len(imp.type_params) == len(type_args) else dict(tmap)
                    imp_tmap["Self"] = ty_struct(mangled)
                    if imp.trait_name:
                        self.trait_impls.add((imp.trait_name, mangled))
                    for m in imp.methods:
                        m_copy = copy.deepcopy(m)
                        mfname = f"{mangled}__{m.name}"
                        if mfname not in self.fn_sigs:
                            ptypes = [
                                ty_ref(ty_struct(mangled), mutable=p.is_mut) if p.is_self else self._rt(p.type_expr, imp_tmap)
                                for p in m_copy.params
                            ]
                            rty = self._rt(m_copy.return_type, imp_tmap)
                            self.fn_sigs[mfname] = (ptypes, rty)
                            hir_m = self._check_fn(mfname, m_copy, mangled, extra_tmap=imp_tmap)
                            self.hir_functions.append(hir_m)
        finally:
            self._mono_depth -= 1
        return ty_struct(mangled)

    def _mono_enum(self, base_name: str, type_args: List[Ty], span: Span) -> Ty:
        en_decl = self.generic_enums[base_name]
        if len(type_args) != len(en_decl.type_params):
            self._err("E0201", f"Generic enum '{base_name}' expects {len(en_decl.type_params)} type arguments, got {len(type_args)}", span)
            return TY_ANY
        mangled = f"{base_name}__{'__'.join(ty_mangle(t) for t in type_args)}"
        if mangled in self.tagged_enums:
            return ty_enum(mangled)
        if self._mono_depth >= self.MAX_MONO_DEPTH:
            self._err("E0205", f"Generic instantiation recursion depth exceeded ({self.MAX_MONO_DEPTH}) while instantiating '{mangled}'", span)
            return TY_ANY
        self._mono_depth += 1
        try:
            self.tagged_enums[mangled] = HIREnum(name=mangled, variants=[], doc=en_decl.doc, span=en_decl.span)
            tmap = dict(zip(en_decl.type_params, type_args))
            tmap["Self"] = ty_enum(mangled)
            variants: List[Tuple[str, int, List[Ty]]] = []
            for idx, v in enumerate(en_decl.variants):
                ptys = [self._rt(pt, tmap) for pt in v.payload_types]
                variants.append((v.name, idx, ptys))
            self.tagged_enums[mangled] = HIREnum(name=mangled, variants=variants, doc=en_decl.doc, span=en_decl.span)
        finally:
            self._mono_depth -= 1
        return ty_enum(mangled)

    def _unify_type_expr(self, te: Optional[TypeExpr], actual: Ty, tparams: Set[str], inferred: Dict[str, Ty]) -> None:
        if te is None or actual.kind in ("any", "generic"):
            return
        if isinstance(te, NamedType):
            if te.name in tparams:
                if te.name not in inferred:
                    inferred[te.name] = actual
                return
            if te.type_args and actual.kind == "struct" and "__" in actual.name:
                # Match e.g. Box<T> against Box__i64
                if te.name in self.generic_structs:
                    st_decl = self.generic_structs[te.name]
                    if actual.name.startswith(te.name + "__") and actual.name in self.structs:
                        for fdecl, (_, fty) in zip(st_decl.fields, self.structs[actual.name].fields):
                            self._unify_type_expr(fdecl.type_expr, fty, tparams, inferred)
            return
        if isinstance(te, RefType) and actual.kind == "ref" and actual.inner:
            self._unify_type_expr(te.inner, actual.inner, tparams, inferred)
        elif isinstance(te, PtrType) and actual.kind == "ptr" and actual.inner:
            self._unify_type_expr(te.inner, actual.inner, tparams, inferred)
        elif isinstance(te, TupleType) and actual.kind == "struct" and actual.name in self.structs:
            for e_te, (_, fty) in zip(te.elements, self.structs[actual.name].fields):
                self._unify_type_expr(e_te, fty, tparams, inferred)

    def _satisfies_trait(self, trait_name: str, ty: Ty) -> bool:
        tname = ty.name if ty.kind in ("struct", "enum") else ty.kind
        if (trait_name, tname) in self.trait_impls:
            return True
        # Built-in primitive trait satisfaction
        if trait_name in ("Add", "Sub", "Mul", "Numeric") and ty.is_numeric():
            return True
        if trait_name == "Copy" and ty.is_copy():
            return True
        if trait_name == "Eq" and (ty.is_numeric() or ty.kind in ("bool", "str")):
            return True
        return False

    def _mono_fn(self, fn_name: str, type_args: List[Ty], span: Span) -> Tuple[str, List[Ty], Ty]:
        fn_decl = self.generic_fns[fn_name]
        if len(type_args) != len(fn_decl.type_params):
            self._err("E0201", f"Generic function '{fn_name}' expects {len(fn_decl.type_params)} type arguments, got {len(type_args)}", span)
            return fn_name, [], TY_ANY
        # Verify trait bounds
        for tp, concrete in zip(fn_decl.type_params, type_args):
            for bound in fn_decl.type_bounds.get(tp, []):
                if not self._satisfies_trait(bound, concrete):
                    self._err(
                        "E0205",
                        f"Type '{concrete}' does not satisfy trait bound '{bound}' for type parameter '{tp}' in '{fn_name}'",
                        span,
                        hint=f"Implement `impl {bound} for {concrete} {{ ... }}`",
                    )
        mangled = f"{fn_name}__{'__'.join(ty_mangle(t) for t in type_args)}"
        if mangled in self.fn_sigs:
            ptys, rty = self.fn_sigs[mangled]
            return mangled, ptys, rty
        if self._mono_depth >= self.MAX_MONO_DEPTH:
            self._err("E0205", f"Generic instantiation recursion depth exceeded ({self.MAX_MONO_DEPTH}) while instantiating '{mangled}'", span)
            return fn_name, [], TY_ANY
        self._mono_depth += 1
        try:
            tmap = dict(zip(fn_decl.type_params, type_args))
            fn_copy = copy.deepcopy(fn_decl)
            fn_copy.type_params = []
            ptys = [self._rt(p.type_expr, tmap) for p in fn_copy.params]
            rty = self._rt(fn_copy.return_type, tmap)
            self.fn_sigs[mangled] = (ptys, rty)
            hir_fn = self._check_fn(mangled, fn_copy, None, extra_tmap=tmap)
            self._mono_fns[mangled] = hir_fn
            self.hir_functions.append(hir_fn)
            return mangled, ptys, rty
        finally:
            self._mono_depth -= 1

    def build(self) -> HIRModule:
        # 0. Register traits
        for tr in getattr(self.program, "traits", []):
            self.traits[tr.name] = tr

        # 0b. Register struct names first (separate generic structs)
        for st in self.program.structs:
            if st.type_params:
                self.generic_structs[st.name] = st
            else:
                self.structs[st.name] = HIRStruct(name=st.name, fields=[], doc=st.doc, span=st.span)

        # 0c. Register enums (unit-only C-like enums vs tagged payload/generic ADTs)
        for en in getattr(self.program, "enums", []):
            has_payload = any(bool(v.payload_types) for v in en.variants)
            if en.type_params:
                self.generic_enums[en.name] = en
            elif has_payload:
                self.tagged_enums[en.name] = HIREnum(name=en.name, variants=[], doc=en.doc, span=en.span)
            else:
                vmap: Dict[str, int] = {}
                for v in en.variants:
                    if v.name in vmap:
                        self._err("E0202", f"Duplicate variant '{v.name}' in enum '{en.name}'", v.span)
                    vmap[v.name] = v.value if v.value is not None else len(vmap)
                self.enums[en.name] = vmap

        # 0c2. Prelude generic Option<T> and Result<T, E> (when not shadowed by user declarations)
        _sp = Span("<prelude>", 1, 1, 1, 1)
        if "Option" not in self.generic_enums and "Option" not in self.tagged_enums and "Option" not in self.enums:
            self.generic_enums["Option"] = EnumDecl(
                name="Option",
                variants=[
                    EnumVariant(name="Some", value=None, payload_types=[NamedType(name="T", type_args=[], span=_sp)], span=_sp),
                    EnumVariant(name="None", value=None, payload_types=[], span=_sp),
                ],
                type_params=["T"],
                span=_sp,
            )
        if "Result" not in self.generic_enums and "Result" not in self.tagged_enums and "Result" not in self.enums:
            self.generic_enums["Result"] = EnumDecl(
                name="Result",
                variants=[
                    EnumVariant(name="Ok", value=None, payload_types=[NamedType(name="T", type_args=[], span=_sp)], span=_sp),
                    EnumVariant(name="Err", value=None, payload_types=[NamedType(name="E", type_args=[], span=_sp)], span=_sp),
                ],
                type_params=["T", "E"],
                span=_sp,
            )

                # Resolve concrete struct fields & tagged enum variant payloads
        for st in self.program.structs:
            if not st.type_params:
                fields = [(f.name, self._rt(f.type_expr, {"Self": ty_struct(st.name)})) for f in st.fields]
                self.structs[st.name] = HIRStruct(name=st.name, fields=fields, doc=st.doc, span=st.span)
        for en in getattr(self.program, "enums", []):
            if not en.type_params and en.name in self.tagged_enums:
                variants: List[Tuple[str, int, List[Ty]]] = []
                seen_v: Set[str] = set()
                for idx, v in enumerate(en.variants):
                    if v.name in seen_v:
                        self._err("E0202", f"Duplicate variant '{v.name}' in enum '{en.name}'", v.span)
                    seen_v.add(v.name)
                    ptys = [self._rt(pt, {"Self": ty_enum(en.name)}) for pt in v.payload_types]
                    variants.append((v.name, idx, ptys))
                self.tagged_enums[en.name] = HIREnum(name=en.name, variants=variants, doc=en.doc, span=en.span)

        # 0d. Register consts
        for c in getattr(self.program, "consts", []):
            inferred = self._check_expr(c.value, {}, {})
            cty = self._rt(c.type_expr) if c.type_expr else inferred
            if c.type_expr is not None and not types_compatible(cty, inferred):
                self._err("E0201", f"Const '{c.name}' type mismatch: declared {cty}, got {inferred}", c.span)
            self.consts[c.name] = (cty, c.value)

        # 2. Register extern functions
        for ex in self.program.externs:
            params = [(p.name, self._rt(p.type_expr)) for p in ex.params]
            ret = self._rt(ex.return_type)
            he = HIRExternFn(abi=ex.abi, name=ex.name, params=params, return_type=ret, span=ex.span)
            self.externs[ex.name] = he
            self.fn_sigs[ex.name] = ([t for _, t in params], ret)

        # 3. Register top-level functions and impl / trait-impl methods
        all_fn_decls: List[Tuple[str, FnDecl, Optional[str]]] = []
        for fn in self.program.functions:
            if fn.type_params:
                self.generic_fns[fn.name] = fn
            else:
                all_fn_decls.append((fn.name, fn, None))
                if any(a.name == "diff" for a in getattr(fn, "attributes", [])):
                    for diff_fn in synthesize_forward_autodiff(fn):
                        all_fn_decls.append((diff_fn.name, diff_fn, None))

        for imp in self.program.impls:
            if imp.type_params or imp.target_name in self.generic_structs:
                self.generic_impls.append(imp)
                continue
            if imp.trait_name:
                self.trait_impls.add((imp.trait_name, imp.target_name))
                if imp.trait_name in self.traits:
                    tr = self.traits[imp.trait_name]
                    impl_mnames = {m.name for m in imp.methods}
                    for req_m in tr.methods:
                        if not req_m.body and req_m.name not in impl_mnames:
                            self._err("E0205", f"Missing required trait method '{req_m.name}' in `impl {imp.trait_name} for {imp.target_name}`", imp.span)
            for m in imp.methods:
                mangled = f"{imp.target_name}__{m.name}"
                self.methods[(imp.target_name, m.name)] = m
                all_fn_decls.append((mangled, m, imp.target_name))

        for fname, fn, owner in all_fn_decls:
            tmap: Dict[str, Ty] = {}
            if owner:
                owner_ty = ty_struct(owner) if owner in self.structs else self._rt(NamedType(name=owner, span=fn.span))
                tmap["Self"] = owner_ty
            ptypes: List[Ty] = []
            for p in fn.params:
                if p.is_self and owner:
                    ptypes.append(ty_ref(tmap["Self"], mutable=p.is_mut))
                else:
                    ptypes.append(self._rt(p.type_expr, tmap))
            ret = self._rt(fn.return_type, tmap)
            self.fn_sigs[fname] = (ptypes, ret)

        # 4. Typecheck every concrete function body (which triggers demand-driven monomorphization!)
        for fname, fn, owner in all_fn_decls:
            hir_fn = self._check_fn(fname, fn, owner)
            self.hir_functions.append(hir_fn)

        if self.diagnostics:
            raise CompileError(self.diagnostics)

        return HIRModule(
            filename=self.program.filename,
            uses=[u.path for u in self.program.uses],
            externs=list(self.externs.values()),
            structs=self.structs,
            functions=self.hir_functions,
            enums=self.enums,
            tagged_enums=self.tagged_enums,
            consts=self.consts,
            traits=self.traits,
            trait_impls=self.trait_impls,
        )

    def _check_fn(self, fname: str, fn: FnDecl, owner: Optional[str], extra_tmap: Optional[Dict[str, Ty]] = None) -> HIRFn:
        self.current_file = fn.span.file if fn.span and fn.span.file else self.program.filename
        tmap = {tp: Ty("generic", name=tp) for tp in fn.type_params}
        if extra_tmap:
            tmap.update(extra_tmap)
        if owner and "Self" not in tmap:
            tmap["Self"] = ty_struct(owner) if owner in self.structs else self._rt(NamedType(name=owner, span=fn.span))
        params: List[Tuple[str, Ty, bool]] = []
        env: Dict[str, Ty] = {}
        for p in fn.params:
            if p.is_self and owner:
                pty = ty_ref(tmap["Self"], mutable=p.is_mut)
            else:
                pty = self._rt(p.type_expr, tmap)
            params.append((p.name, pty, p.is_mut))
            env[p.name] = pty

        ret_ty = self._rt(fn.return_type, tmap)
        expr_types: Dict[int, Ty] = {}
        prev_ret = self._current_ret_ty
        self._current_ret_ty = ret_ty
        try:
            for stmt in fn.body:
                self._check_stmt(stmt, env, ret_ty, expr_types, tmap=tmap, loop_depth=0)
        finally:
            self._current_ret_ty = prev_ret
        if ret_ty.kind not in ("void", "any") and not self._stmts_return(fn.body):
            self._err("E0201", f"Function '{fname}' declares return type {ret_ty} but not all code paths return a value", fn.span)

        attr_names = {a.name for a in fn.attributes}
        preconditions: List[Tuple[Expr, str]] = []
        postconditions: List[Tuple[Expr, str]] = []
        prop_iters = 50
        for a in fn.attributes:
            if a.name == "pre" and a.expr_args:
                ce = a.expr_args[0]
                cty = self._check_expr(ce, env, expr_types, tmap)
                if cty.kind not in ("bool", "any"):
                    self._err("E0201", f"@pre condition in '{fname}' must be bool, got {cty}", a.span)
                preconditions.append((ce, a.raw_args[0] if a.raw_args else "pre"))
            elif a.name == "post" and a.expr_args:
                ce = a.expr_args[0]
                post_env = dict(env)
                post_env["result"] = ret_ty
                cty = self._check_expr(ce, post_env, expr_types, tmap)
                if cty.kind not in ("bool", "any"):
                    self._err("E0201", f"@post condition in '{fname}' must be bool, got {cty}", a.span)
                postconditions.append((ce, a.raw_args[0] if a.raw_args else "post"))
            elif a.name == "prop":
                if a.args:
                    try:
                        prop_iters = max(1, min(10000, int(a.args[0])))
                    except ValueError:
                        pass
                if ret_ty.kind not in ("bool", "any"):
                    self._err("E0201", f"@prop function '{fname}' must return bool, got {ret_ty}", a.span)
        return HIRFn(
            name=fname,
            params=params,
            return_type=ret_ty,
            body=fn.body,
            is_kernel="kernel" in attr_names,
            is_test="test" in attr_names,
            is_bench="bench" in attr_names,
            is_prop="prop" in attr_names,
            prop_iters=prop_iters,
            preconditions=preconditions,
            postconditions=postconditions,
            is_async=fn.is_async,
            is_extern_export=fn.is_extern_export,
            is_pub=fn.is_pub,
            doc=fn.doc,
            expr_types=expr_types,
            span=fn.span,
        )

    def _stmts_return(self, stmts: List[Stmt]) -> bool:
        for s in stmts:
            if isinstance(s, ReturnStmt):
                return True
            if isinstance(s, IfStmt) and s.else_body:
                if self._stmts_return(s.then_body) and self._stmts_return(s.else_body):
                    return True
        return False

    def _check_stmt(
        self,
        stmt: Stmt,
        env: Dict[str, Ty],
        ret_ty: Ty,
        expr_types: Dict[int, Ty],
        tmap: Optional[Dict[str, Ty]] = None,
        loop_depth: int = 0,
    ) -> None:
        if isinstance(stmt, LetTupleStmt):
            val_ty = self._check_expr(stmt.value, env, expr_types, tmap)
            if val_ty.kind == "struct" and val_ty.name in self.structs:
                st = self.structs[val_ty.name]
                if len(st.fields) != len(stmt.names):
                    self._err("E0201", f"Tuple destructuring expects {len(stmt.names)} elements, found {len(st.fields)}", stmt.span)
                else:
                    for nm, (_, fty) in zip(stmt.names, st.fields):
                        env[nm] = fty
            else:
                self._err("E0201", f"Cannot destructure non-tuple type '{val_ty}'", stmt.span)
            return

        if isinstance(stmt, LetStmt):
            ann_ty = self._rt(stmt.type_expr, tmap) if stmt.type_expr is not None else None
            val_ty = self._check_expr(stmt.value, env, expr_types, tmap, expected_ty=ann_ty) if stmt.value else TY_VOID
            if ann_ty is not None:
                if not types_compatible(ann_ty, val_ty):
                    code = "E0301" if (ann_ty.kind == "tensor" and val_ty.kind == "tensor") else "E0201"
                    self._err(
                        code,
                        f"Type mismatch in let binding '{stmt.name}': expected {ann_ty}, found {val_ty}",
                        stmt.span,
                    )
                env[stmt.name] = ann_ty
            else:
                env[stmt.name] = val_ty
            return

        if isinstance(stmt, AssignStmt):
            lhs_ty = self._check_expr(stmt.target, env, expr_types, tmap)
            rhs_ty = self._check_expr(stmt.value, env, expr_types, tmap)
            if not types_compatible(lhs_ty, rhs_ty):
                code = "E0301" if (lhs_ty.kind == "tensor" and rhs_ty.kind == "tensor") else "E0201"
                self._err(code, f"Type mismatch in assignment: cannot assign {rhs_ty} to {lhs_ty}", stmt.span)
            return

        if isinstance(stmt, ReturnStmt):
            actual = self._check_expr(stmt.value, env, expr_types, tmap, expected_ty=ret_ty) if stmt.value else TY_VOID
            if not types_compatible(ret_ty, actual):
                code = "E0301" if (ret_ty.kind == "tensor" and actual.kind == "tensor") else "E0201"
                self._err(code, f"Return type mismatch: expected {ret_ty}, found {actual}", stmt.span)
            return

        if isinstance(stmt, ExprStmt):
            self._check_expr(stmt.expr, env, expr_types, tmap)
            return

        if isinstance(stmt, IfStmt):
            cty = self._check_expr(stmt.cond, env, expr_types, tmap)
            if not types_compatible(TY_BOOL, cty):
                self._err("E0201", f"Condition in 'if' must be bool, found {cty}", stmt.cond.span)
            sub_then = dict(env)
            for s in stmt.then_body:
                self._check_stmt(s, sub_then, ret_ty, expr_types, tmap=tmap, loop_depth=loop_depth)
            sub_else = dict(env)
            for s in stmt.else_body:
                self._check_stmt(s, sub_else, ret_ty, expr_types, tmap=tmap, loop_depth=loop_depth)
            return

        if isinstance(stmt, WhileStmt):
            cty = self._check_expr(stmt.cond, env, expr_types, tmap)
            if not types_compatible(TY_BOOL, cty):
                self._err("E0201", f"Condition in 'while' must be bool, found {cty}", stmt.cond.span)
            sub = dict(env)
            for s in stmt.body:
                self._check_stmt(s, sub, ret_ty, expr_types, tmap=tmap, loop_depth=loop_depth + 1)
            return

        if isinstance(stmt, ForStmt):
            sty = self._check_expr(stmt.start, env, expr_types, tmap)
            ety = self._check_expr(stmt.end, env, expr_types, tmap)
            if not sty.is_int() or not ety.is_int():
                self._err("E0201", f"'for' range bounds must be integers, found {sty}..{ety}", stmt.span)
            sub = dict(env)
            sub[stmt.var_name] = TY_I64
            for s in stmt.body:
                self._check_stmt(s, sub, ret_ty, expr_types, tmap=tmap, loop_depth=loop_depth + 1)
            return

        if isinstance(stmt, SpawnStmt):
            sub = dict(env)
            for s in stmt.body:
                self._check_stmt(s, sub, TY_VOID, expr_types, tmap=tmap, loop_depth=0)
            return

        if isinstance(stmt, (BreakStmt, ContinueStmt)):
            if loop_depth <= 0:
                kw = "break" if isinstance(stmt, BreakStmt) else "continue"
                self._err("E0201", f"`{kw}` statement is only allowed inside a loop", stmt.span)
            return

    def _check_expr(self, expr: Expr, env: Dict[str, Ty], expr_types: Dict[int, Ty], tmap: Optional[Dict[str, Ty]] = None, expected_ty: Optional[Ty] = None) -> Ty:
        ty = self._infer_expr(expr, env, expr_types, tmap, expected_ty)
        expr_types[id(expr)] = ty
        return ty

    def _infer_expr(self, expr: Expr, env: Dict[str, Ty], expr_types: Dict[int, Ty], tmap: Optional[Dict[str, Ty]] = None, expected_ty: Optional[Ty] = None) -> Ty:
        if isinstance(expr, IntLit):
            return TY_I64
        if isinstance(expr, FloatLit):
            return TY_F64
        if isinstance(expr, BoolLit):
            return TY_BOOL
        if isinstance(expr, StrLit):
            return TY_STR
        if isinstance(expr, FStringExpr):
            for part in expr.parts:
                if not isinstance(part, str):
                    pty = self._check_expr(part, env, expr_types, tmap)
                    if pty.kind not in ("str", "i64", "i32", "u64", "usize", "f64", "f32", "bool", "any"):
                        self._err("E0201", f"Cannot interpolate value of type {pty} in f-string", getattr(part, "span", expr.span))
            return TY_STR
        if isinstance(expr, IdentExpr):
            if expr.name in env:
                return env[expr.name]
            if expr.name in self.consts:
                self._check_vis(expr.name, expr.span)
                return self.consts[expr.name][0]
            if expr.name in self.fn_sigs:
                self._check_vis(expr.name, expr.span)
                ptys, rty = self.fn_sigs[expr.name]
                return ty_fn_ptr(tuple(ptys), rty)
            if expr.name in BUILTIN_FNS:
                return TY_ANY
            self._err("E0202", f"Undefined identifier '{expr.name}'", expr.span)
            return TY_ANY
        if isinstance(expr, PathExpr):
            if len(expr.segments) == 2 and expr.segments[0] in self.enums:
                ename, vname = expr.segments[0], expr.segments[1]
                self._check_vis(ename, expr.span)
                if vname not in self.enums[ename]:
                    self._err("E0202", f"Unknown variant '{vname}' on enum '{ename}'", expr.span)
                return TY_I64
            if len(expr.segments) == 2 and expr.segments[0] in self.tagged_enums:
                ename, vname = expr.segments[0], expr.segments[1]
                hen = self.tagged_enums[ename]
                match_v = next((v for v in hen.variants if v[0] == vname), None)
                if match_v is None:
                    self._err("E0202", f"Unknown variant '{vname}' on enum '{ename}'", expr.span)
                    return ty_enum(ename)
                if match_v[2]:
                    self._err("E0203", f"Variant '{ename}::{vname}' expects {len(match_v[2])} payload argument(s)", expr.span)
                expr._resolved_enum = (ename, match_v[1], vname)
                return ty_enum(ename)
            if len(expr.segments) == 2 and expr.segments[0] in self.generic_enums:
                ename, vname = expr.segments[0], expr.segments[1]
                if expected_ty and expected_ty.kind == "enum" and expected_ty.name in self.tagged_enums:
                    hen = self.tagged_enums[expected_ty.name]
                    match_v = next((v for v in hen.variants if v[0] == vname), None)
                    if match_v is not None:
                        expr._resolved_enum = (hen.name, match_v[1], vname)
                        return expected_ty
                # Fallback if no expected_ty yet: check variant exists
                en_decl = self.generic_enums[ename]
                if not any(v.name == vname for v in en_decl.variants):
                    self._err("E0202", f"Unknown variant '{vname}' on generic enum '{ename}'", expr.span)
                return TY_ANY
            # Support std::module::func or Struct::method
            if len(expr.segments) >= 2:
                mangled = f"{expr.segments[-2]}__{expr.segments[-1]}"
                if mangled in self.fn_sigs:
                    return TY_ANY
                leaf = expr.segments[-1]
                if leaf in BUILTIN_FNS or leaf in self.fn_sigs:
                    return TY_ANY
            return TY_ANY
        if isinstance(expr, TupleLitExpr):
            elem_tys = [self._check_expr(el, env, expr_types, tmap) for el in expr.elements]
            return self._get_or_create_tuple_struct(elem_tys, expr.span)

        if isinstance(expr, IfExpr):
            cty = self._check_expr(expr.cond, env, expr_types, tmap)
            if not types_compatible(TY_BOOL, cty):
                self._err("E0201", f"Condition in 'if' expression must be bool, found {cty}", expr.cond.span)
            sub_then = dict(env)
            for st in expr.then_stmts:
                self._check_stmt(st, sub_then, self._current_ret_ty, expr_types, tmap=tmap, loop_depth=0)
            then_ty = self._check_expr(expr.then_expr, sub_then, expr_types, tmap, expected_ty=expected_ty) if expr.then_expr is not None else TY_VOID
            sub_else = dict(env)
            for st in expr.else_stmts:
                self._check_stmt(st, sub_else, self._current_ret_ty, expr_types, tmap=tmap, loop_depth=0)
            else_exp = expected_ty if (expected_ty and expected_ty.kind != "any") else (then_ty if then_ty.kind != "any" else None)
            else_ty = self._check_expr(expr.else_expr, sub_else, expr_types, tmap, expected_ty=else_exp) if expr.else_expr is not None else TY_VOID
            if then_ty.kind == "any" and else_ty.kind != "any":
                then_ty = else_ty
                if expr.then_expr is not None:
                    self._check_expr(expr.then_expr, sub_then, expr_types, tmap, expected_ty=else_ty)
            if not types_compatible(then_ty, else_ty):
                self._err("E0201", f"'if' expression branches have incompatible types: {then_ty} vs {else_ty}", expr.span)
            return then_ty

        if isinstance(expr, MatchExpr):
            scrut_ty = self._check_expr(expr.scrutinee, env, expr_types, tmap)
            has_wildcard = False
            covered_variants: Set[str] = set()
            covered_bools: Set[bool] = set()
            arm_ty: Optional[Ty] = expected_ty if (expected_ty and expected_ty.kind != "any") else None
            # Determine if scrutinee is a tagged enum or C-like enum
            c_enum_name: Optional[str] = None
            if scrut_ty.kind == "i64":
                for arm in expr.arms:
                    if arm.pattern.kind == "variant" and arm.pattern.enum_name in self.enums:
                        c_enum_name = arm.pattern.enum_name
                        break
            for arm in expr.arms:
                pat = arm.pattern
                sub_env = dict(env)
                if pat.kind == "wildcard":
                    has_wildcard = True
                elif pat.kind == "ident":
                    has_wildcard = True
                    sub_env[pat.variant_name] = scrut_ty
                elif pat.kind == "bool":
                    covered_bools.add(pat.bool_val)
                elif pat.kind == "variant":
                    if scrut_ty.kind == "enum" and scrut_ty.name in self.tagged_enums:
                        if pat.enum_name and pat.enum_name != scrut_ty.name and not scrut_ty.name.startswith(pat.enum_name + "__"):
                            self._err("E0201", f"Pattern enum '{pat.enum_name}' does not match scrutinee enum '{scrut_ty.name}'", pat.span)
                        hen = self.tagged_enums[scrut_ty.name]
                        vinfo = next((v for v in hen.variants if v[0] == pat.variant_name), None)
                        if vinfo is None:
                            self._err("E0202", f"Unknown variant '{pat.variant_name}' in match on enum '{scrut_ty.name}'", pat.span)
                        else:
                            covered_variants.add(pat.variant_name)
                            pat._resolved_tag = vinfo[1]
                            pat._resolved_enum = hen.name
                            pat._payload_types = vinfo[2]
                            if len(pat.bindings) != len(vinfo[2]):
                                self._err("E0203", f"Pattern '{pat.variant_name}' binds {len(pat.bindings)} value(s), but variant has {len(vinfo[2])} field(s)", pat.span)
                            else:
                                for bname, bty in zip(pat.bindings, vinfo[2]):
                                    if bname != "_":
                                        sub_env[bname] = bty
                    elif c_enum_name and pat.variant_name in self.enums[c_enum_name]:
                        covered_variants.add(pat.variant_name)
                        pat._resolved_c_enum = (c_enum_name, pat.variant_name)
                    else:
                        self._err("E0202", f"Invalid variant pattern '{pat.variant_name}' for type '{scrut_ty}'", pat.span)
                for st in arm.body_stmts:
                    self._check_stmt(st, sub_env, self._current_ret_ty, expr_types, tmap=tmap, loop_depth=0)
                if arm.body_expr is not None:
                    aty = self._check_expr(arm.body_expr, sub_env, expr_types, tmap, expected_ty=arm_ty)
                else:
                    aty = TY_VOID
                if arm_ty is None or arm_ty.kind == "any":
                    arm_ty = aty
                elif aty.kind != "any" and not types_compatible(arm_ty, aty):
                    self._err("E0201", f"Match arm type mismatch: expected {arm_ty}, found {aty}", arm.span)
            # Exhaustiveness check (E0204)
            if not has_wildcard:
                if scrut_ty.kind == "enum" and scrut_ty.name in self.tagged_enums:
                    all_v = {v[0] for v in self.tagged_enums[scrut_ty.name].variants}
                    missing = sorted(all_v - covered_variants)
                    if missing:
                        self._err("E0204", f"Non-exhaustive match on enum '{scrut_ty.name}': missing variant(s) {', '.join(missing)}", expr.span, hint="Add arms for the missing variants or a wildcard `_ => ...` arm")
                elif c_enum_name:
                    all_v = set(self.enums[c_enum_name].keys())
                    missing = sorted(all_v - covered_variants)
                    if missing:
                        self._err("E0204", f"Non-exhaustive match on enum '{c_enum_name}': missing variant(s) {', '.join(missing)}", expr.span, hint="Add arms for the missing variants or a wildcard `_ => ...` arm")
                elif scrut_ty.kind == "bool":
                    if covered_bools != {True, False}:
                        self._err("E0204", "Non-exhaustive match on bool: must cover both `true` and `false` (or `_`)", expr.span)
                else:
                    self._err("E0204", f"Non-exhaustive match on '{scrut_ty}': add a wildcard `_ => ...` arm", expr.span)
            return arm_ty if arm_ty is not None else TY_VOID

        if isinstance(expr, TryExpr):
            inner_ty = self._check_expr(expr.expr, env, expr_types, tmap)
            if inner_ty.kind != "enum" or inner_ty.name not in self.tagged_enums:
                self._err("E0201", f"Operator '?' requires Result<T, E> or Option<T>, found '{inner_ty}'", expr.span)
                return TY_ANY
            hen = self.tagged_enums[inner_ty.name]
            vmap = {v[0]: (v[1], v[2]) for v in hen.variants}
            ret_ty = self._current_ret_ty
            if "Ok" in vmap and "Err" in vmap:
                ok_tag, ok_tys = vmap["Ok"]
                err_tag, err_tys = vmap["Err"]
                if ret_ty.kind != "enum" or ret_ty.name not in self.tagged_enums:
                    self._err("E0201", f"Operator '?' on Result requires enclosing function to return Result, found '{ret_ty}'", expr.span)
                    return ok_tys[0] if ok_tys else TY_VOID
                ret_hen = self.tagged_enums[ret_ty.name]
                ret_err = next((v for v in ret_hen.variants if v[0] == "Err"), None)
                if ret_err is None:
                    self._err("E0201", f"Enclosing return enum '{ret_ty.name}' has no 'Err' variant for '?'", expr.span)
                elif err_tys and ret_err[2] and not types_compatible(ret_err[2][0], err_tys[0]):
                    self._err("E0201", f"Operator '?' error type mismatch: expected {ret_err[2][0]}, found {err_tys[0]}", expr.span)
                expr._try_info = ("result", inner_ty.name, ok_tag, err_tag, ret_ty.name, ret_err[1] if ret_err else 1)
                return ok_tys[0] if ok_tys else TY_VOID
            if "Some" in vmap and "None" in vmap:
                some_tag, some_tys = vmap["Some"]
                none_tag, _ = vmap["None"]
                if ret_ty.kind != "enum" or ret_ty.name not in self.tagged_enums:
                    self._err("E0201", f"Operator '?' on Option requires enclosing function to return Option, found '{ret_ty}'", expr.span)
                    return some_tys[0] if some_tys else TY_VOID
                ret_hen = self.tagged_enums[ret_ty.name]
                ret_none = next((v for v in ret_hen.variants if v[0] == "None"), None)
                if ret_none is None:
                    self._err("E0201", f"Enclosing return enum '{ret_ty.name}' has no 'None' variant for '?'", expr.span)
                expr._try_info = ("option", inner_ty.name, some_tag, none_tag, ret_ty.name, ret_none[1] if ret_none else 1)
                return some_tys[0] if some_tys else TY_VOID
            self._err("E0201", f"Operator '?' requires enum with Ok/Err or Some/None variants, found '{inner_ty.name}'", expr.span)
            return TY_ANY

        if isinstance(expr, ClosureExpr):
            cid = self._closure_counter
            self._closure_counter += 1
            cname = f"__ail_closure_{cid}"
            c_params: List[Tuple[str, Ty, bool]] = []
            c_env: Dict[str, Ty] = {}
            exp_ptys = expected_ty.fn_params if (expected_ty and expected_ty.kind == "fn_ptr") else ()
            for ci, cp in enumerate(expr.params):
                if cp.type_expr:
                    pty = self._rt(cp.type_expr, tmap)
                elif ci < len(exp_ptys):
                    pty = exp_ptys[ci]
                else:
                    pty = TY_I64
                c_params.append((cp.name, pty, cp.is_mut))
                c_env[cp.name] = pty

            # Collect free variables captured from enclosing lexical env
            param_names = {pn for pn, _, _ in c_params}
            free_order: List[str] = []
            free_seen: Set[str] = set()
            def _walk_e(e: Optional[Expr], bound: Set[str]) -> None:
                if e is None:
                    return
                if isinstance(e, IdentExpr):
                    if e.name not in bound and e.name in env and e.name not in free_seen:
                        free_seen.add(e.name)
                        free_order.append(e.name)
                elif isinstance(e, UnaryExpr):
                    _walk_e(e.operand, bound)
                elif isinstance(e, BinaryExpr):
                    _walk_e(e.left, bound); _walk_e(e.right, bound)
                elif isinstance(e, CallExpr):
                    if isinstance(e.callee, IdentExpr) and e.callee.name in env and e.callee.name not in bound:
                        _walk_e(e.callee, bound)
                    elif not isinstance(e.callee, (IdentExpr, PathExpr)):
                        _walk_e(e.callee, bound)
                    for a in e.args:
                        _walk_e(a, bound)
                elif isinstance(e, MethodCallExpr):
                    _walk_e(e.receiver, bound)
                    for a in e.args:
                        _walk_e(a, bound)
                elif isinstance(e, FieldAccessExpr):
                    _walk_e(e.receiver, bound)
                elif isinstance(e, IndexExpr):
                    _walk_e(e.receiver, bound); _walk_e(e.index, bound)
                elif isinstance(e, CastExpr):
                    _walk_e(e.expr, bound)
                elif isinstance(e, TryExpr):
                    _walk_e(e.expr, bound)
                elif isinstance(e, StructLitExpr):
                    for _, fv in e.fields:
                        _walk_e(fv, bound)
                elif isinstance(e, (TupleLitExpr, ArrayLitExpr)):
                    for el in e.elements:
                        _walk_e(el, bound)
                elif isinstance(e, FStringExpr):
                    for part in e.parts:
                        if not isinstance(part, str):
                            _walk_e(part, bound)
                elif isinstance(e, IfExpr):
                    _walk_e(e.cond, bound)
                    tb = set(bound)
                    _walk_stmts(e.then_stmts, tb)
                    _walk_e(e.then_expr, tb)
                    eb = set(bound)
                    _walk_stmts(e.else_stmts, eb)
                    _walk_e(e.else_expr, eb)
                elif isinstance(e, MatchExpr):
                    _walk_e(e.scrutinee, bound)
                    for arm in e.arms:
                        ab = set(bound)
                        if arm.pattern.kind == "ident" and arm.pattern.variant_name:
                            ab.add(arm.pattern.variant_name)
                        elif arm.pattern.kind == "variant":
                            for b in arm.pattern.bindings:
                                if b != "_":
                                    ab.add(b)
                        _walk_stmts(arm.body_stmts, ab)
                        _walk_e(arm.body_expr, ab)
                elif isinstance(e, ClosureExpr):
                    nb = set(bound) | {p.name for p in e.params}
                    _walk_stmts(e.body_stmts, nb)
                    _walk_e(e.body_expr, nb)
            def _walk_stmts(sts: List[Stmt], bound: Set[str]) -> None:
                for st in sts:
                    if isinstance(st, LetStmt):
                        _walk_e(st.value, bound)
                        bound.add(st.name)
                    elif isinstance(st, LetTupleStmt):
                        _walk_e(st.value, bound)
                        for nm in st.names:
                            bound.add(nm)
                    elif isinstance(st, AssignStmt):
                        _walk_e(st.target, bound); _walk_e(st.value, bound)
                    elif isinstance(st, ReturnStmt):
                        _walk_e(st.value, bound)
                    elif isinstance(st, ExprStmt):
                        _walk_e(st.expr, bound)
                    elif isinstance(st, IfStmt):
                        _walk_e(st.cond, bound)
                        _walk_stmts(st.then_body, set(bound))
                        _walk_stmts(st.else_body, set(bound))
                    elif isinstance(st, WhileStmt):
                        _walk_e(st.cond, bound)
                        _walk_stmts(st.body, set(bound))
                    elif isinstance(st, ForStmt):
                        _walk_e(st.start, bound); _walk_e(st.end, bound)
                        fb = set(bound); fb.add(st.var_name)
                        _walk_stmts(st.body, fb)

            b_init = set(param_names)
            _walk_stmts(expr.body_stmts, b_init)
            _walk_e(expr.body_expr, b_init)
            captures: List[Tuple[str, Ty]] = [(fnm, env[fnm]) for fnm in free_order]
            cap_env: Dict[str, Ty] = {fnm: fty for fnm, fty in captures}
            c_env = {**cap_env, **c_env}

            c_expr_types: Dict[int, Ty] = {}
            body_stmts = list(expr.body_stmts)
            if expr.body_expr is not None:
                body_stmts.append(ReturnStmt(value=expr.body_expr, span=expr.body_expr.span))
            if expr.return_type is not None:
                c_ret = self._rt(expr.return_type, tmap)
                prev_r = self._current_ret_ty
                self._current_ret_ty = c_ret
                c_env2 = {**cap_env, **{pn: pt for pn, pt, _ in c_params}}
                c_expr_types2: Dict[int, Ty] = {}
                try:
                    for st in body_stmts:
                        self._check_stmt(st, c_env2, c_ret, c_expr_types2, tmap=tmap, loop_depth=0)
                finally:
                    self._current_ret_ty = prev_r
            else:
                prev_r = self._current_ret_ty
                self._current_ret_ty = TY_ANY
                try:
                    for st in expr.body_stmts:
                        self._check_stmt(st, c_env, TY_ANY, c_expr_types, tmap=tmap, loop_depth=0)
                    c_ret = self._check_expr(expr.body_expr, c_env, c_expr_types, tmap) if expr.body_expr is not None else TY_VOID
                finally:
                    self._current_ret_ty = prev_r
                c_expr_types2 = c_expr_types
            hir_closure = HIRFn(
                name=cname, params=c_params, return_type=c_ret, body=body_stmts,
                expr_types=c_expr_types2, span=expr.span,
            )
            hir_closure._is_closure = True
            hir_closure._closure_id = cid
            hir_closure._captures = captures
            self.fn_sigs[cname] = ([pt for _, pt, _ in c_params], c_ret)
            self.hir_functions.append(hir_closure)
            ret_fn_ty = ty_fn_ptr(tuple(pt for _, pt, _ in c_params), c_ret)
            expr._hoisted_fn = cname
            expr._closure_id = cid
            expr._captures = captures
            expr._closure_ty = ret_fn_ty
            return ret_fn_ty

        if isinstance(expr, UnaryExpr):
            ot = self._check_expr(expr.operand, env, expr_types, tmap)
            if expr.op == "!":
                if ot.kind not in ("bool", "any"):
                    self._err("E0201", f"Unary '!' requires bool operand, found {ot}", expr.span)
                return TY_BOOL
            if expr.op == "~":
                if not ot.is_int() and ot.kind not in ("any", "generic"):
                    self._err("E0201", f"Unary '~' requires integer operand, found {ot}", expr.span)
                return ot
            if expr.op == "-":
                if not ot.is_numeric() and ot.kind not in ("any", "generic"):
                    self._err("E0201", f"Unary '-' requires numeric operand, found {ot}", expr.span)
                return ot
            if expr.op == "&":
                if ot.kind == "ref" and ot.inner is not None:
                    return ty_ref(ot.inner, mutable=False)
                return ty_ref(ot, mutable=False)
            if expr.op == "&mut":
                if ot.kind == "ref" and ot.mutable and ot.inner is not None:
                    return ty_ref(ot.inner, mutable=True)
                return ty_ref(ot, mutable=True)
            if expr.op == "*":
                if ot.kind not in ("ref", "ptr", "any"):
                    self._err("E0201", f"Cannot dereference non-pointer type {ot}", expr.span)
                    return TY_ANY
                return ot.inner if ot.inner else TY_ANY
            return ot
        if isinstance(expr, BinaryExpr):
            lt = self._check_expr(expr.left, env, expr_types, tmap)
            rt = self._check_expr(expr.right, env, expr_types, tmap)
            # First-class Tensor operations with compile-time shape checking!
            if expr.op == "@":
                if lt.kind == "tensor" and rt.kind == "tensor":
                    if lt.dtype and rt.dtype and lt.dtype != rt.dtype:
                        self._err("E0302", f"Tensor matmul dtype mismatch: {lt.dtype} vs {rt.dtype}", expr.span)
                    if len(lt.shape) in (2, 3) and len(rt.shape) == len(lt.shape):
                        # Check batch dim if 3D
                        if len(lt.shape) == 3:
                            b1, b2 = lt.shape[0], rt.shape[0]
                            bs1 = lt.sym_dims[0] if lt.sym_dims else None
                            bs2 = rt.sym_dims[0] if rt.sym_dims else None
                            if (b1 >= 0 and b2 >= 0 and b1 != b2) or (bs1 and bs2 and bs1 != bs2):
                                self._err("E0301", f"Tensor batched matmul batch dim mismatch: {lt} @ {rt}", expr.span)
                        m, k1 = lt.shape[-2], lt.shape[-1]
                        k2, n = rt.shape[-2], rt.shape[-1]
                        ks1 = lt.sym_dims[-1] if len(lt.sym_dims) == len(lt.shape) else None
                        ks2 = rt.sym_dims[-2] if len(rt.sym_dims) == len(rt.shape) else None
                        if (k1 >= 0 and k2 >= 0 and k1 != k2) or (ks1 and ks2 and ks1 != ks2):
                            self._err(
                                "E0301",
                                f"Tensor matmul shape mismatch: {lt} @ {rt} (inner dimensions {ks1 or k1} != {ks2 or k2})",
                                expr.span,
                                hint="For A @ B, A's inner dimension must equal B's contraction dimension",
                            )
                        ms = lt.sym_dims[-2] if len(lt.sym_dims) == len(lt.shape) else None
                        ns = rt.sym_dims[-1] if len(rt.sym_dims) == len(rt.shape) else None
                        if len(lt.shape) == 3:
                            b_out = lt.shape[0] if lt.shape[0] >= 0 else rt.shape[0]
                            bs_out = (lt.sym_dims[0] if lt.sym_dims else None) or (rt.sym_dims[0] if rt.sym_dims else None)
                            return ty_tensor(lt.dtype or "f64", (b_out, m, n), (bs_out, ms, ns))
                        return ty_tensor(lt.dtype or "f64", (m, n), (ms, ns))
                    self._err("E0301", f"Tensor matmul '@' requires 2D or 3D tensors, found {lt} and {rt}", expr.span)
                    return ty_tensor("f64", (-1, -1))
                self._err("E0201", f"Operator '@' requires Tensor operands, found {lt} and {rt}", expr.span)
                return TY_ANY

            if lt.kind == "tensor" and rt.kind == "tensor" and expr.op in ("+", "-", "*"):
                if lt.dtype and rt.dtype and lt.dtype != rt.dtype:
                    self._err("E0302", f"Tensor '{expr.op}' dtype mismatch: {lt.dtype} vs {rt.dtype}", expr.span)
                # Rank-1/2/3 NumPy-style right-aligned broadcasting + symbolic dim equality
                max_rank = max(len(lt.shape), len(rt.shape))
                if max_rank > 3:
                    self._err("E0301", f"Tensor broadcasting supports up to rank 3, found {lt} and {rt}", expr.span)
                l_pad = (1,) * (max_rank - len(lt.shape)) + lt.shape
                r_pad = (1,) * (max_rank - len(rt.shape)) + rt.shape
                ls_pad = (None,) * (max_rank - len(lt.sym_dims)) + lt.sym_dims
                rs_pad = (None,) * (max_rank - len(rt.sym_dims)) + rt.sym_dims
                out_shape = []
                out_syms = []
                for a, b, sa, sb in zip(l_pad, r_pad, ls_pad, rs_pad):
                    if a == 1:
                        out_shape.append(b)
                        out_syms.append(sb)
                    elif b == 1:
                        out_shape.append(a)
                        out_syms.append(sa)
                    elif a >= 0 and b >= 0 and a != b:
                        self._err("E0301", f"Tensor elementwise '{expr.op}' shape mismatch: {lt} vs {rt}", expr.span)
                        out_shape.append(a)
                        out_syms.append(sa)
                    elif sa and sb and sa != sb:
                        self._err("E0301", f"Tensor elementwise '{expr.op}' symbolic dimension mismatch: '{sa}' vs '{sb}' in {lt} vs {rt}", expr.span)
                        out_shape.append(a)
                        out_syms.append(sa)
                    else:
                        out_shape.append(a if a >= 0 else b)
                        out_syms.append(sa or sb)
                return ty_tensor(lt.dtype or "f64", tuple(out_shape), tuple(out_syms))

            if expr.op in ("&&", "||"):
                if lt.kind not in ("bool", "any") or rt.kind not in ("bool", "any"):
                    self._err("E0201", f"Logical operator '{expr.op}' requires bool operands, found {lt} and {rt}", expr.span)
                return TY_BOOL
            if expr.op in ("==", "!="):
                if not types_compatible(lt, rt):
                    self._err("E0201", f"Cannot compare incompatible types with '{expr.op}': {lt} and {rt}", expr.span)
                return TY_BOOL
            if expr.op in ("<", "<=", ">", ">="):
                if not ((lt.is_numeric() or lt.kind in ("any", "generic")) and (rt.is_numeric() or rt.kind in ("any", "generic")) and types_compatible(lt, rt)):
                    self._err("E0201", f"Ordering operator '{expr.op}' requires compatible numeric operands, found {lt} and {rt}", expr.span)
                return TY_BOOL
            if expr.op in ("|", "^", "&", "<<", ">>"):
                if not (lt.is_int() or lt.kind in ("any", "generic")) or not (rt.is_int() or rt.kind in ("any", "generic")):
                    self._err("E0201", f"Bitwise '{expr.op}' requires integer operands, found {lt} and {rt}", expr.span)
                return lt if lt.is_int() else TY_I64
            if expr.op in ("+", "-", "*", "/", "%"):
                if lt.kind == "bool" or rt.kind == "bool" or lt.kind == "str" or rt.kind == "str":
                    self._err("E0201", f"Arithmetic operator '{expr.op}' requires numeric operands, found {lt} and {rt}", expr.span)
                    return TY_I64
                if lt.is_float() and rt.is_float():
                    return TY_F64
                if lt.is_int() and rt.is_int():
                    return TY_I64
                if not types_compatible(lt, rt):
                    self._err("E0201", f"Incompatible types for '{expr.op}': {lt} and {rt}", expr.span)
                return lt
            return lt

        if isinstance(expr, CastExpr):
            self._check_expr(expr.expr, env, expr_types, tmap)
            return resolve_type_expr(expr.target_type, self.structs, tmap, self.diagnostics, self.enums)

        if isinstance(expr, AwaitExpr):
            return self._check_expr(expr.expr, env, expr_types, tmap)

        if isinstance(expr, StructLitExpr):
            self._check_vis(expr.struct_name, expr.span)
            if expr.struct_name in self.generic_structs:
                st_decl = self.generic_structs[expr.struct_name]
                inferred: Dict[str, Ty] = {}
                field_map = {f.name: f.type_expr for f in st_decl.fields}
                for fn_name, fexpr in expr.fields:
                    fty = self._check_expr(fexpr, env, expr_types, tmap)
                    if fn_name in field_map:
                        self._unify_type_expr(field_map[fn_name], fty, set(st_decl.type_params), inferred)
                targs = [inferred.get(tp, TY_I64) for tp in st_decl.type_params]
                mono_ty = self._mono_struct(expr.struct_name, targs, expr.span)
                expr.struct_name = mono_ty.name
            if expr.struct_name not in self.structs:
                self._err("E0202", f"Unknown struct '{expr.struct_name}'", expr.span)
                return TY_ANY
            st = self.structs[expr.struct_name]
            fmap = dict(st.fields)
            seen_fields = set()
            for fn, fexpr in expr.fields:
                fty = self._check_expr(fexpr, env, expr_types, tmap)
                if fn in seen_fields:
                    self._err("E0201", f"Duplicate field '{fn}' in struct literal '{expr.struct_name}'", fexpr.span)
                seen_fields.add(fn)
                if fn not in fmap:
                    self._err("E0202", f"Struct '{expr.struct_name}' has no field '{fn}'", fexpr.span)
                elif not types_compatible(fmap[fn], fty):
                    self._err("E0201", f"Field '{fn}' expects {fmap[fn]}, found {fty}", fexpr.span)
            for req_name, _ in st.fields:
                if req_name not in seen_fields:
                    self._err("E0201", f"Missing required field '{req_name}' in struct literal '{expr.struct_name}'", expr.span)
            return ty_struct(expr.struct_name)

        if isinstance(expr, FieldAccessExpr):
            rty = self._check_expr(expr.receiver, env, expr_types)
            base = rty.inner if rty.kind in ("ref", "ptr") and rty.inner else rty
            if base.kind == "struct" and base.name in self.structs:
                fmap = dict(self.structs[base.name].fields)
                if expr.field_name in fmap:
                    return fmap[expr.field_name]
                self._err("E0202", f"Struct '{base.name}' has no field '{expr.field_name}'", expr.span)
            return TY_ANY

        if isinstance(expr, IndexExpr):
            rty = self._check_expr(expr.receiver, env, expr_types)
            self._check_expr(expr.index, env, expr_types)
            if rty.kind == "ptr" and rty.inner:
                return rty.inner
            if rty.kind == "vec_i64":
                return TY_I64
            if rty.kind == "vec_f64":
                return TY_F64
            if rty.kind == "vec_str":
                return TY_STR
            return TY_F64

        if isinstance(expr, ArrayLitExpr):
            el_tys = [self._check_expr(el, env, expr_types, tmap) for el in expr.elements]
            if not el_tys:
                return TY_VEC_F64
            first = el_tys[0]
            for el_node, et in zip(expr.elements[1:], el_tys[1:]):
                if not types_compatible(first, et):
                    self._err("E0201", f"Array literal element type mismatch: expected {first}, found {et}", el_node.span)
            if first.is_int():
                return TY_VEC_I64
            if first.kind == "str":
                return TY_VEC_STR
            return TY_VEC_F64

        if isinstance(expr, LaunchExpr):
            self._check_expr(expr.grid_dim, env, expr_types)
            self._check_expr(expr.block_dim, env, expr_types)
            for a in expr.args:
                self._check_expr(a, env, expr_types)
            if expr.kernel_name not in self.fn_sigs:
                self._err("E0202", f"Unknown @kernel function '{expr.kernel_name}'", expr.span)
            return TY_VOID

        if isinstance(expr, MethodCallExpr):
            rty = self._check_expr(expr.receiver, env, expr_types, tmap)
            base = rty.inner if rty.kind in ("ref", "ptr") and rty.inner else rty
            mc_exp_args: List[Optional[Ty]] = [None] * len(expr.args)
            if base.kind in ("vec_i64", "vec_f64"):
                el_ty = TY_F64 if base.kind == "vec_f64" else TY_I64
                if expr.method == "map" and len(expr.args) == 1:
                    mc_exp_args = [ty_fn_ptr((el_ty,), el_ty)]
                elif expr.method == "filter" and len(expr.args) == 1:
                    mc_exp_args = [ty_fn_ptr((el_ty,), TY_BOOL)]
                elif expr.method == "fold" and len(expr.args) == 2:
                    mc_exp_args = [el_ty, ty_fn_ptr((el_ty, el_ty), el_ty)]
            arg_tys = [self._check_expr(a, env, expr_types, tmap, expected_ty=et) for a, et in zip(expr.args, mc_exp_args)]
            if base.kind == "struct":
                mangled = f"{base.name}__{expr.method}"
                if mangled in self.fn_sigs:
                    param_tys, ret = self.fn_sigs[mangled]
                    expected_args = param_tys[1:] if param_tys else []
                    if param_tys and param_tys[0].kind == "ref" and param_tys[0].mutable:
                        if rty.kind == "ref" and not rty.mutable:
                            self._err("E0403", f"Method '{expr.method}' requires `&mut self`, but receiver is immutable `&{base.name}`", expr.span)
                    if len(arg_tys) != len(expected_args):
                        self._err("E0203", f"Method '{base.name}.{expr.method}' expects {len(expected_args)} args, got {len(arg_tys)}", expr.span)
                    else:
                        for pt, at in zip(expected_args, arg_tys):
                            if not types_compatible(pt, at):
                                self._err("E0201", f"Argument mismatch in method '{base.name}.{expr.method}': expected {pt}, found {at}", expr.span)
                    return ret
                self._err("E0202", f"Struct '{base.name}' has no method '{expr.method}'", expr.span)
                return TY_ANY
            # Built-in Tensor methods
            if base.kind == "tensor":
                if expr.method == "transpose" and len(base.shape) == 2:
                    return ty_tensor(base.dtype, (base.shape[1], base.shape[0]))
                if expr.method in ("sum", "mean", "get"):
                    return TY_F64
                if expr.method in ("clone", "relu", "tanh", "sigmoid"):
                    return base
                if expr.method in ("print", "free", "set"):
                    return TY_VOID
                self._err("E0202", f"Tensor has no method '{expr.method}'", expr.span)
                return TY_ANY
            # Built-in Vec methods
            if base.kind == "vec_i64":
                if expr.method in ("get", "len", "pop", "sum", "min", "max", "fold"):
                    return TY_I64
                if expr.method in ("map", "filter"):
                    return TY_VEC_I64
                if expr.method in ("push", "set", "clear", "free"):
                    return TY_VOID
                self._err("E0202", f"VecI64 has no method '{expr.method}'", expr.span)
                return TY_ANY
            if base.kind == "vec_f64":
                if expr.method in ("get", "sum", "min", "max", "fold"):
                    return TY_F64
                if expr.method in ("map", "filter"):
                    return TY_VEC_F64
                if expr.method == "len":
                    return TY_I64
                if expr.method in ("push", "set", "clear", "free"):
                    return TY_VOID
                self._err("E0202", f"VecF64 has no method '{expr.method}'", expr.span)
                return TY_ANY
            if base.kind == "vec_str":
                if expr.method in ("get", "pop"):
                    return TY_STR
                if expr.method == "len":
                    return TY_I64
                if expr.method == "clone":
                    return TY_VEC_STR
                if expr.method in ("push", "set", "clear", "free"):
                    return TY_VOID
                self._err("E0202", f"VecStr has no method '{expr.method}'", expr.span)
                return TY_ANY
            if base.kind == "map_i64":
                if expr.method in ("set", "has", "del"):
                    return TY_BOOL
                if expr.method in ("get", "len"):
                    return TY_I64
                if expr.method == "clone":
                    return TY_MAP_I64
                if expr.method == "keys":
                    return TY_VEC_STR
                if expr.method in ("clear", "free"):
                    return TY_VOID
                self._err("E0202", f"MapI64 has no method '{expr.method}'", expr.span)
                return TY_ANY
            if base.kind == "string":
                if expr.method == "len":
                    return TY_I64
                if expr.method in ("is_empty", "eq"):
                    return TY_BOOL
                if expr.method == "as_str":
                    return TY_STR
                if expr.method == "clone":
                    return TY_STRING
                if expr.method in ("push_str", "clear", "free"):
                    return TY_VOID
                self._err("E0202", f"String has no method '{expr.method}'", expr.span)
                return TY_ANY
            return TY_ANY

        if isinstance(expr, CallExpr):
            # 5a. Tagged enum / generic enum variant constructor: Enum::Variant(args...)
            if isinstance(expr.callee, PathExpr) and len(expr.callee.segments) == 2:
                ename, vname = expr.callee.segments[0], expr.callee.segments[1]
                if ename in self.tagged_enums:
                    hen = self.tagged_enums[ename]
                    vinfo = next((v for v in hen.variants if v[0] == vname), None)
                    if vinfo is None:
                        self._err("E0202", f"Unknown variant '{vname}' on enum '{ename}'", expr.span)
                        return ty_enum(ename)
                    arg_tys = [self._check_expr(a, env, expr_types, tmap, expected_ty=(vinfo[2][i] if i < len(vinfo[2]) else None)) for i, a in enumerate(expr.args)]
                    if len(arg_tys) != len(vinfo[2]):
                        self._err("E0203", f"Variant '{ename}::{vname}' expects {len(vinfo[2])} arg(s), got {len(arg_tys)}", expr.span)
                    else:
                        for pt, at in zip(vinfo[2], arg_tys):
                            if not types_compatible(pt, at):
                                self._err("E0201", f"Payload type mismatch in '{ename}::{vname}': expected {pt}, found {at}", expr.span)
                    expr._resolved_enum = (ename, vinfo[1], vname)
                    return ty_enum(ename)
                if ename in self.generic_enums:
                    en_decl = self.generic_enums[ename]
                    vdecl = next((v for v in en_decl.variants if v.name == vname), None)
                    if vdecl is None:
                        self._err("E0202", f"Unknown variant '{vname}' on generic enum '{ename}'", expr.span)
                        return TY_ANY
                    arg_tys = [self._check_expr(a, env, expr_types, tmap) for a in expr.args]
                    # If expected_ty already specifies concrete monomorphized enum, use it!
                    if expected_ty and expected_ty.kind == "enum" and expected_ty.name in self.tagged_enums:
                        hen = self.tagged_enums[expected_ty.name]
                        vinfo = next((v for v in hen.variants if v[0] == vname), None)
                        if vinfo is not None:
                            expr._resolved_enum = (hen.name, vinfo[1], vname)
                            return expected_ty
                    inferred: Dict[str, Ty] = {}
                    for pt_te, at in zip(vdecl.payload_types, arg_tys):
                        self._unify_type_expr(pt_te, at, set(en_decl.type_params), inferred)
                    targs = [inferred.get(tp, TY_I64) for tp in en_decl.type_params]
                    mono_ty = self._mono_enum(ename, targs, expr.span)
                    hen = self.tagged_enums[mono_ty.name]
                    vinfo = next(v for v in hen.variants if v[0] == vname)
                    expr._resolved_enum = (hen.name, vinfo[1], vname)
                    return mono_ty

            pre_cname = ""
            if isinstance(expr.callee, IdentExpr):
                pre_cname = expr.callee.name
            elif isinstance(expr.callee, PathExpr):
                _m = f"{expr.callee.segments[-2]}__{expr.callee.segments[-1]}"
                pre_cname = _m if _m in self.fn_sigs else expr.callee.segments[-1]
            call_exp_args: List[Optional[Ty]] = [None] * len(expr.args)
            if pre_cname in env and env[pre_cname].kind == "fn_ptr":
                for _i, _pt in enumerate(env[pre_cname].fn_params):
                    if _i < len(call_exp_args):
                        call_exp_args[_i] = _pt
            elif pre_cname in self.fn_sigs:
                for _i, _pt in enumerate(self.fn_sigs[pre_cname][0]):
                    if _i < len(call_exp_args):
                        call_exp_args[_i] = _pt
            if pre_cname in ("vec_map", "vec_filter", "vec_fold") and expr.args:
                a0_ty = self._check_expr(expr.args[0], env, expr_types, tmap)
                b0 = a0_ty.inner if a0_ty.kind in ("ref", "ptr") and a0_ty.inner else a0_ty
                el_ty = TY_F64 if b0.kind == "vec_f64" else TY_I64
                if pre_cname == "vec_map" and len(expr.args) == 2:
                    arg_tys = [a0_ty, self._check_expr(expr.args[1], env, expr_types, tmap, expected_ty=ty_fn_ptr((el_ty,), el_ty))]
                elif pre_cname == "vec_filter" and len(expr.args) == 2:
                    arg_tys = [a0_ty, self._check_expr(expr.args[1], env, expr_types, tmap, expected_ty=ty_fn_ptr((el_ty,), TY_BOOL))]
                elif pre_cname == "vec_fold" and len(expr.args) == 3:
                    arg_tys = [
                        a0_ty,
                        self._check_expr(expr.args[1], env, expr_types, tmap, expected_ty=el_ty),
                        self._check_expr(expr.args[2], env, expr_types, tmap, expected_ty=ty_fn_ptr((el_ty, el_ty), el_ty)),
                    ]
                else:
                    arg_tys = [a0_ty] + [self._check_expr(a, env, expr_types, tmap) for a in expr.args[1:]]
            else:
                arg_tys = [self._check_expr(a, env, expr_types, tmap, expected_ty=et) for a, et in zip(expr.args, call_exp_args)]
            callee_name = ""
            if isinstance(expr.callee, IdentExpr):
                callee_name = expr.callee.name
                # Calling a fn_ptr local/param variable (e.g. closure `f(21)`)
                if callee_name in env and env[callee_name].kind == "fn_ptr":
                    fpty = env[callee_name]
                    if len(arg_tys) != len(fpty.fn_params):
                        self._err("E0203", f"Function value '{callee_name}' expects {len(fpty.fn_params)} arg(s), got {len(arg_tys)}", expr.span)
                    else:
                        for pt, at in zip(fpty.fn_params, arg_tys):
                            if not types_compatible(pt, at):
                                self._err("E0201", f"Argument mismatch calling '{callee_name}': expected {pt}, found {at}", expr.span)
                    return fpty.inner or TY_VOID
                # Demand-driven generic function monomorphization!
                if callee_name in self.generic_fns:
                    gfn = self.generic_fns[callee_name]
                    if expr.type_args:
                        concrete_targs = [self._rt(ta, tmap) for ta in expr.type_args]
                    else:
                        inferred_g: Dict[str, Ty] = {}
                        for gp, at in zip(gfn.params, arg_tys):
                            self._unify_type_expr(gp.type_expr, at, set(gfn.type_params), inferred_g)
                        concrete_targs = [inferred_g.get(tp, TY_I64) for tp in gfn.type_params]
                    mangled, ptys, rty = self._mono_fn(callee_name, concrete_targs, expr.span)
                    expr._mono_callee = mangled
                    if len(arg_tys) != len(ptys):
                        self._err("E0203", f"Function '{callee_name}' expects {len(ptys)} argument(s), got {len(arg_tys)}", expr.span)
                    else:
                        for pt, at in zip(ptys, arg_tys):
                            if not types_compatible(pt, at):
                                self._err("E0201", f"Argument type mismatch in '{callee_name}': expected {pt}, found {at}", expr.span)
                    return rty
            elif isinstance(expr.callee, PathExpr):
                mangled = f"{expr.callee.segments[-2]}__{expr.callee.segments[-1]}"
                callee_name = mangled if mangled in self.fn_sigs else expr.callee.segments[-1]

            # Static tensor constructor shape inference!
            if callee_name in ("tensor_zeros", "tensor_ones", "tensor_fill", "tensor_randn"):
                if callee_name in BUILTIN_FNS:
                    param_tys, _ = BUILTIN_FNS[callee_name]
                    if len(arg_tys) != len(param_tys):
                        self._err("E0203", f"Builtin '{callee_name}' expects {len(param_tys)} args, got {len(arg_tys)}", expr.span)
                    else:
                        for pt, at in zip(param_tys, arg_tys):
                            if not types_compatible(pt, at):
                                self._err("E0201", f"Argument type mismatch in builtin '{callee_name}': expected {pt}, found {at}", expr.span)
                if len(expr.args) >= 2 and isinstance(expr.args[0], IntLit) and isinstance(expr.args[1], IntLit):
                    return ty_tensor("f64", (expr.args[0].value, expr.args[1].value))
                return ty_tensor("f64", (-1, -1))

            if callee_name == "tensor_matmul" and len(arg_tys) == 2:
                lt, rt = arg_tys
                if lt.kind == "tensor" and rt.kind == "tensor" and len(lt.shape) == 2 and len(rt.shape) == 2:
                    if lt.shape[1] >= 0 and rt.shape[0] >= 0 and lt.shape[1] != rt.shape[0]:
                        self._err(
                            "E0301",
                            f"Tensor matmul shape mismatch: {lt} @ {rt} (inner dimensions {lt.shape[1]} != {rt.shape[0]})",
                            expr.span,
                        )
                    return ty_tensor(lt.dtype or "f64", (lt.shape[0], rt.shape[1]))
                return ty_tensor("f64", (-1, -1))

            if callee_name == "tensor_transpose" and len(arg_tys) == 1:
                at = arg_tys[0]
                if at.kind == "tensor" and len(at.shape) == 2:
                    return ty_tensor(at.dtype, (at.shape[1], at.shape[0]))
                return ty_tensor("f64", (-1, -1))

            if callee_name in ("min", "max") and len(arg_tys) == 2:
                return TY_F64 if (arg_tys[0].is_float() or arg_tys[1].is_float()) else TY_I64
            if callee_name == "clamp" and len(arg_tys) == 3:
                return TY_F64 if any(a.is_float() for a in arg_tys) else TY_I64
            if callee_name in ("vec_sum", "vec_min", "vec_max") and len(arg_tys) == 1:
                a0 = arg_tys[0].inner if arg_tys[0].kind in ("ref", "ptr") and arg_tys[0].inner else arg_tys[0]
                return TY_F64 if a0.kind == "vec_f64" else TY_I64
            if callee_name in ("vec_map", "vec_filter") and len(arg_tys) == 2:
                a0 = arg_tys[0].inner if arg_tys[0].kind in ("ref", "ptr") and arg_tys[0].inner else arg_tys[0]
                return TY_VEC_F64 if a0.kind == "vec_f64" else TY_VEC_I64
            if callee_name == "vec_fold" and len(arg_tys) == 3:
                a0 = arg_tys[0].inner if arg_tys[0].kind in ("ref", "ptr") and arg_tys[0].inner else arg_tys[0]
                return TY_F64 if a0.kind == "vec_f64" else TY_I64

            if callee_name in self.fn_sigs:
                self._check_vis(callee_name, expr.span)
                param_tys, ret_ty = self.fn_sigs[callee_name]
                if len(arg_tys) != len(param_tys):
                    self._err("E0203", f"Function '{callee_name}' expects {len(param_tys)} args, got {len(arg_tys)}", expr.span)
                else:
                    # Generic substitution
                    subst: Dict[str, Ty] = {}
                    for pt, at in zip(param_tys, arg_tys):
                        if pt.kind == "generic":
                            if pt.name in subst and not types_compatible(subst[pt.name], at):
                                self._err("E0201", f"Conflicting types for generic parameter '{pt.name}' in call to '{callee_name}': {subst[pt.name]} vs {at}", expr.span)
                            else:
                                subst[pt.name] = at
                        elif not types_compatible(pt, at):
                            code = "E0301" if (pt.kind == "tensor" and at.kind == "tensor") else "E0201"
                            self._err(code, f"Argument mismatch in call to '{callee_name}': expected {pt}, found {at}", expr.span)
                    if ret_ty.kind == "generic" and ret_ty.name in subst:
                        return subst[ret_ty.name]
                return ret_ty

            if callee_name in BUILTIN_FNS:
                param_tys, ret_ty = BUILTIN_FNS[callee_name]
                if callee_name == "assert" and len(arg_tys) == 1:
                    if not types_compatible(TY_BOOL, arg_tys[0]):
                        self._err("E0201", f"Argument type mismatch in builtin 'assert': expected bool, found {arg_tys[0]}", expr.span)
                    return TY_VOID
                if len(arg_tys) != len(param_tys):
                    self._err("E0203", f"Builtin '{callee_name}' expects {len(param_tys)} args, got {len(arg_tys)}", expr.span)
                else:
                    for pt, at in zip(param_tys, arg_tys):
                        if not types_compatible(pt, at):
                            self._err("E0201", f"Argument type mismatch in builtin '{callee_name}': expected {pt}, found {at}", expr.span)
                return ret_ty

            self._err("E0202", f"Undefined function '{callee_name}'", expr.span)
            return TY_ANY

        return TY_ANY


def lower_to_hir(program: Program) -> HIRModule:
    """Lower expanded AST Program into type-checked, shape-checked HIRModule."""
    return HIRBuilder(program).build()
