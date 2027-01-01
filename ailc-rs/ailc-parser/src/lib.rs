//! AIL v4.2.0 Real Recursive-Descent AST Parser & Stage 3 Symbol/Arity Checker (`ailc-parser`).
//! Parses full top-level declarations (`use`, `struct`, `enum`, `trait`, `const`,
//! `impl`, `extern`, `fn` including `fn f(...) -> T = expr;`) AND full function bodies
//! (statements, expressions, `f"..."` interpolated strings, closures, match arms),
//! and performs fast single-file Stage 3 symbol & arity static checking (`E0201`, `E0202`, `E0203`).

extern crate ailc_lexer;
use ailc_lexer::Token;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub struct UseDecl {
    pub path: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GenericParam {
    pub name: String,
    pub bounds: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct MatchPattern {
    pub is_wildcard: bool,
    pub enum_name: Option<String>,
    pub variant_name: Option<String>,
    pub bindings: Vec<String>,
    pub literal: Option<(String, String)>,
    pub nested_enum_pats: Vec<(usize, String, String)>,
}

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name: String,
    pub is_pub: bool,
    pub type_params: Vec<GenericParam>,
    pub fields: Vec<(String, String)>,
    /// `@derive(...)` names in source order (v2 Phase 2; expanded to impl
    /// methods by the parser, mirroring Python `ailc/macros.py`).
    pub derives: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub payload_types: Vec<String>,
    /// Explicit discriminant `Variant = 5` (C-like enums); following
    /// variants auto-increment from it.
    pub value: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name: String,
    pub is_pub: bool,
    pub type_params: Vec<GenericParam>,
    pub variants: Vec<EnumVariant>,
}

#[derive(Debug, Clone)]
pub struct TraitDecl {
    pub name: String,
    pub is_pub: bool,
    pub type_params: Vec<GenericParam>,
    pub method_names: Vec<String>,
    pub methods: Vec<FnDecl>,
}

#[derive(Debug, Clone)]
pub struct ConstDecl {
    pub name: String,
    pub is_pub: bool,
    pub ty: String,
    pub value: Expr,
}

#[derive(Debug, Clone)]
pub struct ImplDecl {
    pub target: String,
    pub trait_name: Option<String>,
    pub line: usize,
    pub col: usize,
    pub methods: Vec<FnDecl>,
}

#[derive(Debug, Clone)]
pub struct FnDecl {
    pub name: String,
    pub is_pub: bool,
    pub is_async: bool,
    pub is_diff: bool,
    pub is_test: bool,
    pub is_bench: bool,
    pub prop_iters: Option<usize>,
    /// Declared capabilities (@fs/@net/@proc/@env/@unsafe), v2 Phase 3
    /// slice 5. Empty = pure: no capability builtin or effectful call.
    pub effects: Vec<String>,
    pub line: usize,
    pub col: usize,
    pub type_params: Vec<GenericParam>,
    pub params: Vec<String>,
    pub param_types: Vec<(String, String)>,
    pub return_type: String,
    pub pre_conds: Vec<(Expr, usize, usize)>,
    pub post_conds: Vec<(Expr, usize, usize)>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let { name: String, is_mut: bool, ty: Option<String>, value: Expr, line: usize, col: usize },
    Assign { target: String, target_expr: Expr, op: String, value: Expr, line: usize, col: usize },
    Return { value: Option<Expr>, line: usize, col: usize },
    If { cond: Expr, then_body: Vec<Stmt>, else_body: Vec<Stmt> },
    While { cond: Expr, body: Vec<Stmt> },
    For { var: String, start: Expr, end: Expr, inclusive: bool, body: Vec<Stmt> },
    ForEach { vars: Vec<String>, iter: Expr, body: Vec<Stmt>, line: usize, col: usize },
    Loop { body: Vec<Stmt> },
    Spawn { body: Vec<Stmt> },
    Break,
    Continue,
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub enum Expr {
    Int(String),
    Float(String),
    Bool(bool),
    Str(String),
    FString(String),
    Ident(String),
    Path(Vec<String>),
    Unary { op: String, operand: Box<Expr> },
    Binary { op: String, left: Box<Expr>, right: Box<Expr> },
    Call { callee: Box<Expr>, args: Vec<Expr>, line: usize, col: usize },
    Launch { kernel: String, cfg_args: Vec<Expr>, args: Vec<Expr>, line: usize, col: usize },
    MethodCall { receiver: Box<Expr>, method: String, args: Vec<Expr> },
    Field { object: Box<Expr>, field: String },
    Index { object: Box<Expr>, index: Box<Expr> },
    StructLit { name: String, fields: Vec<(String, Expr)> },
    ArrayLit(Vec<Expr>),
    TupleLit(Vec<Expr>),
    Try(Box<Expr>),
    Cast { expr: Box<Expr>, ty: String },
    IfExpr { cond: Box<Expr>, then_e: Box<Expr>, else_e: Box<Expr> },
    Match { scrutinee: Box<Expr>, arms: usize, arm_patterns: Vec<MatchPattern>, arm_bodies: Vec<Vec<Stmt>>, line: usize, col: usize },
    Closure { params: Vec<String>, param_types: Vec<(String, String)>, return_type: Option<String>, body: Vec<Stmt>, line: usize, col: usize },
}

#[derive(Debug, Clone)]
pub struct ProgramSummary {
    pub uses: Vec<UseDecl>,
    pub structs: Vec<StructDecl>,
    pub enums: Vec<EnumDecl>,
    pub traits: Vec<TraitDecl>,
    pub consts: Vec<ConstDecl>,
    pub impls: Vec<ImplDecl>,
    pub functions: Vec<FnDecl>,
    pub extern_fns: Vec<FnDecl>,
    pub token_count: usize,
    pub stmt_count: usize,
    pub expr_count: usize,
}

#[derive(Debug, Clone)]
pub struct Diag {
    pub code: &'static str,
    pub line: usize,
    pub col: usize,
    pub msg: String,
    pub fix: String,
}

fn count_expr(e: &Expr) -> usize {
    match e {
        Expr::Int(_) | Expr::Float(_) | Expr::Bool(_) | Expr::Str(_) | Expr::FString(_) | Expr::Ident(_) | Expr::Path(_) => 1,
        Expr::Unary { operand, .. } | Expr::Try(operand) => 1 + count_expr(operand),
        Expr::Cast { expr, .. } => 1 + count_expr(expr),
        Expr::Binary { left, right, .. } => 1 + count_expr(left) + count_expr(right),
        Expr::Call { callee, args, .. } => 1 + count_expr(callee) + args.iter().map(count_expr).sum::<usize>(),
        Expr::Launch { cfg_args, args, .. } => 1 + cfg_args.iter().map(count_expr).sum::<usize>() + args.iter().map(count_expr).sum::<usize>(),
        Expr::MethodCall { receiver, args, .. } => 1 + count_expr(receiver) + args.iter().map(count_expr).sum::<usize>(),
        Expr::Field { object, .. } => 1 + count_expr(object),
        Expr::Index { object, index } => 1 + count_expr(object) + count_expr(index),
        Expr::StructLit { fields, .. } => 1 + fields.iter().map(|(_, v)| count_expr(v)).sum::<usize>(),
        Expr::ArrayLit(es) | Expr::TupleLit(es) => 1 + es.iter().map(count_expr).sum::<usize>(),
        Expr::IfExpr { cond, then_e, else_e } => 1 + count_expr(cond) + count_expr(then_e) + count_expr(else_e),
        Expr::Match { scrutinee, .. } => 1 + count_expr(scrutinee),
        Expr::Closure { body, .. } => 1 + count_stmts(body).1,
    }
}

fn count_stmts(stmts: &[Stmt]) -> (usize, usize) {
    let mut sc = 0usize;
    let mut ec = 0usize;
    for s in stmts {
        sc += 1;
        match s {
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } | Stmt::Expr(value) => {
                ec += count_expr(value);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value { ec += count_expr(v); }
            }
            Stmt::If { cond, then_body, else_body } => {
                ec += count_expr(cond);
                let (s1, e1) = count_stmts(then_body);
                let (s2, e2) = count_stmts(else_body);
                sc += s1 + s2;
                ec += e1 + e2;
            }
            Stmt::While { cond, body } => {
                ec += count_expr(cond);
                let (s1, e1) = count_stmts(body);
                sc += s1;
                ec += e1;
            }
            Stmt::For { start, end, body, .. } => {
                ec += count_expr(start) + count_expr(end);
                let (s1, e1) = count_stmts(body);
                sc += s1;
                ec += e1;
            }
            Stmt::ForEach { iter, body, .. } => {
                ec += count_expr(iter);
                let (s1, e1) = count_stmts(body);
                sc += s1;
                ec += e1;
            }
            Stmt::Loop { body } | Stmt::Spawn { body } => {
                let (s1, e1) = count_stmts(body);
                sc += s1;
                ec += e1;
            }
            Stmt::Break | Stmt::Continue => {}
        }
    }
    (sc, ec)
}

fn esc_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

impl Stmt {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Stmt::Let { .. } => "Let",
            Stmt::Assign { .. } => "Assign",
            Stmt::Return { .. } => "Return",
            Stmt::If { .. } => "If",
            Stmt::While { .. } => "While",
            Stmt::For { .. } => "For",
            Stmt::ForEach { .. } => "ForEach",
            Stmt::Loop { .. } => "Loop",
            Stmt::Spawn { .. } => "Spawn",
            Stmt::Break => "Break",
            Stmt::Continue => "Continue",
            Stmt::Expr(_) => "Expr",
        }
    }
}

impl ProgramSummary {
    pub fn to_ast_json(&self) -> String {
        let uses_j: Vec<String> = self.uses.iter().map(|u| format!("\"{}\"", esc_json(&u.path.join("::")))).collect();
        let structs_j: Vec<String> = self.structs.iter().map(|s| {
            let fj: Vec<String> = s.fields.iter().map(|(k, v)| format!("[\"{}\",\"{}\"]", esc_json(k), esc_json(v))).collect();
            format!("{{\"name\":\"{}\",\"fields\":[{}]}}", esc_json(&s.name), fj.join(","))
        }).collect();
        let enums_j: Vec<String> = self.enums.iter().map(|e| {
            let vj: Vec<String> = e.variants.iter().map(|v| format!("\"{}\"", esc_json(&v.name))).collect();
            format!("{{\"name\":\"{}\",\"variants\":[{}]}}", esc_json(&e.name), vj.join(","))
        }).collect();
        let traits_j: Vec<String> = self.traits.iter().map(|t| format!("\"{}\"", esc_json(&t.name))).collect();
        let consts_j: Vec<String> = self.consts.iter().map(|c| format!("\"{}\"", esc_json(&c.name))).collect();
        let fns_j: Vec<String> = self.functions.iter().map(|f| {
            let pj: Vec<String> = f.params.iter().map(|p| format!("\"{}\"", esc_json(p))).collect();
            let sj: Vec<String> = f.body.iter().map(|s| format!("\"{}\"", s.kind_name())).collect();
            format!(
                "{{\"name\":\"{}\",\"params\":[{}],\"stmts\":[{}]}}",
                esc_json(&f.name),
                pj.join(","),
                sj.join(",")
            )
        }).collect();
        format!(
            "{{\"uses\":[{}],\"structs\":[{}],\"enums\":[{}],\"traits\":[{}],\"consts\":[{}],\"functions\":[{}],\"stmt_count\":{},\"expr_count\":{}}}",
            uses_j.join(","),
            structs_j.join(","),
            enums_j.join(","),
            traits_j.join(","),
            consts_j.join(","),
            fns_j.join(","),
            self.stmt_count,
            self.expr_count,
        )
    }
}

/// Derive names ailc-rs implements (v2 Phase 2), same set as Python
/// `ailc/macros.py`. Unknown names are a hard `E0002` at parse time.
pub const KNOWN_DERIVES: [&str; 4] = ["Debug", "Clone", "Eq", "Serialize"];

fn derive_is_owned_ty(ty: &str) -> bool {
    let t = ty.trim();
    matches!(
        t,
        "String" | "VecI64" | "VecF64" | "VecStr" | "MapI64" | "Tensor" | "Arena" | "Tape"
    ) || t.starts_with("Tensor<") || t.starts_with("Vec<") || t.starts_with("HashMap<")
}

fn derive_is_collection_ty(ty: &str) -> bool {
    let t = ty.trim();
    matches!(t, "VecI64" | "VecF64" | "VecStr" | "MapI64")
        || t.starts_with("Vec<")
        || t.starts_with("HashMap<")
}

fn self_field(field: &str) -> Expr {
    Expr::Field {
        object: Box::new(Expr::Ident("self".to_string())),
        field: field.to_string(),
    }
}

fn other_field(field: &str) -> Expr {
    Expr::Field {
        object: Box::new(Expr::Ident("other".to_string())),
        field: field.to_string(),
    }
}

fn call_expr(name: &str, args: Vec<Expr>, line: usize, col: usize) -> Expr {
    Expr::Call {
        callee: Box::new(Expr::Ident(name.to_string())),
        args,
        line,
        col,
    }
}

fn derive_method(
    st: &StructDecl,
    name: &str,
    extra_params: Vec<(String, String)>,
    return_type: &str,
    body: Vec<Stmt>,
    line: usize,
    col: usize,
) -> FnDecl {
    let mut params = vec!["self".to_string()];
    let mut param_types = vec![("self".to_string(), "&Self".to_string())];
    for (pn, pt) in extra_params {
        params.push(pn.clone());
        param_types.push((pn, pt));
    }
    FnDecl {
        name: name.to_string(),
        is_pub: true,
        is_async: false,
        is_diff: false,
        is_test: false,
        is_bench: false,
        prop_iters: None,
        effects: Vec::new(),
        line,
        col,
        type_params: st.type_params.clone(),
        params,
        param_types,
        return_type: return_type.to_string(),
        pre_conds: Vec::new(),
        post_conds: Vec::new(),
        body,
    }
}

/// Expand `@derive(...)` on a struct into synthesized impl methods,
/// mirroring Python `ailc/macros.py` observable behavior:
/// - `Debug` -> `debug_print(&self)` printing `Name { f: v, ... }`
///   (collection fields print as `[len=N]`, since AIL has no generic
///   value formatting for them; scalar/str/String/bool print directly).
/// - `Clone` -> `clone(&self) -> Name`, deep-cloning owned fields via
///   their `.clone()` (String/Vec/Map/Tensor and nested structs that
///   themselves derive Clone), copying scalar fields.
/// - `Eq` -> `eq(&self, other: &Name) -> bool`, field-wise equality;
///   String fields compare by content, Vec fields by length + elements.
///   (`other` is borrowed, unlike Python's by-value param, so comparing
///   owned structs neither moves nor double-drops them; call sites are
///   identical.)
/// - `Serialize` -> `schema_json(&self) -> str` returning exactly the
///   Python shape `{"struct":"Name","fields":"a,b"}`.
fn expand_derives(st: &StructDecl, line: usize, col: usize) -> Vec<FnDecl> {
    let mut methods = Vec::new();
    for d in &st.derives {
        match d.as_str() {
            "Debug" => {
                let mut body = vec![Stmt::Expr(call_expr(
                    "print",
                    vec![Expr::Str(format!("{} {{ ", st.name))],
                    line,
                    col,
                ))];
                for (idx, (fname, fty)) in st.fields.iter().enumerate() {
                    let prefix = if idx == 0 {
                        format!("{}: ", fname)
                    } else {
                        format!(", {}: ", fname)
                    };
                    body.push(Stmt::Expr(call_expr(
                        "print",
                        vec![Expr::Str(prefix)],
                        line,
                        col,
                    )));
                    if derive_is_collection_ty(fty) {
                        body.push(Stmt::Expr(call_expr(
                            "print",
                            vec![Expr::Str("[len=".to_string())],
                            line,
                            col,
                        )));
                        body.push(Stmt::Expr(call_expr(
                            "print",
                            vec![Expr::MethodCall {
                                receiver: Box::new(self_field(fname)),
                                method: "len".to_string(),
                                args: Vec::new(),
                            }],
                            line,
                            col,
                        )));
                        body.push(Stmt::Expr(call_expr(
                            "print",
                            vec![Expr::Str("]".to_string())],
                            line,
                            col,
                        )));
                    } else if derive_is_owned_ty(fty) && fty.trim() != "String" {
                        body.push(Stmt::Expr(call_expr(
                            "print",
                            vec![Expr::Str("<owned>".to_string())],
                            line,
                            col,
                        )));
                    } else {
                        body.push(Stmt::Expr(call_expr(
                            "print",
                            vec![self_field(fname)],
                            line,
                            col,
                        )));
                    }
                }
                body.push(Stmt::Expr(call_expr(
                    "println",
                    vec![Expr::Str(" }".to_string())],
                    line,
                    col,
                )));
                methods.push(derive_method(st, "debug_print", Vec::new(), "void", body, line, col));
            }
            "Clone" => {
                let fields: Vec<(String, Expr)> = st
                    .fields
                    .iter()
                    .map(|(fname, fty)| {
                        let v = if derive_is_owned_ty(fty)
                            || (!matches!(
                                fty.trim(),
                                "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8" | "usize" | "isize" | "f64" | "f32" | "bool" | "str"
                            ) && !fty.trim().starts_with('&'))
                        {
                            Expr::MethodCall {
                                receiver: Box::new(self_field(fname)),
                                method: "clone".to_string(),
                                args: Vec::new(),
                            }
                        } else {
                            self_field(fname)
                        };
                        (fname.clone(), v)
                    })
                    .collect();
                let body = vec![Stmt::Return {
                    value: Some(Expr::StructLit {
                        name: st.name.clone(),
                        fields,
                    }),
                    line,
                    col,
                }];
                methods.push(derive_method(st, "clone", Vec::new(), &st.name.clone(), body, line, col));
            }
            "Eq" => {
                let mut body: Vec<Stmt> = Vec::new();
                let mut cond: Option<Expr> = None;
                for (fname, fty) in &st.fields {
                    if derive_is_collection_ty(fty) && fty.trim() != "MapI64" && !fty.trim().starts_with("HashMap<") {
                        // Length + element-wise compare via early returns.
                        body.push(Stmt::If {
                            cond: Expr::Binary {
                                op: "!=".to_string(),
                                left: Box::new(Expr::MethodCall {
                                    receiver: Box::new(self_field(fname)),
                                    method: "len".to_string(),
                                    args: Vec::new(),
                                }),
                                right: Box::new(Expr::MethodCall {
                                    receiver: Box::new(other_field(fname)),
                                    method: "len".to_string(),
                                    args: Vec::new(),
                                }),
                            },
                            then_body: vec![Stmt::Return {
                                value: Some(Expr::Bool(false)),
                                line,
                                col,
                            }],
                            else_body: Vec::new(),
                        });
                        let idx = format!("__ail_eq_i_{}", fname);
                        body.push(Stmt::For {
                            var: idx.clone(),
                            start: Expr::Int("0".to_string()),
                            end: Expr::MethodCall {
                                receiver: Box::new(self_field(fname)),
                                method: "len".to_string(),
                                args: Vec::new(),
                            },
                            inclusive: false,
                            body: vec![Stmt::If {
                                cond: Expr::Binary {
                                    op: "!=".to_string(),
                                    left: Box::new(Expr::MethodCall {
                                        receiver: Box::new(self_field(fname)),
                                        method: "get".to_string(),
                                        args: vec![Expr::Ident(idx.clone())],
                                    }),
                                    right: Box::new(Expr::MethodCall {
                                        receiver: Box::new(other_field(fname)),
                                        method: "get".to_string(),
                                        args: vec![Expr::Ident(idx)],
                                    }),
                                },
                                then_body: vec![Stmt::Return {
                                    value: Some(Expr::Bool(false)),
                                    line,
                                    col,
                                }],
                                else_body: Vec::new(),
                            }],
                        });
                        continue;
                    }
                    let cmp = if fty.trim() == "String" {
                        Expr::MethodCall {
                            receiver: Box::new(self_field(fname)),
                            method: "eq".to_string(),
                            args: vec![other_field(fname)],
                        }
                    } else {
                        Expr::Binary {
                            op: "==".to_string(),
                            left: Box::new(self_field(fname)),
                            right: Box::new(other_field(fname)),
                        }
                    };
                    cond = Some(match cond {
                        None => cmp,
                        Some(prev) => Expr::Binary {
                            op: "&&".to_string(),
                            left: Box::new(prev),
                            right: Box::new(cmp),
                        },
                    });
                }
                body.push(Stmt::Return {
                    value: Some(cond.unwrap_or(Expr::Bool(true))),
                    line,
                    col,
                });
                methods.push(derive_method(
                    st,
                    "eq",
                    vec![("other".to_string(), format!("&{}", st.name))],
                    "bool",
                    body,
                    line,
                    col,
                ));
            }
            "Serialize" => {
                let field_names = st
                    .fields
                    .iter()
                    .map(|(n, _)| n.clone())
                    .collect::<Vec<_>>()
                    .join(",");
                let body = vec![Stmt::Return {
                    value: Some(Expr::Str(format!(
                        "{{\"struct\":\"{}\",\"fields\":\"{}\"}}",
                        st.name, field_names
                    ))),
                    line,
                    col,
                }];
                methods.push(derive_method(st, "schema_json", Vec::new(), "str", body, line, col));
            }
            _ => {}
        }
    }
    methods
}

/// Signature rules for `@test` / `@prop` fns (v2 Phase 2), matching the
/// Python compiler's observable behavior: `@test` fns take no arguments
/// (assert inside; return value ignored), `@prop` fns return `bool` and take
/// only scalar parameters the runner can generate (i64/i32/u64/usize/bool/
/// f64/f32). Generic test/prop fns cannot be instantiated by the runner.
fn validate_test_prop_fn(f: &FnDecl) -> Result<(), String> {
    if !f.is_test && !f.is_bench && f.prop_iters.is_none() {
        return Ok(());
    }
    let attr = if f.is_test {
        "@test"
    } else if f.is_bench {
        "@bench"
    } else {
        "@prop"
    };
    if !f.type_params.is_empty() {
        return Err(format!(
            "E0002: {} function '{}' must not be generic at {}:{}",
            attr, f.name, f.line, f.col
        ));
    }
    if (f.is_test || f.is_bench) && !f.param_types.is_empty() {
        return Err(format!(
            "E0002: {} function '{}' must take no arguments at {}:{}",
            attr, f.name, f.line, f.col
        ));
    }
    if f.prop_iters.is_some() {
        if f.return_type.trim() != "bool" {
            return Err(format!(
                "E0002: @prop function '{}' must return bool, got {} at {}:{}",
                f.name,
                if f.return_type.trim().is_empty() { "void" } else { f.return_type.trim() },
                f.line, f.col
            ));
        }
        for (pname, pty) in &f.param_types {
            if !matches!(pty.trim(), "i64" | "i32" | "u64" | "usize" | "bool" | "f64" | "f32") {
                return Err(format!(
                    "E0002: @prop function '{}' parameter '{}' has type {} which the test runner cannot generate (use i64/bool/f64) at {}:{}",
                    f.name, pname, pty.trim(), f.line, f.col
                ));
            }
        }
    }
    Ok(())
}

pub const MAX_PARSE_DEPTH: usize = 128;
pub const MAX_EXPR_DEPTH: usize = 128;
pub const MAX_FSTRING_DEPTH: usize = 16;

pub struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    parse_depth: usize,
    expr_depth: usize,
    fstring_depth: usize,
}

impl<'a> Parser<'a> {
    pub fn new(tokens: &'a [Token]) -> Self {
        Self { tokens, pos: 0, parse_depth: 0, expr_depth: 0, fstring_depth: 0 }
    }

    pub fn new_with_fstring_depth(tokens: &'a [Token], fstring_depth: usize) -> Self {
        Self { tokens, pos: 0, parse_depth: 0, expr_depth: 0, fstring_depth }
    }

    /// Honesty gate (v2 Phase 1, extended Phase 2): only
    /// `@pre`/`@post`/`@diff`/`@test`/`@prop`/`@bench`/`@derive` have
    /// semantics in ailc-rs. `@kernel` (CUDA/ROCm, retiring) and unknown
    /// attributes are hard errors, never silently skipped. `on_method`
    /// additionally rejects the supported attributes, which impl/trait
    /// methods do not carry yet.
    fn check_attribute(&self, name: &str, line: usize, col: usize, on_method: bool) -> Result<(), String> {
        match name {
            "fs" | "net" | "proc" | "env" | "unsafe" => Ok(()),
            "pre" | "post" | "diff" | "test" | "prop" | "bench" | "derive" if !on_method => Ok(()),
            "pre" | "post" | "diff" | "test" | "prop" | "bench" | "derive" => Err(format!(
                "E0002: attribute @{} is not yet supported on impl methods in ailc-rs at {}:{}",
                name, line, col
            )),
            "kernel" => Err(format!(
                "E0002: attribute @{} is not yet supported in ailc-rs (planned for v2 Phase 2) at {}:{}",
                name, line, col
            )),
            "" => Err(format!(
                "E0002: malformed attribute, expected @name at {}:{}",
                line, col
            )),
            other => Err(format!(
                "E0002: unknown attribute @{} at {}:{}",
                other, line, col
            )),
        }
    }

    fn enter_parse(&mut self) -> Result<(), String> {
        self.parse_depth += 1;
        if self.parse_depth > MAX_PARSE_DEPTH {
            return Err(format!(
                "E0002: Maximum parse nesting depth ({}) exceeded at {}:{}",
                MAX_PARSE_DEPTH, self.cur().span.line, self.cur().span.col
            ));
        }
        Ok(())
    }

    fn leave_parse(&mut self) {
        self.parse_depth = self.parse_depth.saturating_sub(1);
    }

    fn enter_expr(&mut self) -> Result<(), String> {
        self.expr_depth += 1;
        if self.expr_depth > MAX_EXPR_DEPTH {
            return Err(format!(
                "E0002: Maximum expression nesting depth ({}) exceeded at {}:{}",
                MAX_EXPR_DEPTH, self.cur().span.line, self.cur().span.col
            ));
        }
        Ok(())
    }

    fn leave_expr(&mut self) {
        self.expr_depth = self.expr_depth.saturating_sub(1);
    }

    fn validate_fstring(&self, raw: &str, line: usize, col: usize) -> Result<(), String> {
        if self.fstring_depth >= MAX_FSTRING_DEPTH {
            return Err(format!(
                "E0002: Maximum f-string nesting depth ({}) exceeded at {}:{}",
                MAX_FSTRING_DEPTH, line, col
            ));
        }
        let bytes = raw.as_bytes();
        let n = bytes.len();
        let mut i = 0usize;
        while i < n {
            if bytes[i] == b'{' && i + 1 < n && bytes[i + 1] == b'{' {
                i += 2;
                continue;
            }
            if bytes[i] == b'}' && i + 1 < n && bytes[i + 1] == b'}' {
                i += 2;
                continue;
            }
            if bytes[i] == b'}' {
                return Err(format!(
                    "E0002: Stray '}}' in f-string at {}:{}; use }}}} or \\}} for a literal brace",
                    line, col
                ));
            }
            if bytes[i] == b'{' {
                let mut depth = 1usize;
                let mut j = i + 1;
                let mut in_quote: Option<u8> = None;
                while j < n && depth > 0 {
                    let ch = bytes[j];
                    if let Some(q) = in_quote {
                        if ch == b'\\' && j + 1 < n {
                            j += 2;
                            continue;
                        }
                        if ch == q {
                            in_quote = None;
                        }
                        j += 1;
                        continue;
                    }
                    if ch == b'"' || ch == b'\'' {
                        in_quote = Some(ch);
                    } else if ch == b'{' {
                        depth += 1;
                        if depth > MAX_FSTRING_DEPTH {
                            return Err(format!(
                                "E0002: Maximum f-string nesting depth ({}) exceeded at {}:{}",
                                MAX_FSTRING_DEPTH, line, col
                            ));
                        }
                    } else if ch == b'}' {
                        depth -= 1;
                    }
                    j += 1;
                }
                if depth != 0 || in_quote.is_some() {
                    return Err(format!(
                        "E0002: Unclosed f-string interpolation at {}:{}; use {{{{ }}}} for literal braces",
                        line, col
                    ));
                }
                if j > i + 1 {
                    let inner = raw[i + 1..j - 1].trim();
                    if inner.is_empty() {
                        return Err(format!(
                            "E0002: Empty f-string interpolation at {}:{}; use {{{{ }}}} for literal braces",
                            line, col
                        ));
                    }
                    let sub_toks = ailc_lexer::tokenize(inner).map_err(|e| {
                        format!("E0002: Invalid f-string interpolation ({}) at {}:{}; use {{{{ }}}} for literal braces", e, line, col)
                    })?;
                    let mut sub_p = Parser::new_with_fstring_depth(&sub_toks, self.fstring_depth + 1);
                    match sub_p.parse_expr() {
                        Ok(_) if sub_p.cur().kind == "EOF" => {}
                        _ => {
                            return Err(format!(
                                "E0002: Invalid f-string interpolation {{{}}} at {}:{}; use {{{{ }}}} for literal braces",
                                inner, line, col
                            ));
                        }
                    }
                }
                i = j;
                continue;
            }
            i += 1;
        }
        Ok(())
    }

