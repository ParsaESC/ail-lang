"""
AIL Compiler Stage 2: Parser (Version 3.2.0)

Input:  List[Token] from Stage 1 (Lexer)
Output: ast_nodes.Program
Invariants:
  - Syntactic errors raise CompileError with code E0002 and exact source Span.
  - Supports `enum`, `const`, empty struct literals (`Empty {}`), bitwise ops,
    char literals, hex/bin/oct int literals, generic turbofish `f::<T>(x)`,
    and preserves generic arguments on `impl` and `extern`.
  - Disallows stray `pub` on `impl` blocks and tightens `return` parsing.
  - Never raises unhandled Python exceptions on arbitrary token streams (fuzz-safe).
"""
from __future__ import annotations

from typing import List, Optional, Tuple

from ailc.api import CompileError, Diagnostic, Span
from ailc.ast_nodes import (
    ArrayLitExpr, AssignStmt, Attribute, AwaitExpr, BinaryExpr, BoolLit,
    BreakStmt, CallExpr, CastExpr, ClosureExpr, ConstDecl, ContinueStmt, EnumDecl,
    EnumVariant, Expr, ExprStmt, ExternFnDecl, FieldAccessExpr, FloatLit,
    FnDecl, FnPtrType, ForStmt, IdentExpr, IfExpr, IfStmt, ImplDecl, IndexExpr, IntLit,
    LaunchExpr, LetStmt, LetTupleStmt, MatchArm, MatchExpr, MatchPattern,
    MethodCallExpr, NamedType, Param, PathExpr,
    Program, PtrType, RefType, ReturnStmt, SpawnStmt, Stmt, StrLit, FStringExpr,
    StructDecl, StructField, StructLitExpr, TensorType, TraitDecl, TryExpr,
    TupleLitExpr, TupleType, TypeExpr, UnaryExpr, UseDecl, WhileStmt,
)
from ailc.lexer import Token, tokenize


PRECEDENCE = {
    "OROR": 1,
    "ANDAND": 2,
    "PIPE": 3,
    "CARET": 4,
    "AMP": 5,
    "EQEQ": 6, "NEQ": 6,
    "LT": 7, "LE": 7, "GT": 7, "GE": 7,
    "SHL": 8, "SHR": 8,
    "PLUS": 9, "MINUS": 9,
    "STAR": 10, "SLASH": 10, "PERCENT": 10, "AT": 10,
}

_ASSIGN_OPS = ("EQ", "PLUSEQ", "MINUSEQ", "STAREQ", "SLASHEQ", "PERCENTEQ", "PIPEEQ", "AMPEQ", "CARETEQ")


def _trunc_lit(raw: str) -> str:
    if len(raw) <= 24:
        return raw
    unit = "digits" if raw.replace("_", "").isdigit() else "chars"
    return f"{raw[:12]}...{raw[-4:]} ({len(raw)} {unit})"


