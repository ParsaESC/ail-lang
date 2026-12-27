"""
AIL Compiler Stage 6: LIR Lowering & Target-Parameterized ABI Layout (Version 3.3.0)

Input:  Verified, optimized MIRModule + optional target_triple
Output: LIRModule with topologically sorted structs, target-ABI sizes/alignments
        (x86_64-unknown-linux-gnu, x86_64-pc-windows-msvc, aarch64-*, wasm32-*, i686-*),
        tagged enum layouts, and lowered functions.
"""
from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Dict, List, Optional, Set, Tuple

from ailc.api import CompileError, Diagnostic, Span
from ailc.hir import HIREnum, HIRExternFn, HIRStruct, Ty
from ailc.mir import MIRFunction, MIRModule


@dataclass(frozen=True)
class TargetABI:
    triple: str
    ptr_size: int
    ptr_align: int
    usize_size: int
    i64_align: int
    f64_align: int


def get_target_abi(target_triple: str = "x86_64-unknown-linux-gnu") -> TargetABI:
    t = (target_triple or "x86_64-unknown-linux-gnu").lower()
    if t.startswith("wasm32") or t.startswith("i686") or t.startswith("i386") or t.startswith("arm-"):
        # 32-bit targets: 4-byte pointers/usize; System V i386 uses 4-byte i64/f64 align, wasm32 uses 8
        align64 = 4 if (t.startswith("i686") or t.startswith("i386")) else 8
        return TargetABI(triple=target_triple, ptr_size=4, ptr_align=4, usize_size=4, i64_align=align64, f64_align=align64)
    # 64-bit targets: x86_64-unknown-linux-gnu, x86_64-pc-windows-msvc, aarch64-*
    return TargetABI(triple=target_triple, ptr_size=8, ptr_align=8, usize_size=8, i64_align=8, f64_align=8)


def ty_size_align(
    ty: Ty,
    struct_layouts: Dict[str, Tuple[int, int]],
    abi: Optional[TargetABI] = None,
    enum_layouts: Optional[Dict[str, Tuple[int, int]]] = None,
) -> Tuple[int, int]:
    """Return (byte_size, alignment) for an AIL type under the given TargetABI."""
    abi = abi or get_target_abi()
    if ty.kind in ("bool",):
        return (1, 1)
    if ty.kind in ("i32", "f32"):
        return (4, 4)
    if ty.kind in ("i64", "u64"):
        return (8, abi.i64_align)
    if ty.kind == "f64":
        return (8, abi.f64_align)
    if ty.kind == "usize":
        return (abi.usize_size, abi.ptr_align)
    if ty.kind in ("str", "ref", "ptr", "tape", "mutex_i64", "channel_i64", "thread", "fn_ptr"):
        return (abi.ptr_size, abi.ptr_align)
    if ty.kind == "void":
        return (0, 1)
    if ty.kind in ("vec_i64", "vec_f64", "vec_str", "string"):
        # { ptr data, int64_t len, int64_t cap }
        sz = abi.ptr_size + 16
        al = max(abi.ptr_align, abi.i64_align)
        if sz % al != 0:
            sz += al - (sz % al)
        return (sz, al)
    if ty.kind == "map_i64":
        sz = 3 * abi.ptr_size + 24
        al = max(abi.ptr_align, abi.i64_align)
        if sz % al != 0:
            sz += al - (sz % al)
        return (sz, al)
    if ty.kind == "arena":
        # { uint8_t* base, size_t capacity, size_t offset }
        return (3 * abi.ptr_size, abi.ptr_align)
    if ty.kind in ("tensor", "tensor_f32"):
        # { ptr data, int64_t rows, int64_t cols, int64_t size }
        sz = abi.ptr_size + 24
        al = max(abi.ptr_align, abi.i64_align)
        if sz % al != 0:
            sz += al - (sz % al)
        return (sz, al)
    if ty.kind == "struct" and ty.name in struct_layouts:
        return struct_layouts[ty.name]
    if ty.kind == "enum" and enum_layouts and ty.name in enum_layouts:
        return enum_layouts[ty.name]
    return (abi.ptr_size, abi.ptr_align)