    fn cur(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek(&self, offset: usize) -> &Token {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) -> &Token {
        let idx = self.pos.min(self.tokens.len() - 1);
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        &self.tokens[idx]
    }

    fn eat(&mut self, kind: &str) -> bool {
        if self.cur().kind == kind {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &str) -> Result<Token, String> {
        if self.cur().kind == kind {
            Ok(self.advance().clone())
        } else {
            Err(format!(
                "E0002: Expected {} but got {} ('{}') at {}:{}",
                kind, self.cur().kind, self.cur().value, self.cur().span.line, self.cur().span.col
            ))
        }
    }

    fn parse_type_str(&mut self) -> String {
        let mut s = String::new();
        // Reference / raw-pointer prefixes, with optional lifetime:
        // `&T`, `&mut T`, `&'a T`, `&'a mut T`, `*mut T`.
        loop {
            if self.cur().kind == "AMP" {
                s.push_str(&self.advance().value);
                if self.cur().kind == "LIFETIME" {
                    s.push_str(&self.advance().value);
                    s.push(' ');
                }
                if self.cur().kind == "MUT" {
                    s.push_str(&self.advance().value);
                    s.push(' ');
                }
            } else if self.cur().kind == "STAR" {
                s.push_str(&self.advance().value);
                if self.cur().kind == "MUT" {
                    s.push_str(&self.advance().value);
                    s.push(' ');
                }
            } else if self.cur().kind == "MUT" && s.is_empty() {
                s.push_str(&self.advance().value);
                s.push(' ');
            } else {
                break;
            }
        }
        // Effect row on a function type: `@fs @net fn(T) -> R` mirrors
        // the declaration spelling `@fs fn name(...)`. No row = pure.
        while self.cur().kind == "AT"
            && self.peek(1).kind == "IDENT"
            && KNOWN_EFFECTS.contains(&self.peek(1).value.as_str())
        {
            s.push_str(&self.advance().value);
            s.push_str(&self.advance().value);
            s.push(' ');
        }
        // Trait object: `dyn Trait` (Phase 3 slice 4).
        if self.cur().kind == "IDENT" && self.cur().value == "dyn" {
            self.advance();
            s.push_str("dyn ");
            if self.cur().kind == "IDENT" {
                s.push_str(&self.advance().value);
                while self.cur().kind == "COLONCOLON" {
                    s.push_str(&self.advance().value);
                    if self.cur().kind == "IDENT" {
                        s.push_str(&self.advance().value);
                    }
                }
            }
            return s;
        }
        if self.cur().kind == "LPAREN" {
            s.push_str(&self.advance().value);
            let mut d = 1usize;
            let mut prev_was_at = false;
            while d > 0 && self.cur().kind != "EOF" {
                if self.cur().kind == "LPAREN" { d += 1; }
                else if self.cur().kind == "RPAREN" { d -= 1; }
                let tok = self.advance().clone();
                s.push_str(&tok.value);
                // Keep `@fs fn(..)` / `dyn Trait` readable in tuple and
                // fn-parameter type soup: `@fsfn(..)` would lose the row.
                if (prev_was_at && KNOWN_EFFECTS.contains(&tok.value.as_str()))
                    || tok.value == "dyn"
                    || tok.kind == "LIFETIME"
                    || tok.kind == "MUT"
                {
                    s.push(' ');
                }
                prev_was_at = tok.kind == "AT";
            }
            return s;
        }
        if self.cur().kind == "FN" {
            if self.parse_depth >= MAX_PARSE_DEPTH {
                self.advance();
                return s;
            }
            self.parse_depth += 1;
            s.push_str(&self.advance().value);
            if self.cur().kind == "LPAREN" {
                s.push_str(&self.parse_type_str());
            }
            if self.cur().kind == "ARROW" {
                s.push_str(&self.advance().value);
                s.push_str(&self.parse_type_str());
            }
            self.parse_depth = self.parse_depth.saturating_sub(1);
            return s;
        }
        if self.cur().kind == "IDENT" {
            s.push_str(&self.advance().value);
            while self.cur().kind == "COLONCOLON" {
                s.push_str(&self.advance().value);
                if self.cur().kind == "IDENT" {
                    s.push_str(&self.advance().value);
                }
            }
            if self.cur().kind == "LT" {
                s.push_str(&self.advance().value);
                let mut d = 1usize;
                let mut prev_was_at = false;
                while d > 0 && self.cur().kind != "EOF" {
                    if self.cur().kind == "LT" { d += 1; }
                    else if self.cur().kind == "GT" { d -= 1; }
                    else if self.cur().kind == "SHR" { d = d.saturating_sub(2); }
                    let tok = self.advance().clone();
                    s.push_str(&tok.value);
                    // Keep `@fs fn(..)` / `dyn Trait` / `&'a T` readable
                    // inside <...>: `@fsfn(..)` would lose the row.
                    if (prev_was_at && KNOWN_EFFECTS.contains(&tok.value.as_str()))
                        || tok.value == "dyn"
                        || tok.kind == "LIFETIME"
                        || tok.kind == "MUT"
                    {
                        s.push(' ');
                    }
                    prev_was_at = tok.kind == "AT";
                }
            }
        }
        s
    }

    fn parse_generics_skip(&mut self) {
        if self.cur().kind != "LT" { return; }
        let mut d = 0usize;
        while self.cur().kind != "EOF" {
            if self.cur().kind == "LT" { d += 1; }
            else if self.cur().kind == "GT" || self.cur().kind == "SHR" {
                d -= if self.cur().kind == "SHR" { 2 } else { 1 };
                self.advance();
                if d == 0 { return; }
                continue;
            }
            self.advance();
        }
    }

    fn parse_generics(&mut self) -> Vec<GenericParam> {
        let mut params = Vec::new();
        if self.cur().kind != "LT" { return params; }
        self.advance(); // consume '<'
        let mut depth = 1usize;
        while depth > 0 && self.cur().kind != "EOF" {
            if self.cur().kind == "GT" {
                self.advance();
                break;
            }
            if self.cur().kind == "CONST" {
                // const generic param: `const N: usize`
                self.advance();
                if self.cur().kind == "IDENT" { self.advance(); }
                if self.eat("COLON") { let _ = self.parse_type_str(); }
                self.eat("COMMA");
                continue;
            }
            if self.cur().kind == "LIFETIME" {
                let name = self.advance().value.clone();
                params.push(GenericParam { name, bounds: Vec::new() });
                self.eat("COMMA");
                continue;
            }
            if self.cur().kind == "IDENT" {
                let name = self.advance().value.clone();
                let mut bounds = Vec::new();
                if self.eat("COLON") {
                    while self.cur().kind != "COMMA" && self.cur().kind != "GT" && self.cur().kind != "EOF" {
                        if self.cur().kind == "IDENT" {
                            let b = self.advance().value.clone();
                            self.parse_generics_skip();
                            bounds.push(b);
                        } else if self.cur().kind == "PLUS" {
                            self.advance();
                        } else {
                            self.advance();
                        }
                    }
                }
                params.push(GenericParam { name, bounds });
                self.eat("COMMA");
            } else {
                if self.cur().kind == "LT" { depth += 1; }
                else if self.cur().kind == "GT" { depth -= 1; }
                self.advance();
            }
        }
        params
    }

    pub fn parse_program(&mut self) -> Result<ProgramSummary, String> {
        let mut uses = Vec::new();
        let mut structs = Vec::new();
        let mut enums = Vec::new();
        let mut traits = Vec::new();
        let mut consts = Vec::new();
        let mut impls = Vec::new();
        let mut functions = Vec::new();
        let mut extern_fns = Vec::new();
        // Indices into `impls` synthesized by @derive, so a user-written
        // method with the same name wins over the generated one.
        let mut generated_impls: Vec<usize> = Vec::new();

        while self.cur().kind != "EOF" {
            while self.cur().kind == "DOC_COMMENT" { self.advance(); }
            let mut has_diff = false;
            let mut is_test = false;
            let mut is_bench = false;
            let mut derives: Vec<String> = Vec::new();
            let mut derive_span = (1usize, 1usize);
            let mut prop_iters: Option<usize> = None;
            let mut effects: Vec<String> = Vec::new();
            let mut pre_conds: Vec<(Expr, usize, usize)> = Vec::new();
            let mut post_conds: Vec<(Expr, usize, usize)> = Vec::new();
            while self.cur().kind == "AT" {
                let at_span = self.cur().span.clone();
                self.advance();
                let attr_name = if self.cur().kind == "IDENT" {
                    let v = self.advance().value.clone();
                    if v == "diff" { has_diff = true; }
                    v
                } else {
                    String::new()
                };
                self.check_attribute(&attr_name, at_span.line, at_span.col, false)?;
                if attr_name == "diff" && self.cur().kind == "LPAREN" {
                    return Err(format!(
                        "E0002: attribute @diff takes no arguments at {}:{}",
                        at_span.line, at_span.col
                    ));
                }
                if matches!(attr_name.as_str(), "fs" | "net" | "proc" | "env" | "unsafe") {
                    if self.cur().kind == "LPAREN" {
                        return Err(format!(
                            "E0002: attribute @{} takes no arguments at {}:{}",
                            attr_name, at_span.line, at_span.col
                        ));
                    }
                    if !effects.contains(&attr_name) {
                        effects.push(attr_name.clone());
                    }
                }
                if attr_name == "test" || attr_name == "bench" {
                    if self.cur().kind == "LPAREN" {
                        return Err(format!(
                            "E0002: attribute @{} takes no arguments at {}:{}",
                            attr_name, at_span.line, at_span.col
                        ));
                    }
                    if attr_name == "test" {
                        is_test = true;
                    } else {
                        is_bench = true;
                    }
                }
                if attr_name == "derive" {
                    derive_span = (at_span.line, at_span.col);
                    if self.cur().kind != "LPAREN" {
                        return Err(format!(
                            "E0002: attribute @derive expects a parenthesized list, e.g. @derive(Debug, Clone), at {}:{}",
                            at_span.line, at_span.col
                        ));
                    }
                    self.advance(); // consume '('
                    loop {
                        if self.cur().kind != "IDENT" {
                            return Err(format!(
                                "E0002: attribute @derive expects derive names ({}), at {}:{}",
                                KNOWN_DERIVES.join(", "),
                                at_span.line, at_span.col
                            ));
                        }
                        let dname = self.advance().value.clone();
                        if !KNOWN_DERIVES.contains(&dname.as_str()) {
                            return Err(format!(
                                "E0101: unknown derive '{}' in @derive (known: {}) at {}:{}",
                                dname,
                                KNOWN_DERIVES.join(", "),
                                at_span.line, at_span.col
                            ));
                        }
                        if !derives.contains(&dname) {
                            derives.push(dname);
                        }
                        if self.eat("COMMA") {
                            if self.cur().kind == "RPAREN" {
                                break;
                            }
                            continue;
                        }
                        break;
                    }
                    if self.cur().kind != "RPAREN" {
                        return Err(format!(
                            "E0002: attribute @derive expects ')' after derive list at {}:{}",
                            at_span.line, at_span.col
                        ));
                    }
                    self.advance(); // consume ')'
                }
                if attr_name == "prop" {
                    // @prop or @prop(<iters>); iters clamp to 1..=10000 like Python.
                    let mut iters = 50usize;
                    if self.cur().kind == "LPAREN" {
                        self.advance(); // consume '('
                        if self.cur().kind != "INT" {
                            return Err(format!(
                                "E0002: attribute @prop expects an integer iteration count, e.g. @prop(50), at {}:{}",
                                at_span.line, at_span.col
                            ));
                        }
                        let raw = self.advance().value.clone();
                        iters = raw
                            .replace('_', "")
                            .parse::<usize>()
                            .map(|n| n.clamp(1, 10000))
                            .map_err(|_| format!(
                                "E0002: attribute @prop iteration count '{}' is not a valid integer at {}:{}",
                                raw, at_span.line, at_span.col
                            ))?;
                        if self.cur().kind != "RPAREN" {
                            return Err(format!(
                                "E0002: attribute @prop takes a single integer argument at {}:{}",
                                at_span.line, at_span.col
                            ));
                        }
                        self.advance(); // consume ')'
                    }
                    prop_iters = Some(iters);
                }
                if (attr_name == "pre" || attr_name == "post") && self.cur().kind != "LPAREN" {
                    return Err(format!(
                        "E0002: attribute @{} requires a parenthesized condition at {}:{}",
                        attr_name, at_span.line, at_span.col
                    ));
                }
                if self.cur().kind == "LPAREN" {
                    if attr_name == "pre" || attr_name == "post" {
                        self.advance(); // consume '('
                        let cond_expr = self.parse_expr()?;
                        if attr_name == "pre" {
                            pre_conds.push((cond_expr, at_span.line, at_span.col));
                        } else {
                            post_conds.push((cond_expr, at_span.line, at_span.col));
                        }
                        // Sync to matching RPAREN
                        let mut d = 1usize;
                        while d > 0 && self.cur().kind != "EOF" {
                            if self.cur().kind == "LPAREN" { d += 1; }
                            else if self.cur().kind == "RPAREN" {
                                self.advance();
                                break;
                            }
                            self.advance();
                        }
                    }
                }
            }
            if self.cur().kind == "EOF" { break; }

            let is_pub = self.eat("PUB");
            if (has_diff || is_test || is_bench || prop_iters.is_some() || !effects.is_empty() || !pre_conds.is_empty() || !post_conds.is_empty())
                && self.cur().kind != "FN"
                && self.cur().kind != "ASYNC"
            {
                return Err(format!(
                    "E0002: @pre/@post/@diff/@test/@prop/@bench/@fs/@net/@proc/@env/@unsafe are only valid on fn declarations at {}:{}",
                    self.cur().span.line, self.cur().span.col
                ));
            }
            if !derives.is_empty() && self.cur().kind != "STRUCT" {
                return Err(format!(
                    "E0002: @derive is only valid on struct declarations at {}:{}",
                    derive_span.0, derive_span.1
                ));
            }
            match self.cur().kind.as_str() {
                "USE" => {
                    self.advance();
                    let mut path = Vec::new();
                    if self.cur().kind == "IDENT" || self.cur().kind == "ASYNC" {
                        path.push(self.advance().value.clone());
                    }
                    while self.eat("COLONCOLON") {
                        if self.cur().kind == "IDENT" || self.cur().kind == "ASYNC" {
                            path.push(self.advance().value.clone());
                        }
                    }
                    self.eat("SEMI");
                    uses.push(UseDecl { path });
                }
                "STRUCT" => {
                    let mut st = self.parse_struct(is_pub)?;
                    if !derives.is_empty() {
                        st.derives = derives.clone();
                        let methods = expand_derives(&st, derive_span.0, derive_span.1);
                        if !methods.is_empty() {
                            generated_impls.push(impls.len());
                            impls.push(ImplDecl {
                                target: st.name.clone(),
                                trait_name: None,
                                line: derive_span.0,
                                col: derive_span.1,
                                methods,
                            });
                        }
                    }
                    structs.push(st);
                }
                "ENUM" => {
                    enums.push(self.parse_enum(is_pub)?);
                }
                "TRAIT" => {
                    traits.push(self.parse_trait(is_pub)?);
                }
                "CONST" => {
                    consts.push(self.parse_const(is_pub)?);
                }
                "IMPL" => {
                    if is_pub {
                        return Err(format!(
                            "E0002: `pub impl` is not allowed at {}:{}",
                            self.cur().span.line, self.cur().span.col
                        ));
                    }
                    impls.push(self.parse_impl()?);
                }
                "ASYNC" | "FN" => {
                    let mut f = self.parse_fn(is_pub)?;
                    f.is_diff = has_diff;
                    f.is_test = is_test;
                    f.is_bench = is_bench;
                    f.prop_iters = prop_iters;
                    f.effects = effects;
                    f.pre_conds = pre_conds;
                    f.post_conds = post_conds;
                    validate_test_prop_fn(&f)?;
                    functions.push(f);
                }
                "EXTERN" => {
                    self.advance();
                    self.eat("STRING");
                    if self.cur().kind == "FN" {
                        let mut f = self.parse_fn(is_pub)?;
                        f.effects = effects.clone();
                        if !f.body.is_empty() {
                            functions.push(f);
                        } else {
                            extern_fns.push(f);
                        }
                    } else if self.eat("LBRACE") {
                        while self.cur().kind != "RBRACE" && self.cur().kind != "EOF" {
                            if self.cur().kind == "FN" {
                                let ef = self.parse_fn(false)?;
                                extern_fns.push(ef);
                            } else {
                                self.advance();
                            }
                        }
                        self.eat("RBRACE");
                    }
                }
                _ => {
                    return Err(format!(
                        "E0002: Unexpected top-level token {} ('{}') at {}:{}",
                        self.cur().kind, self.cur().value, self.cur().span.line, self.cur().span.col
                    ));
                }
            }
        }

        // A user-written impl method wins over a @derive-generated one
        // with the same target+name (Python would emit both and collide).
        if !generated_impls.is_empty() {
            let user_methods: HashSet<(String, String)> = impls
                .iter()
                .enumerate()
                .filter(|(i, _)| !generated_impls.contains(i))
                .flat_map(|(_, imp)| {
                    imp.methods
                        .iter()
                        .map(move |m| (imp.target.clone(), m.name.clone()))
                })
                .collect();
            for &gi in &generated_impls {
                let target = impls[gi].target.clone();
                impls[gi]
                    .methods
                    .retain(|m| !user_methods.contains(&(target.clone(), m.name.clone())));
            }
            impls.retain(|imp| !imp.methods.is_empty());
        }

        let mut stmt_count = 0usize;
        let mut expr_count = 0usize;
        for f in &functions {
            let (s, e) = count_stmts(&f.body);
            stmt_count += s;
            expr_count += e;
        }
        for imp in &impls {
            for m in &imp.methods {
                let (s, e) = count_stmts(&m.body);
                stmt_count += s;
                expr_count += e;
            }
        }

        Ok(ProgramSummary {
            uses,
            structs,
            enums,
            traits,
            consts,
            impls,
            functions,
            extern_fns,
            token_count: self.tokens.len(),
            stmt_count,
            expr_count,
        })
    }

    fn parse_struct(&mut self, is_pub: bool) -> Result<StructDecl, String> {
        self.expect("STRUCT")?;
        let name = self.expect("IDENT")?.value;
        let type_params = self.parse_generics();
        let mut fields = Vec::new();
        self.expect("LBRACE")?;
        while self.cur().kind != "RBRACE" && self.cur().kind != "EOF" {
            while self.cur().kind == "DOC_COMMENT" { self.advance(); }
            self.eat("PUB");
            if self.cur().kind == "RBRACE" { break; }
            let fname = self.expect("IDENT")?.value;
            self.expect("COLON")?;
            let fty = self.parse_type_str();
            fields.push((fname, fty));
            self.eat("COMMA");
        }
        self.expect("RBRACE")?;
        Ok(StructDecl { name, is_pub, type_params, fields, derives: Vec::new() })
    }

    fn parse_int_literal(raw: &str) -> Option<i64> {
    let r = raw.replace('_', "");
    if let Some(h) = r.strip_prefix("0x").or_else(|| r.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).ok()
    } else if let Some(b) = r.strip_prefix("0b").or_else(|| r.strip_prefix("0B")) {
        i64::from_str_radix(b, 2).ok()
    } else if let Some(o) = r.strip_prefix("0o").or_else(|| r.strip_prefix("0O")) {
        i64::from_str_radix(o, 8).ok()
    } else {
        r.parse::<i64>().ok()
    }
}

fn parse_enum(&mut self, is_pub: bool) -> Result<EnumDecl, String> {
        self.expect("ENUM")?;
        let name = self.expect("IDENT")?.value;
        let type_params = self.parse_generics();
        let mut variants = Vec::new();
        self.expect("LBRACE")?;
        while self.cur().kind != "RBRACE" && self.cur().kind != "EOF" {
            while self.cur().kind == "DOC_COMMENT" { self.advance(); }
            if self.cur().kind == "RBRACE" { break; }
            let vname = self.expect("IDENT")?.value;
            let mut payload_types = Vec::new();
            if self.eat("LPAREN") {
                while self.cur().kind != "RPAREN" && self.cur().kind != "EOF" {
                    payload_types.push(self.parse_type_str());
                    if !self.eat("COMMA") { break; }
                }
                self.expect("RPAREN")?;
            }
            let mut value = None;
            if payload_types.is_empty() && self.eat("EQ") {
                let neg = self.eat("MINUS");
                let tok = self.expect("INT")?;
                let v: i64 = Self::parse_int_literal(&tok.value).unwrap_or(0);
                value = Some(if neg { -v } else { v });
            }
            variants.push(EnumVariant { name: vname, payload_types, value });
            self.eat("COMMA");
        }
        self.expect("RBRACE")?;
        Ok(EnumDecl { name, is_pub, type_params, variants })
    }

    fn parse_trait(&mut self, is_pub: bool) -> Result<TraitDecl, String> {
        self.expect("TRAIT")?;
        let name = self.expect("IDENT")?.value;
        let type_params = self.parse_generics();
        let mut method_names = Vec::new();
        let mut methods = Vec::new();
        self.expect("LBRACE")?;
        while self.cur().kind != "RBRACE" && self.cur().kind != "EOF" {
            while self.cur().kind == "DOC_COMMENT" { self.advance(); }
            let mut effects: Vec<String> = Vec::new();
            while self.cur().kind == "AT" {
                let at_span = self.cur().span.clone();
                self.advance();
                let attr_name = if self.cur().kind == "IDENT" {
                    self.advance().value.clone()
                } else {
                    String::new()
                };
                self.check_attribute(&attr_name, at_span.line, at_span.col, true)?;
                if self.cur().kind == "LPAREN" {
                    return Err(format!(
                        "E0002: attribute @{} takes no arguments at {}:{}",
                        attr_name, at_span.line, at_span.col
                    ));
                }
                if !effects.contains(&attr_name) {
                    effects.push(attr_name);
                }
            }
            if self.cur().kind == "RBRACE" { break; }
            let mut m = self.parse_fn(false)?;
            m.effects = effects;
            method_names.push(m.name.clone());
            methods.push(m);
        }
        self.expect("RBRACE")?;
        Ok(TraitDecl { name, is_pub, type_params, method_names, methods })
    }

    fn parse_const(&mut self, is_pub: bool) -> Result<ConstDecl, String> {
        self.expect("CONST")?;
        let name = self.expect("IDENT")?.value;
        let ty = if self.eat("COLON") { self.parse_type_str() } else { String::new() };
        self.expect("EQ")?;
        let value = self.parse_expr()?;
        self.eat("SEMI");
        Ok(ConstDecl { name, is_pub, ty, value })
    }

    fn parse_impl(&mut self) -> Result<ImplDecl, String> {
        let itok = self.expect("IMPL")?;
        let iline = itok.span.line;
        let icol = itok.span.col;
        self.parse_generics_skip();
        let first = self.expect("IDENT")?.value;
        self.parse_generics_skip();
        let (trait_name, target) = if self.eat("FOR") {
            let t = self.expect("IDENT")?.value;
            self.parse_generics_skip();
            (Some(first), t)
        } else {
            (None, first)
        };
        let mut methods = Vec::new();
        self.expect("LBRACE")?;
        while self.cur().kind != "RBRACE" && self.cur().kind != "EOF" {
            while self.cur().kind == "DOC_COMMENT" { self.advance(); }
            let mut effects: Vec<String> = Vec::new();
            while self.cur().kind == "AT" {
                let at_span = self.cur().span.clone();
                self.advance();
                let attr_name = if self.cur().kind == "IDENT" {
                    self.advance().value.clone()
                } else {
                    String::new()
                };
                self.check_attribute(&attr_name, at_span.line, at_span.col, true)?;
                if matches!(attr_name.as_str(), "fs" | "net" | "proc" | "env" | "unsafe") {
                    if self.cur().kind == "LPAREN" {
                        return Err(format!(
                            "E0002: attribute @{} takes no arguments at {}:{}",
                            attr_name, at_span.line, at_span.col
                        ));
                    }
                    if !effects.contains(&attr_name) {
                        effects.push(attr_name.clone());
                    }
                    continue;
                }
                if self.cur().kind == "LPAREN" {
                    self.advance();
                    let mut d = 1usize;
                    while d > 0 && self.cur().kind != "EOF" {
                        if self.cur().kind == "LPAREN" { d += 1; }
                        else if self.cur().kind == "RPAREN" { d -= 1; }
                        self.advance();
                    }
                }
            }
            if self.cur().kind == "RBRACE" { break; }
            let mp = self.eat("PUB");
            let mut m = self.parse_fn(mp)?;
            m.effects = effects;
            methods.push(m);
        }
        self.expect("RBRACE")?;
        Ok(ImplDecl { target, trait_name, line: iline, col: icol, methods })
    }

    fn parse_fn(&mut self, is_pub: bool) -> Result<FnDecl, String> {
        let is_async = self.eat("ASYNC");
        self.expect("FN")?;
        let name_tok = self.expect("IDENT")?;
        let name = name_tok.value;
        let line = name_tok.span.line;
        let col = name_tok.span.col;
        let type_params = self.parse_generics();
        let mut params = Vec::new();
        let mut param_types = Vec::new();
        self.expect("LPAREN")?;
        while self.cur().kind != "RPAREN" && self.cur().kind != "EOF" {
            if self.cur().kind == "AMP" {
                self.advance();
                let self_is_mut = self.eat("MUT");
                if self.cur().kind == "IDENT" && self.cur().value == "self" {
                    params.push("self".to_string());
                    param_types.push(("self".to_string(), if self_is_mut { "&mut Self" } else { "&Self" }.to_string()));
                    self.advance();
                }
            } else {
                let p_is_mut = self.eat("MUT");
                let pname = self.expect("IDENT")?.value;
                let mut pty = if self.eat("COLON") {
                    self.parse_type_str()
                } else {
                    String::new()
                };
                if p_is_mut && !pty.starts_with("mut ") {
                    pty = format!("mut {}", pty);
                }
                params.push(pname.clone());
                param_types.push((pname, pty));
            }
            if !self.eat("COMMA") { break; }
        }
        self.expect("RPAREN")?;
        let return_type = if self.eat("ARROW") {
            self.parse_type_str()
        } else {
            "void".to_string()
        };
        let body = if self.cur().kind == "LBRACE" {
            self.parse_block()?
        } else if self.eat("EQ") {
            let eline = self.cur().span.line;
            let ecol = self.cur().span.col;
            let expr = self.parse_expr()?;
            self.eat("SEMI");
            vec![Stmt::Return { value: Some(expr), line: eline, col: ecol }]
        } else {
            self.eat("SEMI");
            Vec::new()
        };
        Ok(FnDecl { name, is_pub, is_async, is_diff: false, is_test: false, is_bench: false, prop_iters: None, effects: Vec::new(), line, col, type_params, params, param_types, return_type, pre_conds: Vec::new(), post_conds: Vec::new(), body })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        self.enter_parse()?;
        let res = (|| {
            self.expect("LBRACE")?;
            let mut stmts = Vec::new();
            while self.cur().kind != "RBRACE" && self.cur().kind != "EOF" {
                stmts.push(self.parse_stmt()?);
            }
            self.expect("RBRACE")?;
            Ok(stmts)
        })();
        self.leave_parse();
        res
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        self.enter_parse()?;
        let res = self.parse_stmt_inner();
        self.leave_parse();
        res
    }

    fn parse_stmt_inner(&mut self) -> Result<Stmt, String> {
        match self.cur().kind.as_str() {
            "LET" => {
                let ltok = self.advance().clone();
                let is_mut = self.eat("MUT");
                let name = if self.cur().kind == "LPAREN" {
                    // Tuple destructuring: let (a, b) = ...
                    // Binding names reach C codegen verbatim, so each
                    // must be a plain IDENT token — never arbitrary
                    // token text (C injection via crafted bindings).
                    self.advance();
                    let mut names = Vec::new();
                    while self.cur().kind != "RPAREN" {
                        names.push(self.expect("IDENT")?.value);
                        if !self.eat("COMMA") {
                            break;
                        }
                    }
                    self.expect("RPAREN")?;
                    format!("({})", names.join(","))
                } else {
                    self.expect("IDENT")?.value
                };
                let ty = if self.eat("COLON") {
                    Some(self.parse_type_str())
                } else {
                    None
                };
                self.expect("EQ")?;
                let value = self.parse_expr()?;
                self.eat("SEMI");
                Ok(Stmt::Let { name, is_mut, ty, value, line: ltok.span.line, col: ltok.span.col })
            }
            "RETURN" => {
                let rtok = self.advance().clone();
                let value = if self.cur().kind == "SEMI" || self.cur().kind == "RBRACE" {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                self.eat("SEMI");
                Ok(Stmt::Return { value, line: rtok.span.line, col: rtok.span.col })
            }
            "IF" => {
                self.advance();
                let cond = self.parse_expr()?;
                let then_body = self.parse_block()?;
                let else_body = if self.eat("ELSE") {
                    if self.cur().kind == "IF" {
                        vec![self.parse_stmt()?]
                    } else {
                        self.parse_block()?
                    }
                } else {
                    Vec::new()
                };
                Ok(Stmt::If { cond, then_body, else_body })
            }
            "WHILE" => {
                self.advance();
                let cond = self.parse_expr()?;
                let body = self.parse_block()?;
                Ok(Stmt::While { cond, body })
            }
            "LOOP" => {
                self.advance();
                let body = self.parse_block()?;
                Ok(Stmt::Loop { body })
            }
            "FOR" => {
                let ftok = self.advance().clone();
                // `for x in ...` or `for (k, v) in ...`
                let mut vars = Vec::new();
                if self.eat("LPAREN") {
                    loop {
                        vars.push(self.expect("IDENT")?.value);
                        if !self.eat("COMMA") { break; }
                    }
                    self.expect("RPAREN")?;
                } else {
                    vars.push(self.expect("IDENT")?.value);
                }
                self.expect("IN")?;
                let start = self.parse_expr()?;
                if self.cur().kind == "DOTDOTEQ" || self.cur().kind == "DOTDOT" {
                    if vars.len() != 1 {
                        return Err(format!("E0002: range for takes one variable at {}:{}", ftok.span.line, ftok.span.col));
                    }
                    let inclusive = self.eat("DOTDOTEQ");
                    if !inclusive { self.expect("DOTDOT")?; }
                    let end = self.parse_expr()?;
                    let body = self.parse_block()?;
                    Ok(Stmt::For { var: vars.into_iter().next().unwrap(), start, end, inclusive, body })
                } else {
                    let body = self.parse_block()?;
                    Ok(Stmt::ForEach { vars, iter: start, body, line: ftok.span.line, col: ftok.span.col })
                }
            }
            "SPAWN" => {
                self.advance();
                let body = self.parse_block()?;
                Ok(Stmt::Spawn { body })
            }
            "BREAK" => {
                self.advance();
                self.eat("SEMI");
                Ok(Stmt::Break)
            }
            "CONTINUE" => {
                self.advance();
                self.eat("SEMI");
                Ok(Stmt::Continue)
            }
            _ => {
                let expr = self.parse_expr()?;
                let op_kind = self.cur().kind.as_str();
                if matches!(op_kind, "EQ" | "PLUSEQ" | "MINUSEQ" | "STAREQ" | "SLASHEQ" | "PERCENTEQ" | "PIPEEQ" | "AMPEQ" | "CARETEQ" | "SHLEQ" | "SHREQ") {
                    let op_tok = self.advance().clone();
                    let op = op_tok.value;
                    let val = self.parse_expr()?;
                    self.eat("SEMI");
                    let mut cur_lv = &expr;
                    let target = loop {
                        match cur_lv {
                            Expr::Ident(n) => break n.clone(),
                            Expr::Field { object, .. } => cur_lv = object.as_ref(),
                            Expr::Index { object, .. } => cur_lv = object.as_ref(),
                            _ => break "<lvalue>".to_string(),
                        }
                    };
                    return Ok(Stmt::Assign { target, target_expr: expr, op, value: val, line: op_tok.span.line, col: op_tok.span.col });
                }
                self.eat("SEMI");
                Ok(Stmt::Expr(expr))
            }
        }
    }

    fn precedence(kind: &str) -> i32 {
        match kind {
            "OROR" => 1,
            "ANDAND" => 2,
            "PIPE" => 3,
            "CARET" => 4,
            "AMP" => 5,
            "EQEQ" | "NEQ" => 6,
            "LT" | "LE" | "GT" | "GE" => 7,
            "SHL" | "SHR" => 8,
            "PLUS" | "MINUS" => 9,
            "STAR" | "SLASH" | "PERCENT" | "AT" => 10,
            _ => 0,
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.enter_expr()?;
        let res = self.parse_binary(1);
        self.leave_expr();
        res
    }

    fn parse_binary(&mut self, min_prec: i32) -> Result<Expr, String> {
        let mut left = self.parse_unary()?;
        loop {
            if self.cur().kind == "AS" {
                self.advance();
                let ty = self.parse_type_str();
                left = Expr::Cast { expr: Box::new(left), ty };
                continue;
            }
            let prec = Self::precedence(&self.cur().kind);
            if prec < min_prec {
                break;
            }
            let op = self.advance().value.clone();
            let right = self.parse_binary(prec + 1)?;
            left = Expr::Binary { op, left: Box::new(left), right: Box::new(right) };
        }
        Ok(left)
    }

    fn trunc_lit(raw: &str) -> String {
        if raw.len() <= 24 {
            return raw.to_string();
        }
        let unit = if raw.bytes().all(|b| b.is_ascii_digit() || b == b'_') { "digits" } else { "chars" };
        format!("{}...{} ({} {})", &raw[..12], &raw[raw.len() - 4..], raw.len(), unit)
    }

    fn validate_i64_literal(raw: &str, negated: bool, _line: usize, _col: usize) -> Result<(), String> {
        let cleaned: String = raw.chars().filter(|&c| c != '_').collect();
        let parsed = if let Some(hex) = cleaned.strip_prefix("0x").or_else(|| cleaned.strip_prefix("0X")) {
            u128::from_str_radix(hex, 16)
        } else if let Some(bin) = cleaned.strip_prefix("0b").or_else(|| cleaned.strip_prefix("0B")) {
            u128::from_str_radix(bin, 2)
        } else if let Some(oct) = cleaned.strip_prefix("0o").or_else(|| cleaned.strip_prefix("0O")) {
            u128::from_str_radix(oct, 8)
        } else {
            u128::from_str_radix(&cleaned, 10)
        };
        let limit: u128 = if negated { 9223372036854775808u128 } else { 9223372036854775807u128 };
        match parsed {
            Ok(v) if v <= limit => Ok(()),
            _ => {
                let sign = if negated { "-" } else { "" };
                Err(format!("E0002: i64 overflow {}{}", sign, Self::trunc_lit(raw)))
            }
        }
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.cur().kind == "MINUS" && self.peek(1).kind == "INT" {
            let mtok = self.advance().clone();
            let itok = self.advance().clone();
            Self::validate_i64_literal(&itok.value, true, mtok.span.line, mtok.span.col)?;
            return Ok(Expr::Unary { op: "-".to_string(), operand: Box::new(Expr::Int(itok.value)) });
        }
        match self.cur().kind.as_str() {
            "MINUS" | "BANG" | "TILDE" | "STAR" => {
                self.enter_expr()?;
                let op = self.advance().value.clone();
                let res = self.parse_unary().map(|operand| Expr::Unary { op, operand: Box::new(operand) });
                self.leave_expr();
                res
            }
            "AMP" => {
                self.enter_expr()?;
                self.advance();
                let is_mut = self.eat("MUT");
                let op = if is_mut { "&mut" } else { "&" }.to_string();
                let res = self.parse_unary().map(|operand| Expr::Unary { op, operand: Box::new(operand) });
                self.leave_expr();
                res
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.cur().kind.as_str() {
                "LPAREN" => {
                    let call_span = self.cur().span.clone();
                    self.advance();
                    let mut args = Vec::new();
                    while self.cur().kind != "RPAREN" && self.cur().kind != "EOF" {
                        args.push(self.parse_expr()?);
                        if !self.eat("COMMA") { break; }
                    }
                    self.expect("RPAREN")?;
                    expr = Expr::Call {
                        callee: Box::new(expr),
                        args,
                        line: call_span.line,
                        col: call_span.col,
                    };
                }
                "DOT" => {
                    self.advance();
                    if self.cur().kind == "AWAIT" {
                        self.advance();
                        expr = Expr::Unary { op: "await".to_string(), operand: Box::new(expr) };
                    } else if self.cur().kind == "INT" {
                        let idx = self.advance().value.clone();
                        expr = Expr::Field { object: Box::new(expr), field: idx };
                    } else {
                        let member = self.expect("IDENT")?.value;
                        if self.cur().kind == "LPAREN" {
                            self.advance();
                            let mut args = Vec::new();
                            while self.cur().kind != "RPAREN" && self.cur().kind != "EOF" {
                                args.push(self.parse_expr()?);
                                if !self.eat("COMMA") { break; }
                            }
                            self.expect("RPAREN")?;
                            expr = Expr::MethodCall { receiver: Box::new(expr), method: member, args };
                        } else {
                            expr = Expr::Field { object: Box::new(expr), field: member };
                        }
                    }
                }
                "LBRACKET" => {
                    self.advance();
                    let idx = self.parse_expr()?;
                    self.expect("RBRACKET")?;
                    expr = Expr::Index { object: Box::new(expr), index: Box::new(idx) };
                }
                "QUESTION" => {
                    self.advance();
                    expr = Expr::Try(Box::new(expr));
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.cur().kind.as_str() {
            "INT" => {
                let tok = self.advance().clone();
                Self::validate_i64_literal(&tok.value, false, tok.span.line, tok.span.col)?;
                // Normalize 0b/0o literals to decimal so emitted ISO C11 stays strictly standard
                let norm = if let Some(bin) = tok.value.strip_prefix("0b").or_else(|| tok.value.strip_prefix("0B")) {
                    u128::from_str_radix(bin, 2).map(|v| v.to_string()).unwrap_or(tok.value)
                } else if let Some(oct) = tok.value.strip_prefix("0o").or_else(|| tok.value.strip_prefix("0O")) {
                    u128::from_str_radix(oct, 8).map(|v| v.to_string()).unwrap_or(tok.value)
                } else {
                    tok.value
                };
                Ok(Expr::Int(norm))
            }
            "CHAR" => {
                let tok = self.advance().clone();
                Ok(Expr::Int(tok.value))
            }
            "FLOAT" => Ok(Expr::Float(self.advance().value.clone())),
            "TRUE" => { self.advance(); Ok(Expr::Bool(true)) }
            "FALSE" => { self.advance(); Ok(Expr::Bool(false)) }
            "STRING" => Ok(Expr::Str(self.advance().value.clone())),
            "FSTRING" => {
                let tok = self.advance().clone();
                self.validate_fstring(&tok.value, tok.span.line, tok.span.col)?;
                Ok(Expr::FString(tok.value))
            }
            "LPAREN" => {
                self.advance();
                if self.eat("RPAREN") {
                    return Ok(Expr::TupleLit(Vec::new()));
                }
                let first = self.parse_expr()?;
                if self.eat("COMMA") {
                    let mut elems = vec![first];
                    while self.cur().kind != "RPAREN" && self.cur().kind != "EOF" {
                        elems.push(self.parse_expr()?);
                        if !self.eat("COMMA") { break; }
                    }
                    self.expect("RPAREN")?;
                    Ok(Expr::TupleLit(elems))
                } else {
                    self.expect("RPAREN")?;
                    Ok(first)
                }
            }
            "LBRACKET" => {
                self.advance();
                let mut elems = Vec::new();
                while self.cur().kind != "RBRACKET" && self.cur().kind != "EOF" {
                    elems.push(self.parse_expr()?);
                    if !self.eat("COMMA") { break; }
                }
                self.expect("RBRACKET")?;
                Ok(Expr::ArrayLit(elems))
            }
            "IF" => {
                self.advance();
                let cond = self.parse_expr()?;
                self.expect("LBRACE")?;
                let then_e = self.parse_expr()?;
                self.expect("RBRACE")?;
                self.expect("ELSE")?;
                self.expect("LBRACE")?;
                let else_e = self.parse_expr()?;
                self.expect("RBRACE")?;
                Ok(Expr::IfExpr { cond: Box::new(cond), then_e: Box::new(then_e), else_e: Box::new(else_e) })
            }
            "LAUNCH" => {
                let call_span = self.cur().span.clone();
                self.advance();
                let kernel = self.expect("IDENT")?.value;
                self.expect("LAUNCH_L")?;
                let mut cfg_args = Vec::new();
                while self.cur().kind != "LAUNCH_R" && self.cur().kind != "EOF" {
                    cfg_args.push(self.parse_expr()?);
                    if !self.eat("COMMA") { break; }
                }
                self.expect("LAUNCH_R")?;
                self.expect("LPAREN")?;
                let mut args = Vec::new();
                while self.cur().kind != "RPAREN" && self.cur().kind != "EOF" {
                    args.push(self.parse_expr()?);
                    if !self.eat("COMMA") { break; }
                }
                self.expect("RPAREN")?;
                Ok(Expr::Launch {
                    kernel,
                    cfg_args,
                    args,
                    line: call_span.line,
                    col: call_span.col,
                })
            }
            "MATCH" => {
                let mtok = self.advance().clone();
                let scrutinee = self.parse_expr()?;
                self.expect("LBRACE")?;
                let mut arms = 0usize;
                let mut arm_patterns = Vec::new();
                let mut arm_bodies = Vec::new();
                while self.cur().kind != "RBRACE" && self.cur().kind != "EOF" {
                    let mut pat_toks: Vec<Token> = Vec::new();
                    while self.cur().kind != "FATARROW" && self.cur().kind != "EOF" {
                        pat_toks.push(self.advance().clone());
                    }
                    let pat = Self::classify_match_pattern(&pat_toks);
                    self.expect("FATARROW")?;
                    let body = if self.cur().kind == "LBRACE" {
                        self.parse_block()?
                    } else {
                        vec![Stmt::Expr(self.parse_expr()?)]
                    };
                    arm_patterns.push(pat);
                    arm_bodies.push(body);
                    self.eat("COMMA");
                    arms += 1;
                }
                self.expect("RBRACE")?;
                Ok(Expr::Match {
                    scrutinee: Box::new(scrutinee),
                    arms,
                    arm_patterns,
                    arm_bodies,
                    line: mtok.span.line,
                    col: mtok.span.col,
                })
            }
            "PIPE" | "OROR" => {
                let cspan = self.cur().span.clone();
                let mut params = Vec::new();
                let mut param_types = Vec::new();
                if self.eat("OROR") {
                    // zero-arg closure
                } else {
                    self.expect("PIPE")?;
                    while self.cur().kind != "PIPE" && self.cur().kind != "EOF" {
                        let pn = self.expect("IDENT")?.value;
                        let pt = if self.eat("COLON") { self.parse_type_str() } else { String::new() };
                        params.push(pn.clone());
                        param_types.push((pn, pt));
                        if !self.eat("COMMA") { break; }
                    }
                    self.expect("PIPE")?;
                }
                let return_type = if self.eat("ARROW") { Some(self.parse_type_str()) } else { None };
                let body = if self.cur().kind == "LBRACE" {
                    self.parse_block()?
                } else {
                    vec![Stmt::Return { value: Some(self.parse_expr()?), line: cspan.line, col: cspan.col }]
                };
                Ok(Expr::Closure { params, param_types, return_type, body, line: cspan.line, col: cspan.col })
            }
            "IDENT" => {
                let name = self.advance().value.clone();
                if self.cur().kind == "COLONCOLON" {
                    let mut segs = vec![name];
                    while self.eat("COLONCOLON") {
                        if self.cur().kind == "LT" {
                            self.parse_generics_skip();
                        } else if self.cur().kind == "IDENT" {
                            segs.push(self.advance().value.clone());
                        }
                    }
                    return Ok(Expr::Path(segs));
                }
                // Struct literal: `Ident { field: expr, ... }` or uppercase shorthand `Point { x, y }`
                let is_struct_lit = self.cur().kind == "LBRACE" && (
                    (self.peek(1).kind == "IDENT" && self.peek(2).kind == "COLON")
                    || (name.chars().next().map_or(false, |c| c.is_ascii_uppercase())
                        && self.peek(1).kind == "IDENT"
                        && (self.peek(2).kind == "COMMA" || self.peek(2).kind == "RBRACE"))
                    || (name.chars().next().map_or(false, |c| c.is_ascii_uppercase())
                        && self.peek(1).kind == "RBRACE")
                );
                if is_struct_lit {
                    self.advance();
                    let mut fields = Vec::new();
                    while self.cur().kind != "RBRACE" && self.cur().kind != "EOF" {
                        let fnm = self.expect("IDENT")?.value;
                        let fv = if self.eat("COLON") {
                            self.parse_expr()?
                        } else {
                            Expr::Ident(fnm.clone())
                        };
                        fields.push((fnm, fv));
                        if !self.eat("COMMA") { break; }
                    }
                    self.expect("RBRACE")?;
                    return Ok(Expr::StructLit { name, fields });
                }
                Ok(Expr::Ident(name))
            }
            _ => Err(format!(
                "E0002: Unexpected token {} ('{}') in expression at {}:{}",
                self.cur().kind, self.cur().value, self.cur().span.line, self.cur().span.col
            )),
        }
    }

    fn classify_match_pattern(toks: &[Token]) -> MatchPattern {
        if toks.is_empty() {
            return MatchPattern { is_wildcard: true, enum_name: None, variant_name: None, bindings: Vec::new(), literal: None, nested_enum_pats: Vec::new() };
        }
        // Literal patterns: int, -int, bool, str
        if toks.len() == 1 && matches!(toks[0].kind.as_str(), "INT" | "FLOAT" | "STRING" | "STR" | "TRUE" | "FALSE") {
            let k = if toks[0].kind == "TRUE" || toks[0].kind == "FALSE" { "BOOL" } else { toks[0].kind.as_str() };
            return MatchPattern {
                is_wildcard: false,
                enum_name: None,
                variant_name: None,
                bindings: Vec::new(),
                literal: Some((k.to_string(), toks[0].value.clone())),
                nested_enum_pats: Vec::new(),
            };
        }
        if toks.len() == 2 && toks[0].kind == "MINUS" && matches!(toks[1].kind.as_str(), "INT" | "FLOAT") {
            return MatchPattern {
                is_wildcard: false,
                enum_name: None,
                variant_name: None,
                bindings: Vec::new(),
                literal: Some((toks[1].kind.clone(), format!("-{}", toks[1].value))),
                nested_enum_pats: Vec::new(),
            };
        }
        // Single `_` or single lowercase identifier (catch-all binding)
        if toks.len() == 1 && toks[0].kind == "IDENT" {
            let v = toks[0].value.as_str();
            if v == "_" {
                return MatchPattern { is_wildcard: true, enum_name: None, variant_name: None, bindings: Vec::new(), literal: None, nested_enum_pats: Vec::new() };
            }
            if v == "None" {
                return MatchPattern { is_wildcard: false, enum_name: Some("Option".to_string()), variant_name: Some("None".to_string()), bindings: Vec::new(), literal: None, nested_enum_pats: Vec::new() };
            }
            if v.chars().next().map_or(false, |c| c.is_ascii_lowercase() || c == '_') {
                return MatchPattern { is_wildcard: true, enum_name: None, variant_name: None, bindings: vec![v.to_string()], literal: None, nested_enum_pats: Vec::new() };
            }
            return MatchPattern { is_wildcard: false, enum_name: None, variant_name: Some(v.to_string()), bindings: Vec::new(), literal: None, nested_enum_pats: Vec::new() };
        }
        // Check `Enum::Variant` or `Enum::Variant(a, b)`
        let mut enum_name = None;
        let mut bindings = Vec::new();
        if toks[0].kind == "IDENT" {
            let (variant_name, mut idx) = if toks.len() >= 3 && toks[1].kind == "COLONCOLON" && toks[2].kind == "IDENT" {
                enum_name = Some(toks[0].value.clone());
                (Some(toks[2].value.clone()), 3usize)
            } else {
                let v = &toks[0].value;
                if matches!(v.as_str(), "Some" | "None") {
                    enum_name = Some("Option".to_string());
                } else if matches!(v.as_str(), "Ok" | "Err") {
                    enum_name = Some("Result".to_string());
                }
                (Some(v.clone()), 1usize)
            };
            let mut nested_enum_pats = Vec::new();
            if idx < toks.len() && toks[idx].kind == "LPAREN" {
                idx += 1;
                let mut field_idx = 0usize;
                while idx < toks.len() && toks[idx].kind != "RPAREN" {
                    if toks[idx].kind == "COMMA" {
                        idx += 1;
                        continue;
                    }
                    if toks[idx].kind == "IDENT"
                        && idx + 2 < toks.len()
                        && toks[idx + 1].kind == "COLONCOLON"
                        && toks[idx + 2].kind == "IDENT"
                    {
                        nested_enum_pats.push((field_idx, toks[idx].value.clone(), toks[idx + 2].value.clone()));
                        bindings.push("_".to_string());
                        field_idx += 1;
                        idx += 3;
                        continue;
                    }
                    if toks[idx].kind == "IDENT" {
                        bindings.push(toks[idx].value.clone());
                        field_idx += 1;
                    }
                    idx += 1;
                }
            }
            return MatchPattern { is_wildcard: false, enum_name, variant_name, bindings, literal: None, nested_enum_pats };
        }
        MatchPattern { is_wildcard: false, enum_name: None, variant_name: None, bindings: Vec::new(), literal: None, nested_enum_pats: Vec::new() }
    }
}

pub fn parse(tokens: &[Token]) -> Result<ProgramSummary, String> {
    Parser::new(tokens).parse_program()
}

/// Honesty warnings: `async fn`/`.await` are parsed but never lowered to
/// concurrency (W0602). `spawn` runs on a real thread since v2 slice 5,
/// so the old W0601 sequential-spawn warning is retired. Warnings do not
/// change exit codes and point at the enclosing fn.
pub fn concurrency_warnings(prog: &ProgramSummary) -> Vec<Diag> {
    fn walk_expr(e: &Expr, f: &FnDecl, out: &mut Vec<Diag>) {
        match e {
            Expr::Unary { op, operand } => {
                if op == "await" {
                    out.push(Diag {
                        code: "W0602",
                        line: f.line,
                        col: f.col,
                        msg: format!(
                            ".await in fn {} is a no-op: async is not implemented in ailc-rs, expression evaluates synchronously",
                            f.name
                        ),
                        fix: "remove .await or wait for async support".to_string(),
                    });
                }
                walk_expr(operand, f, out);
            }
            Expr::Binary { left, right, .. } => {
                walk_expr(left, f, out);
                walk_expr(right, f, out);
            }
            Expr::Call { callee, args, .. } => {
                walk_expr(callee, f, out);
                for a in args { walk_expr(a, f, out); }
            }
            Expr::Launch { cfg_args, args, .. } => {
                for a in cfg_args.iter().chain(args.iter()) { walk_expr(a, f, out); }
            }
            Expr::MethodCall { receiver, args, .. } => {
                walk_expr(receiver, f, out);
                for a in args { walk_expr(a, f, out); }
            }
            Expr::Field { object, .. } => walk_expr(object, f, out),
            Expr::Index { object, index } => {
                walk_expr(object, f, out);
                walk_expr(index, f, out);
            }
            Expr::StructLit { fields, .. } => {
                for (_, v) in fields { walk_expr(v, f, out); }
            }
            Expr::ArrayLit(items) | Expr::TupleLit(items) => {
                for i in items { walk_expr(i, f, out); }
            }
            Expr::Try(inner) => walk_expr(inner, f, out),
            Expr::IfExpr { cond, then_e, else_e } => {
                walk_expr(cond, f, out);
                walk_expr(then_e, f, out);
                walk_expr(else_e, f, out);
            }
            Expr::Match { scrutinee, arm_bodies, .. } => {
                walk_expr(scrutinee, f, out);
                for b in arm_bodies { walk_stmts(b, f, out); }
            }
            Expr::Closure { body, .. } => walk_stmts(body, f, out),
            _ => {}
        }
    }
    fn walk_stmts(stmts: &[Stmt], f: &FnDecl, out: &mut Vec<Diag>) {
        for s in stmts {
            match s {
                // spawn runs on a real thread via task groups (v2 slice 5);
                // only async/await still warn (W0602).
                Stmt::Spawn { body } => walk_stmts(body, f, out),
                Stmt::Let { value, .. } => walk_expr(value, f, out),
                Stmt::Assign { target_expr, value, .. } => {
                    walk_expr(target_expr, f, out);
                    walk_expr(value, f, out);
                }
                Stmt::Return { value, .. } => {
                    if let Some(v) = value { walk_expr(v, f, out); }
                }
                Stmt::If { cond, then_body, else_body } => {
                    walk_expr(cond, f, out);
                    walk_stmts(then_body, f, out);
                    walk_stmts(else_body, f, out);
                }
                Stmt::While { cond, body } => {
                    walk_expr(cond, f, out);
                    walk_stmts(body, f, out);
                }
                Stmt::For { start, end, body, .. } => {
                    walk_expr(start, f, out);
                    walk_expr(end, f, out);
                    walk_stmts(body, f, out);
                }
                Stmt::ForEach { iter, body, .. } => {
                    walk_expr(iter, f, out);
                    walk_stmts(body, f, out);
                }
                Stmt::Loop { body } => walk_stmts(body, f, out),
                Stmt::Expr(e) => walk_expr(e, f, out),
                Stmt::Break | Stmt::Continue => {}
            }
        }
    }
    fn walk_fn(f: &FnDecl, out: &mut Vec<Diag>) {
        if f.is_async {
            out.push(Diag {
                code: "W0602",
                line: f.line,
                col: f.col,
                msg: format!(
                    "async fn {} runs synchronously: async is not implemented in ailc-rs",
                    f.name
                ),
                fix: "remove async or wait for async support".to_string(),
            });
        }
        walk_stmts(&f.body, f, out);
    }
    let mut out = Vec::new();
    for f in &prog.functions { walk_fn(f, &mut out); }
    for imp in &prog.impls {
        for m in &imp.methods { walk_fn(m, &mut out); }
    }
    for t in &prog.traits {
        for m in &t.methods { walk_fn(m, &mut out); }
    }
    out
}

// ---------------------------------------------------------------------------
// Stage 3: Symbol & Arity Static Checker (`E0201`, `E0202`, `E0203`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Arity {
    Exact(usize),
    Range(usize, usize),
}

impl Arity {
    fn matches(&self, n: usize) -> bool {
        match *self {
            Arity::Exact(e) => n == e,
            Arity::Range(lo, hi) => n >= lo && n <= hi,
        }
    }

    fn describe(&self) -> String {
        match *self {
            Arity::Exact(e) => format!("{}", e),
            Arity::Range(lo, hi) => format!("{}..{}", lo, hi),
        }
    }
}

fn builtin_arities() -> HashMap<String, Arity> {
    let exact: &[(&str, usize)] = &[
        ("abs", 1), ("ad_add", 3), ("ad_add_bias", 3), ("ad_backward", 2),
        ("ad_grad", 2), ("ad_matmul", 3), ("ad_mse", 3), ("ad_mul", 3),
        ("ad_relu", 2), ("ad_scalar", 2), ("ad_sgd_step", 3), ("ad_sigmoid", 2),
        ("ad_sub", 3), ("ad_sum", 2), ("ad_tanh", 2), ("ad_value", 2),
        ("ad_var", 3), ("ad_zero_grad", 1), ("ad_tape_new", 0), ("ad_tape_free", 1), ("ad_tape_reset", 1),
        ("alloc_count", 0), ("alloc_count_reset", 0), ("alloc_live_count", 0), ("alloc_live_reset", 0),
        ("arena_alloc", 2), ("arena_free", 1), ("arena_new", 1), ("arena_reset", 1),
        ("argc", 0), ("argv", 1), ("assert_eq", 2), ("assert_near", 3),
        ("bench_actor_msgs", 1), ("bench_channel_ops", 1),
        ("block_dim_x", 0), ("block_idx_x", 0),
        ("channel_i64_close", 1), ("channel_i64_free", 1), ("channel_i64_new", 1),
        ("channel_i64_recv", 1), ("channel_i64_send", 2),
        ("clamp", 3), ("cos", 1), ("count_lines", 1), ("count_words", 1),
        ("elementwise_fma_bench_f32", 1), ("exp", 1), ("fabs", 1), ("fft_1d_bench", 1),
        ("fs_read", 1), ("fs_write", 2),
        ("gguf_save_header", 3), ("gguf_verify_magic", 1),
        ("grad_scalar", 2), ("hessian_scalar", 2), ("http_serve", 3),
        ("json_count_objects", 2), ("jvp_scalar", 3), ("log", 1),
        ("lora_forward", 5), ("max", 2), ("min", 2), ("moe_top1_forward", 4),
        ("mutex_i64_add", 2), ("mutex_i64_free", 1), ("mutex_i64_get", 1), ("mutex_i64_new", 1),
        ("now_ms", 0), ("now_ns", 0), ("panic", 1), ("parallel_map_reduce_f64", 1),
        ("peak_rss_kb", 0), ("pow", 2), ("py_eval_f64", 1), ("py_exec", 1),
        ("safetensors_load", 1), ("safetensors_load_named", 2), ("safetensors_save", 3),
        ("scaled_dot_product_attention", 3), ("sin", 1), ("sqrt", 1),
        ("str_byte_at", 2), ("str_concat", 2), ("str_eq", 2), ("str_find", 2),
        ("str_hash", 1), ("str_is_i64", 1), ("str_len", 1), ("str_parse_i64", 1),
        ("str_slice", 3), ("str_split_lines", 1), ("str_starts_with", 2),
        ("tanh", 1), ("tape_free", 1), ("tape_new", 0), ("tape_reset", 1),
        ("tensor_add", 2), ("tensor_clone", 1), ("tensor_f32_free", 1),
        ("tensor_f32_matmul", 2), ("tensor_f32_randn", 3), ("tensor_f32_sum", 1),
        ("tensor_fill", 3), ("tensor_fma", 3), ("tensor_fma_relu", 3),
        ("tensor_free", 1), ("tensor_get", 3), ("tensor_matmul", 2),
        ("tensor_mean", 1), ("tensor_mul", 2), ("tensor_ones", 2),
        ("tensor_print", 1), ("tensor_randn", 3), ("tensor_relu", 1),
        ("tensor_set", 4), ("tensor_sigmoid", 1), ("tensor_sub", 2),
        ("tensor_sum", 1), ("tensor_tanh", 1), ("tensor_transpose", 1),
        ("tensor_zeros", 2), ("thread_idx_x", 0),
        ("vec_f64_clear", 1), ("vec_f64_free", 1), ("vec_f64_get", 2),
        ("vec_f64_len", 1), ("vec_f64_new", 0), ("vec_f64_pop", 1), ("vec_f64_push", 2),
        ("vec_f64_set", 3),
        ("vec_filter", 2), ("vec_fold", 3),
        ("vec_i64_clear", 1), ("vec_i64_clone", 1), ("vec_i64_free", 1), ("vec_i64_get", 2),
        ("vec_i64_len", 1), ("vec_i64_new", 0), ("vec_i64_pop", 1),
        ("vec_i64_push", 2), ("vec_i64_set", 3),
        ("vec_map", 2), ("vec_max", 1), ("vec_min", 1), ("vec_sum", 1),
        ("wrapping_add", 2), ("wrapping_sub", 2), ("wrapping_mul", 2),
        ("wrapping_shl", 2), ("wrapping_shr", 2),
        ("vec_str_clear", 1), ("vec_str_clone", 1), ("vec_str_free", 1), ("vec_str_get", 2),
        ("vec_str_len", 1), ("vec_str_new", 0), ("vec_str_pop", 1), ("vec_str_push", 2), ("vec_str_set", 3),
        ("map_i64_clear", 1), ("map_i64_clone", 1), ("map_i64_del", 2), ("map_i64_free", 1),
        ("map_i64_get", 2), ("map_i64_has", 2), ("map_i64_keys", 1), ("map_i64_len", 1),
        ("map_i64_new", 0), ("map_i64_set", 3),
        ("string_new", 1), ("string_from", 1), ("string_len", 1), ("string_is_empty", 1),
        ("string_push_str", 2), ("string_as_str", 1), ("string_clone", 1), ("string_clear", 1),
        ("string_eq", 2), ("string_free", 1),
        ("fs_read_to_string", 1), ("fs_write_string", 2), ("fs_exists", 1), ("fs_remove", 1), ("fs_list_dir", 1),
        ("fs_try_read_to_string", 1), ("fs_try_write_string", 2), ("fs_try_remove", 1), ("fs_try_list_dir", 1),
        ("fs_last_error", 0),
        ("env_args", 0), ("env_get", 1), ("env_has", 1), ("env_cwd", 0),
        ("proc_exit", 1), ("proc_run", 1), ("proc_exec", 2),
        ("rand_next", 1), ("rand_below", 2), ("rand_range", 3), ("rand_f64", 1), ("rand_bool", 1),
        ("hex_encode", 1), ("hex_decode", 1), ("hex_is_valid", 1),
        ("base64_encode", 1), ("base64_decode", 1), ("base64_is_valid", 1),
        ("time_monotonic_ms", 0), ("time_unix_ms", 0), ("time_sleep_ms", 1),
        ("json_is_valid", 1), ("json_escape", 1), ("json_has_key", 2), ("json_get_str", 2), ("json_get_i64", 2), ("json_get_f64", 2), ("json_get_bool", 2),
        ("net_tcp_listen", 2), ("net_tcp_local_port", 1), ("net_tcp_accept", 2), ("net_tcp_connect", 3), ("net_tcp_send", 2), ("net_tcp_recv", 3), ("net_tcp_close", 1),
        // Built-in Option/Result constructors
        ("Some", 1), ("Ok", 1), ("Err", 1),
        ("Option::Some", 1), ("Result::Ok", 1), ("Result::Err", 1),
    ];
    let mut m = HashMap::with_capacity(exact.len() + 8);
    for &(name, arity) in exact {
        m.insert(name.to_string(), Arity::Exact(arity));
    }
    m.insert("print".to_string(), Arity::Range(1, 32));
    m.insert("println".to_string(), Arity::Range(0, 32));
    m.insert("assert".to_string(), Arity::Range(1, 2));
    m
}

/// Sorted builtin names (for LSP completion / agent tooling).
pub fn builtin_names() -> Vec<String> {
    let mut names: Vec<String> = builtin_arities().into_keys().collect();
    names.sort();
    names
}

struct SymbolChecker<'a> {
    symbols: &'a HashMap<String, Arity>,
    scopes: Vec<HashSet<String>>,
    diags: Vec<Diag>,
}

impl<'a> SymbolChecker<'a> {
    fn new(symbols: &'a HashMap<String, Arity>, globals: HashSet<String>) -> Self {
        Self {
            symbols,
            scopes: vec![globals],
            diags: Vec::new(),
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashSet::new());
    }

    fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    fn define_local(&mut self, name: &str) {
        if let Some(top) = self.scopes.last_mut() {
            if name.starts_with('(') && name.ends_with(')') {
                for part in name[1..name.len() - 1].split(',') {
                    let p = part.trim();
                    if !p.is_empty() {
                        top.insert(p.to_string());
                    }
                }
            } else {
                top.insert(name.to_string());
            }
        }
    }

    fn is_local(&self, name: &str) -> bool {
        self.scopes.iter().rev().any(|s| s.contains(name))
    }

    fn check_stmts(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            match s {
                Stmt::Let { name, value, .. } => {
                    self.check_expr(value);
                    self.define_local(name);
                }
                Stmt::Assign { value, .. } => {
                    self.check_expr(value);
                }
                Stmt::Return { value, .. } => {
                    if let Some(v) = value {
                        self.check_expr(v);
                    }
                }
                Stmt::If { cond, then_body, else_body } => {
                    self.check_expr(cond);
                    self.push_scope();
                    self.check_stmts(then_body);
                    self.pop_scope();
                    self.push_scope();
                    self.check_stmts(else_body);
                    self.pop_scope();
                }
                Stmt::While { cond, body } => {
                    self.check_expr(cond);
                    self.push_scope();
                    self.check_stmts(body);
                    self.pop_scope();
                }
                Stmt::For { var, start, end, body, .. } => {
                    self.check_expr(start);
                    self.check_expr(end);
                    self.push_scope();
                    self.define_local(var);
                    self.check_stmts(body);
                    self.pop_scope();
                }
                Stmt::ForEach { vars, iter, body, .. } => {
                    self.check_expr(iter);
                    self.push_scope();
                    for v in vars { self.define_local(v); }
                    self.check_stmts(body);
                    self.pop_scope();
                }
                Stmt::Loop { body } | Stmt::Spawn { body } => {
                    self.push_scope();
                    self.check_stmts(body);
                    self.pop_scope();
                }
                Stmt::Expr(e) => self.check_expr(e),
                Stmt::Break | Stmt::Continue => {}
            }
        }
    }

    fn check_expr(&mut self, e: &Expr) {
        match e {
            Expr::Int(_) | Expr::Float(_) | Expr::Bool(_) | Expr::Str(_) | Expr::FString(_) | Expr::Ident(_) | Expr::Path(_) => {}
            Expr::Unary { operand, .. } | Expr::Try(operand) => self.check_expr(operand),
            Expr::Cast { expr, .. } => self.check_expr(expr),
            Expr::Binary { left, right, .. } => {
                self.check_expr(left);
                self.check_expr(right);
            }
            Expr::Call { callee, args, line, col } => {
                for a in args {
                    self.check_expr(a);
                }
                match callee.as_ref() {
                    Expr::Ident(name) => {
                        if !self.is_local(name) {
                            if let Some(arity) = self.symbols.get(name) {
                                if !arity.matches(args.len()) {
                                    let exp = arity.describe();
                                    self.diags.push(Diag {
                                        code: "E0203",
                                        line: *line,
                                        col: *col,
                                        msg: format!("{} expects {} args, got {}", name, exp, args.len()),
                                        fix: format!("pass {} args", exp),
                                    });
                                }
                            } else {
                                self.diags.push(Diag {
                                    code: "E0202",
                                    line: *line,
                                    col: *col,
                                    msg: format!("undefined fn {}", name),
                                    fix: format!("define {}", name),
                                });
                            }
                        }
                    }
                    Expr::Path(segs) => {
                        let full = segs.join("::");
                        if let Some(arity) = self.symbols.get(&full) {
                            if !arity.matches(args.len()) {
                                let exp = arity.describe();
                                self.diags.push(Diag {
                                    code: "E0203",
                                    line: *line,
                                    col: *col,
                                    msg: format!("{} expects {} args, got {}", full, exp, args.len()),
                                    fix: format!("pass {} args", exp),
                                });
                            }
                        }
                    }
                    other => self.check_expr(other),
                }
            }
            Expr::Launch { kernel, cfg_args, args, line, col } => {
                for c in cfg_args { self.check_expr(c); }
                for a in args { self.check_expr(a); }
                if let Some(arity) = self.symbols.get(kernel) {
                    if !arity.matches(args.len()) {
                        let exp = arity.describe();
                        self.diags.push(Diag {
                            code: "E0203",
                            line: *line,
                            col: *col,
                            msg: format!("{} expects {} args, got {}", kernel, exp, args.len()),
                            fix: format!("pass {} args", exp),
                        });
                    }
                } else {
                    self.diags.push(Diag {
                        code: "E0202",
                        line: *line,
                        col: *col,
                        msg: format!("undefined fn {}", kernel),
                        fix: format!("define {}", kernel),
                    });
                }
            }
            Expr::MethodCall { receiver, args, .. } => {
                self.check_expr(receiver);
                for a in args {
                    self.check_expr(a);
                }
            }
            Expr::Field { object, .. } => self.check_expr(object),
            Expr::Index { object, index } => {
                self.check_expr(object);
                self.check_expr(index);
            }
            Expr::StructLit { fields, .. } => {
                for (_, v) in fields {
                    self.check_expr(v);
                }
            }
            Expr::ArrayLit(es) | Expr::TupleLit(es) => {
                for x in es {
                    self.check_expr(x);
                }
            }
            Expr::IfExpr { cond, then_e, else_e } => {
                self.check_expr(cond);
                self.check_expr(then_e);
                self.check_expr(else_e);
            }
            Expr::Match { scrutinee, arm_patterns, arm_bodies, .. } => {
                self.check_expr(scrutinee);
                for (i, body) in arm_bodies.iter().enumerate() {
                    self.push_scope();
                    if let Some(pat) = arm_patterns.get(i) {
                        for b in &pat.bindings {
                            self.define_local(b);
                        }
                    }
                    self.check_stmts(body);
                    self.pop_scope();
                }
            }
            Expr::Closure { params, body, .. } => {
                self.push_scope();
                for p in params {
                    self.define_local(p);
                }
                self.check_stmts(body);
                self.pop_scope();
            }
        }
    }
}


// ── Effects / capabilities (v2 Phase 3 slice 5 + function values) ──────
//
// `@fs @net @proc @env @unsafe` on a fn/method declares the capabilities
// its body may use. No annotation = pure. Calling a capability builtin or
// an effectful fn/method requires the caller to declare a superset.
// `main`/`@test`/`@prop`/`@bench` follow the same rule: the annotation is
// the entry grant, undeclared entry points calling effectful code are
// E0701 with the missing annotation in the fix hint. `print`/`println`
// and time reads are ambient (no capability in the set).
//
// Function values carry effect rows in their type, spelled like the
// declaration: `@fs fn(T) -> R` (no row = pure handle). The row is part
// of the type everywhere a handle can flow — params, returns, struct
// fields, `Vec`/`Option`/`Result`/tuple elements, generic instantiations,
// casts, assignments — and subtyping is row inclusion: a pure handle
// fits an `@fs` slot, an `@fs` handle never fits a pure slot (E0701 at
// the flow site). Calling a handle requires the caller to declare a
// superset of its row. Closure literals get their row inferred from the
// effects their body uses; a closure checked against a row slot is
// checked against that row, otherwise against the enclosing fn's
// declared set (so an unused effectful closure in a pure fn is still
// E0701 at creation). Named fns, externs (unannotated = `@unsafe`),
// capability builtins, and `Type::method` values used as handles carry
// their declared effects as their row. `dyn Trait` dispatch requires
// the union of trait/impl method effects, and an impl method's
// param/return rows must fit the trait signature it implements.
// Passing an effectful handle through a generic (`T`) or otherwise
// unknown slot is conservative: the caller (or the generic callee)
// must declare the effects, since the instantiation may invoke it.
// There are no effect variables; rows are concrete capability sets.
//
// A local only shadows a builtin/fn name for this check when it is
// provably fn-typed (closure literal, `fn(..) -> ..` annotation/param,
// alias of a callable): a non-fn local (`let fs_read_to_string = 1;`)
// does not stop codegen emitting the builtin call, so it must not
// suppress E0701 either. Locals are scoped like the language: a shadow
// inside a block ends with the block.

pub const KNOWN_EFFECTS: &[&str] = &["fs", "net", "proc", "env", "unsafe"];

/// Capability a builtin requires, if any.
pub fn builtin_effect(name: &str) -> Option<&'static str> {
    if name.starts_with("fs_") || name.starts_with("safetensors_") || name.starts_with("gguf_") {
        Some("fs")
    } else if name.starts_with("net_") || name == "http_serve" {
        Some("net")
    } else if name.starts_with("proc_")
        || matches!(name, "py_exec" | "py_eval_f64" | "numpy_eval")
    {
        Some("proc")
    } else if name.starts_with("env_") || name == "argv" || name == "argc" {
        Some("env")
    } else if matches!(name, "arena_new" | "arena_alloc" | "arena_reset" | "arena_free") {
        Some("unsafe")
    } else {
        None
    }
}

/// Strip reference/pointer/mut/lifetime prefixes and one layer of
/// whole-type parentheses from a type string.
fn strip_ty_prefix(raw: &str) -> &str {
    let mut s = raw.trim();
    loop {
        if let Some(r) = s.strip_prefix("&mut") {
            s = r.trim();
        } else if let Some(r) = s.strip_prefix('&') {
            s = r.trim();
            if let Some(lt) = s.strip_prefix('\'') {
                let end = lt
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(lt.len());
                s = lt[end..].trim();
            }
        } else if let Some(r) = s.strip_prefix("*mut") {
            s = r.trim();
        } else if let Some(r) = s.strip_prefix("*const") {
            s = r.trim();
        } else if let Some(r) = s.strip_prefix('*') {
            s = r.trim();
        } else if let Some(r) = s.strip_prefix("mut ") {
            s = r.trim();
        } else {
            break;
        }
    }
    if s.starts_with('(') && s.ends_with(')') && matching_paren(s, 0) == Some(s.len() - 1) {
        let inner = s[1..s.len() - 1].trim();
        // A parenthesized single type, not a tuple: no top-level comma.
        if split_type_args(inner).len() <= 1 {
            return strip_ty_prefix(inner);
        }
    }
    s
}

/// Byte index of the `)` matching the `(` at `open`, if any.
fn matching_paren(s: &str, open: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    for i in open..bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Split a type-argument/parameter list on top-level commas. The `>` of
/// `->` in a nested fn type must not close a generic argument list.
fn split_type_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut angle, mut paren, mut bracket) = (0i32, 0i32, 0i32);
    let mut prev = '\0';
    for ch in s.chars() {
        match ch {
            '<' => {
                angle += 1;
                cur.push(ch);
            }
            '>' => {
                if prev != '-' {
                    angle -= 1;
                }
                cur.push(ch);
            }
            '(' => {
                paren += 1;
                cur.push(ch);
            }
            ')' => {
                paren -= 1;
                cur.push(ch);
            }
            '[' => {
                bracket += 1;
                cur.push(ch);
            }
            ']' => {
                bracket -= 1;
                cur.push(ch);
            }
            ',' if angle == 0 && paren == 0 && bracket == 0 => {
                let t = cur.trim().to_string();
                if !t.is_empty() {
                    out.push(t);
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
        if !ch.is_whitespace() {
            prev = ch;
        }
    }
    let t = cur.trim().to_string();
    if !t.is_empty() {
        out.push(t);
    }
    out
}

/// Parse `@fs @net fn(P, ..) -> R` into (row, params, return type).
/// A plain `fn(P) -> R` has an empty (pure) row. `None` if not a fn type.
pub fn parse_fn_type(raw: &str) -> Option<(HashSet<String>, Vec<String>, String)> {
    let mut s = strip_ty_prefix(raw);
    let mut row = HashSet::new();
    loop {
        let t = s.trim_start();
        if let Some(rest) = t.strip_prefix('@') {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let name = &rest[..end];
            if KNOWN_EFFECTS.contains(&name) {
                row.insert(name.to_string());
                s = rest[end..].trim_start();
                continue;
            }
        }
        s = t;
        break;
    }
    let rest = s.strip_prefix("fn")?.trim_start();
    if !rest.starts_with('(') {
        return None;
    }
    let close = matching_paren(rest, 0)?;
    let params = split_type_args(&rest[1..close]);
    let tail = rest[close + 1..].trim();
    let ret = match tail.strip_prefix("->") {
        Some(r) => r.trim().to_string(),
        None if tail.is_empty() => "void".to_string(),
        None => return None,
    };
    Some((row, params, ret))
}

/// Effect row of a fn type string, if it is one.
pub fn fn_type_effects(raw: &str) -> Option<HashSet<String>> {
    parse_fn_type(raw).map(|(row, _, _)| row)
}

pub fn is_fn_type(raw: &str) -> bool {
    parse_fn_type(raw).is_some()
}

/// Remove effect rows from a type string (`Vec<@fs fn(i64) -> i64>` ->
/// `Vec<fn(i64) -> i64>`), for consumers that only need the handle shape
/// (e.g. codegen, where the row is erased).
pub fn strip_effect_rows(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let rest = &raw[i + 1..];
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            if KNOWN_EFFECTS.contains(&&rest[..end]) {
                i += 1 + end;
                while i < bytes.len() && bytes[i] == b' ' {
                    i += 1;
                }
                continue;
            }
        }
        let ch_len = raw[i..].chars().next().map_or(1, |c| c.len_utf8());
        out.push_str(&raw[i..i + ch_len]);
        i += ch_len;
    }
    out
}

fn row_prefix(row: &HashSet<String>) -> String {
    let mut s = String::new();
    for eff in KNOWN_EFFECTS {
        if row.contains(*eff) {
            s.push_str(&format!("@{} ", eff));
        }
    }
    s
}

/// `(base, args)` for `Base<A, B>` type strings.
fn generic_parts(raw: &str) -> Option<(String, Vec<String>)> {
    let s = strip_ty_prefix(raw);
    if parse_fn_type(s).is_some() {
        return None;
    }
    let lt = s.find('<')?;
    if !s.ends_with('>') {
        return None;
    }
    let base = s[..lt].trim().to_string();
    if base.is_empty() || base.contains(char::is_whitespace) {
        return None;
    }
    Some((base, split_type_args(&s[lt + 1..s.len() - 1])))
}

/// Element types for a tuple type `(A, B)`.
fn tuple_parts(raw: &str) -> Option<Vec<String>> {
    let s = strip_ty_prefix(raw);
    if s.starts_with('(') && s.ends_with(')') && matching_paren(s, 0) == Some(s.len() - 1) {
        let parts = split_type_args(&s[1..s.len() - 1]);
        if parts.len() >= 2 {
            return Some(parts);
        }
    }
    None
}

fn base_type_name(raw: &str) -> String {
    let s = strip_ty_prefix(raw);
    if let Some(rest) = s.strip_prefix("dyn ") {
        return format!("dyn {}", rest.trim().split('<').next().unwrap_or(rest).trim());
    }
    match generic_parts(s) {
        Some((base, _)) => base,
        None => s.split('<').next().unwrap_or(s).trim().to_string(),
    }
}

/// Substitute whole-word type parameters in a type string.
fn subst_type(raw: &str, env: &HashMap<String, String>) -> String {
    if env.is_empty() {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &raw[start..i];
            match env.get(word) {
                Some(rep) => out.push_str(rep),
                None => out.push_str(word),
            }
        } else {
            out.push(b as char);
            i += 1;
        }
    }
    out
}

/// Unify a declared type pattern against an actual type, recording
/// type-parameter bindings (for generic call/struct instantiation).
fn unify_type(pattern: &str, actual: &str, env: &mut HashMap<String, String>, tparams: &HashSet<String>) {
    let p = strip_ty_prefix(pattern);
    if tparams.contains(p) {
        env.entry(p.to_string()).or_insert_with(|| actual.trim().to_string());
        return;
    }
    if let (Some((pb, pa)), Some((ab, aa))) = (generic_parts(p), generic_parts(actual)) {
        if pb == ab {
            for (x, y) in pa.iter().zip(aa.iter()) {
                unify_type(x, y, env, tparams);
            }
        }
        return;
    }
    if let (Some(pt), Some(at)) = (tuple_parts(p), tuple_parts(actual)) {
        for (x, y) in pt.iter().zip(at.iter()) {
            unify_type(x, y, env, tparams);
        }
        return;
    }
    if let (Some((_, pp, pr)), Some((_, ap, ar))) = (parse_fn_type(p), parse_fn_type(actual)) {
        for (x, y) in pp.iter().zip(ap.iter()) {
            unify_type(x, y, env, tparams);
        }
        unify_type(&pr, &ar, env, tparams);
    }
}

/// Effects a value of this type may perform when invoked/extracted and
/// called: fn rows in covariant positions (the handle itself, container
/// elements, return handles). Parameter-position rows are obligations
/// on the handle's caller, not effects of the handle, so excluded.
fn covariant_rows(raw: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    if let Some((row, _, ret)) = parse_fn_type(raw) {
        out.extend(row);
        out.extend(covariant_rows(&ret));
        return out;
    }
    if let Some((_, args)) = generic_parts(raw) {
        for a in &args {
            out.extend(covariant_rows(a));
        }
        return out;
    }
    if let Some(parts) = tuple_parts(raw) {
        for p in &parts {
            out.extend(covariant_rows(p));
        }
    }
    out
}

/// Effects in `actual` not covered by slot type `slot` (row subtyping:
/// actual row must be a subset of slot row, covariantly in containers
/// and returns, contravariantly in fn parameters).
fn uncovered_effects(actual: &str, slot: &str) -> HashSet<String> {
    if let Some((slot_row, slot_params, slot_ret)) = parse_fn_type(slot) {
        return match parse_fn_type(actual) {
            Some((actual_row, actual_params, actual_ret)) => {
                let mut out: HashSet<String> = actual_row.difference(&slot_row).cloned().collect();
                for (sp, ap) in slot_params.iter().zip(actual_params.iter()) {
                    // The stored handle must accept whatever handle the
                    // slot's caller may pass: slot param row ⊆ actual.
                    out.extend(uncovered_effects(sp, ap));
                }
                out.extend(uncovered_effects(&actual_ret, &slot_ret));
                out
            }
            None => HashSet::new(),
        };
    }
    if let (Some((ab, aa)), Some((sb, sa))) = (generic_parts(actual), generic_parts(slot)) {
        if ab == sb && aa.len() == sa.len() {
            let mut out = HashSet::new();
            for (x, y) in aa.iter().zip(sa.iter()) {
                out.extend(uncovered_effects(x, y));
            }
            return out;
        }
        return covariant_rows(actual);
    }
    if let (Some(at), Some(st)) = (tuple_parts(actual), tuple_parts(slot)) {
        if at.len() == st.len() {
            let mut out = HashSet::new();
            for (x, y) in at.iter().zip(st.iter()) {
                out.extend(uncovered_effects(x, y));
            }
            return out;
        }
        return covariant_rows(actual);
    }
    if strip_ty_prefix(slot).starts_with("dyn ") {
        // Trait-object coercion: method effects are checked at dispatch
        // (union) and impl/trait signature fit is checked separately.
        return HashSet::new();
    }
    // Concrete non-handle slot (or mismatched shapes): an effectful
    // handle value cannot soundly fit it.
    covariant_rows(actual)
}

/// Merge two candidate types for the same value (if/match branches,
/// method candidates): union fn rows so no branch's effects are lost.
fn merge_types(a: &str, b: &str) -> String {
    if a == b {
        return a.to_string();
    }
    if let (Some((ra, pa, reta)), Some((rb, _, retb))) = (parse_fn_type(a), parse_fn_type(b)) {
        let row: HashSet<String> = ra.union(&rb).cloned().collect();
        return format!(
            "{}fn({}) -> {}",
            row_prefix(&row),
            pa.join(", "),
            merge_types(&reta, &retb)
        );
    }
    if parse_fn_type(a).is_some() {
        return a.to_string();
    }
    if parse_fn_type(b).is_some() {
        return b.to_string();
    }
    if let (Some((ba, aa)), Some((bb, ab))) = (generic_parts(a), generic_parts(b)) {
        if ba == bb && aa.len() == ab.len() {
            let merged: Vec<String> = aa
                .iter()
                .zip(ab.iter())
                .map(|(x, y)| merge_types(x, y))
                .collect();
            return format!("{}<{}>", ba, merged.join(", "));
        }
    }
    if let (Some(ta), Some(tb)) = (tuple_parts(a), tuple_parts(b)) {
        if ta.len() == tb.len() {
            let merged: Vec<String> = ta
                .iter()
                .zip(tb.iter())
                .map(|(x, y)| merge_types(x, y))
                .collect();
            return format!("({})", merged.join(", "));
        }
    }
    a.to_string()
}

#[derive(Clone)]
struct Sig {
    effects: HashSet<String>,
    params: Vec<(String, String)>,
    ret: String,
    type_params: Vec<String>,
}

impl Sig {
    fn of(f: &FnDecl, effects: HashSet<String>) -> Sig {
        Sig {
            effects,
            params: f.param_types.clone(),
            ret: if f.return_type.trim().is_empty() {
                "void".to_string()
            } else {
                f.return_type.clone()
            },
            type_params: f.type_params.iter().map(|g| g.name.clone()).collect(),
        }
    }
    /// Params excluding a `self` receiver.
    fn value_params(&self) -> Vec<(String, String)> {
        self.params
            .iter()
            .filter(|(n, _)| n != "self")
            .cloned()
            .collect()
    }
    /// This callable as a handle type: `@row fn(params) -> ret`.
    fn handle_ty(&self) -> String {
        let ps: Vec<String> = self
            .value_params()
            .iter()
            .map(|(_, t)| {
                if t.trim().is_empty() {
                    "void".to_string()
                } else {
                    t.clone()
                }
            })
            .collect();
        format!(
            "{}fn({}) -> {}",
            row_prefix(&self.effects),
            ps.join(", "),
            self.ret
        )
    }
}

/// What a local binding is, for effect-shadowing purposes.
#[derive(Clone)]
enum LocalKind {
    /// Provably not callable (i64/str/struct/...). A call through this
    /// name still reaches the same-named builtin/fn in codegen, so it
    /// must not shadow the effect check.
    NonFn,
    /// Callable handle with its effect row.
    Fn(HashSet<String>),
    /// Type not inferable here (foreach/match binding without a known
    /// scrutinee type, untyped param, ...). Only a provably fn-typed
    /// local suppresses the check, so this behaves like `NonFn` for
    /// shadowing.
    Unknown,
}

#[derive(Clone)]
struct LocalInfo {
    kind: LocalKind,
    ty: Option<String>,
}

impl LocalInfo {
    fn from_ty(ty: Option<String>) -> LocalInfo {
        let kind = match &ty {
            Some(t) => match parse_fn_type(t) {
                Some((row, _, _)) => LocalKind::Fn(row),
                None if t.trim().is_empty() => LocalKind::Unknown,
                None => LocalKind::NonFn,
            },
            None => LocalKind::Unknown,
        };
        LocalInfo { kind, ty }
    }
    fn unknown() -> LocalInfo {
        LocalInfo {
            kind: LocalKind::Unknown,
            ty: None,
        }
    }
}

/// Where a value flows, for the row check at the flow site.
#[derive(Clone)]
enum Slot {
    /// A declared type: the value's rows must fit it.
    Known(String),
    /// A generic (`T`) slot: the instantiation may invoke/store the
    /// handle, so its effects must be declared by the caller or by the
    /// generic callee (whose callers must declare them anyway).
    Generic(HashSet<String>),
    /// An unknown slot that may invoke/store the handle (combinator
    /// argument, unknown method argument, unknown container store).
    Unknown,
    /// No restriction: the value's type is inferred from the value
    /// itself (unannotated `let`, constructor element, plain traversal).
    Inferred,
    /// A slot that provably neither calls nor stores a handle
    /// (builtin arguments such as `println`).
    Ignore,
}

struct EffectChecker<'a> {
    fns: &'a HashMap<String, Sig>,
    /// Method candidates by bare name (all impls + trait decls).
    methods: &'a HashMap<String, Vec<Sig>>,
    /// Method candidates by `Type::method` / `Trait::method`.
    qualified_methods: &'a HashMap<String, Vec<Sig>>,
    struct_defs: &'a HashMap<String, &'a StructDecl>,
    enum_defs: &'a HashMap<String, &'a EnumDecl>,
    const_tys: &'a HashMap<String, String>,
    caller: String,
    declared: HashSet<String>,
    return_type: String,
    type_params: HashSet<String>,
    scopes: Vec<HashMap<String, LocalInfo>>,
    seen: HashSet<(String, String)>,
    diags: Vec<Diag>,
    fstring_depth: usize,
}

type Scopes = Vec<HashMap<String, LocalInfo>>;

fn lookup_in<'s>(scopes: &'s Scopes, name: &str) -> Option<&'s LocalInfo> {
    scopes.iter().rev().find_map(|s| s.get(name))
}

