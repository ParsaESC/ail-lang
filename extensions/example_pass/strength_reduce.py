"""External MIR CompilerPass example: replaces integer `x * 2` with `x + x`."""
from ailc.api import API_VERSION, CompilerPass
from ailc.ast_nodes import BinaryExpr, Expr, ExprStmt, IntLit, LetStmt, ReturnStmt


class StrengthReduceMul2Pass(CompilerPass):
    name = "ext-strength-reduce-mul2"
    api_version = API_VERSION
    description = "Replace integer multiplication by 2 with addition (x * 2 -> x + x)"

    def run(self, mir_module):
        rewrites = 0

        def rewrite(e: Expr) -> Expr:
            nonlocal rewrites
            if isinstance(e, BinaryExpr):
                e.left = rewrite(e.left)
                e.right = rewrite(e.right)
                if e.op == "*" and isinstance(e.right, IntLit) and e.right.value == 2:
                    rewrites += 1
                    return BinaryExpr(op="+", left=e.left, right=e.left, span=e.span)
            return e

        for fn in mir_module.functions:
            for s in fn.body:
                if isinstance(s, LetStmt) and s.value:
                    s.value = rewrite(s.value)
                elif isinstance(s, ReturnStmt) and s.value:
                    s.value = rewrite(s.value)
                elif isinstance(s, ExprStmt):
                    s.expr = rewrite(s.expr)
        mir_module.pass_stats[self.name] = rewrites
        return mir_module
