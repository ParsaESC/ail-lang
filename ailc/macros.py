"""
AIL Compiler Stage 3: Derive Macro Expander (Version 1.0.0)

Input:  ast_nodes.Program + MacroRegistry
Output: ast_nodes.Program with synthesized impl methods from @derive(...)
Invariants:
  - Unknown derive macro names raise CompileError with code E0101.
  - All synthesized AST nodes carry valid Spans pointing to the annotated struct.
"""
from __future__ import annotations

from typing import List

from ailc.api import CompileError, DeriveMacro, Diagnostic, MacroRegistry
from ailc.ast_nodes import (
    BinaryExpr, BoolLit, CallExpr, ExprStmt, FieldAccessExpr, FnDecl,
    IdentExpr, ImplDecl, NamedType, Param, Program, ReturnStmt, StrLit,
    StructDecl, StructLitExpr,
)


class DebugDeriveMacro(DeriveMacro):
    name = "Debug"

    def expand(self, struct_decl: StructDecl) -> List[ImplDecl]:
        sp = struct_decl.span
        stmts = [
            ExprStmt(
                expr=CallExpr(callee=IdentExpr(name="print", span=sp), args=[StrLit(value=f"{struct_decl.name} {{ ", span=sp)], span=sp),
                span=sp,
            )
        ]
        for idx, f in enumerate(struct_decl.fields):
            prefix = f"{f.name}: " if idx == 0 else f", {f.name}: "
            stmts.append(ExprStmt(
                expr=CallExpr(callee=IdentExpr(name="print", span=sp), args=[StrLit(value=prefix, span=sp)], span=sp),
                span=sp,
            ))
            stmts.append(ExprStmt(
                expr=CallExpr(
                    callee=IdentExpr(name="print", span=sp),
                    args=[FieldAccessExpr(receiver=IdentExpr(name="self", span=sp), field_name=f.name, span=sp)],
                    span=sp,
                ),
                span=sp,
            ))
        stmts.append(ExprStmt(
            expr=CallExpr(callee=IdentExpr(name="println", span=sp), args=[StrLit(value=" }", span=sp)], span=sp),
            span=sp,
        ))
        method = FnDecl(
            name="debug_print",
            type_params=[],
            params=[Param(name="self", type_expr=None, is_mut=False, is_self=True, span=sp)],
            return_type=NamedType(name="void", span=sp),
            body=stmts,
            is_pub=True,
            span=sp,
        )
        return [ImplDecl(target_name=struct_decl.name, type_params=list(struct_decl.type_params), methods=[method], span=sp)]


class CloneDeriveMacro(DeriveMacro):
    name = "Clone"

    def expand(self, struct_decl: StructDecl) -> List[ImplDecl]:
        sp = struct_decl.span
        fields = [
            (f.name, FieldAccessExpr(receiver=IdentExpr(name="self", span=sp), field_name=f.name, span=sp))
            for f in struct_decl.fields
        ]
        method = FnDecl(
            name="clone",
            type_params=[],
            params=[Param(name="self", type_expr=None, is_mut=False, is_self=True, span=sp)],
            return_type=NamedType(name=struct_decl.name, span=sp),
            body=[ReturnStmt(value=StructLitExpr(struct_name=struct_decl.name, fields=fields, span=sp), span=sp)],
            is_pub=True,
            span=sp,
        )
        return [ImplDecl(target_name=struct_decl.name, type_params=list(struct_decl.type_params), methods=[method], span=sp)]


class EqDeriveMacro(DeriveMacro):
    name = "Eq"

    def expand(self, struct_decl: StructDecl) -> List[ImplDecl]:
        sp = struct_decl.span
        if not struct_decl.fields:
            cond = BoolLit(value=True, span=sp)
        else:
            cond = None
            for f in struct_decl.fields:
                cmp = BinaryExpr(
                    op="==",
                    left=FieldAccessExpr(receiver=IdentExpr(name="self", span=sp), field_name=f.name, span=sp),
                    right=FieldAccessExpr(receiver=IdentExpr(name="other", span=sp), field_name=f.name, span=sp),
                    span=sp,
                )
                cond = cmp if cond is None else BinaryExpr(op="&&", left=cond, right=cmp, span=sp)
        method = FnDecl(
            name="eq",
            type_params=[],
            params=[
                Param(name="self", type_expr=None, is_mut=False, is_self=True, span=sp),
                Param(name="other", type_expr=NamedType(name=struct_decl.name, span=sp), is_mut=False, is_self=False, span=sp),
            ],
            return_type=NamedType(name="bool", span=sp),
            body=[ReturnStmt(value=cond, span=sp)],
            is_pub=True,
            span=sp,
        )
        return [ImplDecl(target_name=struct_decl.name, type_params=list(struct_decl.type_params), methods=[method], span=sp)]


class SerializeDeriveMacro(DeriveMacro):
    name = "Serialize"

    def expand(self, struct_decl: StructDecl) -> List[ImplDecl]:
        sp = struct_decl.span
        field_names = ",".join(f.name for f in struct_decl.fields)
        method = FnDecl(
            name="schema_json",
            type_params=[],
            params=[Param(name="self", type_expr=None, is_mut=False, is_self=True, span=sp)],
            return_type=NamedType(name="str", span=sp),
            body=[ReturnStmt(value=StrLit(value=f'{{"struct":"{struct_decl.name}","fields":"{field_names}"}}', span=sp), span=sp)],
            is_pub=True,
            span=sp,
        )
        return [ImplDecl(target_name=struct_decl.name, type_params=list(struct_decl.type_params), methods=[method], span=sp)]


def default_macro_registry() -> MacroRegistry:
    reg = MacroRegistry()
    reg.register(DebugDeriveMacro())
    reg.register(CloneDeriveMacro())
    reg.register(EqDeriveMacro())
    reg.register(SerializeDeriveMacro())
    return reg


def expand_macros(program: Program, registry: MacroRegistry) -> Program:
    """Expand all @derive(...) attributes on structs using registered DeriveMacros."""
    diagnostics: List[Diagnostic] = []
    for st in program.structs:
        for attr in st.attributes:
            if attr.name == "derive":
                for macro_name in attr.args:
                    macro = registry.get(macro_name)
                    if macro is None:
                        diagnostics.append(Diagnostic(
                            "E0101", "error",
                            f"Unknown derive macro '{macro_name}' on struct '{st.name}'",
                            attr.span,
                            hint=f"Registered macros: {', '.join(registry.list_macros())}",
                        ))
                        continue
                    generated = macro.expand(st)
                    for item in generated:
                        if isinstance(item, ImplDecl):
                            program.impls.append(item)
                        elif isinstance(item, FnDecl):
                            program.functions.append(item)
    if diagnostics:
        raise CompileError(diagnostics)
    return program