impl<'a> EffectChecker<'a> {
    fn require(&mut self, callee: &str, needed: &HashSet<String>, line: usize, col: usize) {
        for eff in KNOWN_EFFECTS {
            if needed.contains(*eff) && !self.declared.contains(*eff) {
                if self.seen.insert((callee.to_string(), eff.to_string())) {
                    self.diags.push(Diag {
                        code: "E0701",
                        line,
                        col,
                        msg: format!(
                            "fn '{}' needs @{} to call '{}'",
                            self.caller, eff, callee
                        ),
                        fix: format!("add @{} to fn {}", eff, self.caller),
                    });
                }
            }
        }
    }

    /// E0701 for a handle whose row does not fit its destination slot.
    fn require_flow(&mut self, label: &str, slot_ty: &str, missing: &HashSet<String>, line: usize, col: usize) {
        for eff in KNOWN_EFFECTS {
            if missing.contains(*eff) {
                let key = format!("{} -> {}", label, slot_ty);
                if self.seen.insert((key, eff.to_string())) {
                    self.diags.push(Diag {
                        code: "E0701",
                        line,
                        col,
                        msg: format!(
                            "fn '{}' cannot pass @{} handle '{}' into slot '{}' without an @{} effect row",
                            self.caller, eff, label, slot_ty, eff
                        ),
                        fix: format!(
                            "annotate the slot as @{} fn(..) -> .. or use a pure handle",
                            eff
                        ),
                    });
                }
            }
        }
    }

