"""External DeriveMacro example: @derive(FieldCount) synthesizes `fn field_count(&self) -> i64`."""
from ailc.api import API_VERSION, DeriveMacro
from ailc.ast_nodes import FnDecl, ImplDecl, IntLit, NamedType, Param, ReturnStmt


class FieldCountMacro(DeriveMacro):
    name = "FieldCount"
    api_version = API_VERSION

    def expand(self, struct_decl):
        sp = struct_decl.span
        method = FnDecl(
            name="field_count",
            type_params=[],
            params=[Param(name="self", type_expr=None, is_mut=False, is_self=True, span=sp)],
            return_type=NamedType(name="i64", span=sp),
            body=[ReturnStmt(value=IntLit(value=len(struct_decl.fields), span=sp), span=sp)],
            is_pub=True,
            span=sp,
        )
        return [ImplDecl(target_name=struct_decl.name, type_params=list(struct_decl.type_params), methods=[method], span=sp)]