def _topo_sort_structs(structs: Dict[str, HIRStruct]) -> Dict[str, HIRStruct]:
    """Topologically sort structs so value dependencies come before dependents."""
    ordered: Dict[str, HIRStruct] = {}
    visiting: Set[str] = set()
    visited: Set[str] = set()

    def visit(name: str) -> None:
        if name in visited:
            return
        if name in visiting:
            st = structs[name]
            raise CompileError([
                Diagnostic(
                    "E0201",
                    "error",
                    f"Recursive struct value cycle involving '{name}' has infinite size",
                    st.span,
                    hint="Break the cycle using a reference (`&T`) or pointer (`*T`)",
                )
            ])
        visiting.add(name)
        st = structs[name]
        for _, fty in st.fields:
            if fty.kind == "struct" and fty.name in structs:
                visit(fty.name)
        visiting.remove(name)
        visited.add(name)
        ordered[name] = st

    for sname in structs:
        visit(sname)
    return ordered


@dataclass
class LIRStructLayout:
    name: str
    fields: List[Tuple[str, Ty, int]]  # (name, ty, byte_offset)
    size: int
    align: int


@dataclass
class LIRModule:
    filename: str
    externs: List[HIRExternFn]
    structs: Dict[str, HIRStruct]
    layouts: Dict[str, LIRStructLayout]
    functions: List[MIRFunction]
    enums: Dict[str, Dict[str, int]] = field(default_factory=dict)
    tagged_enums: Dict[str, HIREnum] = field(default_factory=dict)
    enum_layouts: Dict[str, Tuple[int, int]] = field(default_factory=dict)
    consts: Dict[str, Tuple[Ty, Any]] = field(default_factory=dict)
    pass_stats: Dict[str, int] = field(default_factory=dict)
    target_triple: str = "x86_64-unknown-linux-gnu"
    abi: TargetABI = field(default_factory=get_target_abi)


def lower_to_lir(mir_module: MIRModule, target_triple: str = "x86_64-unknown-linux-gnu") -> LIRModule:
    """Topologically sort structs, compute target-ABI layouts, and construct LIRModule."""
    abi = get_target_abi(target_triple)
    sorted_structs = _topo_sort_structs(mir_module.structs)
    size_align: Dict[str, Tuple[int, int]] = {}
    layouts: Dict[str, LIRStructLayout] = {}
    tagged_enums = dict(getattr(mir_module, "tagged_enums", {}))
    enum_layouts: Dict[str, Tuple[int, int]] = {}

    for name, st in sorted_structs.items():
        offset = 0
        max_align = 1
        field_offsets: List[Tuple[str, Ty, int]] = []
        for fname, fty in st.fields:
            sz, al = ty_size_align(fty, size_align, abi, enum_layouts)
            max_align = max(max_align, al)
            if offset % al != 0:
                offset += al - (offset % al)
            field_offsets.append((fname, fty, offset))
            offset += sz
        if offset % max_align != 0:
            offset += max_align - (offset % max_align)
        size_align[name] = (max(offset, 1), max_align)
        layouts[name] = LIRStructLayout(
            name=name,
            fields=field_offsets,
            size=max(offset, 1),
            align=max_align,
        )

    for ename, hen in tagged_enums.items():
        union_sz = 4
        union_al = 4
        for _, _, ptys in hen.variants:
            v_off = 0
            v_al = 1
            for pty in ptys:
                sz, al = ty_size_align(pty, size_align, abi, enum_layouts)
                v_al = max(v_al, al)
                if v_off % al != 0:
                    v_off += al - (v_off % al)
                v_off += sz
            if v_off % v_al != 0:
                v_off += v_al - (v_off % v_al)
            union_sz = max(union_sz, v_off)
            union_al = max(union_al, v_al)
        total_al = max(4, union_al)
        data_off = 4
        if data_off % union_al != 0:
            data_off += union_al - (data_off % union_al)
        total_sz = data_off + union_sz
        if total_sz % total_al != 0:
            total_sz += total_al - (total_sz % total_al)
        enum_layouts[ename] = (total_sz, total_al)

    return LIRModule(
        filename=mir_module.filename,
        externs=mir_module.externs,
        structs=sorted_structs,
        layouts=layouts,
        functions=mir_module.functions,
        pass_stats=dict(mir_module.pass_stats),
        enums=dict(mir_module.enums),
        tagged_enums=tagged_enums,
        enum_layouts=enum_layouts,
        consts=dict(mir_module.consts),
        target_triple=target_triple,
        abi=abi,
    )