    fn lookup_local(&self, name: &str) -> Option<LocalInfo> {
        lookup_in(&self.scopes, name).cloned()
    }

    fn define_local(&mut self, name: &str, info: LocalInfo) {
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name.to_string(), info);
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    // ── Type inference for effect purposes ─────────────────────────────
    // Type strings only; enough to know handle rows and container
    // element rows. `None` = unknown (other checkers own type errors).

    fn struct_field_ty(&self, struct_ty: &str, field: &str) -> Option<String> {
        let base = base_type_name(struct_ty);
        let sd = self.struct_defs.get(&base)?;
        let (_, fty) = sd.fields.iter().find(|(n, _)| n == field)?;
        let mut env = HashMap::new();
        if let Some((_, args)) = generic_parts(struct_ty) {
            for (gp, arg) in sd.type_params.iter().zip(args.iter()) {
                env.insert(gp.name.clone(), arg.clone());
            }
        }
        Some(subst_type(fty, &env))
    }

    fn method_candidates(&self, receiver_ty: Option<&str>, method: &str) -> Vec<Sig> {
        if let Some(rty) = receiver_ty {
            let base = base_type_name(rty);
            let key = format!("{}::{}", base, method);
            if let Some(sigs) = self.qualified_methods.get(&key) {
                return sigs.clone();
            }
            if let Some(tname) = strip_ty_prefix(rty).strip_prefix("dyn ") {
                let key = format!("{}::{}", tname.trim(), method);
                if let Some(sigs) = self.qualified_methods.get(&key) {
                    return sigs.clone();
                }
            }
        }
        self.methods.get(method).cloned().unwrap_or_default()
    }