class Parser:
    MAX_PARSE_DEPTH = 128
    MAX_EXPR_DEPTH = 128
    MAX_FSTRING_DEPTH = 16

    def __init__(self, tokens: List[Token], filename: str = "<input>", fstring_depth: int = 0) -> None:
        self.tokens = tokens
        self.filename = filename
        self.pos = 0
        self.depth = 0
        self.max_depth = self.MAX_PARSE_DEPTH
        self.fstring_depth = fstring_depth
        self.allow_struct_lit = True

    def _cur(self) -> Token:
        if self.pos < len(self.tokens):
            return self.tokens[self.pos]
        return self.tokens[-1]

    def _peek(self, offset: int = 1) -> Token:
        idx = self.pos + offset
        if idx < len(self.tokens):
            return self.tokens[idx]
        return self.tokens[-1]

    def _advance(self) -> Token:
        tok = self._cur()
        if self.pos < len(self.tokens) - 1:
            self.pos += 1
        return tok

    def _error(self, msg: str, span: Optional[Span] = None) -> CompileError:
        return CompileError([Diagnostic("E0002", "error", msg, span or self._cur().span)])

    def _expect(self, kind: str, msg: Optional[str] = None) -> Token:
        tok = self._cur()
        if tok.kind != kind:
            raise self._error(msg or f"Expected {kind}, found {tok.kind} ('{tok.value}')", tok.span)
        return self._advance()

    def _match(self, kind: str) -> Optional[Token]:
        if self._cur().kind == kind:
            return self._advance()
        return None

    def _enter(self) -> None:
        self.depth += 1
        if self.depth > self.max_depth:
            raise self._error("Maximum nesting depth exceeded")

    def _leave(self) -> None:
        self.depth -= 1

    def parse_program(self) -> Program:
        prog = Program(filename=self.filename)
        while self._cur().kind != "EOF":
            doc_lines: List[str] = []
            while self._cur().kind == "DOC_COMMENT":
                doc_lines.append(self._advance().value)
            doc = "\n".join(doc_lines)

            attrs: List[Attribute] = []
            while self._cur().kind == "AT":
                attrs.append(self._parse_attribute())

            if self._cur().kind == "EOF":
                break

            if self._cur().kind == "USE":
                prog.uses.append(self._parse_use())
                continue

            pub_tok = self._match("PUB")
            is_pub = pub_tok is not None

            if self._cur().kind == "EXTERN":
                item = self._parse_extern(doc, is_pub, attrs)
                if isinstance(item, ExternFnDecl):
                    prog.externs.append(item)
                else:
                    prog.functions.append(item)
                continue

            if self._cur().kind == "STRUCT":
                prog.structs.append(self._parse_struct(doc, is_pub, attrs))
                continue

            if self._cur().kind == "ENUM":
                prog.enums.append(self._parse_enum(doc, is_pub, attrs))
                continue

            if self._cur().kind == "TRAIT":
                prog.traits.append(self._parse_trait(doc, is_pub))
                continue

            if self._cur().kind == "CONST":
                prog.consts.append(self._parse_const(doc, is_pub))
                continue

            if self._cur().kind == "IMPL":
                if is_pub:
                    raise self._error("'pub' visibility modifier is not allowed on 'impl' blocks", pub_tok.span)
                prog.impls.append(self._parse_impl())
                continue

            is_async = self._match("ASYNC") is not None
            if self._cur().kind == "FN":
                prog.functions.append(self._parse_fn(doc, is_pub, is_async, False, attrs))
                continue

            raise self._error(f"Unexpected top-level token {self._cur().kind} ('{self._cur().value}')")
        return prog

    def _parse_attribute(self) -> Attribute:
        at_tok = self._expect("AT")
        name_tok = self._expect("IDENT", "Expected attribute name after '@'")
        args: List[str] = []
        expr_args: List[Expr] = []
        raw_args: List[str] = []
        if self._match("LPAREN"):
            if name_tok.value in ("pre", "post"):
                start_pos = self.pos
                cond_expr = self._parse_expr()
                end_pos = self.pos
                raw_txt = " ".join(t.value for t in self.tokens[start_pos:end_pos])
                expr_args.append(cond_expr)
                raw_args.append(raw_txt)
            elif name_tok.value == "prop":
                if self._cur().kind in ("INT", "IDENT"):
                    args.append(self._advance().value)
            else:
                while self._cur().kind not in ("RPAREN", "EOF"):
                    if self._cur().kind in ("IDENT", "INT", "STRING"):
                        args.append(self._advance().value)
                    else:
                        arg_tok = self._expect("IDENT", "Expected identifier in attribute arguments")
                        args.append(arg_tok.value)
                    if not self._match("COMMA"):
                        break
            self._expect("RPAREN")
        return Attribute(name=name_tok.value, args=args, expr_args=expr_args, raw_args=raw_args, span=at_tok.span)

    def _parse_use(self) -> UseDecl:
        tok = self._expect("USE")
        path = [self._expect("IDENT").value]
        while self._match("COLONCOLON"):
            if self._cur().kind in ("IDENT", "ASYNC"):
                path.append(self._advance().value)
            else:
                path.append(self._expect("IDENT").value)
        self._expect("SEMI")
        return UseDecl(path=path, span=tok.span)

    def _parse_extern(self, doc: str, is_pub: bool, attrs: List[Attribute]):
        tok = self._expect("EXTERN")
        abi = "C"
        if self._cur().kind == "STRING":
            abi = self._advance().value
        if self._cur().kind == "FN":
            fn_tok = self._expect("FN")
            name = self._expect("IDENT").value
            type_params = self._parse_type_params()
            params = self._parse_params()
            ret_type = self._parse_type() if self._match("ARROW") else None
            if self._match("SEMI"):
                return ExternFnDecl(
                    abi=abi, name=name, params=params, return_type=ret_type,
                    type_params=type_params, is_pub=is_pub or True, doc=doc, span=tok.span,
                )
            body = self._parse_block()
            return FnDecl(
                name=name, type_params=type_params, params=params,
                return_type=ret_type, body=body, attributes=attrs,
                is_pub=is_pub, is_async=False, is_extern_export=True,
                doc=doc, span=fn_tok.span,
            )
        raise self._error("Expected 'fn' after 'extern'")

    def _parse_type_params_with_bounds(self) -> Tuple[List[str], dict]:
        tparams: List[str] = []
        bounds: dict = {}
        if self._match("LT"):
            while self._cur().kind not in ("GT", "EOF"):
                tp = self._expect("IDENT").value
                tparams.append(tp)
                if self._match("COLON"):
                    b_list: List[str] = [self._expect("IDENT", "Expected trait bound name").value]
                    while self._match("PLUS"):
                        b_list.append(self._expect("IDENT", "Expected trait bound name after '+'").value)
                    bounds[tp] = b_list
                if not self._match("COMMA"):
                    break
            self._expect("GT")
        return tparams, bounds

    def _parse_type_params(self) -> List[str]:
        tparams, _ = self._parse_type_params_with_bounds()
        return tparams

    def _parse_type_args(self) -> List[TypeExpr]:
        targs: List[TypeExpr] = []
        if self._match("LT"):
            while self._cur().kind not in ("GT", "EOF"):
                targs.append(self._parse_type())
                if not self._match("COMMA"):
                    break
            self._expect("GT")
        return targs

    def _parse_struct(self, doc: str, is_pub: bool, attrs: List[Attribute]) -> StructDecl:
        tok = self._expect("STRUCT")
        name = self._expect("IDENT").value
        type_params = self._parse_type_params()
        self._expect("LBRACE")
        fields: List[StructField] = []
        while self._cur().kind not in ("RBRACE", "EOF"):
            self._match("PUB")
            f_tok = self._expect("IDENT")
            self._expect("COLON")
            f_ty = self._parse_type()
            fields.append(StructField(name=f_tok.value, type_expr=f_ty, span=f_tok.span))
            if not self._match("COMMA"):
                break
        self._expect("RBRACE")
        return StructDecl(name=name, type_params=type_params, fields=fields,
                          attributes=attrs, is_pub=is_pub, doc=doc, span=tok.span)

    def _parse_enum(self, doc: str, is_pub: bool, attrs: List[Attribute]) -> EnumDecl:
        tok = self._expect("ENUM")
        name = self._expect("IDENT").value
        type_params = self._parse_type_params()
        self._expect("LBRACE")
        variants: List[EnumVariant] = []
        next_val = 0
        while self._cur().kind not in ("RBRACE", "EOF"):
            v_tok = self._expect("IDENT", "Expected enum variant name")
            payload_types: List[TypeExpr] = []
            if self._match("LPAREN"):
                while self._cur().kind not in ("RPAREN", "EOF"):
                    payload_types.append(self._parse_type())
                    if not self._match("COMMA"):
                        break
                self._expect("RPAREN")
            if self._match("EQ"):
                neg = self._match("MINUS") is not None
                num_tok = self._expect("INT", "Expected integer discriminant for enum variant")
                val = int(num_tok.value, 0)
                if neg:
                    val = -val
                next_val = val + 1
            else:
                val = next_val
                next_val += 1
            variants.append(EnumVariant(name=v_tok.value, value=val, payload_types=payload_types, span=v_tok.span))
            if not self._match("COMMA"):
                break
        self._expect("RBRACE")
        return EnumDecl(name=name, variants=variants, type_params=type_params, attributes=attrs, is_pub=is_pub, doc=doc, span=tok.span)

    def _parse_trait(self, doc: str, is_pub: bool) -> TraitDecl:
        tok = self._expect("TRAIT")
        name = self._expect("IDENT", "Expected trait name").value
        type_params = self._parse_type_params()
        self._expect("LBRACE")
        methods: List[FnDecl] = []
        while self._cur().kind not in ("RBRACE", "EOF"):
            doc_lines: List[str] = []
            while self._cur().kind == "DOC_COMMENT":
                doc_lines.append(self._advance().value)
            fn_tok = self._expect("FN", "Expected 'fn' inside trait declaration")
            mname = self._expect("IDENT").value
            m_tparams, m_bounds = self._parse_type_params_with_bounds()
            params = self._parse_params()
            ret_type = self._parse_type() if self._match("ARROW") else None
            if self._match("SEMI"):
                body: List[Stmt] = []
            else:
                body = self._parse_block()
            methods.append(FnDecl(
                name=mname, type_params=m_tparams, type_bounds=m_bounds,
                params=params, return_type=ret_type, body=body,
                doc="\n".join(doc_lines), span=fn_tok.span,
            ))
        self._expect("RBRACE")
        return TraitDecl(name=name, type_params=type_params, methods=methods, is_pub=is_pub, doc=doc, span=tok.span)

    def _parse_const(self, doc: str, is_pub: bool) -> ConstDecl:
        tok = self._expect("CONST")
        name = self._expect("IDENT", "Expected constant name").value
        ty = self._parse_type() if self._match("COLON") else None
        self._expect("EQ")
        val = self._parse_expr()
        self._expect("SEMI")
        return ConstDecl(name=name, type_expr=ty, value=val, is_pub=is_pub, doc=doc, span=tok.span)

    def _parse_impl(self) -> ImplDecl:
        tok = self._expect("IMPL")
        type_params = self._parse_type_params()
        first_name = self._expect("IDENT").value
        first_type_args = self._parse_type_args() if self._cur().kind == "LT" else []
        trait_name: Optional[str] = None
        if self._match("FOR"):
            trait_name = first_name
            target_name = self._expect("IDENT").value
            target_type_args = self._parse_type_args() if self._cur().kind == "LT" else []
        else:
            target_name = first_name
            target_type_args = first_type_args
        self._expect("LBRACE")
        methods: List[FnDecl] = []
        while self._cur().kind not in ("RBRACE", "EOF"):
            doc_lines: List[str] = []
            while self._cur().kind == "DOC_COMMENT":
                doc_lines.append(self._advance().value)
            attrs: List[Attribute] = []
            while self._cur().kind == "AT":
                attrs.append(self._parse_attribute())
            is_pub = self._match("PUB") is not None
            is_async = self._match("ASYNC") is not None
            methods.append(self._parse_fn("\n".join(doc_lines), is_pub, is_async, False, attrs))
        self._expect("RBRACE")
        return ImplDecl(
            target_name=target_name, type_params=type_params,
            methods=methods, target_type_args=target_type_args, trait_name=trait_name, span=tok.span,
        )

    def _parse_fn(self, doc: str, is_pub: bool, is_async: bool, is_extern_export: bool, attrs: List[Attribute]) -> FnDecl:
        tok = self._expect("FN")
        name = self._expect("IDENT").value
        type_params, type_bounds = self._parse_type_params_with_bounds()
        params = self._parse_params()
        ret_type = self._parse_type() if self._match("ARROW") else None
        if self._match("EQ"):
            body_expr = self._parse_expr()
            self._expect("SEMI")
            body = [ReturnStmt(value=body_expr, span=body_expr.span)]
        else:
            body = self._parse_block()
        return FnDecl(
            name=name, type_params=type_params, type_bounds=type_bounds, params=params, return_type=ret_type,
            body=body, attributes=attrs, is_pub=is_pub, is_async=is_async,
            is_extern_export=is_extern_export, doc=doc, span=tok.span,
        )

    def _parse_params(self) -> List[Param]:
        self._expect("LPAREN")
        params: List[Param] = []
        while self._cur().kind not in ("RPAREN", "EOF"):
            if self._cur().kind == "AMP" and (
                (self._peek(1).kind == "IDENT" and self._peek(1).value == "self") or
                (self._peek(1).kind == "MUT" and self._peek(2).kind == "IDENT" and self._peek(2).value == "self")
            ):
                sp = self._advance().span
                is_mut = self._match("MUT") is not None
                self._expect("IDENT")
                params.append(Param(name="self", type_expr=None, is_mut=is_mut, is_self=True, span=sp))
            elif self._cur().kind == "IDENT" and self._cur().value == "self":
                sp = self._advance().span
                params.append(Param(name="self", type_expr=None, is_mut=False, is_self=True, span=sp))
            else:
                is_mut = self._match("MUT") is not None
                p_tok = self._expect("IDENT")
                self._expect("COLON")
                p_ty = self._parse_type()
                params.append(Param(name=p_tok.value, type_expr=p_ty, is_mut=is_mut, is_self=False, span=p_tok.span))
            if not self._match("COMMA"):
                break
        self._expect("RPAREN")
        return params

    def _parse_type(self) -> TypeExpr:
        self._enter()
        try:
            tok = self._cur()
            if self._match("AMP"):
                is_mut = self._match("MUT") is not None
                inner = self._parse_type()
                return RefType(inner=inner, mutable=is_mut, span=tok.span)
            if self._match("STAR"):
                is_mut = self._match("MUT") is not None
                inner = self._parse_type()
                return PtrType(inner=inner, mutable=is_mut, span=tok.span)
            if self._match("LPAREN"):
                elems: List[TypeExpr] = []
                while self._cur().kind not in ("RPAREN", "EOF"):
                    elems.append(self._parse_type())
                    if not self._match("COMMA"):
                        break
                self._expect("RPAREN")
                if len(elems) == 1:
                    return elems[0]
                return TupleType(elements=elems, span=tok.span)
            if self._match("FN"):
                self._expect("LPAREN")
                ptypes: List[TypeExpr] = []
                while self._cur().kind not in ("RPAREN", "EOF"):
                    ptypes.append(self._parse_type())
                    if not self._match("COMMA"):
                        break
                self._expect("RPAREN")
                rty = self._parse_type() if self._match("ARROW") else None
                return FnPtrType(params=ptypes, return_type=rty, span=tok.span)

            name_tok = self._expect("IDENT", f"Expected type name, found {tok.kind}")
            if name_tok.value == "Tensor" and self._match("LT"):
                dtype = self._expect("IDENT", "Expected tensor dtype (e.g. f64, f32)").value
                self._expect("COMMA")
                self._expect("LBRACKET")
                dims: List[int] = []
                sym_dims: List[Optional[str]] = []
                while self._cur().kind not in ("RBRACKET", "EOF"):
                    if self._cur().kind == "INT":
                        dims.append(int(self._advance().value, 0))
                        sym_dims.append(None)
                    elif self._cur().kind == "IDENT":
                        sym_tok = self._advance()
                        dims.append(-1)
                        sym_dims.append(sym_tok.value)
                    else:
                        raise self._error("Expected integer or symbolic dimension in Tensor shape")
                    if not self._match("COMMA"):
                        break
                self._expect("RBRACKET")
                self._expect("GT")
                return TensorType(dtype=dtype, shape=dims, sym_dims=sym_dims, span=name_tok.span)

            type_args: List[TypeExpr] = []
            if self._match("LT"):
                while self._cur().kind not in ("GT", "EOF"):
                    type_args.append(self._parse_type())
                    if not self._match("COMMA"):
                        break
                self._expect("GT")
            return NamedType(name=name_tok.value, type_args=type_args, span=name_tok.span)
        finally:
            self._leave()

    def _parse_block(self) -> List[Stmt]:
        self._enter()
        try:
            self._expect("LBRACE")
            stmts: List[Stmt] = []
            while self._cur().kind not in ("RBRACE", "EOF"):
                if self._cur().kind == "DOC_COMMENT":
                    self._advance()
                    continue
                stmts.append(self._parse_stmt())
            self._expect("RBRACE")
            return stmts
        finally:
            self._leave()

    def _parse_stmt(self) -> Stmt:
        tok = self._cur()
        if tok.kind == "LET":
            return self._parse_let()
        if tok.kind == "RETURN":
            return self._parse_return()
        if tok.kind == "IF":
            return self._parse_if()
        if tok.kind == "WHILE":
            return self._parse_while()
        if tok.kind == "LOOP":
            ltok = self._advance()
            body = self._parse_block()
            return WhileStmt(cond=BoolLit(value=True, span=ltok.span), body=body, span=ltok.span)
        if tok.kind == "FOR":
            return self._parse_for()
        if tok.kind == "MATCH":
            mexpr = self._parse_match_expr()
            if self._cur().kind == "RBRACE":
                return ReturnStmt(value=mexpr, span=tok.span)
            self._match("SEMI")
            return ExprStmt(expr=mexpr, span=tok.span)
        if tok.kind == "SPAWN":
            return self._parse_spawn()
        if tok.kind == "BREAK":
            self._advance()
            self._match("SEMI")
            return BreakStmt(span=tok.span)
        if tok.kind == "CONTINUE":
            self._advance()
            self._match("SEMI")
            return ContinueStmt(span=tok.span)

        expr = self._parse_expr()
        if self._cur().kind in _ASSIGN_OPS:
            op = self._advance().value
            val = self._parse_expr()
            self._expect("SEMI")
            return AssignStmt(target=expr, op=op, value=val, span=tok.span)

        # Allow trailing expression without semicolon before `}` (implicit return)
        if self._cur().kind == "RBRACE":
            return ReturnStmt(value=expr, span=tok.span)
        self._expect("SEMI")
        return ExprStmt(expr=expr, span=tok.span)

    def _parse_let(self) -> Stmt:
        tok = self._expect("LET")
        is_mut = self._match("MUT") is not None
        if self._match("LPAREN"):
            names: List[str] = []
            while self._cur().kind not in ("RPAREN", "EOF"):
                names.append(self._expect("IDENT", "Expected identifier in tuple destructuring").value)
                if not self._match("COMMA"):
                    break
            self._expect("RPAREN")
            self._expect("EQ")
            val = self._parse_expr()
            self._expect("SEMI")
            return LetTupleStmt(names=names, is_mut=is_mut, value=val, span=tok.span)
        name = self._expect("IDENT").value
        ty = self._parse_type() if self._match("COLON") else None
        self._expect("EQ")
        val = self._parse_expr()
        self._expect("SEMI")
        return LetStmt(name=name, is_mut=is_mut, type_expr=ty, value=val, span=tok.span)

    def _parse_return(self) -> ReturnStmt:
        tok = self._expect("RETURN")
        if self._cur().kind == "SEMI":
            self._advance()
            return ReturnStmt(value=None, span=tok.span)
        if self._cur().kind == "RBRACE":
            return ReturnStmt(value=None, span=tok.span)
        val = self._parse_expr()
        if self._cur().kind != "RBRACE":
            self._expect("SEMI", "Expected ';' after return expression")
        return ReturnStmt(value=val, span=tok.span)

    def _parse_cond_expr(self) -> Expr:
        prev = self.allow_struct_lit
        self.allow_struct_lit = False
        try:
            return self._parse_expr()
        finally:
            self.allow_struct_lit = prev

    def _parse_if(self) -> IfStmt:
        tok = self._expect("IF")
        cond = self._parse_cond_expr()
        then_body = self._parse_block()
        else_body: List[Stmt] = []
        if self._match("ELSE"):
            if self._cur().kind == "IF":
                else_body = [self._parse_if()]
            else:
                else_body = self._parse_block()
        return IfStmt(cond=cond, then_body=then_body, else_body=else_body, span=tok.span)

    def _parse_while(self) -> WhileStmt:
        tok = self._expect("WHILE")
        cond = self._parse_cond_expr()
        body = self._parse_block()
        return WhileStmt(cond=cond, body=body, span=tok.span)

    def _parse_for(self) -> ForStmt:
        tok = self._expect("FOR")
        var_name = self._expect("IDENT").value
        self._expect("IN")
        start = self._parse_cond_expr()
        inclusive = False
        if self._match("DOTDOTEQ"):
            inclusive = True
        else:
            self._expect("DOTDOT")
        end = self._parse_cond_expr()
        body = self._parse_block()
        return ForStmt(var_name=var_name, start=start, end=end, body=body, inclusive=inclusive, span=tok.span)

    def _parse_spawn(self) -> SpawnStmt:
        tok = self._expect("SPAWN")
        body = self._parse_block()
        return SpawnStmt(body=body, span=tok.span)

    def _parse_expr(self, min_prec: int = 1) -> Expr:
        self._enter()
        try:
            left = self._parse_unary()
            while True:
                if self._cur().kind == "AS":
                    self._advance()
                    ty = self._parse_type()
                    left = CastExpr(expr=left, target_type=ty, span=left.span)
                    continue
                tok = self._cur()
                prec = PRECEDENCE.get(tok.kind, 0)
                if prec < min_prec:
                    break
                op_tok = self._advance()
                right = self._parse_expr(prec + 1)
                left = BinaryExpr(op=op_tok.value, left=left, right=right, span=op_tok.span)
            return left
        finally:
            self._leave()

    def _parse_unary(self) -> Expr:
        tok = self._cur()
        if tok.kind == "MINUS" and self._peek(1).kind == "INT":
            self._advance()
            int_tok = self._advance()
            val = int(int_tok.value.replace("_", ""), 0)
            if val > 9223372036854775808:
                raise self._error(f"Integer literal '-{_trunc_lit(int_tok.value)}' overflows i64", tok.span)
            if val == 9223372036854775808:
                return IntLit(value=-9223372036854775808, span=tok.span)
            return UnaryExpr(op="-", operand=IntLit(value=val, span=int_tok.span), span=tok.span)
        if tok.kind in ("MINUS", "BANG", "TILDE", "AMP", "STAR"):
            self._enter()
            try:
                self._advance()
                if tok.kind == "AMP":
                    is_mut = self._match("MUT") is not None
                    op = "&mut" if is_mut else "&"
                else:
                    op = tok.value
                return UnaryExpr(op=op, operand=self._parse_unary(), span=tok.span)
            finally:
                self._leave()
        if tok.kind == "AWAIT":
            self._advance()
            return AwaitExpr(expr=self._parse_unary(), span=tok.span)
        return self._parse_postfix()

    def _parse_postfix(self) -> Expr:
        expr = self._parse_primary()
        while True:
            # Generic call turbofish: `foo::<i64>(x)`
            if self._cur().kind == "COLONCOLON" and self._peek(1).kind == "LT":
                self._advance()  # ::
                targs = self._parse_type_args()
                self._expect("LPAREN", "Expected '(' after generic type arguments in call")
                args = self._parse_arg_list()
                expr = CallExpr(callee=expr, args=args, type_args=targs, span=expr.span)
            elif self._match("LPAREN"):
                args = self._parse_arg_list()
                expr = CallExpr(callee=expr, args=args, span=expr.span)
            elif self._match("DOT"):
                if self._cur().kind == "INT":
                    idx_tok = self._advance()
                    expr = FieldAccessExpr(receiver=expr, field_name=f"_{idx_tok.value}", span=expr.span)
                else:
                    name = self._expect("IDENT").value
                    if self._match("LPAREN"):
                        args = self._parse_arg_list()
                        expr = MethodCallExpr(receiver=expr, method=name, args=args, span=expr.span)
                    else:
                        expr = FieldAccessExpr(receiver=expr, field_name=name, span=expr.span)
            elif self._match("LBRACKET"):
                idx = self._parse_expr()
                self._expect("RBRACKET")
                expr = IndexExpr(receiver=expr, index=idx, span=expr.span)
            elif self._match("QUESTION"):
                expr = TryExpr(expr=expr, span=expr.span)
            else:
                break
        return expr

    def _parse_arg_list(self) -> List[Expr]:
        args: List[Expr] = []
        while self._cur().kind not in ("RPAREN", "EOF"):
            args.append(self._parse_expr())
            if not self._match("COMMA"):
                break
        self._expect("RPAREN")
        return args

    def _parse_primary(self) -> Expr:
        tok = self._cur()
        if tok.kind == "INT":
            self._advance()
            val = int(tok.value.replace("_", ""), 0)
            if val > 9223372036854775807:
                raise self._error(f"Integer literal '{_trunc_lit(tok.value)}' overflows i64", tok.span)
            return IntLit(value=val, span=tok.span)
        if tok.kind == "CHAR":
            self._advance()
            return IntLit(value=int(tok.value), span=tok.span)
        if tok.kind == "FLOAT":
            self._advance()
            return FloatLit(value=float(tok.value), span=tok.span)
        if tok.kind == "TRUE":
            self._advance()
            return BoolLit(value=True, span=tok.span)
        if tok.kind == "FALSE":
            self._advance()
            return BoolLit(value=False, span=tok.span)
        if tok.kind == "STRING":
            self._advance()
            return StrLit(value=tok.value, span=tok.span)
        if tok.kind == "FSTRING":
            self._advance()
            return self._parse_fstring(tok)
        if tok.kind == "LAUNCH":
            self._advance()
            kname = self._expect("IDENT").value
            self._expect("LAUNCH_L", "Expected '<<<' after kernel name")
            grid = self._parse_expr()
            self._expect("COMMA")
            block = self._parse_expr()
            self._expect("LAUNCH_R", "Expected '>>>' after kernel launch config")
            self._expect("LPAREN")
            args = self._parse_arg_list()
            return LaunchExpr(kernel_name=kname, grid_dim=grid, block_dim=block, args=args, span=tok.span)
        if tok.kind == "IF":
            return self._parse_if_expr()
        if tok.kind == "MATCH":
            return self._parse_match_expr()
        if tok.kind in ("PIPE", "OROR"):
            return self._parse_closure_expr()
        if tok.kind == "LPAREN":
            self._advance()
            prev = self.allow_struct_lit
            self.allow_struct_lit = True
            try:
                first = self._parse_expr()
                if self._match("COMMA"):
                    elems = [first]
                    while self._cur().kind not in ("RPAREN", "EOF"):
                        elems.append(self._parse_expr())
                        if not self._match("COMMA"):
                            break
                    self._expect("RPAREN")
                    return TupleLitExpr(elements=elems, span=tok.span)
            finally:
                self.allow_struct_lit = prev
            self._expect("RPAREN")
            return first
        if tok.kind == "LBRACKET":
            self._advance()
            elems: List[Expr] = []
            while self._cur().kind not in ("RBRACKET", "EOF"):
                elems.append(self._parse_expr())
                if not self._match("COMMA"):
                    break
            self._expect("RBRACKET")
            return ArrayLitExpr(elements=elems, span=tok.span)
        if tok.kind == "IDENT":
            self._advance()
            if self._cur().kind == "COLONCOLON" and self._peek(1).kind != "LT":
                segs = [tok.value]
                while self._cur().kind == "COLONCOLON" and self._peek(1).kind != "LT":
                    self._advance()
                    segs.append(self._expect("IDENT").value)
                return PathExpr(segments=segs, span=tok.span)
            # Struct literal: `Point { x: 1.0, y: 2.0 }` or empty `Empty {}`
            if (
                self.allow_struct_lit
                and tok.value[0].isupper()
                and self._cur().kind == "LBRACE"
                and (
                    self._peek(1).kind == "RBRACE"
                    or (self._peek(1).kind == "IDENT" and self._peek(2).kind in ("COLON", "COMMA", "RBRACE"))
                )
            ):
                self._advance()  # {
                fields: List[Tuple[str, Expr]] = []
                while self._cur().kind not in ("RBRACE", "EOF"):
                    ftok = self._expect("IDENT")
                    fname = ftok.value
                    if self._match("COLON"):
                        fval = self._parse_expr()
                    else:
                        fval = IdentExpr(name=fname, span=ftok.span)
                    fields.append((fname, fval))
                    if not self._match("COMMA"):
                        break
                self._expect("RBRACE")
                return StructLitExpr(struct_name=tok.value, fields=fields, span=tok.span)
            return IdentExpr(name=tok.value, span=tok.span)
        raise self._error(f"Unexpected token {tok.kind} ('{tok.value}') in expression", tok.span)


    def _parse_expr_block(self) -> Tuple[List[Stmt], Optional[Expr]]:
        """Parse `{ stmt*; expr? }` returning (stmts, optional_tail_expr)."""
        stmts = self._parse_block()
        if stmts and isinstance(stmts[-1], ReturnStmt) and stmts[-1].value is not None:
            # In expression blocks, a trailing expression without semicolon was parsed as ReturnStmt
            return stmts[:-1], stmts[-1].value
        return stmts, None

    def _parse_if_expr(self) -> IfExpr:
        tok = self._expect("IF")
        cond = self._parse_cond_expr()
        then_stmts, then_expr = self._parse_expr_block()
        else_stmts: List[Stmt] = []
        else_expr: Optional[Expr] = None
        if self._match("ELSE"):
            if self._cur().kind == "IF":
                else_expr = self._parse_if_expr()
            else:
                else_stmts, else_expr = self._parse_expr_block()
        return IfExpr(
            cond=cond, then_stmts=then_stmts, then_expr=then_expr,
            else_stmts=else_stmts, else_expr=else_expr, span=tok.span,
        )

    def _parse_match_pattern(self) -> MatchPattern:
        tok = self._cur()
        if tok.kind == "IDENT" and tok.value == "_":
            self._advance()
            return MatchPattern(kind="wildcard", span=tok.span)
        if tok.kind == "TRUE":
            self._advance()
            return MatchPattern(kind="bool", bool_val=True, span=tok.span)
        if tok.kind == "FALSE":
            self._advance()
            return MatchPattern(kind="bool", bool_val=False, span=tok.span)
        if tok.kind == "MINUS" and self._peek(1).kind == "INT":
            self._advance()
            ntok = self._advance()
            return MatchPattern(kind="int", int_val=-int(ntok.value, 0), span=tok.span)
        if tok.kind == "INT":
            self._advance()
            return MatchPattern(kind="int", int_val=int(tok.value, 0), span=tok.span)
        if tok.kind == "IDENT":
            first = self._advance().value
            if self._match("COLONCOLON"):
                vname = self._expect("IDENT", "Expected enum variant name after '::'").value
                bindings: List[str] = []
                if self._match("LPAREN"):
                    while self._cur().kind not in ("RPAREN", "EOF"):
                        bindings.append(self._expect("IDENT", "Expected pattern binding name").value)
                        if not self._match("COMMA"):
                            break
                    self._expect("RPAREN")
                return MatchPattern(kind="variant", enum_name=first, variant_name=vname, bindings=bindings, span=tok.span)
            # Short variant pattern like Some(x) or None or bare binding
            if self._match("LPAREN"):
                bindings = []
                while self._cur().kind not in ("RPAREN", "EOF"):
                    bindings.append(self._expect("IDENT", "Expected pattern binding name").value)
                    if not self._match("COMMA"):
                        break
                self._expect("RPAREN")
                return MatchPattern(kind="variant", enum_name="", variant_name=first, bindings=bindings, span=tok.span)
            if first[0].isupper():
                return MatchPattern(kind="variant", enum_name="", variant_name=first, bindings=[], span=tok.span)
            return MatchPattern(kind="ident", variant_name=first, bindings=[first], span=tok.span)
        raise self._error(f"Unexpected token {tok.kind} ('{tok.value}') in match pattern", tok.span)

    def _parse_match_expr(self) -> MatchExpr:
        tok = self._expect("MATCH")
        scrutinee = self._parse_cond_expr()
        self._expect("LBRACE")
        arms: List[MatchArm] = []
        while self._cur().kind not in ("RBRACE", "EOF"):
            pat = self._parse_match_pattern()
            self._expect("FATARROW", "Expected '=>' after match pattern")
            if self._cur().kind == "LBRACE":
                bstmts, bexpr = self._parse_expr_block()
                arms.append(MatchArm(pattern=pat, body_stmts=bstmts, body_expr=bexpr, span=pat.span))
                self._match("COMMA")
            else:
                bexpr = self._parse_expr()
                arms.append(MatchArm(pattern=pat, body_stmts=[], body_expr=bexpr, span=pat.span))
                if not self._match("COMMA"):
                    if self._cur().kind != "RBRACE":
                        raise self._error("Expected ',' or '}' after match arm")
        self._expect("RBRACE")
        return MatchExpr(scrutinee=scrutinee, arms=arms, span=tok.span)

    def _parse_closure_expr(self) -> ClosureExpr:
        tok = self._cur()
        params: List[Param] = []
        if self._match("OROR"):
            pass
        else:
            self._expect("PIPE")
            while self._cur().kind not in ("PIPE", "EOF"):
                is_mut = self._match("MUT") is not None
                ptok = self._expect("IDENT", "Expected closure parameter name")
                pty = self._parse_type() if self._match("COLON") else None
                params.append(Param(name=ptok.value, type_expr=pty, is_mut=is_mut, span=ptok.span))
                if not self._match("COMMA"):
                    break
            self._expect("PIPE")
        ret_ty = self._parse_type() if self._match("ARROW") else None
        if self._cur().kind == "LBRACE":
            bstmts, bexpr = self._parse_expr_block()
            return ClosureExpr(params=params, return_type=ret_ty, body_stmts=bstmts, body_expr=bexpr, span=tok.span)
        bexpr = self._parse_expr()
        return ClosureExpr(params=params, return_type=ret_ty, body_stmts=[], body_expr=bexpr, span=tok.span)


    def _parse_fstring(self, tok: Token) -> FStringExpr:
        if self.fstring_depth >= self.MAX_FSTRING_DEPTH:
            raise self._error(
                f"Maximum f-string nesting depth ({self.MAX_FSTRING_DEPTH}) exceeded",
                tok.span,
            )
        raw = tok.value
        parts: List[Any] = []
        buf: List[str] = []
        i = 0
        n = len(raw)
        while i < n:
            c = raw[i]
            if c == "{" and i + 1 < n and raw[i + 1] == "{":
                buf.append("{")
                i += 2
                continue
            if c == "}" and i + 1 < n and raw[i + 1] == "}":
                buf.append("}")
                i += 2
                continue
            if c == "}":
                raise self._error("Unmatched '}' in interpolated string", tok.span)
            if c == "{":
                if buf:
                    parts.append("".join(buf))
                    buf = []
                depth = 1
                j = i + 1
                in_quote: Optional[str] = None
                while j < n and depth > 0:
                    ch = raw[j]
                    if in_quote is not None:
                        if ch == "\\" and j + 1 < n:
                            j += 2
                            continue
                        if ch == in_quote:
                            in_quote = None
                        j += 1
                        continue
                    if ch in ('"', "'"):
                        in_quote = ch
                    elif ch == "{":
                        depth += 1
                    elif ch == "}":
                        depth -= 1
                    j += 1
                if in_quote is not None or depth != 0:
                    raise self._error("Unterminated '{' in interpolated string", tok.span)
                raw_slice = raw[i + 1 : j - 1]
                expr_src = raw_slice.strip()
                if not expr_src:
                    raise self._error("Empty interpolation '{}' in f-string", tok.span)
                lead_ws = len(raw_slice) - len(raw_slice.lstrip())
                prefix_before = raw[: i + 1 + lead_ws]
                nl_count = prefix_before.count("\n")
                if nl_count == 0:
                    base_line = tok.span.line
                    base_col = tok.span.col + 2 + len(prefix_before)
                else:
                    base_line = tok.span.line + nl_count
                    base_col = 1 + len(prefix_before.rsplit("\n", 1)[1])
                raw_sub_tokens = tokenize(expr_src, tok.span.file)
                sub_tokens = []
                for st in raw_sub_tokens:
                    s = st.span
                    n_line = base_line + (s.line - 1)
                    n_col = (base_col + (s.col - 1)) if s.line == 1 else s.col
                    e_line = base_line + (s.end_line - 1)
                    e_col = (base_col + (s.end_col - 1)) if s.end_line == 1 else s.end_col
                    sub_tokens.append(Token(st.kind, st.value, Span(tok.span.file, n_line, n_col, e_line, e_col)))
                sub_parser = Parser(sub_tokens, filename=tok.span.file, fstring_depth=self.fstring_depth + 1)
                sub_expr = sub_parser._parse_expr()
                if sub_parser._cur().kind != "EOF":
                    raise CompileError([Diagnostic("E0002", "error", f"Unexpected token '{sub_parser._cur().value}' in f-string interpolation", tok.span, hint="Use '{{' and '}}' for literal braces inside f-strings")])
                parts.append(sub_expr)
                i = j
                continue
            buf.append(c)
            i += 1
        if buf:
            parts.append("".join(buf))
        return FStringExpr(parts=parts, span=tok.span)


def parse(tokens: List[Token], filename: str = "<input>") -> Program:
    """Parse a token stream into an AST Program."""
    return Parser(tokens, filename=filename).parse_program()