    fn method_effects_union(&self, receiver_ty: Option<&str>, method: &str) -> HashSet<String> {
        // Dispatch is dynamic / receiver type may be imprecise: union
        // across candidates is the conservative row (as before).
        let mut out = HashSet::new();
        for sig in self.method_candidates(receiver_ty, method) {
            out.extend(sig.effects.iter().cloned());
        }
        if receiver_ty.is_none() || out.is_empty() {
            if let Some(sigs) = self.methods.get(method) {
                for sig in sigs {
                    out.extend(sig.effects.iter().cloned());
                }
            }
        }
        out
    }

    fn expr_ty(&self, e: &Expr) -> Option<String> {
        self.expr_ty_in(&self.scopes, e)
    }

    fn expr_ty_in(&self, scopes: &Scopes, e: &Expr) -> Option<String> {
        match e {
            Expr::Int(_) => Some("i64".to_string()),
            Expr::Float(_) => Some("f64".to_string()),
            Expr::Bool(_) => Some("bool".to_string()),
            Expr::Str(_) | Expr::FString(_) => Some("str".to_string()),
            Expr::Ident(name) => {
                if let Some(info) = lookup_in(scopes, name) {
                    return info.ty.clone();
                }
                if let Some(ty) = self.const_tys.get(name) {
                    return Some(ty.clone());
                }
                if let Some(sig) = self.fns.get(name) {
                    return Some(sig.handle_ty());
                }
                if let Some(eff) = builtin_effect(name) {
                    let row: HashSet<String> = [eff.to_string()].into_iter().collect();
                    return Some(format!("{}fn() -> void", row_prefix(&row)));
                }
                None
            }
            Expr::Path(segs) => {
                let full = segs.join("::");
                if let Some(sigs) = self.qualified_methods.get(&full) {
                    let mut tys = sigs.iter().map(|s| s.handle_ty());
                    let first = tys.next()?;
                    return Some(tys.fold(first, |a, b| merge_types(&a, &b)));
                }
                let last = segs.last()?;
                if let Some(sig) = self.fns.get(last) {
                    return Some(sig.handle_ty());
                }
                if let Some(eff) = builtin_effect(last) {
                    let row: HashSet<String> = [eff.to_string()].into_iter().collect();
                    return Some(format!("{}fn() -> void", row_prefix(&row)));
                }
                None
            }
            Expr::Closure {
                params,
                param_types,
                return_type,
                body,
                ..
            } => {
                let row = self.closure_effects_in(scopes, params, param_types, body);
                let ps: Vec<String> = params
                    .iter()
                    .map(|p| {
                        param_types
                            .iter()
                            .find(|(n, _)| n == p)
                            .map(|(_, t)| t.clone())
                            .filter(|t| !t.trim().is_empty())
                            .unwrap_or_else(|| "void".to_string())
                    })
                    .collect();
                let ret = match return_type {
                    Some(r) if !r.trim().is_empty() => r.clone(),
                    _ => self
                        .closure_return_ty_in(scopes, params, param_types, body)
                        .unwrap_or_else(|| "void".to_string()),
                };
                Some(format!(
                    "{}fn({}) -> {}",
                    row_prefix(&row),
                    ps.join(", "),
                    ret
                ))
            }
            Expr::Cast { ty, .. } => Some(ty.clone()),
            Expr::Unary { op, operand } => match op.as_str() {
                "&" | "&mut" => self
                    .expr_ty_in(scopes, operand)
                    .map(|t| format!("&{}", t)),
                "*" => self
                    .expr_ty_in(scopes, operand)
                    .map(|t| strip_ty_prefix(&t).to_string()),
                "!" => Some("bool".to_string()),
                _ => self.expr_ty_in(scopes, operand),
            },
            Expr::Try(inner) => {
                let ty = self.expr_ty_in(scopes, inner)?;
                let (base, args) = generic_parts(&ty)?;
                if (base == "Option" || base == "Result") && !args.is_empty() {
                    Some(args[0].clone())
                } else {
                    None
                }
            }
            Expr::Field { object, field } => {
                let oty = self.expr_ty_in(scopes, object)?;
                if let Some(fty) = self.struct_field_ty(&oty, field) {
                    return Some(fty);
                }
                // Method value `obj.method` (if the language accepts it):
                // its row is the method's declared effects.
                let sigs = self.method_candidates(Some(&oty), field);
                if !sigs.is_empty() {
                    let mut tys = sigs.iter().map(|s| s.handle_ty());
                    let first = tys.next()?;
                    return Some(tys.fold(first, |a, b| merge_types(&a, &b)));
                }
                None
            }
            Expr::Index { object, .. } => {
                let oty = self.expr_ty_in(scopes, object)?;
                match generic_parts(&oty) {
                    Some((base, args)) if base == "Vec" && args.len() == 1 => {
                        Some(args[0].clone())
                    }
                    Some((base, args)) if base == "HashMap" && args.len() == 2 => {
                        Some(format!("Option<{}>", args[1]))
                    }
                    _ => match base_type_name(&oty).as_str() {
                        "VecI64" => Some("i64".to_string()),
                        "VecF64" => Some("f64".to_string()),
                        "VecStr" => Some("str".to_string()),
                        _ => None,
                    },
                }
            }
            Expr::StructLit { name, fields } => {
                if let Some(sd) = self.struct_defs.get(name) {
                    if !sd.type_params.is_empty() {
                        let tparams: HashSet<String> =
                            sd.type_params.iter().map(|g| g.name.clone()).collect();
                        let mut env = HashMap::new();
                        for (fnm, fty) in &sd.fields {
                            if let Some((_, val)) = fields.iter().find(|(n, _)| n == fnm) {
                                if let Some(vty) = self.expr_ty_in(scopes, val) {
                                    unify_type(fty, &vty, &mut env, &tparams);
                                }
                            }
                        }
                        let args: Vec<String> = sd
                            .type_params
                            .iter()
                            .map(|g| {
                                env.get(&g.name)
                                    .cloned()
                                    .unwrap_or_else(|| g.name.clone())
                            })
                            .collect();
                        return Some(format!("{}<{}>", name, args.join(", ")));
                    }
                }
                Some(name.clone())
            }
            Expr::ArrayLit(elems) => {
                let mut elem_ty: Option<String> = None;
                for el in elems {
                    if let Some(t) = self.expr_ty_in(scopes, el) {
                        elem_ty = Some(match elem_ty {
                            None => t,
                            Some(prev) => merge_types(&prev, &t),
                        });
                    }
                }
                elem_ty.map(|t| format!("Vec<{}>", t))
            }
            Expr::TupleLit(elems) => {
                let parts: Vec<String> = elems
                    .iter()
                    .map(|el| {
                        self.expr_ty_in(scopes, el)
                            .unwrap_or_else(|| "void".to_string())
                    })
                    .collect();
                Some(format!("({})", parts.join(", ")))
            }
            Expr::IfExpr { then_e, else_e, .. } => {
                match (
                    self.expr_ty_in(scopes, then_e),
                    self.expr_ty_in(scopes, else_e),
                ) {
                    (Some(a), Some(b)) => Some(merge_types(&a, &b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                }
            }
            Expr::Match {
                scrutinee,
                arm_patterns,
                arm_bodies,
                ..
            } => {
                let sty = self.expr_ty_in(scopes, scrutinee);
                let mut result: Option<String> = None;
                for (i, body) in arm_bodies.iter().enumerate() {
                    let mut inner = scopes.clone();
                    inner.push(HashMap::new());
                    if let Some(pat) = arm_patterns.get(i) {
                        for (name, ty) in self.pattern_bindings(sty.as_deref(), pat) {
                            inner
                                .last_mut()
                                .unwrap()
                                .insert(name, LocalInfo::from_ty(ty));
                        }
                    }
                    if let Some(tail) = tail_expr(body) {
                        if let Some(t) = self.expr_ty_in(&inner, tail) {
                            result = Some(match result {
                                None => t,
                                Some(prev) => merge_types(&prev, &t),
                            });
                        }
                    }
                }
                result
            }
            Expr::Call { callee, args, .. } => self.call_result_ty_in(scopes, callee, args),
            Expr::MethodCall {
                receiver,
                method,
                args,
            } => self.method_result_ty_in(scopes, receiver, method, args),
            _ => None,
        }
    }

    fn call_result_ty_in(&self, scopes: &Scopes, callee: &Expr, args: &[Expr]) -> Option<String> {
        match callee {
            Expr::Ident(name) => {
                match name.as_str() {
                    "Some" if args.len() == 1 => {
                        let t = self.expr_ty_in(scopes, &args[0])?;
                        return Some(format!("Option<{}>", t));
                    }
                    "Ok" if args.len() == 1 => {
                        let t = self.expr_ty_in(scopes, &args[0])?;
                        return Some(format!("Result<{}, void>", t));
                    }
                    "Err" if args.len() == 1 => {
                        let t = self.expr_ty_in(scopes, &args[0])?;
                        return Some(format!("Result<void, {}>", t));
                    }
                    _ => {}
                }
                if lookup_in(scopes, name).is_none() {
                    if let Some(sig) = self.fns.get(name) {
                        return Some(self.instantiated_ret_in(scopes, sig, args));
                    }
                    // Enum variant constructor.
                    if let Some((ename, _)) = self.variant_payloads(name) {
                        return Some(ename);
                    }
                }
                let cty = self.expr_ty_in(scopes, callee)?;
                parse_fn_type(&cty).map(|(_, _, ret)| ret)
            }
            Expr::Path(segs) => {
                let full = segs.join("::");
                if segs.len() == 2 {
                    match (segs[0].as_str(), segs[1].as_str()) {
                        ("Option", "Some") if args.len() == 1 => {
                            let t = self.expr_ty_in(scopes, &args[0])?;
                            return Some(format!("Option<{}>", t));
                        }
                        ("Result", "Ok") if args.len() == 1 => {
                            let t = self.expr_ty_in(scopes, &args[0])?;
                            return Some(format!("Result<{}, void>", t));
                        }
                        ("Result", "Err") if args.len() == 1 => {
                            let t = self.expr_ty_in(scopes, &args[0])?;
                            return Some(format!("Result<void, {}>", t));
                        }
                        _ => {}
                    }
                    if self.enum_defs.contains_key(&segs[0]) {
                        return Some(segs[0].clone());
                    }
                }
                if let Some(sigs) = self.qualified_methods.get(&full) {
                    let mut rets = sigs
                        .iter()
                        .map(|s| self.instantiated_ret_in(scopes, s, args));
                    let first = rets.next()?;
                    return Some(rets.fold(first, |a, b| merge_types(&a, &b)));
                }
                let last = segs.last()?;
                if let Some(sig) = self.fns.get(last) {
                    return Some(self.instantiated_ret_in(scopes, sig, args));
                }
                None
            }
            other => {
                let cty = self.expr_ty_in(scopes, other)?;
                parse_fn_type(&cty).map(|(_, _, ret)| ret)
            }
        }
    }

    fn instantiated_ret_in(&self, scopes: &Scopes, sig: &Sig, args: &[Expr]) -> String {
        if sig.type_params.is_empty() {
            return sig.ret.clone();
        }
        let tparams: HashSet<String> = sig.type_params.iter().cloned().collect();
        let mut env = HashMap::new();
        for ((_, pty), arg) in sig.value_params().iter().zip(args.iter()) {
            if let Some(aty) = self.expr_ty_in(scopes, arg) {
                unify_type(pty, &aty, &mut env, &tparams);
            }
        }
        subst_type(&sig.ret, &env)
    }

    fn method_result_ty_in(
        &self,
        scopes: &Scopes,
        receiver: &Expr,
        method: &str,
        args: &[Expr],
    ) -> Option<String> {
        let rty = self.expr_ty_in(scopes, receiver);
        if let Some(rty) = &rty {
            // Field-call: `h.run(x)` where run is a handle field.
            if let Some(fty) = self.struct_field_ty(rty, method) {
                if let Some((_, _, ret)) = parse_fn_type(&fty) {
                    return Some(ret);
                }
            }
            if let Some((base, gargs)) = generic_parts(rty) {
                if base == "Vec" && gargs.len() == 1 {
                    let elem = gargs[0].clone();
                    return match method {
                        "get" => Some(elem),
                        "pop" => Some(format!("Option<{}>", elem)),
                        "map" => {
                            let cty = args.first().and_then(|a| self.expr_ty_in(scopes, a));
                            let out = cty
                                .as_deref()
                                .and_then(parse_fn_type)
                                .map(|(_, _, ret)| ret)
                                .unwrap_or_else(|| "void".to_string());
                            Some(format!("Vec<{}>", out))
                        }
                        "filter" | "clone" => Some(rty.clone()),
                        "fold" => args.first().and_then(|a| self.expr_ty_in(scopes, a)),
                        "len" => Some("i64".to_string()),
                        "is_empty" | "contains" => Some("bool".to_string()),
                        _ => None,
                    };
                }
                if base == "HashMap" && gargs.len() == 2 {
                    return match method {
                        "get" => Some(format!("Option<{}>", gargs[1])),
                        "keys" => Some(format!("Vec<{}>", gargs[0])),
                        "clone" => Some(rty.clone()),
                        "len" => Some("i64".to_string()),
                        "has" | "insert" | "set" | "del" | "is_empty" => {
                            Some("bool".to_string())
                        }
                        _ => None,
                    };
                }
            }
            match (base_type_name(rty).as_str(), method) {
                ("VecI64", "get" | "pop" | "sum" | "len") => return Some("i64".to_string()),
                ("VecF64", "get" | "pop" | "sum") => return Some("f64".to_string()),
                ("VecF64", "len") => return Some("i64".to_string()),
                ("VecStr", "get" | "pop") => return Some("str".to_string()),
                ("VecStr", "len") => return Some("i64".to_string()),
                ("String", "len") => return Some("i64".to_string()),
                ("String", "as_str") => return Some("str".to_string()),
                ("String", "clone") => return Some("String".to_string()),
                _ => {}
            }
            if method == "clone" {
                return Some(rty.clone());
            }
        }
        let sigs = self.method_candidates(rty.as_deref(), method);
        if sigs.is_empty() {
            return None;
        }
        let mut rets = sigs.iter().map(|s| {
            // Substitute receiver generic args into the return type.
            let mut ret = self.instantiated_ret_in(scopes, s, args);
            if let Some(rty) = &rty {
                if let Some(sd) = self.struct_defs.get(&base_type_name(rty)) {
                    if let Some((_, gargs)) = generic_parts(rty) {
                        let mut env = HashMap::new();
                        for (gp, arg) in sd.type_params.iter().zip(gargs.iter()) {
                            env.insert(gp.name.clone(), arg.clone());
                        }
                        ret = subst_type(&ret, &env);
                    }
                }
            }
            ret
        });
        let first = rets.next()?;
        Some(rets.fold(first, |a, b| merge_types(&a, &b)))
    }

    /// Payload types of a uniquely-named enum variant.
    fn variant_payloads(&self, name: &str) -> Option<(String, Vec<String>)> {
        let mut found: Option<(String, Vec<String>)> = None;
        for (ename, ed) in self.enum_defs.iter() {
            for v in &ed.variants {
                if v.name == name {
                    if found.is_some() {
                        return None;
                    }
                    found = Some((ename.clone(), v.payload_types.clone()));
                }
            }
        }
        found
    }

    fn pattern_bindings(
        &self,
        scrut_ty: Option<&str>,
        pat: &MatchPattern,
    ) -> Vec<(String, Option<String>)> {
        if pat.is_wildcard {
            return pat
                .bindings
                .iter()
                .map(|b| (b.clone(), scrut_ty.map(|t| t.to_string())))
                .collect();
        }
        if let (Some(sty), Some(vname)) = (scrut_ty, &pat.variant_name) {
            let (base, gargs) = match generic_parts(sty) {
                Some((b, a)) => (b, a),
                None => (base_type_name(sty), Vec::new()),
            };
            let payloads: Option<Vec<String>> = match (base.as_str(), vname.as_str()) {
                ("Option", "Some") if gargs.len() == 1 => Some(vec![gargs[0].clone()]),
                ("Result", "Ok") if gargs.len() == 2 => Some(vec![gargs[0].clone()]),
                ("Result", "Err") if gargs.len() == 2 => Some(vec![gargs[1].clone()]),
                _ => self.enum_defs.get(&base).and_then(|ed| {
                    ed.variants
                        .iter()
                        .find(|v| &v.name == vname)
                        .map(|v| {
                            let mut env = HashMap::new();
                            for (gp, arg) in ed.type_params.iter().zip(gargs.iter()) {
                                env.insert(gp.name.clone(), arg.clone());
                            }
                            v.payload_types
                                .iter()
                                .map(|t| subst_type(t, &env))
                                .collect()
                        })
                }),
            };
            if let Some(payloads) = payloads {
                return pat
                    .bindings
                    .iter()
                    .enumerate()
                    .map(|(i, b)| (b.clone(), payloads.get(i).cloned()))
                    .collect();
            }
        }
        pat.bindings.iter().map(|b| (b.clone(), None)).collect()
    }

    /// Row of a handle value expression, if statically known.
    fn handle_effs_in(&self, scopes: &Scopes, e: &Expr) -> Option<HashSet<String>> {
        if let Expr::Ident(name) = e {
            if let Some(info) = lookup_in(scopes, name) {
                if let LocalKind::Fn(row) = &info.kind {
                    return Some(row.clone());
                }
            }
        }
        self.expr_ty_in(scopes, e)
            .as_deref()
            .and_then(parse_fn_type)
            .map(|(row, _, _)| row)
    }

    fn closure_return_ty_in(
        &self,
        scopes: &Scopes,
        params: &[String],
        param_types: &[(String, String)],
        body: &[Stmt],
    ) -> Option<String> {
        let mut inner = scopes.clone();
        inner.push(HashMap::new());
        for p in params {
            let ty = param_types
                .iter()
                .find(|(n, _)| n == p)
                .map(|(_, t)| t.clone())
                .filter(|t| !t.trim().is_empty());
            inner
                .last_mut()
                .unwrap()
                .insert(p.clone(), LocalInfo::from_ty(ty));
        }
        let mut result: Option<String> = None;
        collect_return_tys(self, &inner, body, &mut result);
        if let Some(tail) = tail_expr(body) {
            if let Some(t) = self.expr_ty_in(&inner, tail) {
                result = Some(match result {
                    None => t,
                    Some(prev) => merge_types(&prev, &t),
                });
            }
        }
        result
    }

    /// Effects a closure body performs when invoked: direct capability
    /// calls, handle calls, combinator executions, and handles passed
    /// through generic/unknown slots. Nested closure bodies are their
    /// own rows; `spawn` bodies execute with the closure.
    fn closure_effects_in(
        &self,
        scopes: &Scopes,
        params: &[String],
        param_types: &[(String, String)],
        body: &[Stmt],
    ) -> HashSet<String> {
        let mut inner = scopes.clone();
        inner.push(HashMap::new());
        for p in params {
            let ty = param_types
                .iter()
                .find(|(n, _)| n == p)
                .map(|(_, t)| t.clone())
                .filter(|t| !t.trim().is_empty());
            inner
                .last_mut()
                .unwrap()
                .insert(p.clone(), LocalInfo::from_ty(ty));
        }
        let mut effs = HashSet::new();
        self.collect_stmts(&mut inner, body, &mut effs);
        effs
    }

    fn collect_stmts(&self, scopes: &mut Scopes, stmts: &[Stmt], effs: &mut HashSet<String>) {
        for s in stmts {
            match s {
                Stmt::Let { name, ty, value, .. } => {
                    self.collect_expr(scopes, value, effs);
                    if name.starts_with('(') && name.ends_with(')') {
                        let names: Vec<&str> = name[1..name.len() - 1]
                            .split(',')
                            .map(|n| n.trim())
                            .filter(|n| !n.is_empty())
                            .collect();
                        let vty = self.expr_ty_in(scopes, value);
                        let parts = vty.as_deref().and_then(tuple_parts);
                        for (i, n) in names.into_iter().enumerate() {
                            let t = parts.as_ref().and_then(|p| p.get(i).cloned());
                            scopes
                                .last_mut()
                                .unwrap()
                                .insert(n.to_string(), LocalInfo::from_ty(t));
                        }
                    } else {
                        let t = ty.clone().filter(|t| !t.trim().is_empty()).or_else(|| {
                            self.expr_ty_in(scopes, value)
                        });
                        scopes
                            .last_mut()
                            .unwrap()
                            .insert(name.clone(), LocalInfo::from_ty(t));
                    }
                }
                Stmt::Assign {
                    target,
                    target_expr,
                    value,
                    ..
                } => {
                    self.collect_expr(scopes, target_expr, effs);
                    self.collect_expr(scopes, value, effs);
                    if matches!(target_expr, Expr::Ident(n) if n == target) {
                        let t = self.expr_ty_in(scopes, value);
                        for scope in scopes.iter_mut().rev() {
                            if scope.contains_key(target) {
                                scope.insert(target.clone(), LocalInfo::from_ty(t));
                                break;
                            }
                        }
                    }
                }
                Stmt::Return { value, .. } => {
                    if let Some(v) = value {
                        self.collect_expr(scopes, v, effs);
                    }
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    self.collect_expr(scopes, cond, effs);
                    scopes.push(HashMap::new());
                    self.collect_stmts(scopes, then_body, effs);
                    scopes.pop();
                    scopes.push(HashMap::new());
                    self.collect_stmts(scopes, else_body, effs);
                    scopes.pop();
                }
                Stmt::While { cond, body } => {
                    self.collect_expr(scopes, cond, effs);
                    scopes.push(HashMap::new());
                    self.collect_stmts(scopes, body, effs);
                    scopes.pop();
                }
                Stmt::For {
                    var,
                    start,
                    end,
                    body,
                    ..
                } => {
                    self.collect_expr(scopes, start, effs);
                    self.collect_expr(scopes, end, effs);
                    scopes.push(HashMap::new());
                    scopes
                        .last_mut()
                        .unwrap()
                        .insert(var.clone(), LocalInfo::from_ty(Some("i64".to_string())));
                    self.collect_stmts(scopes, body, effs);
                    scopes.pop();
                }
                Stmt::ForEach { vars, iter, body, .. } => {
                    self.collect_expr(scopes, iter, effs);
                    let ity = self.expr_ty_in(scopes, iter);
                    scopes.push(HashMap::new());
                    for (i, v) in vars.iter().enumerate() {
                        let t = iter_elem_ty(ity.as_deref(), i, vars.len());
                        scopes
                            .last_mut()
                            .unwrap()
                            .insert(v.clone(), LocalInfo::from_ty(t));
                    }
                    self.collect_stmts(scopes, body, effs);
                    scopes.pop();
                }
                Stmt::Loop { body } | Stmt::Spawn { body } => {
                    scopes.push(HashMap::new());
                    self.collect_stmts(scopes, body, effs);
                    scopes.pop();
                }
                Stmt::Expr(e) => self.collect_expr(scopes, e, effs),
                Stmt::Break | Stmt::Continue => {}
            }
        }
    }

    fn collect_expr(&self, scopes: &mut Scopes, e: &Expr, effs: &mut HashSet<String>) {
        match e {
            Expr::Call { callee, args, .. } => {
                match &**callee {
                    Expr::Ident(name) => {
                        let local = lookup_in(scopes, name).cloned();
                        match local {
                            Some(LocalInfo {
                                kind: LocalKind::Fn(row),
                                ..
                            }) => effs.extend(row),
                            _ => {
                                if let Some(eff) = builtin_effect(name) {
                                    effs.insert(eff.to_string());
                                } else if let Some(sig) = self.fns.get(name) {
                                    effs.extend(sig.effects.iter().cloned());
                                }
                            }
                        }
                        // Combinator builtins execute their handle arg;
                        // generic/unknown callees may invoke/store it.
                        let generic = self
                            .fns
                            .get(name)
                            .map_or(false, |s| !s.type_params.is_empty());
                        for (i, a) in args.iter().enumerate() {
                            let combinator_arg = matches!(
                                (name.as_str(), i),
                                ("vec_map", 1) | ("vec_filter", 1) | ("vec_fold", 2)
                            );
                            if combinator_arg || generic {
                                if let Some(t) = self.expr_ty_in(scopes, a) {
                                    effs.extend(covariant_rows(&t));
                                }
                            }
                        }
                    }
                    Expr::Path(segs) => {
                        let full = segs.join("::");
                        if let Some(sigs) = self.qualified_methods.get(&full) {
                            for sig in sigs {
                                effs.extend(sig.effects.iter().cloned());
                            }
                        } else if let Some(last) = segs.last() {
                            if let Some(eff) = builtin_effect(last) {
                                effs.insert(eff.to_string());
                            } else if let Some(sig) = self.fns.get(last) {
                                effs.extend(sig.effects.iter().cloned());
                            }
                        }
                    }
                    other => {
                        if let Some(row) = self.handle_effs_in(scopes, other) {
                            effs.extend(row);
                        }
                        self.collect_expr(scopes, other, effs);
                    }
                }
                for a in args {
                    self.collect_expr(scopes, a, effs);
                }
            }
            Expr::MethodCall {
                receiver,
                method,
                args,
            } => {
                let rty = self.expr_ty_in(scopes, receiver);
                let field_row = rty
                    .as_deref()
                    .and_then(|t| self.struct_field_ty(t, method))
                    .and_then(|t| parse_fn_type(&t))
                    .map(|(row, _, _)| row);
                match field_row {
                    Some(row) => effs.extend(row),
                    None => {
                        effs.extend(self.method_effects_union(rty.as_deref(), method));
                    }
                }
                if matches!(method.as_str(), "map" | "filter" | "fold") {
                    if let Some(a) = args.last() {
                        if let Some(t) = self.expr_ty_in(scopes, a) {
                            effs.extend(covariant_rows(&t));
                        }
                    }
                }
                self.collect_expr(scopes, receiver, effs);
                for a in args {
                    self.collect_expr(scopes, a, effs);
                }
            }
            Expr::Launch { cfg_args, args, .. } => {
                effs.insert("unsafe".to_string());
                for a in cfg_args.iter().chain(args.iter()) {
                    self.collect_expr(scopes, a, effs);
                }
            }
            Expr::Closure { .. } => {
                // Nested closure body is its own row, not executed here.
            }
            Expr::Match {
                scrutinee,
                arm_patterns,
                arm_bodies,
                ..
            } => {
                self.collect_expr(scopes, scrutinee, effs);
                let sty = self.expr_ty_in(scopes, scrutinee);
                for (i, body) in arm_bodies.iter().enumerate() {
                    scopes.push(HashMap::new());
                    if let Some(pat) = arm_patterns.get(i) {
                        for (name, ty) in self.pattern_bindings(sty.as_deref(), pat) {
                            scopes
                                .last_mut()
                                .unwrap()
                                .insert(name, LocalInfo::from_ty(ty));
                        }
                    }
                    self.collect_stmts(scopes, body, effs);
                    scopes.pop();
                }
            }
            Expr::FString(raw) => {
                for inner in fstring_interpolations(raw) {
                    if let Ok(toks) = ailc_lexer::tokenize(inner.trim()) {
                        let mut sub = Parser::new_with_fstring_depth(&toks, 1);
                        if let Ok(e) = sub.parse_expr() {
                            if sub.cur().kind == "EOF" {
                                self.collect_expr(scopes, &e, effs);
                                continue;
                            }
                        }
                    }
                    for name in fstring_call_names(inner) {
                        if let Some(eff) = builtin_effect(&name) {
                            effs.insert(eff.to_string());
                        } else if let Some(sig) = self.fns.get(&name) {
                            effs.extend(sig.effects.iter().cloned());
                        }
                    }
                }
            }
            Expr::Unary { operand, .. } | Expr::Try(operand) => {
                self.collect_expr(scopes, operand, effs)
            }
            Expr::Cast { expr, .. } => self.collect_expr(scopes, expr, effs),
            Expr::Binary { left, right, .. } => {
                self.collect_expr(scopes, left, effs);
                self.collect_expr(scopes, right, effs);
            }
            Expr::Field { object, .. } => self.collect_expr(scopes, object, effs),
            Expr::Index { object, index } => {
                self.collect_expr(scopes, object, effs);
                self.collect_expr(scopes, index, effs);
            }
            Expr::StructLit { fields, .. } => {
                for (_, v) in fields {
                    self.collect_expr(scopes, v, effs);
                }
            }
            Expr::ArrayLit(es) | Expr::TupleLit(es) => {
                for x in es {
                    self.collect_expr(scopes, x, effs);
                }
            }
            Expr::IfExpr { cond, then_e, else_e } => {
                self.collect_expr(scopes, cond, effs);
                self.collect_expr(scopes, then_e, effs);
                self.collect_expr(scopes, else_e, effs);
            }
            _ => {}
        }
    }

    // ── Flow + traversal ───────────────────────────────────────────────

    fn expr_label(&self, e: &Expr) -> String {
        match e {
            Expr::Ident(name) => name.clone(),
            Expr::Path(segs) => segs.join("::"),
            Expr::Closure { .. } => "closure".to_string(),
            Expr::Field { field, .. } => format!(".{}", field),
            _ => self
                .expr_ty(e)
                .unwrap_or_else(|| "handle".to_string()),
        }
    }

    /// Row check for a value flowing into `slot`.
    fn flow_check(&mut self, e: &Expr, slot: &Slot, line: usize, col: usize) {
        match slot {
            Slot::Inferred | Slot::Ignore => {}
            Slot::Known(slot_ty) => {
                // A slot mentioning the caller's own type parameter is
                // generic: instantiation decides the concrete row.
                let slot_base = base_type_name(slot_ty);
                if self.type_params.contains(&slot_base)
                    && parse_fn_type(slot_ty).is_none()
                {
                    self.flow_check(e, &Slot::Generic(HashSet::new()), line, col);
                    return;
                }
                if let Some(actual_ty) = self.expr_ty(e) {
                    let missing = uncovered_effects(&actual_ty, slot_ty);
                    if !missing.is_empty() {
                        let label = self.expr_label(e);
                        self.require_flow(&label, slot_ty, &missing, line, col);
                    }
                } else if let Some(row) = self.handle_effs_in(&self.scopes.clone(), e) {
                    if let Some((slot_row, _, _)) = parse_fn_type(slot_ty) {
                        let missing: HashSet<String> =
                            row.difference(&slot_row).cloned().collect();
                        if !missing.is_empty() {
                            let label = self.expr_label(e);
                            self.require_flow(&label, slot_ty, &missing, line, col);
                        }
                    }
                }
            }
            Slot::Unknown => {
                self.flow_check(e, &Slot::Generic(HashSet::new()), line, col);
            }
            Slot::Generic(callee_effects) => {
                let mut needed = HashSet::new();
                if let Some(ty) = self.expr_ty(e) {
                    needed.extend(covariant_rows(&ty));
                }
                if let Some(row) = self.handle_effs_in(&self.scopes.clone(), e) {
                    needed.extend(row);
                }
                let allowed: HashSet<String> =
                    self.declared.union(callee_effects).cloned().collect();
                let missing: HashSet<String> =
                    needed.difference(&allowed).cloned().collect();
                if !missing.is_empty() {
                    // Report as a missing declaration on the caller: it
                    // must declare the effects to pass this handle
                    // through a generic/unknown slot.
                    let label = self.expr_label(e);
                    for eff in KNOWN_EFFECTS {
                        if missing.contains(*eff)
                            && self
                                .seen
                                .insert((format!("generic:{}", label), eff.to_string()))
                        {
                            self.diags.push(Diag {
                                code: "E0701",
                                line,
                                col,
                                msg: format!(
                                    "fn '{}' needs @{} to pass @{} handle '{}' through a generic or unknown slot",
                                    self.caller, eff, eff, label
                                ),
                                fix: format!(
                                    "add @{} to fn {} or give the slot an @{} fn(..) -> .. type",
                                    eff, self.caller, eff
                                ),
                            });
                        }
                    }
                }
            }
        }
    }

    /// Slot for a call argument given the callee's declared param type.
    fn arg_slot(&self, param_ty: &str, callee: Option<&Sig>) -> Slot {
        let t = param_ty.trim();
        if t.is_empty() || t == "void" {
            return Slot::Unknown;
        }
        if let Some(sig) = callee {
            if !sig.type_params.is_empty()
                && parse_fn_type(t).is_none()
                && sig
                    .type_params
                    .iter()
                    .any(|tp| type_mentions(t, tp))
            {
                return Slot::Generic(sig.effects.clone());
            }
        }
        Slot::Known(t.to_string())
    }

    fn expr(&mut self, e: &Expr) {
        self.expr_slot(e, &Slot::Inferred, 1, 1);
    }

    fn expr_slot(&mut self, e: &Expr, slot: &Slot, line: usize, col: usize) {
        // Constructor/branch shapes are checked elementwise by the
        // child visits below; everything else is checked as a value.
        let elementwise = matches!(
            e,
            Expr::IfExpr { .. }
                | Expr::Match { .. }
                | Expr::TupleLit(_)
                | Expr::ArrayLit(_)
                | Expr::StructLit { .. }
        );
        if !elementwise {
            self.flow_check(e, slot, line, col);
        }
        match e {
            Expr::Call {
                callee,
                args,
                line: cl,
                col: cc,
            } => {
                let (cl, cc) = (*cl, *cc);
                let arg_slots = self.call_arg_slots(callee, args, slot, cl, cc);
                if !matches!(&**callee, Expr::Ident(_) | Expr::Path(_)) {
                    self.expr_slot(callee, &Slot::Inferred, cl, cc);
                }
                for (a, s) in args.iter().zip(arg_slots.iter()) {
                    self.expr_slot(a, s, cl, cc);
                }
            }
            Expr::MethodCall {
                receiver,
                method,
                args,
            } => {
                let arg_slots = self.method_arg_slots(receiver, method, args);
                self.expr(receiver);
                for (a, s) in args.iter().zip(arg_slots.iter()) {
                    self.expr_slot(a, s, 1, 1);
                }
            }
            Expr::Launch {
                cfg_args,
                args,
                line: ll,
                col: lc,
                ..
            } => {
                let needed: HashSet<String> = ["unsafe".to_string()].into_iter().collect();
                self.require("launch", &needed, *ll, *lc);
                for a in cfg_args.iter().chain(args.iter()) {
                    self.expr(a);
                }
            }
            Expr::Unary { op, operand } => {
                let inner_slot = match (op.as_str(), slot) {
                    ("&" | "&mut", Slot::Known(t)) => {
                        Slot::Known(strip_ty_prefix(t).to_string())
                    }
                    _ => Slot::Inferred,
                };
                self.expr_slot(operand, &inner_slot, line, col);
            }
            Expr::Try(operand) => self.expr(operand),
            Expr::Cast { expr, ty } => {
                self.expr_slot(expr, &Slot::Known(ty.clone()), line, col);
            }
            Expr::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Expr::Field { object, .. } => self.expr(object),
            Expr::Index { object, index } => {
                self.expr(object);
                self.expr(index);
            }
            Expr::StructLit { name, fields } => {
                // Field slots: declared field types, with generic
                // substitution from the destination slot and from
                // inference over the literal's own values.
                let mut env: HashMap<String, String> = HashMap::new();
                if let Slot::Known(slot_ty) = slot {
                    if let (Some(sd), Some((base, gargs))) =
                        (self.struct_defs.get(name), generic_parts(slot_ty))
                    {
                        if base == *name {
                            for (gp, arg) in sd.type_params.iter().zip(gargs.iter()) {
                                env.insert(gp.name.clone(), arg.clone());
                            }
                        }
                    }
                }
                if let Some(sd) = self.struct_defs.get(name).copied() {
                    if !sd.type_params.is_empty() {
                        let tparams: HashSet<String> =
                            sd.type_params.iter().map(|g| g.name.clone()).collect();
                        for (fnm, fty) in &sd.fields {
                            if let Some((_, val)) = fields.iter().find(|(n, _)| n == fnm) {
                                if let Some(vty) = self.expr_ty(val) {
                                    unify_type(fty, &vty, &mut env, &tparams);
                                }
                            }
                        }
                    }
                    for (fnm, val) in fields {
                        let fslot = match sd.fields.iter().find(|(n, _)| n == fnm) {
                            Some((_, fty)) => {
                                let substituted = subst_type(fty, &env);
                                if sd
                                    .type_params
                                    .iter()
                                    .any(|g| type_mentions(&substituted, &g.name))
                                    && parse_fn_type(&substituted).is_none()
                                {
                                    Slot::Generic(HashSet::new())
                                } else {
                                    Slot::Known(substituted)
                                }
                            }
                            None => Slot::Inferred,
                        };
                        self.expr_slot(val, &fslot, line, col);
                    }
                } else {
                    for (_, val) in fields {
                        self.expr(val);
                    }
                }
                // Whole-value flow into a generic/unknown slot still
                // applies (the struct may carry handles).
                if matches!(slot, Slot::Generic(_) | Slot::Unknown) {
                    self.flow_check(e, slot, line, col);
                }
            }
            Expr::ArrayLit(elems) => {
                let elem_slot = match slot {
                    Slot::Known(t) => match generic_parts(t) {
                        Some((base, args)) if base == "Vec" && args.len() == 1 => {
                            Slot::Known(args[0].clone())
                        }
                        _ => Slot::Inferred,
                    },
                    _ => Slot::Inferred,
                };
                for el in elems {
                    self.expr_slot(el, &elem_slot, line, col);
                }
                if matches!(slot, Slot::Generic(_) | Slot::Unknown) {
                    self.flow_check(e, slot, line, col);
                }
            }
            Expr::TupleLit(elems) => {
                let parts = match slot {
                    Slot::Known(t) => tuple_parts(t),
                    _ => None,
                };
                for (i, el) in elems.iter().enumerate() {
                    let s = match parts.as_ref().and_then(|p| p.get(i)) {
                        Some(t) => Slot::Known(t.clone()),
                        None => Slot::Inferred,
                    };
                    self.expr_slot(el, &s, line, col);
                }
                if matches!(slot, Slot::Generic(_) | Slot::Unknown) {
                    self.flow_check(e, slot, line, col);
                }
            }
            Expr::IfExpr { cond, then_e, else_e } => {
                self.expr(cond);
                self.expr_slot(then_e, slot, line, col);
                self.expr_slot(else_e, slot, line, col);
            }
            Expr::Match {
                scrutinee,
                arm_patterns,
                arm_bodies,
                ..
            } => {
                self.expr(scrutinee);
                let sty = self.expr_ty(scrutinee);
                for (i, body) in arm_bodies.iter().enumerate() {
                    self.push_scope();
                    if let Some(pat) = arm_patterns.get(i) {
                        for (name, ty) in self.pattern_bindings(sty.as_deref(), pat) {
                            self.define_local(&name, LocalInfo::from_ty(ty));
                        }
                    }
                    self.stmts_ctx(body, slot);
                    self.pop_scope();
                }
            }
            Expr::Closure {
                params,
                param_types,
                return_type,
                body,
                ..
            } => {
                // The body is checked against the row of the slot the
                // closure flows into, or the enclosing fn's declared
                // set when there is no row slot.
                let slot_fn = match slot {
                    Slot::Known(t) => parse_fn_type(t),
                    _ => None,
                };
                let saved_declared = self.declared.clone();
                let saved_ret = self.return_type.clone();
                if let Some((row, _, _)) = &slot_fn {
                    self.declared = row.clone();
                }
                let ret_slot = match return_type {
                    Some(r) if !r.trim().is_empty() => {
                        self.return_type = r.clone();
                        Slot::Known(r.clone())
                    }
                    _ => match &slot_fn {
                        Some((_, _, ret)) => {
                            self.return_type = ret.clone();
                            Slot::Known(ret.clone())
                        }
                        None => Slot::Inferred,
                    },
                };
                self.push_scope();
                for (i, p) in params.iter().enumerate() {
                    let ty = param_types
                        .iter()
                        .find(|(n, _)| n == p)
                        .map(|(_, t)| t.clone())
                        .filter(|t| !t.trim().is_empty())
                        .or_else(|| {
                            slot_fn
                                .as_ref()
                                .and_then(|(_, ps, _)| ps.get(i).cloned())
                        });
                    self.define_local(p, LocalInfo::from_ty(ty));
                }
                self.stmts_ctx(body, &ret_slot);
                self.pop_scope();
                self.declared = saved_declared;
                self.return_type = saved_ret;
            }
            Expr::FString(raw) => self.fstring(raw),
            _ => {}
        }
    }

    /// Require the callee's effects and compute argument slots for a call.
    fn call_arg_slots(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        slot: &Slot,
        line: usize,
        col: usize,
    ) -> Vec<Slot> {
        match callee {
            Expr::Ident(name) => {
                if let Some(info) = self.lookup_local(name) {
                    if let LocalKind::Fn(row) = &info.kind {
                        let row = row.clone();
                        self.require(name, &row, line, col);
                        let params = info
                            .ty
                            .as_deref()
                            .and_then(parse_fn_type)
                            .map(|(_, ps, _)| ps)
                            .unwrap_or_default();
                        return args
                            .iter()
                            .enumerate()
                            .map(|(i, _)| match params.get(i) {
                                Some(t) => self.arg_slot(t, None),
                                None => Slot::Unknown,
                            })
                            .collect();
                    }
                }
                // Constructors: element slot from the destination type.
                match name.as_str() {
                    "Some" | "Ok" | "Err" if args.len() == 1 => {
                        let elem = match slot {
                            Slot::Known(t) => match generic_parts(t) {
                                Some((base, gargs))
                                    if (base == "Option" && *name == "Some"
                                        && gargs.len() == 1) =>
                                {
                                    Some(gargs[0].clone())
                                }
                                Some((base, gargs))
                                    if base == "Result" && gargs.len() == 2 =>
                                {
                                    Some(
                                        gargs[if *name == "Ok" { 0 } else { 1 }].clone(),
                                    )
                                }
                                _ => None,
                            },
                            _ => None,
                        };
                        return vec![match elem {
                            Some(t) => Slot::Known(t),
                            None => Slot::Inferred,
                        }];
                    }
                    _ => {}
                }
                if let Some(eff) = builtin_effect(name) {
                    let needed: HashSet<String> = [eff.to_string()].into_iter().collect();
                    self.require(name, &needed, line, col);
                    return args.iter().map(|_| Slot::Ignore).collect();
                }
                if let Some(sig) = self.fns.get(name).cloned() {
                    self.require(name, &sig.effects.clone(), line, col);
                    let params = sig.value_params();
                    return args
                        .iter()
                        .enumerate()
                        .map(|(i, _)| match params.get(i) {
                            Some((_, t)) => self.arg_slot(t, Some(&sig)),
                            None => Slot::Unknown,
                        })
                        .collect();
                }
                if let Some((_, payloads)) = self.variant_payloads(name) {
                    return args
                        .iter()
                        .enumerate()
                        .map(|(i, _)| match payloads.get(i) {
                            Some(t) => Slot::Known(t.clone()),
                            None => Slot::Inferred,
                        })
                        .collect();
                }
                // Combinator builtins execute their handle argument;
                // other builtins neither call nor store handles.
                args.iter()
                    .enumerate()
                    .map(|(i, _)| {
                        if matches!(
                            (name.as_str(), i),
                            ("vec_map", 1) | ("vec_filter", 1) | ("vec_fold", 2)
                        ) {
                            Slot::Unknown
                        } else {
                            Slot::Ignore
                        }
                    })
                    .collect()
            }
            Expr::Path(segs) => {
                let full = segs.join("::");
                let last = segs.last().cloned().unwrap_or_default();
                if segs.len() == 2
                    && matches!(
                        (segs[0].as_str(), segs[1].as_str()),
                        ("Option", "Some") | ("Result", "Ok") | ("Result", "Err")
                    )
                {
                    return args.iter().map(|_| Slot::Inferred).collect();
                }
                if segs.len() == 2 {
                    if let Some(ed) = self.enum_defs.get(&segs[0]).copied() {
                        if let Some(v) = ed.variants.iter().find(|v| v.name == segs[1]) {
                            let mut env = HashMap::new();
                            if let Slot::Known(t) = slot {
                                if let Some((base, gargs)) = generic_parts(t) {
                                    if base == segs[0] {
                                        for (gp, arg) in
                                            ed.type_params.iter().zip(gargs.iter())
                                        {
                                            env.insert(gp.name.clone(), arg.clone());
                                        }
                                    }
                                }
                            }
                            return args
                                .iter()
                                .enumerate()
                                .map(|(i, _)| match v.payload_types.get(i) {
                                    Some(t) => Slot::Known(subst_type(t, &env)),
                                    None => Slot::Inferred,
                                })
                                .collect();
                        }
                    }
                }
                if let Some(sigs) = self.qualified_methods.get(&full).cloned() {
                    let mut union = HashSet::new();
                    for sig in &sigs {
                        union.extend(sig.effects.iter().cloned());
                    }
                    self.require(&full, &union, line, col);
                    return self.candidate_arg_slots(&sigs, args.len());
                }
                if let Some(eff) = builtin_effect(&last) {
                    let needed: HashSet<String> = [eff.to_string()].into_iter().collect();
                    self.require(&full, &needed, line, col);
                    return args.iter().map(|_| Slot::Ignore).collect();
                }
                if let Some(sig) = self.fns.get(&last).cloned() {
                    self.require(&full, &sig.effects.clone(), line, col);
                    let params = sig.value_params();
                    return args
                        .iter()
                        .enumerate()
                        .map(|(i, _)| match params.get(i) {
                            Some((_, t)) => self.arg_slot(t, Some(&sig)),
                            None => Slot::Unknown,
                        })
                        .collect();
                }
                args.iter().map(|_| Slot::Unknown).collect()
            }
            other => {
                if let Some(row) = self.handle_effs_in(&self.scopes.clone(), other) {
                    let label = self.expr_label(other);
                    self.require(&label, &row, line, col);
                }
                let params = self
                    .expr_ty(other)
                    .as_deref()
                    .and_then(parse_fn_type)
                    .map(|(_, ps, _)| ps)
                    .unwrap_or_default();
                args.iter()
                    .enumerate()
                    .map(|(i, _)| match params.get(i) {
                        Some(t) => self.arg_slot(t, None),
                        None => Slot::Unknown,
                    })
                    .collect()
            }
        }
    }

    /// Argument slots from method candidates: a param type is used only
    /// when all candidates agree on its row-relevant shape; otherwise
    /// the slot row is the intersection of candidate rows (the value
    /// must fit every possible dispatch target).
    fn candidate_arg_slots(&self, sigs: &[Sig], nargs: usize) -> Vec<Slot> {
        (0..nargs)
            .map(|i| {
                let tys: Vec<Option<String>> = sigs
                    .iter()
                    .map(|s| {
                        s.value_params()
                            .get(i)
                            .map(|(_, t)| t.clone())
                            .filter(|t| !t.trim().is_empty())
                    })
                    .collect();
                if tys.iter().any(|t| t.is_none()) {
                    return Slot::Unknown;
                }
                let tys: Vec<String> = tys.into_iter().map(|t| t.unwrap()).collect();
                if tys.iter().all(|t| *t == tys[0]) {
                    let sig = sigs.first();
                    return self.arg_slot(&tys[0], sig);
                }
                // Differing param types: if all are fn types, the
                // strictest (intersection) row governs.
                let rows: Vec<Option<HashSet<String>>> =
                    tys.iter().map(|t| fn_type_effects(t)).collect();
                if rows.iter().all(|r| r.is_some()) {
                    let mut inter: Option<HashSet<String>> = None;
                    for r in rows.into_iter().map(|r| r.unwrap()) {
                        inter = Some(match inter {
                            None => r,
                            Some(prev) => prev.intersection(&r).cloned().collect(),
                        });
                    }
                    let row = inter.unwrap_or_default();
                    return Slot::Known(format!("{}fn() -> void", row_prefix(&row)));
                }
                Slot::Unknown
            })
            .collect()
    }

    fn method_arg_slots(
        &mut self,
        receiver: &Expr,
        method: &str,
        args: &[Expr],
    ) -> Vec<Slot> {
        let rty = self.expr_ty(receiver);
        // Field-call through a handle field.
        if let Some(rty) = &rty {
            if let Some(fty) = self.struct_field_ty(rty, method) {
                if let Some((row, params, _)) = parse_fn_type(&fty) {
                    self.require(&format!(".{}", method), &row, 1, 1);
                    return args
                        .iter()
                        .enumerate()
                        .map(|(i, _)| match params.get(i) {
                            Some(t) => self.arg_slot(t, None),
                            None => Slot::Unknown,
                        })
                        .collect();
                }
            }
        }
        let union = self.method_effects_union(rty.as_deref(), method);
        if !union.is_empty() {
            self.require(&format!(".{}", method), &union, 1, 1);
        }
        // Container/combinator methods with known slot semantics.
        if let Some(rty) = &rty {
            if let Some((base, gargs)) = generic_parts(rty) {
                if base == "Vec" && gargs.len() == 1 {
                    let elem = Slot::Known(gargs[0].clone());
                    return match method {
                        "push" | "contains" => vec![elem],
                        "set" => vec![Slot::Ignore, elem],
                        "map" | "filter" => vec![Slot::Unknown],
                        "fold" => vec![Slot::Inferred, Slot::Unknown],
                        _ => args.iter().map(|_| Slot::Ignore).collect(),
                    };
                }
                if base == "HashMap" && gargs.len() == 2 {
                    return match method {
                        "insert" | "set" => {
                            vec![Slot::Known(gargs[0].clone()), Slot::Known(gargs[1].clone())]
                        }
                        _ => args.iter().map(|_| Slot::Ignore).collect(),
                    };
                }
            }
            match base_type_name(rty).as_str() {
                "VecI64" | "VecF64" | "VecStr" | "MapI64" | "String" | "str" => {
                    return match method {
                        "map" | "filter" => vec![Slot::Unknown],
                        "fold" => vec![Slot::Inferred, Slot::Unknown],
                        _ => args.iter().map(|_| Slot::Ignore).collect(),
                    };
                }
                _ => {}
            }
        }
        if matches!(method, "map" | "filter") && args.len() == 1 {
            return vec![Slot::Unknown];
        }
        if method == "fold" && args.len() == 2 {
            return vec![Slot::Inferred, Slot::Unknown];
        }
        let sigs = self.method_candidates(rty.as_deref(), method);
        if !sigs.is_empty() {
            return self.candidate_arg_slots(&sigs, args.len());
        }
        args.iter().map(|_| Slot::Unknown).collect()
    }

    /// F-string interpolations are raw text in the AST. Re-parse each
    /// interpolation and check it as a real expression, so plain,
    /// method (`{s.load()}`), path (`{S::load()}`), and cast calls all
    /// get the same effect check as ordinary code. Falls back to a
    /// name scan if an interpolation does not re-parse (the parser's
    /// validate_fstring normally rejects those first).
    fn fstring(&mut self, raw: &str) {
        if self.fstring_depth >= MAX_FSTRING_DEPTH {
            return;
        }
        for inner in fstring_interpolations(raw) {
            let parsed = ailc_lexer::tokenize(inner.trim()).ok().and_then(|toks| {
                let mut sub = Parser::new_with_fstring_depth(&toks, self.fstring_depth + 1);
                match sub.parse_expr() {
                    Ok(e) if sub.cur().kind == "EOF" => Some(e),
                    _ => None,
                }
            });
            match parsed {
                Some(e) => {
                    let mark = self.diags.len();
                    self.fstring_depth += 1;
                    self.expr(&e);
                    self.fstring_depth -= 1;
                    // Spans are relative to the interpolation text;
                    // re-anchor at the caller decl like method calls.
                    for d in &mut self.diags[mark..] {
                        d.line = 1;
                        d.col = 1;
                    }
                }
                None => {
                    for name in fstring_call_names(inner) {
                        if let Some(eff) = builtin_effect(&name) {
                            let needed: HashSet<String> =
                                [eff.to_string()].into_iter().collect();
                            self.require(&name, &needed, 1, 1);
                        } else if let Some(sig) = self.fns.get(&name).cloned() {
                            self.require(&name, &sig.effects.clone(), 1, 1);
                        }
                        let union = self.method_effects_union(None, &name);
                        if !union.is_empty() {
                            self.require(&format!(".{}", name), &union, 1, 1);
                        }
                    }
                }
            }
        }
    }

    fn scoped_stmts(&mut self, stmts: &[Stmt]) {
        self.push_scope();
        self.stmts_ctx(stmts, &Slot::Inferred);
        self.pop_scope();
    }

    /// `tail_slot` is where a trailing expression statement's value
    /// flows (fn/closure return, match arm value); `Inferred` elsewhere.
    fn stmts_ctx(&mut self, stmts: &[Stmt], tail_slot: &Slot) {
        let len = stmts.len();
        for (idx, s) in stmts.iter().enumerate() {
            let is_tail = idx + 1 == len;
            match s {
                Stmt::Let {
                    name,
                    ty,
                    value,
                    line,
                    col,
                    ..
                } => {
                    let slot = match ty {
                        Some(t) if !t.trim().is_empty() => Slot::Known(t.clone()),
                        _ => Slot::Inferred,
                    };
                    self.expr_slot(value, &slot, *line, *col);
                    if name.starts_with('(') && name.ends_with(')') {
                        let names: Vec<&str> = name[1..name.len() - 1]
                            .split(',')
                            .map(|n| n.trim())
                            .filter(|n| !n.is_empty())
                            .collect();
                        let vty = ty
                            .clone()
                            .filter(|t| !t.trim().is_empty())
                            .or_else(|| self.expr_ty(value));
                        let parts = vty.as_deref().and_then(tuple_parts);
                        for (i, n) in names.into_iter().enumerate() {
                            let t = parts.as_ref().and_then(|p| p.get(i).cloned());
                            self.define_local(n, LocalInfo::from_ty(t));
                        }
                    } else {
                        let t = ty
                            .clone()
                            .filter(|t| !t.trim().is_empty())
                            .or_else(|| self.expr_ty(value));
                        self.define_local(name, LocalInfo::from_ty(t));
                    }
                }
                Stmt::Assign {
                    target,
                    target_expr,
                    op,
                    value,
                    line,
                    col,
                } => {
                    let slot = if op != "=" {
                        Slot::Ignore
                    } else {
                        match target_expr {
                            Expr::Ident(n) if n == target => {
                                match self.lookup_local(target).and_then(|i| i.ty) {
                                    Some(t) => Slot::Known(t),
                                    None => Slot::Inferred,
                                }
                            }
                            Expr::Field { object, field } => {
                                match self
                                    .expr_ty(object)
                                    .and_then(|t| self.struct_field_ty(&t, field))
                                {
                                    Some(t) => Slot::Known(t),
                                    None => Slot::Unknown,
                                }
                            }
                            Expr::Index { object, .. } => {
                                match self.expr_ty(object).and_then(|t| {
                                    generic_parts(&t).and_then(|(base, args)| {
                                        if base == "Vec" && args.len() == 1 {
                                            Some(args[0].clone())
                                        } else if base == "HashMap" && args.len() == 2 {
                                            Some(args[1].clone())
                                        } else {
                                            None
                                        }
                                    })
                                }) {
                                    Some(t) => Slot::Known(t),
                                    None => Slot::Unknown,
                                }
                            }
                            _ => Slot::Unknown,
                        }
                    };
                    self.expr(target_expr);
                    self.expr_slot(value, &slot, *line, *col);
                    if matches!(target_expr, Expr::Ident(n) if n == target) {
                        let info = if op != "=" {
                            LocalInfo::from_ty(Some("i64".to_string()))
                        } else if matches!(slot, Slot::Known(_)) {
                            // Binding type is unchanged by assignment.
                            self.lookup_local(target)
                                .unwrap_or_else(LocalInfo::unknown)
                        } else {
                            LocalInfo::from_ty(self.expr_ty(value))
                        };
                        let mut updated = false;
                        for scope in self.scopes.iter_mut().rev() {
                            if scope.contains_key(target) {
                                scope.insert(target.clone(), info.clone());
                                updated = true;
                                break;
                            }
                        }
                        if !updated {
                            self.define_local(target, info);
                        }
                    }
                }
                Stmt::Return { value, line, col } => {
                    if let Some(v) = value {
                        let slot = Slot::Known(self.return_type.clone());
                        self.expr_slot(v, &slot, *line, *col);
                    }
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    self.expr(cond);
                    self.scoped_stmts(then_body);
                    self.scoped_stmts(else_body);
                }
                Stmt::While { cond, body } => {
                    self.expr(cond);
                    self.scoped_stmts(body);
                }
                Stmt::For {
                    start,
                    end,
                    body,
                    var,
                    ..
                } => {
                    self.expr(start);
                    self.expr(end);
                    self.push_scope();
                    self.define_local(
                        var,
                        LocalInfo::from_ty(Some("i64".to_string())),
                    );
                    self.stmts_ctx(body, &Slot::Inferred);
                    self.pop_scope();
                }
                Stmt::ForEach {
                    vars, iter, body, ..
                } => {
                    self.expr(iter);
                    let ity = self.expr_ty(iter);
                    self.push_scope();
                    for (i, v) in vars.iter().enumerate() {
                        let t = iter_elem_ty(ity.as_deref(), i, vars.len());
                        self.define_local(v, LocalInfo::from_ty(t));
                    }
                    self.stmts_ctx(body, &Slot::Inferred);
                    self.pop_scope();
                }
                Stmt::Loop { body } | Stmt::Spawn { body } => self.scoped_stmts(body),
                Stmt::Expr(e) => {
                    if is_tail {
                        self.expr_slot(e, tail_slot, 1, 1);
                    } else {
                        self.expr(e);
                    }
                }
                Stmt::Break | Stmt::Continue => {}
            }
        }
    }
}

fn type_mentions(ty: &str, name: &str) -> bool {
    ty.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|w| w == name)
}

fn tail_expr(stmts: &[Stmt]) -> Option<&Expr> {
    match stmts.last() {
        Some(Stmt::Expr(e)) => Some(e),
        Some(Stmt::Return { value: Some(e), .. }) => Some(e),
        _ => None,
    }
}

fn collect_return_tys(
    ck: &EffectChecker,
    scopes: &Scopes,
    stmts: &[Stmt],
    result: &mut Option<String>,
) {
    for s in stmts {
        match s {
            Stmt::Return { value: Some(v), .. } => {
                if let Some(t) = ck.expr_ty_in(scopes, v) {
                    *result = Some(match result.take() {
                        None => t,
                        Some(prev) => merge_types(&prev, &t),
                    });
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                collect_return_tys(ck, scopes, then_body, result);
                collect_return_tys(ck, scopes, else_body, result);
            }
            Stmt::While { body, .. }
            | Stmt::Loop { body }
            | Stmt::For { body, .. }
            | Stmt::ForEach { body, .. } => {
                collect_return_tys(ck, scopes, body, result);
            }
            _ => {}
        }
    }
}

fn iter_elem_ty(iter_ty: Option<&str>, idx: usize, nvars: usize) -> Option<String> {
    let ty = iter_ty?;
    let inner = strip_ty_prefix(ty);
    if let Some((base, args)) = generic_parts(inner) {
        if base == "Vec" && args.len() == 1 {
            return Some(args[0].clone());
        }
        if base == "HashMap" && args.len() == 2 {
            return Some(args[idx.min(1)].clone());
        }
    }
    match (base_type_name(inner).as_str(), nvars) {
        ("VecI64", _) => Some("i64".to_string()),
        ("VecF64", _) => Some("f64".to_string()),
        ("VecStr", _) => Some("str".to_string()),
        ("MapI64", 2) => Some(if idx == 0 { "str" } else { "i64" }.to_string()),
        ("str" | "String", _) => Some("str".to_string()),
        _ => None,
    }
}

/// Interpolation bodies (`{...}` contents) of an f-string template,
/// mirroring `validate_fstring`: `{{`/`}}` are literal braces and
/// braces inside quoted strings do not nest.
fn fstring_interpolations(raw: &str) -> Vec<&str> {
    let bytes = raw.as_bytes();
    let n = bytes.len();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'{' && i + 1 < n && bytes[i + 1] == b'{' {
            i += 2;
            continue;
        }
        if bytes[i] == b'}' && i + 1 < n && bytes[i + 1] == b'}' {
            i += 2;
            continue;
        }
        if bytes[i] == b'{' {
            let mut depth = 1usize;
            let mut j = i + 1;
            let mut in_quote: Option<u8> = None;
            while j < n && depth > 0 {
                let ch = bytes[j];
                if let Some(q) = in_quote {
                    if ch == b'\\' && j + 1 < n {
                        j += 2;
                        continue;
                    }
                    if ch == q {
                        in_quote = None;
                    }
                    j += 1;
                    continue;
                }
                if ch == b'"' || ch == b'\'' {
                    in_quote = Some(ch);
                } else if ch == b'{' {
                    depth += 1;
                } else if ch == b'}' {
                    depth -= 1;
                }
                j += 1;
            }
            if depth == 0 && j > i + 1 {
                out.push(&raw[i + 1..j - 1]);
            }
            i = j.max(i + 1);
            continue;
        }
        i += 1;
    }
    out
}

/// Parsed interpolation expressions of an f-string template, in order.
/// Shared by typeck/borrow/tools so every phase sees the same
/// interpolations (nested f-strings recurse through their own
/// `Expr::FString` node) instead of re-scanning raw text. Malformed
/// interpolations are omitted; `validate_fstring` rejects them at
/// parse time with E0002.
pub fn fstring_interpolation_exprs(raw: &str) -> Vec<Expr> {
    let mut out = Vec::new();
    for inner in fstring_interpolations(raw) {
        if let Ok(toks) = ailc_lexer::tokenize(inner.trim()) {
            let mut sub = Parser::new_with_fstring_depth(&toks, 1);
            if let Ok(e) = sub.parse_expr() {
                if sub.cur().kind == "EOF" {
                    out.push(e);
                }
            }
        }
    }
    out
}

/// Identifiers immediately followed by `(` inside f-string interpolations.
fn fstring_call_names(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let mut j = i;
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'(' {
                out.push(raw[start..i].to_string());
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Transitive capability check (E0701), including effect rows through
/// function values. Runs inside `check_symbols_and_arity` so CLI, LSP,
/// and MCP all surface it.
pub fn check_effects(prog: &ProgramSummary) -> Vec<Diag> {
    let mut fns: HashMap<String, Sig> = HashMap::new();
    for f in &prog.functions {
        fns.insert(
            f.name.clone(),
            Sig::of(f, f.effects.iter().cloned().collect()),
        );
        if f.is_diff {
            // Generated derivative fns inherit the source fn's effects.
            fns.insert(
                format!("{}_grad", f.name),
                Sig::of(f, f.effects.iter().cloned().collect()),
            );
        }
    }
    for ef in &prog.extern_fns {
        // Unannotated extern "C" is @unsafe by default.
        let effs: HashSet<String> = if ef.effects.is_empty() {
            ["unsafe".to_string()].into_iter().collect()
        } else {
            ef.effects.iter().cloned().collect()
        };
        fns.insert(ef.name.clone(), Sig::of(ef, effs));
    }
    let mut methods: HashMap<String, Vec<Sig>> = HashMap::new();
    let mut qualified_methods: HashMap<String, Vec<Sig>> = HashMap::new();
    let mut register_method = |prefixes: &[&str], m: &FnDecl| {
        let sig = Sig::of(m, m.effects.iter().cloned().collect());
        methods.entry(m.name.clone()).or_default().push(sig.clone());
        for prefix in prefixes {
            qualified_methods
                .entry(format!("{}::{}", prefix, m.name))
                .or_default()
                .push(sig.clone());
        }
    };
    for imp in &prog.impls {
        for m in &imp.methods {
            let mut prefixes = vec![imp.target.as_str()];
            if let Some(tr) = &imp.trait_name {
                prefixes.push(tr.as_str());
            }
            register_method(&prefixes, m);
        }
    }
    for tr in &prog.traits {
        for m in &tr.methods {
            register_method(&[tr.name.as_str()], m);
        }
    }
    let struct_defs: HashMap<String, &StructDecl> =
        prog.structs.iter().map(|s| (s.name.clone(), s)).collect();
    let enum_defs: HashMap<String, &EnumDecl> =
        prog.enums.iter().map(|e| (e.name.clone(), e)).collect();
    let trait_defs: HashMap<String, &TraitDecl> =
        prog.traits.iter().map(|t| (t.name.clone(), t)).collect();
    let const_tys: HashMap<String, String> = prog
        .consts
        .iter()
        .map(|c| (c.name.clone(), c.ty.clone()))
        .collect();

    let mut diags = Vec::new();

    // Impl methods must fit the trait signature's rows: a handle
    // returned through `dyn Trait` (or a generic bound) is typed by the
    // trait, so an impl returning a more-effectful handle than the
    // trait declares would launder its row. Parameter rows are
    // contravariant: the impl must accept every handle the trait
    // caller may pass.
    for imp in &prog.impls {
        let Some(tname) = &imp.trait_name else { continue };
        let Some(tdecl) = trait_defs.get(tname) else {
            continue;
        };
        for m in &imp.methods {
            let Some(req) = tdecl.methods.iter().find(|r| r.name == m.name) else {
                continue;
            };
            let mut missing = uncovered_effects(
                &if m.return_type.trim().is_empty() {
                    "void".to_string()
                } else {
                    m.return_type.clone()
                },
                &if req.return_type.trim().is_empty() {
                    "void".to_string()
                } else {
                    req.return_type.clone()
                },
            );
            for ((_, req_ty), (_, got_ty)) in req
                .param_types
                .iter()
                .filter(|(n, _)| n != "self")
                .zip(m.param_types.iter().filter(|(n, _)| n != "self"))
            {
                missing.extend(uncovered_effects(req_ty, got_ty));
            }
            for eff in KNOWN_EFFECTS {
                if missing.contains(*eff) {
                    diags.push(Diag {
                        code: "E0701",
                        line: m.line,
                        col: m.col,
                        msg: format!(
                            "impl {} for {} method '{}' has an @{} effect row that does not fit trait {}",
                            tname, imp.target, m.name, eff, tname
                        ),
                        fix: format!(
                            "annotate trait {} method {} with an @{} fn(..) -> .. row or make the impl pure",
                            tname, m.name, eff
                        ),
                    });
                }
            }
        }
    }

    let check_one = |f: &FnDecl, self_ty: Option<String>, diags: &mut Vec<Diag>| {
        let mut params: HashMap<String, LocalInfo> = HashMap::new();
        for (n, t) in &f.param_types {
            let ty = if n == "self" {
                self_ty.clone().or_else(|| {
                    if t.trim().is_empty() {
                        None
                    } else {
                        Some(t.clone())
                    }
                })
            } else if t.trim().is_empty() {
                None
            } else {
                Some(t.clone())
            };
            params.insert(n.clone(), LocalInfo::from_ty(ty));
        }
        for p in &f.params {
            params.entry(p.clone()).or_insert_with(LocalInfo::unknown);
        }
        let return_type = if f.return_type.trim().is_empty() {
            "void".to_string()
        } else {
            f.return_type.clone()
        };
        let mut ck = EffectChecker {
            fns: &fns,
            methods: &methods,
            qualified_methods: &qualified_methods,
            struct_defs: &struct_defs,
            enum_defs: &enum_defs,
            const_tys: &const_tys,
            caller: f.name.clone(),
            declared: f.effects.iter().cloned().collect(),
            return_type: return_type.clone(),
            type_params: f.type_params.iter().map(|g| g.name.clone()).collect(),
            scopes: vec![params],
            seen: HashSet::new(),
            diags: Vec::new(),
            fstring_depth: 0,
        };
        for (cond, _, _) in f.pre_conds.iter().chain(f.post_conds.iter()) {
            ck.expr(cond);
        }
        let tail = Slot::Known(return_type);
        ck.stmts_ctx(&f.body, &tail);
        // Anchor spanless diags (method/f-string calls) at the caller decl.
        for mut d in ck.diags {
            if d.line == 1 && d.col == 1 && f.line != 1 {
                d.line = f.line;
                d.col = f.col;
            }
            diags.push(d);
        }
    };
    for f in &prog.functions {
        check_one(f, None, &mut diags);
    }
    for imp in &prog.impls {
        for m in &imp.methods {
            check_one(m, Some(imp.target.clone()), &mut diags);
        }
    }
    for tr in &prog.traits {
        for m in &tr.methods {
            if !m.body.is_empty() {
                check_one(m, Some(format!("dyn {}", tr.name)), &mut diags);
            }
        }
    }
    for c in &prog.consts {
        // Const initializers are pure; a handle const's row must fit
        // its declared type.
        let mut ck = EffectChecker {
            fns: &fns,
            methods: &methods,
            qualified_methods: &qualified_methods,
            struct_defs: &struct_defs,
            enum_defs: &enum_defs,
            const_tys: &const_tys,
            caller: c.name.clone(),
            declared: HashSet::new(),
            return_type: c.ty.clone(),
            type_params: HashSet::new(),
            scopes: vec![HashMap::new()],
            seen: HashSet::new(),
            diags: Vec::new(),
            fstring_depth: 0,
        };
        let slot = Slot::Known(c.ty.clone());
        ck.expr_slot(&c.value, &slot, 1, 1);
        diags.extend(ck.diags);
    }
    diags
}


pub fn check_symbols_and_arity(prog: &ProgramSummary) -> Vec<Diag> {
    let mut symbols = builtin_arities();
    let mut diags: Vec<Diag> = Vec::new();
    let mut user_fns: HashSet<String> = HashSet::new();

    // Register enum variants
    for en in &prog.enums {
        for v in &en.variants {
            let ar = Arity::Exact(v.payload_types.len());
            symbols.insert(format!("{}::{}", en.name, v.name), ar);
            symbols.entry(v.name.clone()).or_insert(ar);
        }
    }

    // Register extern functions
    for ef in &prog.extern_fns {
        symbols.insert(ef.name.clone(), Arity::Exact(ef.params.len()));
    }

    // Register impl methods (Type::method)
    for imp in &prog.impls {
        for m in &imp.methods {
            let total = m.params.len();
            let non_self = m.params.iter().filter(|p| p.as_str() != "self").count();
            let ar = if non_self == total {
                Arity::Exact(total)
            } else {
                Arity::Range(non_self, total)
            };
            symbols.insert(format!("{}::{}", imp.target, m.name), ar);
        }
    }

    // Register top-level user functions & detect duplicates (E0201)
    for f in &prog.functions {
        if !user_fns.insert(f.name.clone()) {
            diags.push(Diag {
                code: "E0201",
                line: f.line,
                col: f.col,
                msg: format!("duplicate fn {}", f.name),
                fix: format!("rename {}", f.name),
            });
        } else {
            symbols.insert(f.name.clone(), Arity::Exact(f.params.len()));
            if f.is_diff {
                // @diff fn foo(...) auto-generates foo_grad(...)
                symbols.insert(format!("{}_grad", f.name), Arity::Exact(f.params.len()));
                for pi in 0..f.params.len() {
                    symbols.insert(format!("{}_d{}", f.name, pi), Arity::Exact(f.params.len()));
                }
            }
        }
    }

    let mut globals: HashSet<String> = HashSet::new();
    for c in &prog.consts {
        globals.insert(c.name.clone());
    }

        // Undefined-fn E0202 is reported even when the program has `use`
    // imports: HIR merging resolves imports into `prog`, so an unknown
    // callee is genuinely unknown (previously suppressed, which let
    // typoed calls pass `check` and fail only in the C compiler).
    let mut checker = SymbolChecker::new(&symbols, globals);
    for f in &prog.functions {
        checker.push_scope();
        for p in &f.params {
            checker.define_local(p);
        }
        checker.check_stmts(&f.body);
        checker.pop_scope();
    }
    for imp in &prog.impls {
        for m in &imp.methods {
            checker.push_scope();
            for p in &m.params {
                checker.define_local(p);
            }
            checker.check_stmts(&m.body);
            checker.pop_scope();
        }
    }

    diags.extend(checker.diags);
    diags.extend(check_effects(prog));
    if diags.is_empty() {
        diags.extend(check_stage4_types(prog));
    }
    diags
}

// ── Stage 4: Basic Type Checker (Scalar, Struct Field, Enum, Return, Call) ──

#[derive(Debug, Clone, PartialEq, Eq)]
enum SimpleTy {
    Int,
    Float,
    Bool,
    Str,
    Void,
    VecI64,
    VecF64,
    VecStr,
    MapI64,
    OwnedString,
    GenVec(Box<SimpleTy>),
    GenMap(Box<SimpleTy>, Box<SimpleTy>),
    Struct(String),
    Enum(String),
    Any,
}

impl SimpleTy {
    fn label(&self) -> String {
        match self {
            SimpleTy::Int => "i64".to_string(),
            SimpleTy::Float => "f64".to_string(),
            SimpleTy::Bool => "bool".to_string(),
            SimpleTy::Str => "str".to_string(),
            SimpleTy::Void => "void".to_string(),
            SimpleTy::VecI64 => "VecI64".to_string(),
            SimpleTy::VecF64 => "VecF64".to_string(),
            SimpleTy::VecStr => "VecStr".to_string(),
            SimpleTy::MapI64 => "MapI64".to_string(),
            SimpleTy::OwnedString => "String".to_string(),
            SimpleTy::GenVec(e) => format!("Vec<{}>", e.label()),
            SimpleTy::GenMap(k, v) => format!("HashMap<{},{}>", k.label(), v.label()),
            SimpleTy::Struct(s) => s.clone(),
            SimpleTy::Enum(e) => e.clone(),
            SimpleTy::Any => "any".to_string(),
        }
    }
    fn compat(&self, other: &SimpleTy) -> bool {
        if *self == SimpleTy::Any || *other == SimpleTy::Any {
            return true;
        }
        self == other
    }
    fn compat_with(&self, other: &SimpleTy, c_like_enums: &HashSet<String>) -> bool {
        if self.compat(other) { return true; }
        match (self, other) {
            (SimpleTy::Int, SimpleTy::Enum(e)) | (SimpleTy::Enum(e), SimpleTy::Int) => c_like_enums.contains(e),
            _ => false,
        }
    }
}

fn split_simple_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    let mut prev = '\0';
    for ch in s.chars() {
        match ch {
            '<' | '(' | '[' => { depth += 1; cur.push(ch); }
            // The `>` of a nested fn type's `->` closes nothing.
            '>' if prev == '-' => { cur.push(ch); }
            '>' | ')' | ']' => { depth -= 1; cur.push(ch); }
            ',' if depth == 0 => {
                let t = cur.trim().to_string();
                if !t.is_empty() { out.push(t); }
                cur.clear();
            }
            _ => cur.push(ch),
        }
        if !ch.is_whitespace() {
            prev = ch;
        }
    }
    let t = cur.trim().to_string();
    if !t.is_empty() { out.push(t); }
    out
}

fn parse_simple_ty(raw: &str, structs: &HashSet<String>, enums: &HashSet<String>, self_ty: Option<&str>) -> SimpleTy {
    let mut s = raw.trim();
    // Strip leading & / &mut / * / *mut / *const
    loop {
        if let Some(rest) = s.strip_prefix("&mut ") { s = rest.trim(); continue; }
        if let Some(rest) = s.strip_prefix("&mut") { s = rest.trim(); continue; }
        if let Some(rest) = s.strip_prefix('&') { s = rest.trim(); continue; }
        if let Some(rest) = s.strip_prefix("*mut ") { s = rest.trim(); continue; }
        if let Some(rest) = s.strip_prefix("*const ") { s = rest.trim(); continue; }
        if let Some(rest) = s.strip_prefix('*') { s = rest.trim(); continue; }
        break;
    }
    // Strip generic args <...> to inspect base name
    let base = match s.find('<') {
        Some(idx) => s[..idx].trim(),
        None => s,
    };
    if (base == "Vec" || base == "HashMap") && s.ends_with('>') {
        if let Some(lt) = s.find('<') {
            let args = split_simple_args(&s[lt + 1..s.len() - 1]);
            let parsed: Vec<SimpleTy> = args
                .iter()
                .map(|a| parse_simple_ty(a, structs, enums, self_ty))
                .collect();
            if base == "Vec" && parsed.len() == 1 {
                return SimpleTy::GenVec(Box::new(parsed.into_iter().next().unwrap()));
            }
            if base == "HashMap" && parsed.len() == 2 {
                let mut it = parsed.into_iter();
                return SimpleTy::GenMap(
                    Box::new(it.next().unwrap()),
                    Box::new(it.next().unwrap()),
                );
            }
            return SimpleTy::Any;
        }
    }
    if base == "Self" {
        if let Some(st) = self_ty {
            if structs.contains(st) { return SimpleTy::Struct(st.to_string()); }
            if enums.contains(st) { return SimpleTy::Enum(st.to_string()); }
        }
        return SimpleTy::Any;
    }
    match base {
        "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8" | "usize" | "isize" => SimpleTy::Int,
        "f64" | "f32" => SimpleTy::Float,
        "bool" => SimpleTy::Bool,
        "str" => SimpleTy::Str,
        "String" => SimpleTy::OwnedString,
        "void" | "()" | "" => SimpleTy::Void,
        "VecI64" => SimpleTy::VecI64,
        "VecF64" => SimpleTy::VecF64,
        "VecStr" => SimpleTy::VecStr,
        "MapI64" => SimpleTy::MapI64,
        other => {
            if structs.contains(other) {
                SimpleTy::Struct(other.to_string())
            } else if enums.contains(other) {
                SimpleTy::Enum(other.to_string())
            } else {
                SimpleTy::Any
            }
        }
    }
}

fn builtin_ret_ty(name: &str) -> SimpleTy {
    match name {
        "str_len" | "str_find" | "str_byte_at" | "str_parse_i64" | "str_hash"
        | "argc" | "now_ns" | "count_lines" | "count_words"
        | "vec_i64_len" | "vec_i64_get" | "vec_i64_pop" | "vec_f64_len"
        | "vec_str_len" | "map_i64_len" | "map_i64_get" | "string_len"
        | "proc_run" | "proc_exec" | "fs_last_error" | "rand_next" | "rand_below" | "rand_range"
        | "time_monotonic_ms" | "time_unix_ms" | "json_get_i64"
        | "net_tcp_listen" | "net_tcp_local_port" | "net_tcp_accept" | "net_tcp_connect" | "net_tcp_send" => SimpleTy::Int,
        "str_eq" | "str_starts_with" | "str_is_i64" | "fs_write"
        | "map_i64_set" | "map_i64_has" | "map_i64_del"
        | "string_is_empty" | "string_eq" | "fs_write_string" | "fs_exists" | "fs_remove" | "env_has"
        | "fs_try_write_string" | "fs_try_remove" | "rand_bool" | "hex_is_valid" | "base64_is_valid"
        | "json_is_valid" | "json_has_key" | "json_get_bool" => SimpleTy::Bool,
        "str_concat" | "str_slice" | "argv" | "fs_read" | "vec_str_get" | "vec_str_pop" | "string_as_str" => SimpleTy::Str,
        "sqrt" | "sin" | "cos" | "exp" | "log" | "tanh" | "fabs" | "abs" | "pow"
        | "vec_f64_get" | "vec_f64_pop" | "ad_scalar" | "now_ms" | "rand_f64" | "json_get_f64" => SimpleTy::Float,
        "vec_i64_new" => SimpleTy::VecI64,
        "vec_f64_new" => SimpleTy::VecF64,
        "vec_str_new" | "vec_str_clone" | "map_i64_keys" | "fs_list_dir" | "fs_try_list_dir" | "env_args" | "str_split_lines" => SimpleTy::VecStr,
        "map_i64_new" | "map_i64_clone" => SimpleTy::MapI64,
        "string_new" | "string_from" | "string_clone" | "fs_read_to_string" | "fs_try_read_to_string" | "env_get" | "env_cwd"
        | "hex_encode" | "hex_decode" | "base64_encode" | "base64_decode"
        | "json_escape" | "json_get_str" | "net_tcp_recv" => SimpleTy::OwnedString,
        "print" | "println" | "assert" | "assert_eq" | "assert_near" | "panic"
        | "string_push_str" | "string_clear" | "string_free" | "proc_exit" | "time_sleep_ms" | "net_tcp_close" => SimpleTy::Void,
        _ => SimpleTy::Any,
    }
}

struct Stage4Checker<'a> {
    struct_fields: &'a HashMap<String, HashMap<String, SimpleTy>>,
    enum_variants: &'a HashMap<String, HashMap<String, Vec<SimpleTy>>>,
    fn_sigs: &'a HashMap<String, (Vec<SimpleTy>, SimpleTy)>,
    method_sigs: &'a HashMap<(String, String), (Vec<SimpleTy>, SimpleTy)>,
    struct_names: &'a HashSet<String>,
    enum_names: &'a HashSet<String>,
    c_like_enums: &'a HashSet<String>,
    const_tys: &'a HashMap<String, SimpleTy>,
    scopes: Vec<HashMap<String, SimpleTy>>,
    cur_ret: SimpleTy,
    cur_self: Option<String>,
    diags: Vec<Diag>,
}

impl<'a> Stage4Checker<'a> {
    fn push_scope(&mut self) { self.scopes.push(HashMap::new()); }
    fn pop_scope(&mut self) { self.scopes.pop(); }
    fn def(&mut self, name: &str, ty: SimpleTy) {
        if let Some(s) = self.scopes.last_mut() {
            s.insert(name.to_string(), ty);
        }
    }
    fn lookup(&self, name: &str) -> SimpleTy {
        for s in self.scopes.iter().rev() {
            if let Some(t) = s.get(name) { return t.clone(); }
        }
        if let Some(t) = self.const_tys.get(name) { return t.clone(); }
        SimpleTy::Any
    }
    fn err(&mut self, code: &'static str, line: usize, col: usize, msg: String, fix: &str) {
        self.diags.push(Diag { code, line, col, msg, fix: fix.to_string() });
    }

    fn infer_expr(&mut self, e: &Expr, line: usize, col: usize) -> SimpleTy {
        match e {
            Expr::Int(_) => SimpleTy::Int,
            Expr::Float(_) => SimpleTy::Float,
            Expr::Bool(_) => SimpleTy::Bool,
            Expr::Str(_) | Expr::FString(_) => SimpleTy::Str,
            Expr::Ident(name) => self.lookup(name),
            Expr::Path(segs) => {
                if segs.len() == 2 {
                    let ename = &segs[0];
                    let vname = &segs[1];
                    if let Some(vmap) = self.enum_variants.get(ename) {
                        if !vmap.contains_key(vname) {
                            self.err("E0202", line, col, format!("{} has no variant {}", ename, vname), &format!("use a declared {} variant or add {}", ename, vname));
                        }
                        return SimpleTy::Enum(ename.clone());
                    }
                }
                SimpleTy::Any
            }
            Expr::Cast { expr, ty } => {
                let _ = self.infer_expr(expr, line, col);
                parse_simple_ty(ty, self.struct_names, self.enum_names, self.cur_self.as_deref())
            }
            Expr::Unary { op, operand } => {
                let ot = self.infer_expr(operand, line, col);
                match op.as_str() {
                    "!" => {
                        if !ot.compat_with(&SimpleTy::Bool, self.c_like_enums) {
                            self.err("E0201", line, col, format!("! expected bool, got {}", ot.label()), "apply ! to a bool");
                        }
                        SimpleTy::Bool
                    }
                    "-" => ot,
                    _ => ot,
                }
            }
            Expr::Binary { op, left, right } => {
                let lt = self.infer_expr(left, line, col);
                let rt = self.infer_expr(right, line, col);
                match op.as_str() {
                    "==" | "!=" | "<" | "<=" | ">" | ">=" => SimpleTy::Bool,
                    "&&" | "||" => {
                        if !lt.compat_with(&SimpleTy::Bool, self.c_like_enums) {
                            self.err("E0201", line, col, format!("{} lhs expected bool, got {}", op, lt.label()), &format!("make the {} lhs a bool", op));
                        }
                        if !rt.compat_with(&SimpleTy::Bool, self.c_like_enums) {
                            self.err("E0201", line, col, format!("{} rhs expected bool, got {}", op, rt.label()), &format!("make the {} rhs a bool", op));
                        }
                        SimpleTy::Bool
                    }
                    "+" | "-" | "*" | "/" | "%" => {
                        if lt == SimpleTy::Str || rt == SimpleTy::Str || lt == SimpleTy::Bool || rt == SimpleTy::Bool {
                            self.err("E0201", line, col, format!("invalid op {} on {}, {}", op, lt.label(), rt.label()), "use numeric operands (convert str/bool first)");
                            return SimpleTy::Any;
                        }
                        if lt == SimpleTy::Float || rt == SimpleTy::Float {
                            SimpleTy::Float
                        } else if lt == SimpleTy::Int && rt == SimpleTy::Int {
                            SimpleTy::Int
                        } else {
                            SimpleTy::Any
                        }
                    }
                    _ => SimpleTy::Any,
                }
            }
            Expr::Field { object, field } => {
                let ot = self.infer_expr(object, line, col);
                if let SimpleTy::Struct(ref sname) = ot {
                    if let Some(fmap) = self.struct_fields.get(sname) {
                        if let Some(fty) = fmap.get(field) {
                            return fty.clone();
                        } else {
                            self.err("E0202", line, col, format!("{} has no field {}", sname, field), &format!("use a declared {} field or add {}", sname, field));
                            return SimpleTy::Any;
                        }
                    }
                }
                SimpleTy::Any
            }
            Expr::StructLit { name, fields } => {
                let mut seen: HashSet<String> = HashSet::new();
                let mut fvals: Vec<(String, SimpleTy)> = Vec::new();
                for (fname, fexpr) in fields {
                    let ft = self.infer_expr(fexpr, line, col);
                    seen.insert(fname.clone());
                    fvals.push((fname.clone(), ft));
                }
                if let Some(fmap) = self.struct_fields.get(name) {
                    for (fname, got_ty) in &fvals {
                        match fmap.get(fname) {
                            None => self.err("E0202", line, col, format!("{} has no field {}", name, fname), &format!("use a declared {} field or add {}", name, fname)),
                            Some(exp_ty) => {
                                if !exp_ty.compat_with(got_ty, self.c_like_enums) {
                                    self.err("E0201", line, col, format!("field {} expected {}, got {}", fname, exp_ty.label(), got_ty.label()), &format!("give {} type {}", fname, exp_ty.label()));
                                }
                            }
                        }
                    }
                    for req in fmap.keys() {
                        if !seen.contains(req) {
                            self.err("E0201", line, col, format!("{} missing field {}", name, req), &format!("add {}", req));
                        }
                    }
                    return SimpleTy::Struct(name.clone());
                }
                SimpleTy::Any
            }
            Expr::Call { callee, args, line: cl, col: cc } => {
                let arg_tys: Vec<SimpleTy> = args.iter().map(|a| self.infer_expr(a, *cl, *cc)).collect();
                match callee.as_ref() {
                    Expr::Ident(fname) => {
                        if let Some((ptys, rty)) = self.fn_sigs.get(fname) {
                            if ptys.len() == arg_tys.len() {
                                for (idx, (pt, at)) in ptys.iter().zip(arg_tys.iter()).enumerate() {
                                    if !pt.compat_with(at, self.c_like_enums) {
                                        self.err("E0201", *cl, *cc, format!("{} arg {} expected {}, got {}", fname, idx, pt.label(), at.label()), &format!("give arg {} type {}", idx, pt.label()));
                                    }
                                }
                            }
                            return rty.clone();
                        }
                        builtin_ret_ty(fname)
                    }
                    Expr::Path(segs) if segs.len() == 2 => {
                        let ename = &segs[0];
                        let vname = &segs[1];
                        if let Some(vmap) = self.enum_variants.get(ename) {
                            match vmap.get(vname) {
                                None => self.err("E0202", *cl, *cc, format!("{} has no variant {}", ename, vname), &format!("use a declared {} variant or add {}", ename, vname)),
                                Some(ptys) => {
                                    if ptys.len() == arg_tys.len() {
                                        for (idx, (pt, at)) in ptys.iter().zip(arg_tys.iter()).enumerate() {
                                            if !pt.compat_with(at, self.c_like_enums) {
                                                self.err("E0201", *cl, *cc, format!("{}::{} arg {} expected {}, got {}", ename, vname, idx, pt.label(), at.label()), &format!("give arg {} type {}", idx, pt.label()));
                                            }
                                        }
                                    }
                                }
                            }
                            return SimpleTy::Enum(ename.clone());
                        }
                        if let Some((_, rty)) = self.method_sigs.get(&(ename.clone(), vname.clone())) {
                            return rty.clone();
                        }
                        SimpleTy::Any
                    }
                    _ => SimpleTy::Any,
                }
            }
            Expr::MethodCall { receiver, method, args } => {
                let rty = self.infer_expr(receiver, line, col);
                for a in args { self.infer_expr(a, line, col); }
                match rty {
                    SimpleTy::VecI64 => match method.as_str() {
                        "len" | "get" | "pop" | "sum" | "min" | "max" | "fold" => SimpleTy::Int,
                        "map" | "filter" => SimpleTy::VecI64,
                        "push" | "set" | "clear" | "free" => SimpleTy::Void,
                        _ => SimpleTy::Any,
                    },
                    SimpleTy::VecF64 => match method.as_str() {
                        "len" => SimpleTy::Int,
                        "get" | "sum" | "min" | "max" | "fold" => SimpleTy::Float,
                        "map" | "filter" => SimpleTy::VecF64,
                        "push" | "set" | "clear" | "free" => SimpleTy::Void,
                        _ => SimpleTy::Any,
                    },
                    SimpleTy::VecStr => match method.as_str() {
                        "len" => SimpleTy::Int,
                        "get" | "pop" => SimpleTy::Str,
                        "clone" => SimpleTy::VecStr,
                        "push" | "set" | "clear" | "free" => SimpleTy::Void,
                        _ => SimpleTy::Any,
                    },
                    SimpleTy::MapI64 => match method.as_str() {
                        "len" | "get" => SimpleTy::Int,
                        "set" | "has" | "del" => SimpleTy::Bool,
                        "clone" => SimpleTy::MapI64,
                        "keys" => SimpleTy::VecStr,
                        "clear" | "free" => SimpleTy::Void,
                        _ => SimpleTy::Any,
                    },
                    SimpleTy::OwnedString => match method.as_str() {
                        "len" => SimpleTy::Int,
                        "is_empty" | "eq" => SimpleTy::Bool,
                        "as_str" => SimpleTy::Str,
                        "clone" => SimpleTy::OwnedString,
                        "push_str" | "clear" | "free" => SimpleTy::Void,
                        _ => SimpleTy::Any,
                    },
                    SimpleTy::GenVec(ref elem) => match method.as_str() {
                        "len" => SimpleTy::Int,
                        "is_empty" | "contains" => SimpleTy::Bool,
                        "get" => (**elem).clone(),
                        "pop" => SimpleTy::Enum("Option".to_string()),
                        "clone" | "map" | "filter" => SimpleTy::GenVec(elem.clone()),
                        "push" | "set" | "clear" | "sort" | "free" => SimpleTy::Void,
                        _ => SimpleTy::Any,
                    },
                    SimpleTy::GenMap(ref k, ref v) => match method.as_str() {
                        "len" => SimpleTy::Int,
                        "is_empty" | "insert" | "set" | "has" | "del" => SimpleTy::Bool,
                        "get" => SimpleTy::Enum("Option".to_string()),
                        "keys" => SimpleTy::GenVec(Box::new(
                            if **k == SimpleTy::Str { SimpleTy::OwnedString } else { (**k).clone() },
                        )),
                        "clone" => SimpleTy::GenMap(k.clone(), v.clone()),
                        "clear" | "free" => SimpleTy::Void,
                        _ => SimpleTy::Any,
                    },
                    SimpleTy::Struct(ref sname) => {
                        if let Some((_, ret)) = self.method_sigs.get(&(sname.clone(), method.clone())) {
                            ret.clone()
                        } else {
                            SimpleTy::Any
                        }
                    }
                    _ => SimpleTy::Any,
                }
            }
            Expr::Index { object, index } => {
                let ot = self.infer_expr(object, line, col);
                self.infer_expr(index, line, col);
                match ot {
                    SimpleTy::VecI64 => SimpleTy::Int,
                    SimpleTy::VecF64 => SimpleTy::Float,
                    SimpleTy::VecStr => SimpleTy::Str,
                    SimpleTy::GenVec(ref e) => (**e).clone(),
                    SimpleTy::GenMap(_, _) => SimpleTy::Enum("Option".to_string()),
                    _ => SimpleTy::Any,
                }
            }
            Expr::ArrayLit(els) => {
                let mut first = SimpleTy::Any;
                for (i, el) in els.iter().enumerate() {
                    let t = self.infer_expr(el, line, col);
                    if i == 0 { first = t; }
                }
                match first {
                    SimpleTy::Int => SimpleTy::VecI64,
                    SimpleTy::Float => SimpleTy::VecF64,
                    SimpleTy::Str => SimpleTy::VecStr,
                    _ => SimpleTy::Any,
                }
            }
            Expr::TupleLit(els) => {
                for el in els { self.infer_expr(el, line, col); }
                SimpleTy::Any
            }
            Expr::Try(inner) => { self.infer_expr(inner, line, col); SimpleTy::Any }
            Expr::Launch { cfg_args, args, line: ll, col: lc, .. } => {
                for a in cfg_args { self.infer_expr(a, *ll, *lc); }
                for a in args { self.infer_expr(a, *ll, *lc); }
                SimpleTy::Void
            }
            Expr::IfExpr { cond, then_e, else_e } => {
                let ct = self.infer_expr(cond, line, col);
                if !ct.compat_with(&SimpleTy::Bool, self.c_like_enums) {
                    self.err("E0201", line, col, format!("if cond expected bool, got {}", ct.label()), "make the if condition a bool");
                }
                let tt = self.infer_expr(then_e, line, col);
                let _et = self.infer_expr(else_e, line, col);
                tt
            }
            Expr::Match { scrutinee, arm_bodies, .. } => {
                self.infer_expr(scrutinee, line, col);
                for ab in arm_bodies {
                    self.push_scope();
                    self.check_stmts(ab, false, line, col);
                    self.pop_scope();
                }
                SimpleTy::Any
            }
            Expr::Closure { params, body, .. } => {
                self.push_scope();
                for p in params { self.def(p, SimpleTy::Any); }
                let prev = self.cur_ret.clone();
                self.cur_ret = SimpleTy::Any;
                self.check_stmts(body, false, line, col);
                self.cur_ret = prev;
                self.pop_scope();
                SimpleTy::Any
            }
        }
    }


    /// Item types for a for-each head in this lightweight pass (mirrors
    /// ailc-typeck, which owns arity/iterability diagnostics).
    fn simple_iter_types(&mut self, iter: &Expr, line: usize, col: usize) -> Vec<SimpleTy> {
        if let Expr::MethodCall { receiver, method, args } = iter {
            match method.as_str() {
                "enumerate" if args.is_empty() => {
                    let mut out = vec![SimpleTy::Int];
                    out.extend(self.simple_iter_types(receiver, line, col));
                    return out;
                }
                "take" | "skip" if args.len() == 1 => {
                    self.infer_expr(&args[0], line, col);
                    return self.simple_iter_types(receiver, line, col);
                }
                "zip" if args.len() == 1 => {
                    let a = self.simple_iter_types(receiver, line, col);
                    let b = self.simple_iter_types(&args[0], line, col);
                    return vec![
                        a.into_iter().next().unwrap_or(SimpleTy::Any),
                        b.into_iter().next().unwrap_or(SimpleTy::Any),
                    ];
                }
                _ => {}
            }
        }
        let inner = match iter {
            Expr::Unary { op, operand } if op == "&" || op == "&mut" => operand.as_ref(),
            other => other,
        };
        match self.infer_expr(inner, line, col) {
            SimpleTy::VecI64 => vec![SimpleTy::Int],
            SimpleTy::VecF64 => vec![SimpleTy::Float],
            SimpleTy::VecStr | SimpleTy::Str | SimpleTy::OwnedString => vec![SimpleTy::Str],
            SimpleTy::MapI64 => vec![SimpleTy::Str, SimpleTy::Int],
            SimpleTy::GenVec(ref e) => vec![(**e).clone()],
            SimpleTy::GenMap(ref k, ref v) => vec![(**k).clone(), (**v).clone()],
            _ => vec![SimpleTy::Any],
        }
    }

    fn check_stmts(&mut self, stmts: &[Stmt], is_fn_body: bool, fn_line: usize, fn_col: usize) {
        let len = stmts.len();
        for (idx, st) in stmts.iter().enumerate() {
            let is_tail = is_fn_body && idx + 1 == len;
            match st {
                Stmt::Let { name, ty, value, line, col, .. } => {
                    let vt = self.infer_expr(value, *line, *col);
                    let final_ty = if let Some(ref raw_ty) = ty {
                        let ann = parse_simple_ty(raw_ty, self.struct_names, self.enum_names, self.cur_self.as_deref());
                        if !ann.compat_with(&vt, self.c_like_enums) {
                            self.err("E0201", *line, *col, format!("let {} expected {}, got {}", name, ann.label(), vt.label()), &format!("give {} type {} or change its annotation", name, ann.label()));
                        }
                        if ann != SimpleTy::Any { ann } else { vt }
                    } else {
                        vt
                    };
                    if name.starts_with('(') && name.ends_with(')') {
                        for part in name[1..name.len()-1].split(',') {
                            let p = part.trim();
                            if !p.is_empty() { self.def(p, SimpleTy::Any); }
                        }
                    } else {
                        self.def(name, final_ty);
                    }
                }
                Stmt::Assign { value, .. } => {
                    self.infer_expr(value, fn_line, fn_col);
                }
                Stmt::Return { value, line, col } => {
                    let got = match value {
                        Some(v) => self.infer_expr(v, *line, *col),
                        None => SimpleTy::Void,
                    };
                    if !self.cur_ret.compat_with(&got, self.c_like_enums) {
                        self.err("E0201", *line, *col, format!("return expected {}, got {}", self.cur_ret.label(), got.label()), &format!("return a {}", self.cur_ret.label()));
                    }
                }
                Stmt::If { cond, then_body, else_body } => {
                    let ct = self.infer_expr(cond, fn_line, fn_col);
                    if !ct.compat_with(&SimpleTy::Bool, self.c_like_enums) {
                        self.err("E0201", fn_line, fn_col, format!("if cond expected bool, got {}", ct.label()), "make the if condition a bool");
                    }
                    self.push_scope();
                    self.check_stmts(then_body, false, fn_line, fn_col);
                    self.pop_scope();
                    self.push_scope();
                    self.check_stmts(else_body, false, fn_line, fn_col);
                    self.pop_scope();
                }
                Stmt::While { cond, body } => {
                    let ct = self.infer_expr(cond, fn_line, fn_col);
                    if !ct.compat_with(&SimpleTy::Bool, self.c_like_enums) {
                        self.err("E0201", fn_line, fn_col, format!("while cond expected bool, got {}", ct.label()), "make the while condition a bool");
                    }
                    self.push_scope();
                    self.check_stmts(body, false, fn_line, fn_col);
                    self.pop_scope();
                }
                Stmt::For { var, start, end, body, .. } => {
                    self.infer_expr(start, fn_line, fn_col);
                    self.infer_expr(end, fn_line, fn_col);
                    self.push_scope();
                    self.def(var, SimpleTy::Int);
                    self.check_stmts(body, false, fn_line, fn_col);
                    self.pop_scope();
                }
                Stmt::ForEach { vars, iter, body, line, col } => {
                    let item_tys = self.simple_iter_types(iter, *line, *col);
                    self.push_scope();
                    for (i, v) in vars.iter().enumerate() {
                        self.def(v, item_tys.get(i).cloned().unwrap_or(SimpleTy::Any));
                    }
                    self.check_stmts(body, false, fn_line, fn_col);
                    self.pop_scope();
                }
                Stmt::Loop { body } | Stmt::Spawn { body } => {
                    self.push_scope();
                    self.check_stmts(body, false, fn_line, fn_col);
                    self.pop_scope();
                }
                Stmt::Break | Stmt::Continue => {}
                Stmt::Expr(e) => {
                    let et = self.infer_expr(e, fn_line, fn_col);
                    if is_tail && self.cur_ret != SimpleTy::Void && self.cur_ret != SimpleTy::Any {
                        if !self.cur_ret.compat_with(&et, self.c_like_enums) {
                            self.err("E0201", fn_line, fn_col, format!("return expected {}, got {}", self.cur_ret.label(), et.label()), &format!("return a {}", self.cur_ret.label()));
                        }
                    }
                }
            }
        }
    }
}

pub fn check_stage4_types(prog: &ProgramSummary) -> Vec<Diag> {
    let struct_names: HashSet<String> = prog.structs.iter().map(|s| s.name.clone()).collect();
    let enum_names: HashSet<String> = prog.enums.iter().map(|e| e.name.clone()).collect();
    let c_like_enums: HashSet<String> = prog.enums.iter()
        .filter(|e| e.variants.iter().all(|v| v.payload_types.is_empty()))
        .map(|e| e.name.clone())
        .collect();

    let mut struct_fields: HashMap<String, HashMap<String, SimpleTy>> = HashMap::new();
    for st in &prog.structs {
        let mut fm = HashMap::new();
        for (fnm, fty) in &st.fields {
            fm.insert(fnm.clone(), parse_simple_ty(fty, &struct_names, &enum_names, Some(&st.name)));
        }
        struct_fields.insert(st.name.clone(), fm);
    }

    let mut enum_variants: HashMap<String, HashMap<String, Vec<SimpleTy>>> = HashMap::new();
    for en in &prog.enums {
        let mut vm = HashMap::new();
        for v in &en.variants {
            let ptys: Vec<SimpleTy> = v.payload_types.iter()
                .map(|t| parse_simple_ty(t, &struct_names, &enum_names, Some(&en.name)))
                .collect();
            vm.insert(v.name.clone(), ptys);
        }
        enum_variants.insert(en.name.clone(), vm);
    }

    let mut fn_sigs: HashMap<String, (Vec<SimpleTy>, SimpleTy)> = HashMap::new();
    for f in &prog.functions {
        let ptys: Vec<SimpleTy> = f.param_types.iter()
            .map(|(_, t)| parse_simple_ty(t, &struct_names, &enum_names, None))
            .collect();
        let rty = parse_simple_ty(&f.return_type, &struct_names, &enum_names, None);
        fn_sigs.insert(f.name.clone(), (ptys, rty));
    }
    for ef in &prog.extern_fns {
        let ptys: Vec<SimpleTy> = ef.param_types.iter()
            .map(|(_, t)| parse_simple_ty(t, &struct_names, &enum_names, None))
            .collect();
        let rty = parse_simple_ty(&ef.return_type, &struct_names, &enum_names, None);
        fn_sigs.insert(ef.name.clone(), (ptys, rty));
    }

    let mut method_sigs: HashMap<(String, String), (Vec<SimpleTy>, SimpleTy)> = HashMap::new();
    for imp in &prog.impls {
        for m in &imp.methods {
            let ptys: Vec<SimpleTy> = m.param_types.iter()
                .map(|(_, t)| parse_simple_ty(t, &struct_names, &enum_names, Some(&imp.target)))
                .collect();
            let rty = parse_simple_ty(&m.return_type, &struct_names, &enum_names, Some(&imp.target));
            method_sigs.insert((imp.target.clone(), m.name.clone()), (ptys, rty));
        }
    }

    let mut const_tys: HashMap<String, SimpleTy> = HashMap::new();
    for c in &prog.consts {
        const_tys.insert(c.name.clone(), parse_simple_ty(&c.ty, &struct_names, &enum_names, None));
    }

    let mut tc = Stage4Checker {
        struct_fields: &struct_fields,
        enum_variants: &enum_variants,
        fn_sigs: &fn_sigs,
        method_sigs: &method_sigs,
        struct_names: &struct_names,
        enum_names: &enum_names,
        c_like_enums: &c_like_enums,
        const_tys: &const_tys,
        scopes: Vec::new(),
        cur_ret: SimpleTy::Void,
        cur_self: None,
        diags: Vec::new(),
    };

    for f in &prog.functions {
        if f.body.is_empty() { continue; }
        tc.cur_self = None;
        tc.cur_ret = parse_simple_ty(&f.return_type, &struct_names, &enum_names, None);
        tc.push_scope();
        for (pn, pt) in &f.param_types {
            let sty = parse_simple_ty(pt, &struct_names, &enum_names, None);
            tc.def(pn, sty);
        }
        tc.check_stmts(&f.body, true, f.line, f.col);
        tc.pop_scope();
    }

    for imp in &prog.impls {
        for m in &imp.methods {
            if m.body.is_empty() { continue; }
            tc.cur_self = Some(imp.target.clone());
            tc.cur_ret = parse_simple_ty(&m.return_type, &struct_names, &enum_names, Some(&imp.target));
            tc.push_scope();
            for (pn, pt) in &m.param_types {
                let sty = parse_simple_ty(pt, &struct_names, &enum_names, Some(&imp.target));
                tc.def(pn, sty);
            }
            tc.check_stmts(&m.body, true, m.line, m.col);
            tc.pop_scope();
        }
    }

    tc.diags
}

