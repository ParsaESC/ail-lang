//! AIL v4.8.0 Native Rust Full Type Checker & Inference Engine (`ailc-typeck`).
//! Zero external crate dependencies — compiles directly via `rustc` in `ailc-rs/build.sh`.
//!
//! Checks:
//! 1. Generics & demand-driven monomorphization (`Option<T>`, `Result<T, E>`, user `<T>`).
//! 2. Traits & bounds (`E0205` on missing trait impl methods, arity mismatches, unsatisfied `<T: Trait>` bounds).
//! 3. ADTs & exhaustive `match` (`E0204` across user enums & prelude `Option`/`Result`, plus payload bindings).
//! 4. Closures & `?` propagation (contextual param inference, FnMut/FnOnce owned captures, escaping heap handles, `?` validation).
//! 5. Contracts (`@pre` / `@post` typed as `bool`, with `result` bound to function return type in `@post`).
//! 6. Undefined variables (`E0202`, scope-correct incl. f-string interpolations and assign targets).

extern crate ailc_parser;

use ailc_parser::{Diag, EnumDecl, Expr, FnDecl, GenericParam, MatchPattern, ProgramSummary, Stmt, StructDecl, TraitDecl};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    Int,
    Float,
    Bool,
    Str,
    OwnedString,
    Void,
    VecI64,
    VecF64,
    VecStr,
    MapI64,
    Tensor,
    Arena,
    Mutex,
    Channel,
    Struct(String, Vec<Ty>),
    Enum(String, Vec<Ty>),
    /// Function handle with its effect row: `@fs fn(P) -> R`;
    /// empty row = pure handle.
    Fn(Vec<Ty>, Box<Ty>, Vec<String>),
    /// Raw pointer `*mut T` / `*const T` (e.g. `arena_alloc` result).
    Ptr(Box<Ty>),
    /// Trait object `dyn Trait` (Phase 3 slice 4): owned heap box + vtable.
    Dyn(String),
    TypeParam(String),
    Any,
}

impl Ty {
    pub fn label(&self) -> String {
        match self {
            Ty::Int => "i64".to_string(),
            Ty::Float => "f64".to_string(),
            Ty::Bool => "bool".to_string(),
            Ty::Str => "str".to_string(),
            Ty::OwnedString => "String".to_string(),
            Ty::Void => "void".to_string(),
            Ty::VecI64 => "VecI64".to_string(),
            Ty::VecF64 => "VecF64".to_string(),
            Ty::VecStr => "VecStr".to_string(),
            Ty::MapI64 => "MapI64".to_string(),
            Ty::Tensor => "Tensor".to_string(),
            Ty::Arena => "Arena".to_string(),
            Ty::Mutex => "Mutex".to_string(),
            Ty::Channel => "Channel".to_string(),
            Ty::Struct(n, args) | Ty::Enum(n, args) => {
                if args.is_empty() {
                    n.clone()
                } else {
                    let inner: Vec<String> = args.iter().map(|a| a.label()).collect();
                    format!("{}<{}>", n, inner.join(","))
                }
            }
            Ty::Fn(ps, r, effs) => {
                let inner: Vec<String> = ps.iter().map(|a| a.label()).collect();
                let row: String = effs.iter().map(|e| format!("@{} ", e)).collect();
                format!("{}fn({})->{}", row, inner.join(","), r.label())
            }
            Ty::Ptr(inner) => format!("*mut {}", inner.label()),
            Ty::Dyn(t) => format!("dyn {}", t),
            Ty::TypeParam(n) => n.clone(),
            Ty::Any => "any".to_string(),
        }
    }

    pub fn base_name(&self) -> Option<String> {
        match self {
            Ty::Int => Some("i64".to_string()),
            Ty::Float => Some("f64".to_string()),
            Ty::Bool => Some("bool".to_string()),
            Ty::Str => Some("str".to_string()),
            Ty::OwnedString => Some("String".to_string()),
            Ty::VecI64 => Some("VecI64".to_string()),
            Ty::VecF64 => Some("VecF64".to_string()),
            Ty::VecStr => Some("VecStr".to_string()),
            Ty::MapI64 => Some("MapI64".to_string()),
            Ty::Struct(n, _) | Ty::Enum(n, _) => Some(n.clone()),
            Ty::Dyn(t) => Some(format!("dyn {}", t)),
            _ => None,
        }
    }

    pub fn is_non_copy(&self) -> bool {
        if let Ty::Struct(n, _) = self {
            if n == "Vec" || n == "HashMap" {
                return true;
            }
        }
        matches!(
            self,
            Ty::Fn(_, _, _)
                | Ty::Dyn(_)
                | Ty::OwnedString
                | Ty::VecI64
                | Ty::VecF64
                | Ty::VecStr
                | Ty::MapI64
                | Ty::Tensor
                | Ty::Arena
                | Ty::Mutex
                | Ty::Channel
        )
    }

    /// Generic collection views: `Vec<T>` / `HashMap<K, V>` are carried
    /// as `Struct(name, args)` so substitution/unification/compat work.
    pub fn vec_elem(&self) -> Option<Ty> {
        if let Ty::Struct(n, a) = self {
            if n == "Vec" && a.len() == 1 {
                return Some(a[0].clone());
            }
        }
        None
    }
    pub fn map_kv(&self) -> Option<(Ty, Ty)> {
        if let Ty::Struct(n, a) = self {
            if n == "HashMap" && a.len() == 2 {
                return Some((a[0].clone(), a[1].clone()));
            }
        }
        None
    }

    pub fn substitute(&self, env: &HashMap<String, Ty>) -> Ty {
        match self {
            Ty::TypeParam(name) => env.get(name).cloned().unwrap_or_else(|| self.clone()),
            Ty::Struct(n, args) => Ty::Struct(n.clone(), args.iter().map(|a| a.substitute(env)).collect()),
            Ty::Enum(n, args) => Ty::Enum(n.clone(), args.iter().map(|a| a.substitute(env)).collect()),
            Ty::Fn(ps, r, effs) => Ty::Fn(
                ps.iter().map(|a| a.substitute(env)).collect(),
                Box::new(r.substitute(env)),
                effs.clone(),
            ),
            Ty::Ptr(inner) => Ty::Ptr(Box::new(inner.substitute(env))),
            _ => self.clone(),
        }
    }

    pub fn compat_with(&self, other: &Ty, c_like_enums: &HashSet<String>) -> bool {
        if matches!(self, Ty::Any | Ty::TypeParam(_)) || matches!(other, Ty::Any | Ty::TypeParam(_)) {
            return true;
        }
        if self == other {
            return true;
        }
        if matches!((self, other), (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int)) {
            return true;
        }
        if let (Ty::Enum(e, _), Ty::Int) | (Ty::Int, Ty::Enum(e, _)) = (self, other) {
            if c_like_enums.contains(e) {
                return true;
            }
        }
        if let (Ty::Struct(n1, a1), Ty::Struct(n2, a2)) = (self, other) {
            if n1 == n2 {
                if a1.is_empty() || a2.is_empty() || a1.len() != a2.len() {
                    return true;
                }
                return a1.iter().zip(a2.iter()).all(|(x, y)| x.compat_with(y, c_like_enums));
            }
        }
        if let (Ty::Fn(p1, r1, e1), Ty::Fn(p2, r2, e2)) = (self, other) {
            // Row subtyping: the value's effects (e2) must fit the
            // slot's row (e1); params contravariant, return covariant.
            return p1.len() == p2.len()
                && e2.iter().all(|e| e1.contains(e))
                && p1.iter().zip(p2.iter()).all(|(x, y)| y.compat_with(x, c_like_enums))
                && r1.compat_with(r2, c_like_enums);
        }
        if let (Ty::Enum(n1, a1), Ty::Enum(n2, a2)) = (self, other) {
            if n1 == n2 {
                if a1.is_empty() || a2.is_empty() || a1.len() != a2.len() {
                    return true;
                }
                return a1.iter().zip(a2.iter()).all(|(x, y)| x.compat_with(y, c_like_enums));
            }
        }
        false
    }
}

fn split_top_level_comma(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut angle = 0usize;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut prev = '\0';
    for ch in s.chars() {
        match ch {
            '<' => { angle += 1; cur.push(ch); }
            '>' => { if angle > 0 && prev != '-' { angle -= 1; } cur.push(ch); }
            '(' => { paren += 1; cur.push(ch); }
            ')' => { if paren > 0 { paren -= 1; } cur.push(ch); }
            '[' => { bracket += 1; cur.push(ch); }
            ']' => { if bracket > 0 { bracket -= 1; } cur.push(ch); }
            ',' if angle == 0 && paren == 0 && bracket == 0 => {
                let t = cur.trim().to_string();
                if !t.is_empty() { out.push(t); }
                cur.clear();
            }
            _ => cur.push(ch),
        }
        if !ch.is_whitespace() { prev = ch; }
    }
    let t = cur.trim().to_string();
    if !t.is_empty() { out.push(t); }
    out
}

fn parse_ty(
    raw: &str,
    structs: &HashSet<String>,
    enums: &HashSet<String>,
    type_params: &HashSet<String>,
    self_ty: Option<&str>,
) -> Ty {
    let mut s = raw.trim();
    // Raw pointers keep their pointee: `*mut i64` is Ty::Ptr(Int), not Int.
    if let Some(r) = s.strip_prefix("*mut") {
        return Ty::Ptr(Box::new(parse_ty(r.trim(), structs, enums, type_params, self_ty)));
    }
    if let Some(r) = s.strip_prefix("*const") {
        return Ty::Ptr(Box::new(parse_ty(r.trim(), structs, enums, type_params, self_ty)));
    }
    loop {
        if let Some(r) = s.strip_prefix("&mut") { s = r.trim(); }
        else if let Some(r) = s.strip_prefix('&') {
            s = r.trim();
            // Lifetime annotation `&'a T` / `&'a mut T`: erased in Ty,
            // enforced by the borrow checker.
            if let Some(lt) = s.strip_prefix('\'') {
                let end = lt.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(lt.len());
                s = lt[end..].trim();
            }
        }
        else if let Some(r) = s.strip_prefix('*') { s = r.trim(); }
        else if let Some(r) = s.strip_prefix("mut ") { s = r.trim(); }
        else { break; }
    }
    if let Some(rest) = s.strip_prefix("dyn ") {
        return Ty::Dyn(rest.trim().split('<').next().unwrap_or(rest).trim().to_string());
    }
    if let Some((row, param_tys, ret_ty)) = ailc_parser::parse_fn_type(s) {
        let ps: Vec<Ty> = param_tys
            .iter()
            .map(|a| parse_ty(a, structs, enums, type_params, self_ty))
            .collect();
        let rty = parse_ty(&ret_ty, structs, enums, type_params, self_ty);
        // Canonical row order for Eq/label stability.
        let effs: Vec<String> = ailc_parser::KNOWN_EFFECTS
            .iter()
            .filter(|e| row.contains(**e))
            .map(|e| e.to_string())
            .collect();
        return Ty::Fn(ps, Box::new(rty), effs);
    }
    let (base, generic_args) = if let Some(lt) = s.find('<') {
        if s.ends_with('>') && lt < s.len() - 1 {
            let b = s[..lt].trim();
            let inner = &s[lt + 1..s.len() - 1];
            let args: Vec<Ty> = split_top_level_comma(inner)
                .into_iter()
                .map(|a| parse_ty(&a, structs, enums, type_params, self_ty))
                .collect();
            (b, args)
        } else {
            (s[..lt].trim(), Vec::new())
        }
    } else {
        (s, Vec::new())
    };

    if base == "Self" {
        if let Some(st) = self_ty {
            if structs.contains(st) { return Ty::Struct(st.to_string(), Vec::new()); }
            if enums.contains(st) { return Ty::Enum(st.to_string(), Vec::new()); }
        }
        return Ty::Any;
    }
    if type_params.contains(base) {
        return Ty::TypeParam(base.to_string());
    }
    match base {
        "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8" | "usize" | "isize" => Ty::Int,
        "f64" | "f32" => Ty::Float,
        "bool" => Ty::Bool,
        "str" => Ty::Str,
        "String" => Ty::OwnedString,
        "void" | "()" | "" => Ty::Void,
        "Vec" => Ty::Struct("Vec".to_string(), generic_args),
        "HashMap" => Ty::Struct("HashMap".to_string(), generic_args),
        "VecI64" => Ty::VecI64,
        "VecF64" => Ty::VecF64,
        "VecStr" => Ty::VecStr,
        "MapI64" => Ty::MapI64,
        "Tensor" => Ty::Tensor,
        "Arena" => Ty::Arena,
        "MutexI64" | "Mutex" => Ty::Mutex,
        "ChannelI64" | "Channel" => Ty::Channel,
        other => {
            if structs.contains(other) {
                Ty::Struct(other.to_string(), generic_args)
            } else if enums.contains(other) {
                Ty::Enum(other.to_string(), generic_args)
            } else {
                Ty::Any
            }
        }
    }
}

fn unify(pattern: &Ty, actual: &Ty, env: &mut HashMap<String, Ty>, c_like: &HashSet<String>) -> bool {
    match pattern {
        Ty::TypeParam(name) => {
            if matches!(actual, Ty::Any | Ty::TypeParam(_)) {
                return true;
            }
            if let Some(prev) = env.get(name).cloned() {
                prev.compat_with(actual, c_like)
            } else {
                env.insert(name.clone(), actual.clone());
                true
            }
        }
        Ty::Struct(n1, a1) => {
            if let Ty::Struct(n2, a2) = actual {
                if n1 != n2 { return false; }
                for (x, y) in a1.iter().zip(a2.iter()) {
                    if !unify(x, y, env, c_like) { return false; }
                }
                true
            } else {
                matches!(actual, Ty::Any)
            }
        }
        Ty::Enum(n1, a1) => {
            if let Ty::Enum(n2, a2) = actual {
                if n1 != n2 { return false; }
                for (x, y) in a1.iter().zip(a2.iter()) {
                    if !unify(x, y, env, c_like) { return false; }
                }
                true
            } else {
                matches!(actual, Ty::Any)
            }
        }
        Ty::Fn(pp, pr, _) => {
            if let Ty::Fn(ap, ar, _) = actual {
                if pp.len() != ap.len() { return false; }
                for (x, y) in pp.iter().zip(ap.iter()) {
                    if !unify(x, y, env, c_like) { return false; }
                }
                unify(pr, ar, env, c_like)
            } else {
                matches!(actual, Ty::Any)
            }
        }
        _ => pattern.compat_with(actual, c_like),
    }
}

fn builtin_ret_ty(name: &str) -> Ty {
    match name {
        "str_len" | "str_find" | "str_byte_at" | "str_char_len" | "str_parse_i64" | "str_hash"
        | "argc" | "now_ns" | "count_lines" | "count_words"
        | "vec_i64_len" | "vec_i64_get" | "vec_i64_pop" | "vec_f64_len"
        | "vec_str_len" | "map_i64_len" | "map_i64_get" | "string_len"
        | "proc_run" | "proc_exec" | "fs_last_error" | "rand_next" | "rand_below" | "rand_range"
        | "time_monotonic_ms" | "time_unix_ms" | "json_get_i64"
        | "net_tcp_listen" | "net_tcp_local_port" | "net_tcp_accept" | "net_tcp_connect" | "net_tcp_send" | "http_serve"
        | "min" | "max" | "clamp" | "vec_sum" | "vec_min" | "vec_max"
        | "wrapping_add" | "wrapping_sub" | "wrapping_mul" | "wrapping_shl" | "wrapping_shr" => Ty::Int,
        "str_eq" | "str_starts_with" | "str_is_i64" | "fs_write"
        | "map_i64_set" | "map_i64_has" | "map_i64_del"
        | "string_is_empty" | "string_eq" | "fs_write_string" | "fs_exists" | "fs_remove" | "env_has"
        | "fs_try_write_string" | "fs_try_remove" | "rand_bool" | "hex_is_valid" | "base64_is_valid"
        | "json_is_valid" | "json_has_key" | "json_get_bool" | "gguf_save_header" | "gguf_verify_magic" => Ty::Bool,
        "str_concat" | "str_slice" | "argv" | "fs_read" | "vec_str_get" | "vec_str_pop" | "string_as_str" => Ty::Str,
        "sqrt" | "sin" | "cos" | "exp" | "log" | "tanh" | "fabs" | "abs" | "pow"
        | "vec_f64_get" | "vec_f64_pop" | "ad_scalar" | "now_ms" | "rand_f64" | "json_get_f64" => Ty::Float,
        "vec_i64_new" => Ty::VecI64,
        "vec_f64_new" => Ty::VecF64,
        "vec_str_new" | "vec_str_clone" | "map_i64_keys" | "fs_list_dir" | "fs_try_list_dir" | "env_args" | "str_split_lines" => Ty::VecStr,
        "map_i64_new" | "map_i64_clone" => Ty::MapI64,
        "string_new" | "string_from" | "string_clone" | "fs_read_to_string" | "fs_try_read_to_string" | "env_get" | "env_cwd"
        | "hex_encode" | "hex_decode" | "base64_encode" | "base64_decode"
        | "json_escape" | "json_get_str" | "net_tcp_recv" => Ty::OwnedString,
        "tensor_zeros" | "tensor_ones" | "tensor_fill" | "tensor_randn" | "tensor_clone"
        | "tensor_add" | "tensor_sub" | "tensor_mul" | "tensor_matmul" | "tensor_transpose"
        | "tensor_relu" | "tensor_sigmoid" | "tensor_tanh" => Ty::Tensor,
        "arena_new" => Ty::Arena,
        // Python parity (ailc/hir.py): arena_alloc(&mut Arena, i64) -> *mut i64
        "arena_alloc" => Ty::Ptr(Box::new(Ty::Int)),
        "mutex_i64_new" => Ty::Mutex,
        "channel_i64_new" => Ty::Channel,
        "print" | "println" | "assert" | "assert_eq" | "assert_near" | "panic"
        | "string_push_str" | "string_clear" | "string_free" | "proc_exit" | "time_sleep_ms" | "net_tcp_close"
        | "arena_reset" | "arena_free" => Ty::Void,
        _ => Ty::Any,
    }
}

fn split_top_level_commas(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    let mut prev = '\0';
    for c in s.chars() {
        match c {
            '<' | '(' | '[' => { depth += 1; cur.push(c); }
            '>' if prev == '-' => { cur.push(c); }
            '>' | ')' | ']' => { depth -= 1; cur.push(c); }
            ',' if depth == 0 => { out.push(cur.trim().to_string()); cur = String::new(); }
            _ => cur.push(c),
        }
        if !c.is_whitespace() { prev = c; }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out.into_iter().filter(|x| !x.is_empty()).collect()
}

fn collect_stmt_idents(stmts: &[Stmt], out: &mut HashSet<String>) {
    for st in stmts {
        match st {
            Stmt::Let { value, .. } => collect_expr_idents(value, out),
            Stmt::Assign { target, target_expr, value, .. } => {
                out.insert(target.clone());
                collect_expr_idents(target_expr, out);
                collect_expr_idents(value, out);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value { collect_expr_idents(v, out); }
            }
            Stmt::If { cond, then_body, else_body } => {
                collect_expr_idents(cond, out);
                collect_stmt_idents(then_body, out);
                collect_stmt_idents(else_body, out);
            }
            Stmt::While { cond, body } => {
                collect_expr_idents(cond, out);
                collect_stmt_idents(body, out);
            }
            Stmt::For { start, end, body, .. } => {
                collect_expr_idents(start, out);
                collect_expr_idents(end, out);
                collect_stmt_idents(body, out);
            }
            Stmt::ForEach { iter, body, .. } => {
                collect_expr_idents(iter, out);
                collect_stmt_idents(body, out);
            }
            Stmt::Loop { body } | Stmt::Spawn { body } => collect_stmt_idents(body, out),
            Stmt::Expr(e) => collect_expr_idents(e, out),
            Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn collect_expr_idents(e: &Expr, out: &mut HashSet<String>) {
    match e {
        Expr::Ident(n) => { out.insert(n.clone()); }
        Expr::Binary { left, right, .. } => { collect_expr_idents(left, out); collect_expr_idents(right, out); }
        Expr::Unary { operand, .. } => collect_expr_idents(operand, out),
        Expr::Call { callee, args, .. } => {
            collect_expr_idents(callee, out);
            for a in args { collect_expr_idents(a, out); }
        }
        Expr::MethodCall { receiver, args, .. } => {
            collect_expr_idents(receiver, out);
            for a in args { collect_expr_idents(a, out); }
        }
        Expr::Field { object, .. } => collect_expr_idents(object, out),
        Expr::Index { object, index } => { collect_expr_idents(object, out); collect_expr_idents(index, out); }
        Expr::StructLit { fields, .. } => {
            for (_, v) in fields { collect_expr_idents(v, out); }
        }
        Expr::ArrayLit(els) | Expr::TupleLit(els) => {
            for el in els { collect_expr_idents(el, out); }
        }
        Expr::Closure { body, .. } => collect_stmt_idents(body, out),
        Expr::Match { scrutinee, arm_bodies, .. } => {
            collect_expr_idents(scrutinee, out);
            for b in arm_bodies { collect_stmt_idents(b, out); }
        }
        Expr::IfExpr { cond, then_e, else_e } => {
            collect_expr_idents(cond, out);
            collect_expr_idents(then_e, out);
            collect_expr_idents(else_e, out);
        }
        Expr::Try(inner) => collect_expr_idents(inner, out),
        Expr::Launch { cfg_args, args, .. } => {
            for a in cfg_args.iter().chain(args.iter()) { collect_expr_idents(a, out); }
        }
        Expr::FString(raw) => {
            for e in ailc_parser::fstring_interpolation_exprs(raw) {
                collect_expr_idents(&e, out);
            }
        }
        _ => {}
    }
}

fn collect_local_defs(stmts: &[Stmt], out: &mut HashSet<String>) {
    for st in stmts {
        match st {
            Stmt::Let { name, .. } => {
                if name.starts_with('(') {
                    for part in name[1..name.len().saturating_sub(1)].split(',') {
                        out.insert(part.trim().to_string());
                    }
                } else {
                    out.insert(name.clone());
                }
            }
            Stmt::For { var, body, .. } => {
                out.insert(var.clone());
                collect_local_defs(body, out);
            }
            Stmt::ForEach { vars, body, .. } => {
                for v in vars { out.insert(v.clone()); }
                collect_local_defs(body, out);
            }
            Stmt::If { then_body, else_body, .. } => {
                collect_local_defs(then_body, out);
                collect_local_defs(else_body, out);
            }
            Stmt::While { body, .. } | Stmt::Loop { body } | Stmt::Spawn { body } => {
                collect_local_defs(body, out);
            }
            _ => {}
        }
    }
}

/// Elementwise broadcast compatibility: trailing-aligned dims equal or 1.
fn broadcast_shape(a: &[String], b: &[String]) -> Option<Vec<String>> {
    let n = a.len().max(b.len());
    let mut out = Vec::new();
    for i in 0..n {
        let da = if i + a.len() >= n { Some(&a[i + a.len() - n]) } else { None };
        let db = if i + b.len() >= n { Some(&b[i + b.len() - n]) } else { None };
        match (da, db) {
            (Some(x), Some(y)) => {
                if x == y {
                    out.push(x.clone());
                } else if x == "1" {
                    out.push(y.clone());
                } else if y == "1" {
                    out.push(x.clone());
                } else {
                    return None;
                }
            }
            (Some(x), None) => out.push(x.clone()),
            (None, Some(y)) => out.push(y.clone()),
            (None, None) => {}
        }
    }
    Some(out)
}

fn matmul_result_shape(a: &[String], b: &[String]) -> Option<Vec<String>> {
    if a.len() < 2 || b.len() < 2 {
        return None;
    }
    // Batch dims (all but last two) must match exactly, symbolic included.
    if a[..a.len() - 2] != b[..b.len() - 2] {
        return None;
    }
    if a[a.len() - 1] != b[b.len() - 2] {
        return None;
    }
    let mut out: Vec<String> = a[..a.len() - 2].to_vec();
    out.push(a[a.len() - 2].clone());
    out.push(b[b.len() - 1].clone());
    Some(out)
}

/// Parse `Tensor<f64, [2, 3]>` / `Tensor<f32, [B, M, K]>` shape dims.
fn parse_tensor_shape(raw: &str) -> Option<Vec<String>> {
    let t = raw.trim().trim_start_matches('&').trim_start_matches("mut ").trim();
    let inner = t.strip_prefix("Tensor<")?.strip_suffix('>')?;
    let lb = inner.find('[')?;
    let rb = inner.rfind(']')?;
    if rb <= lb {
        return None;
    }
    let dims: Vec<String> = inner[lb + 1..rb]
        .split(',')
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
        .collect();
    if dims.is_empty() { None } else { Some(dims) }
}

fn shape_label(shape: &[String]) -> String {
    format!("[{}]", shape.join(", "))
}

/// Builtin method table for receivers with a fixed method set:
/// `Some(arity)` for a known builtin method, `None` for an unknown
/// one. Returns `None` for every method on builtin receivers that
/// have no builtin methods at all (i64/f64/bool/Arena/Mutex/Channel/
/// fn handles/pointers/void). Only call for builtin receiver types;
/// struct/enum/dyn/generic receivers are checked elsewhere, and
/// `any`/type-parameter receivers cannot be checked statically.
/// Keep in sync with the codegen table in ailc-codegen
/// (`builtin_method_arity`), which re-checks at lowering time so a
/// receiver whose type only becomes concrete there cannot fall
/// through to a silent `0`.
fn builtin_method_arity(rty: &Ty, method: &str) -> Option<usize> {
    let table: &[(&str, usize)] = match rty {
        Ty::Str => &[
            ("as_str", 0), ("clone", 0), ("to_string", 0), ("len", 0),
            ("is_empty", 0), ("eq", 1), ("starts_with", 1), ("find", 1),
            ("slice", 2),
        ],
        Ty::OwnedString => &[
            ("len", 0), ("is_empty", 0), ("as_str", 0), ("clear", 0),
            ("clone", 0), ("push_str", 1), ("eq", 1), ("free", 0),
        ],
        Ty::VecI64 | Ty::VecF64 => &[
            ("len", 0), ("is_empty", 0), ("push", 1), ("pop", 0),
            ("get", 1), ("set", 2), ("clear", 0), ("sum", 0),
            ("min", 0), ("max", 0), ("contains", 1), ("clone", 0),
            ("free", 0), ("map", 1), ("filter", 1), ("fold", 2),
        ],
        // VecStr has no sum/min/max/contains/map/filter/fold runtime
        // backing; those used to emit undeclared C or silent `0`.
        Ty::VecStr => &[
            ("len", 0), ("is_empty", 0), ("push", 1), ("pop", 0),
            ("get", 1), ("set", 2), ("clear", 0), ("clone", 0),
            ("free", 0),
        ],
        Ty::MapI64 => &[
            ("len", 0), ("is_empty", 0), ("set", 2), ("get", 1),
            ("has", 1), ("del", 1), ("clear", 0), ("keys", 0),
            ("clone", 0), ("free", 0),
        ],
        Ty::Tensor => &[
            ("sum", 0), ("mean", 0), ("clone", 0), ("relu", 0),
            ("tanh", 0), ("sigmoid", 0), ("transpose", 0),
            ("print", 0), ("get", 2), ("set", 3), ("free", 0),
        ],
        _ => &[],
    };
    table.iter().find(|(m, _)| *m == method).map(|(_, a)| *a)
}

/// Receiver types whose method set is fixed by the compiler (the
/// table above, possibly empty). `any` and type parameters are
/// deliberately excluded: their method set is not known statically.
fn is_builtin_receiver(rty: &Ty) -> bool {
    matches!(
        rty,
        Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::OwnedString
            | Ty::Void | Ty::VecI64 | Ty::VecF64 | Ty::VecStr
            | Ty::MapI64 | Ty::Tensor | Ty::Arena | Ty::Mutex
            | Ty::Channel | Ty::Fn(..) | Ty::Ptr(_)
    )
}

/// Builtin receivers with a dedicated codegen dispatch arm. A user
/// `impl` method on one of these is shadowed by that arm and never
/// dispatched, so it does not make an unknown method known. On the
/// remaining builtin receivers (i64/f64/bool/Arena/...) codegen
/// falls through to the user-impl lookup, so `impl i64` methods
/// are real and must stay callable.
fn has_builtin_dispatch(rty: &Ty) -> bool {
    matches!(
        rty,
        Ty::Str | Ty::OwnedString | Ty::VecI64 | Ty::VecF64
            | Ty::VecStr | Ty::MapI64 | Ty::Tensor
    )
}

struct FnSig {
    type_params: Vec<GenericParam>,
    params: Vec<Ty>,
    ret: Ty,
    /// Declared capability effects; the row when used as a handle.
    effects: Vec<String>,
}

impl FnSig {
    fn handle_ty(&self) -> Ty {
        Ty::Fn(self.params.clone(), Box::new(self.ret.clone()), self.effects.clone())
    }
}

pub struct TypeckResult {
    pub diags: Vec<Diag>,
    pub instantiations: Vec<String>,
}

struct TypeChecker<'a> {
    struct_defs: HashMap<String, &'a StructDecl>,
    enum_defs: HashMap<String, &'a EnumDecl>,
    trait_defs: HashMap<String, &'a TraitDecl>,
    trait_impls: HashSet<(String, String)>, // (TraitName, TargetType)
    fn_sigs: HashMap<String, FnSig>,
    method_sigs: HashMap<(String, String), FnSig>,
    struct_names: HashSet<String>,
    enum_names: HashSet<String>,
    variant_names: HashSet<String>,
    c_like_enums: HashSet<String>,
    const_tys: HashMap<String, Ty>,
    builtin_names: HashSet<String>,
    scopes: Vec<HashMap<String, Ty>>,
    shape_scopes: Vec<HashMap<String, Vec<String>>>,
    loop_depth: usize,
    closure_vars: HashSet<String>,
    closure_capturing: HashSet<String>,
    closure_start_scopes: Vec<usize>,
    cur_ret: Ty,
    cur_self: Option<String>,
    cur_type_params: HashSet<String>,
    instantiations: HashSet<String>,
    diags: Vec<Diag>,
}

impl<'a> TypeChecker<'a> {
    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
        self.shape_scopes.push(HashMap::new());
    }
    fn pop_scope(&mut self) {
        self.scopes.pop();
        self.shape_scopes.pop();
    }
    fn def_shape(&mut self, name: &str, shape: Vec<String>) {
        if let Some(s) = self.shape_scopes.last_mut() {
            s.insert(name.to_string(), shape);
        }
    }
    fn lookup_shape(&self, name: &str) -> Option<Vec<String>> {
        for s in self.shape_scopes.iter().rev() {
            if let Some(v) = s.get(name) {
                return Some(v.clone());
            }
        }
        None
    }
    fn def(&mut self, name: &str, ty: Ty) {
        if let Some(s) = self.scopes.last_mut() {
            s.insert(name.to_string(), ty);
        }
    }
    fn lookup_with_depth(&self, name: &str) -> Option<(usize, Ty)> {
        for (idx, s) in self.scopes.iter().enumerate().rev() {
            if let Some(t) = s.get(name) {
                return Some((idx, t.clone()));
            }
        }
        None
    }
    fn lookup(&self, name: &str) -> Ty {
        if let Some((_, t)) = self.lookup_with_depth(name) {
            return t;
        }
        if let Some(t) = self.const_tys.get(name) {
            return t.clone();
        }
        Ty::Any
    }
    /// Is `name` a defined value in scope? Covers locals/params/for-vars/
    /// closure params/captures/match bindings (scope stack), consts,
    /// top-level fns used as values, bare enum variants, and type names.
    /// Field and method names never reach here (they are not `Expr::Ident`).
    fn is_defined(&self, name: &str) -> bool {
        self.lookup_with_depth(name).is_some()
            || self.const_tys.contains_key(name)
            || self.fn_sigs.contains_key(name)
            || self.builtin_names.contains(name)
            || self.variant_names.contains(name)
            || self.struct_names.contains(name)
            || self.enum_names.contains(name)
    }
    fn check_defined(&mut self, name: &str, line: usize, col: usize) {
        if !self.is_defined(name) {
            self.err(
                "E0202",
                line,
                col,
                format!("undefined variable {}", name),
                &format!("define {}", name),
            );
        }
    }
    fn err(&mut self, code: &'static str, line: usize, col: usize, msg: String, fix: &str) {
        self.diags.push(Diag {
            code,
            line,
            col,
            msg,
            fix: fix.to_string(),
        });
    }

    fn shape_of(&self, e: &Expr) -> Option<Vec<String>> {
        match e {
            Expr::Ident(name) => self.lookup_shape(name),
            Expr::Unary { operand, .. } => self.shape_of(operand),
            Expr::Call { callee, args, .. } => {
                if let Expr::Ident(fname) = callee.as_ref() {
                    match fname.as_str() {
                        "tensor_zeros" | "tensor_ones" | "tensor_fill" | "tensor_randn" => {
                            let mut dims = Vec::new();
                            for a in args.iter().take(2) {
                                if let Expr::Int(v) = a {
                                    dims.push(v.clone());
                                } else {
                                    return None;
                                }
                            }
                            if dims.len() == 2 { Some(dims) } else { None }
                        }
                        "tensor_add" | "tensor_sub" | "tensor_mul" => {
                            let a = self.shape_of(args.first()?)?;
                            match args.get(1).and_then(|b| self.shape_of(b)) {
                                Some(b) => broadcast_shape(&a, &b),
                                None => Some(a),
                            }
                        }
                        "tensor_matmul" => {
                            let a = self.shape_of(args.first()?)?;
                            let b = self.shape_of(args.get(1)?)?;
                            matmul_result_shape(&a, &b)
                        }
                        "tensor_transpose" => {
                            let mut sh = self.shape_of(args.first()?)?;
                            let n = sh.len();
                            if n >= 2 {
                                sh.swap(n - 2, n - 1);
                            }
                            Some(sh)
                        }
                        "tensor_clone" | "tensor_relu" | "tensor_tanh" | "tensor_sigmoid" => {
                            self.shape_of(args.first()?)
                        }
                        _ => None,
                    }
                } else {
                    None
                }
            }
            Expr::Binary { op, left, right } => {
                let a = self.shape_of(left)?;
                let b = self.shape_of(right)?;
                if op == "@" {
                    matmul_result_shape(&a, &b)
                } else if matches!(op.as_str(), "+" | "-" | "*") {
                    broadcast_shape(&a, &b)
                } else {
                    None
                }
            }
            Expr::MethodCall { receiver, method, .. } => match method.as_str() {
                "clone" | "relu" | "tanh" | "sigmoid" => self.shape_of(receiver),
                "transpose" => {
                    let mut sh = self.shape_of(receiver)?;
                    let n = sh.len();
                    if n >= 2 {
                        sh.swap(n - 2, n - 1);
                    }
                    Some(sh)
                }
                _ => None,
            },
            Expr::Field { object, field } => {
                // Struct field with Tensor<..> annotation
                if let Expr::Ident(oname) = object.as_ref() {
                    if let Ty::Struct(sname, _) = self.lookup(oname) {
                        if let Some(sd) = self.struct_defs.get(&sname) {
                            for (fnm, fty) in &sd.fields {
                                if fnm == field {
                                    return parse_tensor_shape(fty);
                                }
                            }
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn check_tensor_binop(&mut self, op: &str, left: &Expr, right: &Expr, line: usize, col: usize) {
        let (Some(a), Some(b)) = (self.shape_of(left), self.shape_of(right)) else {
            return;
        };
        if op == "@" {
            if matmul_result_shape(&a, &b).is_none() {
                self.err(
                    "E0301",
                    line,
                    col,
                    format!("tensor matmul shape mismatch {} @ {}", shape_label(&a), shape_label(&b)),
                    "match inner/batch dims",
                );
            }
        } else if broadcast_shape(&a, &b).is_none() {
            self.err(
                "E0301",
                line,
                col,
                format!("tensor shape mismatch {} {} {}", shape_label(&a), op, shape_label(&b)),
                "match tensor shapes",
            );
        }
    }

    /// Unknown type name rejection (E0202). Known: primitives, builtin
    /// container/handle types, declared structs/enums/traits, type
    /// params, Self, Option/Result.
    fn validate_ty(&mut self, raw: &str, line: usize, col: usize) {
        let t = raw.trim();
        if t.is_empty() {
            return;
        }
        if let Some(rest) = t.strip_prefix("dyn ") {
            let tname = rest.trim().split('<').next().unwrap_or(rest).trim();
            match self.trait_defs.get(tname).copied() {
                None => self.err("E0202", line, col,
                    format!("unknown trait {} in dyn {}", tname, tname),
                    "declare trait or fix name"),
                Some(td) => {
                    if !td.type_params.iter().all(|g| g.name.starts_with('\'')) {
                        self.err("E0205", line, col,
                            format!("dyn {} is not object-safe: generic trait", tname),
                            "use a non-generic trait for dyn");
                    }
                    for m in &td.methods {
                        if !m.type_params.iter().all(|g| g.name.starts_with('\'')) {
                            self.err("E0205", line, col,
                                format!("dyn {} is not object-safe: method {} is generic", tname, m.name),
                                "remove type params from trait method");
                        }
                        let ret = m.return_type.trim();
                        if ret == "Self" || ret.starts_with("Self<") || ret.contains("Self") && !ret.starts_with("dyn") {
                            self.err("E0205", line, col,
                                format!("dyn {} is not object-safe: method {} returns Self", tname, m.name),
                                "return a concrete or dyn type");
                        }
                        for (_, pt) in &m.param_types {
                            let p = pt.trim().trim_start_matches('&').trim();
                            let p = p.strip_prefix("mut ").unwrap_or(p).trim();
                            if p == "Self" && pt.trim() != "Self" {
                                // &Self / &mut Self receivers are fine;
                                // Self by value as a later param is not.
                            }
                        }
                        // Self in non-receiver params cannot be dispatched.
                        for (pn, pt) in m.param_types.iter().skip(1) {
                            if pt.contains("Self") {
                                self.err("E0205", line, col,
                                    format!("dyn {} is not object-safe: method {} param {} mentions Self", tname, m.name, pn),
                                    "use a concrete or dyn param type");
                            }
                        }
                        if m.param_types.first().map_or(true, |(pn, _)| pn != "self") {
                            self.err("E0205", line, col,
                                format!("dyn {} is not object-safe: method {} has no self receiver", tname, m.name),
                                "add &self, &mut self, or self");
                        }
                    }
                }
            }
            return;
        }
        if let Some(rest) = t.strip_prefix('*') {
            let rest = rest.trim();
            let rest = rest.strip_prefix("mut ").map(|r| r.trim()).unwrap_or(rest);
            self.validate_ty(rest, line, col);
            return;
        }
        if let Some(rest) = t.strip_prefix('&') {
            let rest = rest.trim();
            let rest = if let Some(lt) = rest.strip_prefix('\'') {
                let end = lt.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(lt.len());
                lt[end..].trim()
            } else { rest };
            let rest = if let Some(r) = rest.strip_prefix("mut ") {
                r.trim()
            } else if rest.starts_with("mut")
                && rest[3..].chars().next().map_or(false, |c| c.is_ascii_uppercase())
            {
                &rest[3..]
            } else {
                rest
            };
            self.validate_ty(rest, line, col);
            return;
        }
        // Effect row prefix: `@fs fn(T) -> R` (row only on fn types).
        if t.starts_with('@') {
            match ailc_parser::parse_fn_type(t) {
                Some((_, params, ret)) => {
                    for part in &params {
                        self.validate_ty(part, line, col);
                    }
                    self.validate_ty(&ret, line, col);
                }
                None => {
                    self.err("E0202", line, col,
                        format!("effect row on non-function type {}", t),
                        "write @fs fn(T) -> R");
                }
            }
            return;
        }
        if let Some((_, params, ret)) = ailc_parser::parse_fn_type(t) {
            for part in &params {
                self.validate_ty(part, line, col);
            }
            self.validate_ty(&ret, line, col);
            return;
        }
        if t.starts_with('(') && t.ends_with(')') {
            for part in split_top_level_commas(&t[1..t.len() - 1]) {
                self.validate_ty(&part, line, col);
            }
            return;
        }
        // Generic: Base<args> (Tensor shape brackets skipped)
        let (base, args) = match t.find('<') {
            Some(lt) if t.ends_with('>') => (t[..lt].trim(), Some(t[lt + 1..t.len() - 1].to_string())),
            _ => (t, None),
        };
        const KNOWN: &[&str] = &[
            "i64", "i32", "i16", "i8", "u64", "u32", "u16", "u8", "isize", "usize",
            "f64", "f32", "bool", "str", "String", "char", "void", "Self", "any",
            "Tensor", "VecI64", "VecF64", "VecStr", "MapI64", "Tape", "MutexI64",
            "ChannelI64", "Option", "Result", "Vec", "HashMap", "Map", "Box", "Arena",
            "Counter", "FileHandle", "TcpStream", "TcpListener", "HttpServer",
            "HttpRequest", "WsServer", "WsConn", "Process", "TaskGroup", "Rng",
        ];
        if !KNOWN.contains(&base)
            && !self.struct_names.contains(base)
            && !self.enum_names.contains(base)
            && !self.trait_defs.contains_key(base)
            && !self.cur_type_params.contains(base)
        {
            self.err(
                "E0202",
                line,
                col,
                format!("unknown type {}", base),
                "declare type or fix name",
            );
            return;
        }
        if base == "Vec" || base == "HashMap" {
            let parts: Vec<String> = match &args {
                Some(a) => split_top_level_commas(a),
                None => Vec::new(),
            };
            let want = if base == "Vec" { 1 } else { 2 };
            if parts.len() != want {
                self.err("E0201", line, col,
                    format!("{} expects {} type argument(s), got {}", base, want, parts.len()),
                    if base == "Vec" { "write Vec<T>" } else { "write HashMap<K, V>" });
            } else {
                if base == "HashMap" {
                    let k = parts[0].trim();
                    if !matches!(k, "str" | "i64" | "i32" | "u64" | "usize" | "isize") {
                        self.err("E0201", line, col,
                            format!("HashMap key must be str or i64, got {}", k),
                            "use HashMap<str, V> or HashMap<i64, V>");
                    }
                }
                for part in &parts {
                    let pb = part.trim().split('<').next().unwrap_or("").trim();
                    let pb = pb.trim_start_matches('&').trim();
                    if matches!(pb, "Tensor" | "Arena" | "Tape" | "MutexI64" | "ChannelI64" | "void") {
                        self.err("E0201", line, col,
                            format!("{} element type {} is not supported", base, part.trim()),
                            "use scalar, String, struct, enum, Vec, HashMap, or fn elements");
                    }
                }
            }
        }
        if let Some(args) = args {
            if base != "Tensor" {
                for part in split_top_level_commas(&args) {
                    let part = part.trim();
                    if !part.starts_with('[') {
                        self.validate_ty(part, line, col);
                    }
                }
            }
        }
    }

    fn closure_captures_outer(&self, params: &[String], body: &[Stmt]) -> bool {
        let mut idents = HashSet::new();
        collect_stmt_idents(body, &mut idents);
        let mut locals: HashSet<String> = params.iter().cloned().collect();
        collect_local_defs(body, &mut locals);
        idents.iter().any(|n| {
            !locals.contains(n) && self.lookup_with_depth(n).is_some()
        })
    }

    fn check_trait_impls(&mut self, prog: &ProgramSummary) {
        for imp in &prog.impls {
            let tname = match &imp.trait_name {
                Some(t) => t,
                None => continue,
            };
            let tdecl = match self.trait_defs.get(tname) {
                Some(td) => *td,
                None => {
                    self.err("E0202", imp.line, imp.col, format!("undefined trait {}", tname), &format!("define or import trait {}", tname));
                    continue;
                }
            };
            let impl_methods: HashMap<&str, &FnDecl> = imp.methods.iter().map(|m| (m.name.as_str(), m)).collect();
            for req in &tdecl.methods {
                match impl_methods.get(req.name.as_str()) {
                    None => {
                        if req.body.is_empty() {
                            self.err(
                                "E0205",
                                imp.line,
                                imp.col,
                                format!("missing method {} in impl {} for {}", req.name, tname, imp.target),
                                &format!("add fn {}", req.name),
                            );
                        }
                    }
                    Some(got) => {
                        if got.param_types.len() != req.param_types.len() {
                            self.err(
                                "E0205",
                                got.line,
                                got.col,
                                format!("method {} arity mismatch in impl {} for {}", req.name, tname, imp.target),
                                "match trait signature",
                            );
                        }
                    }
                }
            }
        }
    }

    fn check_captured_ident(&mut self, _name: &str, _line: usize, _col: usize) {
        // Phase 3 slice 3: captures move (owned) or copy (Copy) into a
        // heap env, so non-Copy capture is legal. Borrowed captures
        // (would dangle on escape) and use-after-move are rejected by
        // ailc-borrow (E0603/E0401), which tracks ref-ness and moves.
    }

    fn check_closure_expr(
        &mut self,
        param_types: &[(String, String)],
        return_type: &Option<String>,
        body: &[Stmt],
        expected_params: Option<&[Ty]>,
        line: usize,
        col: usize,
    ) -> Ty {
        let closure_scope_idx = self.scopes.len();
        self.closure_start_scopes.push(closure_scope_idx);
        self.push_scope();
        let mut resolved_params = Vec::new();
        for (i, (pn, raw_pt)) in param_types.iter().enumerate() {
            let pt = if !raw_pt.is_empty() {
                parse_ty(raw_pt, &self.struct_names, &self.enum_names, &self.cur_type_params, self.cur_self.as_deref())
            } else if let Some(exp) = expected_params {
                exp.get(i).cloned().unwrap_or(Ty::Any)
            } else {
                Ty::Any
            };
            self.def(pn, pt.clone());
            resolved_params.push(pt);
        }
        let ann_ret = return_type.as_ref().map(|r| {
            parse_ty(r, &self.struct_names, &self.enum_names, &self.cur_type_params, self.cur_self.as_deref())
        });
        let prev_ret = self.cur_ret.clone();
        self.cur_ret = ann_ret.clone().unwrap_or(Ty::Any);
        let saved_loop = self.loop_depth;
        self.loop_depth = 0;
        let inferred_ret = self.check_stmts(body, true, line, col, true);
        self.loop_depth = saved_loop;
        self.cur_ret = prev_ret;
        self.pop_scope();
        self.closure_start_scopes.pop();
        let final_ret = ann_ret.unwrap_or(inferred_ret);
        // Closure row is inferred by the effects checker in
        // ailc-parser; typeck treats the literal as pure here so it
        // fits any row slot (the flow check rejects effectful bodies
        // into pure slots with E0701).
        Ty::Fn(resolved_params, Box::new(final_ret), Vec::new())
    }

    /// Can values of this type be deep-cloned by generated code?
    /// Scalars/str copy; String and builtin/generic collections clone
    /// recursively; structs/enums need a `clone` method (@derive(Clone)
    /// or hand-written), except C-like enums which copy.
    fn cloneable(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::OwnedString
            | Ty::VecI64 | Ty::VecF64 | Ty::VecStr | Ty::MapI64 | Ty::Any
            | Ty::TypeParam(_) => true,
            Ty::Struct(n, a) if n == "Vec" => a.first().map_or(false, |e| self.cloneable(e)),
            Ty::Struct(n, a) if n == "HashMap" => {
                a.get(1).map_or(false, |v| self.cloneable(v))
            }
            Ty::Struct(n, _) => self.method_sigs.contains_key(&(n.clone(), "clone".to_string())),
            Ty::Enum(n, a) => {
                if self.c_like_enums.contains(n) {
                    true
                } else if n == "Option" || n == "Result" {
                    a.iter().all(|e| self.cloneable(e))
                } else {
                    self.method_sigs.contains_key(&(n.clone(), "clone".to_string()))
                }
            }
            _ => false,
        }
    }

    /// Compatibility including `dyn Trait` coercion: a concrete type
    /// that impls the trait coerces to the trait object; `Option<T>`
    /// coerces elementwise so `Some(circle)` fits `Option<dyn Shape>`.
    fn compat2(&self, expected: &Ty, actual: &Ty) -> bool {
        if expected.compat_with(actual, &self.c_like_enums) {
            return true;
        }
        match (expected, actual) {
            (Ty::Dyn(t), Ty::Dyn(u)) => t == u,
            (Ty::Dyn(t), other) => other
                .base_name()
                .map_or(false, |b| self.trait_impls.contains(&(t.clone(), b))),
            (Ty::Enum(n1, a1), Ty::Enum(n2, a2)) if n1 == n2 => {
                a1.len() == a2.len()
                    && a1.iter().zip(a2.iter()).all(|(x, y)| {
                        matches!(x, Ty::Any) || matches!(y, Ty::Any) || self.compat2(x, y)
                    })
            }
            (Ty::Struct(n1, a1), Ty::Struct(n2, a2)) if n1 == n2 => {
                a1.len() == a2.len()
                    && a1.iter().zip(a2.iter()).all(|(x, y)| self.compat2(x, y))
            }
            _ => false,
        }
    }

    fn check_arg_ty(&mut self, expected: &Ty, arg: &Expr, what: &str, line: usize, col: usize) -> Ty {
        // Contextual inference: closure literal against fn(P) -> R.
        if let (Ty::Fn(eps, _, _), Expr::Closure { param_types, return_type, body, line: cl, col: cc, .. }) =
            (expected, arg)
        {
            let eps = eps.clone();
            let at = self.check_closure_expr(param_types, return_type, body, Some(&eps), *cl, *cc);
            if !expected.compat_with(&at, &self.c_like_enums) {
                self.err("E0201", line, col,
                    format!("{} expected {}, got {}", what, expected.label(), at.label()),
                    &format!("give {} type {}", what, expected.label()));
            }
            return at;
        }
        let at = self.infer_expr(arg, line, col);
        // `&T` where T expected (contains(&x)) and String where str
        // expected are accepted spellings.
        let ok = self.compat2(expected, &at)
            || matches!(at, Ty::Any)
            || (matches!(expected, Ty::Str) && matches!(at, Ty::OwnedString));
        if !ok {
            self.err("E0201", line, col,
                format!("{} expected {}, got {}", what, expected.label(), at.label()),
                "fix element type");
        }
        at
    }

    fn infer_expr(&mut self, e: &Expr, line: usize, col: usize) -> Ty {
        match e {
            Expr::Int(_) => Ty::Int,
            Expr::Float(_) => Ty::Float,
            Expr::Bool(_) => Ty::Bool,
            Expr::Str(_) => Ty::Str,
            Expr::FString(raw) => {
                // Check each interpolation as a real expression:
                // definedness (E0202, incl. nested f-strings) and a
                // formattable type. Aggregates (struct/enum/Vec/Map/
                // Tensor/...) have no f-string form; rejecting here
                // keeps `check` honest instead of failing in codegen
                // or emitting C that does not compile.
                for e in ailc_parser::fstring_interpolation_exprs(raw) {
                    let t = self.infer_expr(&e, line, col);
                    match t {
                        Ty::Int
                        | Ty::Float
                        | Ty::Bool
                        | Ty::Str
                        | Ty::OwnedString
                        | Ty::Ptr(_)
                        | Ty::TypeParam(_)
                        | Ty::Any => {}
                        other => {
                            self.err(
                                "E0201",
                                line,
                                col,
                                format!(
                                    "cannot interpolate value of type {} in f-string",
                                    other.label()
                                ),
                                "interpolate a field or convert it to str/i64/f64/bool/char first",
                            );
                        }
                    }
                }
                Ty::Str
            }
            Expr::Ident(name) => {
                if name == "None" {
                    return Ty::Enum("Option".to_string(), vec![Ty::Any]);
                }
                self.check_captured_ident(name, line, col);
                self.check_defined(name, line, col);
                if self.lookup_with_depth(name).is_none() {
                    if let Some(sig) = self.fn_sigs.get(name) {
                        return sig.handle_ty();
                    }
                    if let Some(eff) = ailc_parser::builtin_effect(name) {
                        return Ty::Fn(Vec::new(), Box::new(Ty::Void), vec![eff.to_string()]);
                    }
                }
                self.lookup(name)
            }
            Expr::Path(segs) => {
                if segs.len() == 2 {
                    let ename = &segs[0];
                    if self.enum_names.contains(ename) {
                        return Ty::Enum(ename.clone(), Vec::new());
                    }
                    if let Some(sig) = self.method_sigs.get(&(segs[0].clone(), segs[1].clone())) {
                        return sig.handle_ty();
                    }
                }
                Ty::Any
            }
            Expr::Unary { op, operand } => {
                let ot = self.infer_expr(operand, line, col);
                if op == "!" { Ty::Bool } else { ot }
            }
            Expr::Cast { expr, ty } => {
                let _ = self.infer_expr(expr, line, col);
                parse_ty(ty, &self.struct_names, &self.enum_names, &HashSet::new(), None)
            }
            Expr::Binary { op, left, right } => {
                let lt = self.infer_expr(left, line, col);
                let rt = self.infer_expr(right, line, col);
                if lt == Ty::Tensor && rt == Ty::Tensor && matches!(op.as_str(), "+" | "-" | "*" | "@") {
                    self.check_tensor_binop(op, left, right, line, col);
                    return Ty::Tensor;
                }
                match op.as_str() {
                    "==" | "!=" | "<" | "<=" | ">" | ">=" | "&&" | "||" => Ty::Bool,
                    "+" | "-" | "*" | "/" | "%" => {
                        if lt == Ty::Float || rt == Ty::Float { Ty::Float }
                        else if lt == Ty::Int && rt == Ty::Int { Ty::Int }
                        else { Ty::Any }
                    }
                    _ => Ty::Any,
                }
            }
            Expr::Field { object, field } => {
                let ot = self.infer_expr(object, line, col);
                if let Ty::Struct(ref sname, ref targs) = ot {
                    if let Some(sdecl) = self.struct_defs.get(sname).copied() {
                        let mut env = HashMap::new();
                        for (gp, ta) in sdecl.type_params.iter().zip(targs.iter()) {
                            env.insert(gp.name.clone(), ta.clone());
                        }
                        let stp: HashSet<String> = sdecl.type_params.iter().map(|g| g.name.clone()).collect();
                        for (fnm, fty) in &sdecl.fields {
                            if fnm == field {
                                let raw_t = parse_ty(fty, &self.struct_names, &self.enum_names, &stp, Some(sname));
                                return raw_t.substitute(&env);
                            }
                        }
                    }
                }
                Ty::Any
            }
            Expr::StructLit { name, fields } => {
                let fvals: Vec<(String, Ty)> = fields
                    .iter()
                    .map(|(fnm, fe)| (fnm.clone(), self.infer_expr(fe, line, col)))
                    .collect();
                if let Some(sdecl) = self.struct_defs.get(name).copied() {
                    let mut seen_fields = HashSet::new();
                    for (fnm, _) in fields {
                        if !seen_fields.insert(fnm.clone()) {
                            self.err("E0201", line, col, format!("duplicate field {} in {} literal", fnm, name), &format!("keep one {} field", fnm));
                        } else if !sdecl.fields.iter().any(|(f, _)| f == fnm) {
                            self.err("E0201", line, col, format!("unknown field {} in {} literal", fnm, name), &format!("use a declared {} field or add {}", name, fnm));
                        }
                    }
                    if !sdecl.type_params.is_empty() {
                        let stp: HashSet<String> = sdecl.type_params.iter().map(|g| g.name.clone()).collect();
                        let mut env = HashMap::new();
                        for (fnm, fty) in &sdecl.fields {
                            let pt = parse_ty(fty, &self.struct_names, &self.enum_names, &stp, Some(name));
                            if let Some((_, at)) = fvals.iter().find(|(k, _)| k == fnm) {
                                if !unify(&pt, at, &mut env, &self.c_like_enums) {
                                    self.err("E0201", line, col, format!("{} field {} type mismatch", name, fnm), &format!("make {} match the declared {} field type", fnm, name));
                                }
                            }
                        }
                        let concrete: Vec<Ty> = sdecl.type_params.iter()
                            .map(|g| env.get(&g.name).cloned().unwrap_or(Ty::Any))
                            .collect();
                        let inst = format!("{}<{}>", name, concrete.iter().map(|t| t.label()).collect::<Vec<_>>().join(","));
                        self.instantiations.insert(inst);
                        return Ty::Struct(name.clone(), concrete);
                    }
                    // Field types (dyn coercion + plain mismatches the
                    // Stage-4 checker cannot see through generics).
                    for (fnm, fty) in &sdecl.fields {
                        if let Some((_, at)) = fvals.iter().find(|(k, _)| k == fnm) {
                            let pt = parse_ty(fty, &self.struct_names, &self.enum_names,
                                &HashSet::new(), Some(name));
                            if !matches!(at, Ty::Any) && !matches!(pt, Ty::Any)
                                && !self.compat2(&pt, at)
                                && (matches!(pt, Ty::Dyn(_))
                                    || matches!(pt, Ty::Enum(_, ref a) if a.iter().any(|x| matches!(x, Ty::Dyn(_)))))
                            {
                                self.err("E0201", line, col,
                                    format!("{} field {} expected {}, got {}", name, fnm, pt.label(), at.label()),
                                    "impl the trait or fix field type");
                            }
                        }
                    }
                    return Ty::Struct(name.clone(), Vec::new());
                }
                Ty::Any
            }
            Expr::Call { callee, args, line: cl, col: cc } => {
                // Special-case HOF builtins (`vec_map`, `vec_filter`, `vec_fold`) for contextual closure inference
                if let Expr::Ident(ref fname) = callee.as_ref() {
                    if matches!(fname.as_str(), "vec_map" | "vec_filter" | "vec_fold") && args.len() >= 2 {
                        let vty = self.infer_expr(&args[0], *cl, *cc);
                        let elem_ty = match vty {
                            Ty::VecI64 => Ty::Int,
                            Ty::VecF64 => Ty::Float,
                            Ty::VecStr => Ty::Str,
                            ref t if t.vec_elem().is_some() => t.vec_elem().unwrap(),
                            _ => Ty::Any,
                        };
                        if fname == "vec_fold" && args.len() == 3 {
                            let acc_ty = self.infer_expr(&args[1], *cl, *cc);
                            if let Expr::Closure { param_types, return_type, body, line: cll, col: clc, .. } = &args[2] {
                                self.check_closure_expr(param_types, return_type, body, Some(&[acc_ty.clone(), elem_ty]), *cll, *clc);
                            } else {
                                self.infer_expr(&args[2], *cl, *cc);
                            }
                            return acc_ty;
                        } else {
                            let cty = if let Expr::Closure { param_types, return_type, body, line: cll, col: clc, .. } = &args[1] {
                                self.check_closure_expr(param_types, return_type, body, Some(&[elem_ty]), *cll, *clc)
                            } else {
                                self.infer_expr(&args[1], *cl, *cc)
                            };
                            if fname == "vec_filter" {
                                if let Ty::Fn(_, ref rty, _) = cty {
                                    if !rty.compat_with(&Ty::Bool, &self.c_like_enums) {
                                        self.err("E0201", *cl, *cc, format!("vec_filter predicate must return bool, got {}", rty.label()), "return bool");
                                    }
                                }
                            }
                            return vty;
                        }
                    }
                }

                let arg_tys: Vec<Ty> = args.iter().map(|a| self.infer_expr(a, *cl, *cc)).collect();
                if let Expr::Ident(fname) = callee.as_ref() {
                    let binop = match fname.as_str() {
                        "tensor_add" => Some("+"),
                        "tensor_sub" => Some("-"),
                        "tensor_mul" => Some("*"),
                        "tensor_matmul" => Some("@"),
                        _ => None,
                    };
                    if let (Some(op), Some(a), Some(b)) = (binop, args.first(), args.get(1)) {
                        self.check_tensor_binop(op, a, b, *cl, *cc);
                    }
                }
                match callee.as_ref() {
                    Expr::Ident(fname) => {
                        // Prelude unqualified constructors
                        if fname == "Some" && arg_tys.len() == 1 {
                            return Ty::Enum("Option".to_string(), vec![arg_tys[0].clone()]);
                        }
                        if fname == "Ok" && arg_tys.len() == 1 {
                            return Ty::Enum("Result".to_string(), vec![arg_tys[0].clone(), Ty::Any]);
                        }
                        if fname == "Err" && arg_tys.len() == 1 {
                            return Ty::Enum("Result".to_string(), vec![Ty::Any, arg_tys[0].clone()]);
                        }
                        if let Some(sig) = self.fn_sigs.get(fname) {
                            let type_params = sig.type_params.clone();
                            let params = sig.params.clone();
                            let ret = sig.ret.clone();
                            if !type_params.is_empty() && params.len() == arg_tys.len() {
                                let mut env = HashMap::new();
                                for (idx, (pt, at)) in params.iter().zip(arg_tys.iter()).enumerate() {
                                    if !unify(pt, at, &mut env, &self.c_like_enums) {
                                        self.err(
                                            "E0201",
                                            *cl,
                                            *cc,
                                            format!("{} arg {} generic type mismatch", fname, idx),
                                            "match generic type",
                                        );
                                    }
                                }
                                // Check trait bounds `<T: Trait>`
                                for gp in &type_params {
                                    if let Some(concrete) = env.get(&gp.name) {
                                        if let Some(cname) = concrete.base_name() {
                                            for bound in &gp.bounds {
                                                if !self.trait_impls.contains(&(bound.clone(), cname.clone())) {
                                                    self.err(
                                                        "E0205",
                                                        *cl,
                                                        *cc,
                                                        format!("{} does not impl {} for {}", cname, bound, fname),
                                                        &format!("impl {} for {}", bound, cname),
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                                let concrete_labels: Vec<String> = type_params
                                    .iter()
                                    .map(|g| env.get(&g.name).map(|t| t.label()).unwrap_or_else(|| "any".to_string()))
                                    .collect();
                                self.instantiations.insert(format!("{}<{}>", fname, concrete_labels.join(",")));
                                return ret.substitute(&env);
                            }
                            // dyn params: concrete arg must impl trait.
                            for (idx, (pt, at)) in params.iter().zip(arg_tys.iter()).enumerate() {
                                if matches!(pt, Ty::Dyn(_)) && !matches!(at, Ty::Any)
                                    && !self.compat2(pt, at) {
                                    self.err("E0201", *cl, *cc,
                                        format!("{} arg {} expected {}, got {}", fname, idx, pt.label(), at.label()),
                                        "impl the trait or fix arg type");
                                }
                            }
                            return ret;
                        }
                        builtin_ret_ty(fname)
                    }
                    Expr::Path(segs) if segs.len() == 2 => {
                        let ename = &segs[0];
                        let vname = &segs[1];
                        if ename == "Option" && vname == "Some" && arg_tys.len() == 1 {
                            return Ty::Enum("Option".to_string(), vec![arg_tys[0].clone()]);
                        }
                        if ename == "Result" && vname == "Ok" && arg_tys.len() == 1 {
                            return Ty::Enum("Result".to_string(), vec![arg_tys[0].clone(), Ty::Any]);
                        }
                        if ename == "Result" && vname == "Err" && arg_tys.len() == 1 {
                            return Ty::Enum("Result".to_string(), vec![Ty::Any, arg_tys[0].clone()]);
                        }
                        if self.enum_names.contains(ename) {
                            return Ty::Enum(ename.clone(), Vec::new());
                        }
                        if let Some(sig) = self.method_sigs.get(&(ename.clone(), vname.clone())) {
                            return sig.ret.clone();
                        }
                        Ty::Any
                    }
                    other => {
                        self.infer_expr(other, *cl, *cc);
                        Ty::Any
                    }
                }
            }
            Expr::MethodCall { receiver, method, args } => {
                let rty = self.infer_expr(receiver, line, col);
                // dyn Trait dispatch (Phase 3 slice 4).
                if let Ty::Dyn(ref tname) = rty {
                    let tname = tname.clone();
                    for a in args { self.infer_expr(a, line, col); }
                    if let Some(td) = self.trait_defs.get(&tname).copied() {
                        if let Some(m) = td.methods.iter().find(|m| m.name == *method) {
                            let has_self = m.param_types.first().map_or(false, |(pn, _)| pn == "self");
                            let exp = m.param_types.len() - usize::from(has_self);
                            if args.len() != exp {
                                self.err("E0203", line, col,
                                    format!("dyn {}.{} expects {} args, got {}", tname, method, exp, args.len()),
                                    &format!("pass {} args", exp));
                                return Ty::Any;
                            }
                            let tp: HashSet<String> = td.type_params.iter().map(|g| g.name.clone()).collect();
                            return parse_ty(&m.return_type, &self.struct_names, &self.enum_names, &tp, None);
                        }
                    }
                    self.err("E0202", line, col,
                        format!("unknown method {} on dyn {}", method, tname),
                        "declare method in trait or fix name");
                    return Ty::Any;
                }
                // Generic Vec<T> / HashMap<K, V> methods (Phase 3 slice 2).
                // get yields &T / Option<&V> (ref-erased in Ty, as with
                // &T params); pop moves out as Option<T>.
                if let Some(elem) = rty.vec_elem() {
                    // Known method, wrong arity is E0203 (not the
                    // E0202 unknown-method fallthrough below); len/
                    // is_empty previously accepted any arity.
                    let known_arity = match method.as_str() {
                        "len" | "is_empty" | "pop" | "clear" | "sort" | "clone" => Some(0),
                        "push" | "get" | "contains" | "map" | "filter" => Some(1),
                        "set" | "fold" => Some(2),
                        _ => None,
                    };
                    if let Some(exp) = known_arity {
                        if args.len() != exp {
                            for a in args { self.infer_expr(a, line, col); }
                            self.err("E0203", line, col,
                                format!("{}.{} expects {} args, got {}", rty.label(), method, exp, args.len()),
                                &format!("pass {} args", exp));
                            return Ty::Any;
                        }
                    }
                    match method.as_str() {
                        "len" => return Ty::Int,
                        "is_empty" => return Ty::Bool,
                        "push" if args.len() == 1 => {
                            self.check_arg_ty(&elem, &args[0], "Vec push", line, col);
                            return Ty::Void;
                        }
                        "set" if args.len() == 2 => {
                            self.check_arg_ty(&Ty::Int, &args[0], "Vec set index", line, col);
                            self.check_arg_ty(&elem, &args[1], "Vec set", line, col);
                            return Ty::Void;
                        }
                        "get" if args.len() == 1 => {
                            self.check_arg_ty(&Ty::Int, &args[0], "Vec get index", line, col);
                            return elem;
                        }
                        "pop" if args.is_empty() => {
                            return Ty::Enum("Option".to_string(), vec![elem]);
                        }
                        "clear" | "sort" if args.is_empty() => {
                            if method == "sort"
                                && !matches!(elem, Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::OwnedString)
                            {
                                self.err("E0201", line, col,
                                    format!("Vec<{}> sort needs scalar/str/String elements", elem.label()),
                                    "sort by key manually");
                            }
                            return Ty::Void;
                        }
                        "contains" if args.len() == 1 => {
                            self.check_arg_ty(&elem, &args[0], "Vec contains", line, col);
                            return Ty::Bool;
                        }
                        "clone" if args.is_empty() => {
                            if !self.cloneable(&elem) {
                                self.err("E0205", line, col,
                                    format!("Vec<{}> clone needs {}: Clone", elem.label(), elem.label()),
                                    "add @derive(Clone)");
                            }
                            return rty;
                        }
                        "map" if args.len() == 1 => {
                            let cty = if let Expr::Closure { param_types, return_type, body, line: cll, col: clc, .. } = &args[0] {
                                self.check_closure_expr(param_types, return_type, body, Some(&[elem.clone()]), *cll, *clc)
                            } else {
                                self.infer_expr(&args[0], line, col)
                            };
                            let out_elem = match cty {
                                Ty::Fn(_, ref r, _) => (**r).clone(),
                                _ => Ty::Any,
                            };
                            return Ty::Struct("Vec".to_string(), vec![out_elem]);
                        }
                        "filter" if args.len() == 1 => {
                            let cty = if let Expr::Closure { param_types, return_type, body, line: cll, col: clc, .. } = &args[0] {
                                self.check_closure_expr(param_types, return_type, body, Some(&[elem.clone()]), *cll, *clc)
                            } else {
                                self.infer_expr(&args[0], line, col)
                            };
                            if let Ty::Fn(_, ref crt, _) = cty {
                                if !crt.compat_with(&Ty::Bool, &self.c_like_enums) {
                                    self.err("E0201", line, col,
                                        format!("filter closure must return bool, got {}", crt.label()),
                                        "return bool");
                                }
                            }
                            if !self.cloneable(&elem) {
                                self.err("E0205", line, col,
                                    format!("Vec<{}> filter clones kept elements, needs Clone", elem.label()),
                                    "add @derive(Clone)");
                            }
                            return rty;
                        }
                        "fold" if args.len() == 2 => {
                            let acc_ty = self.infer_expr(&args[0], line, col);
                            if let Expr::Closure { param_types, return_type, body, line: cll, col: clc, .. } = &args[1] {
                                self.check_closure_expr(param_types, return_type, body, Some(&[acc_ty.clone(), elem.clone()]), *cll, *clc);
                            } else {
                                self.infer_expr(&args[1], line, col);
                            }
                            return acc_ty;
                        }
                        _ => {
                            for a in args { self.infer_expr(a, line, col); }
                            self.err("E0202", line, col,
                                format!("unknown method {} on {}", method, rty.label()),
                                "use len/push/pop/get/set/clear/clone/contains/sort/map/filter/fold");
                            return Ty::Any;
                        }
                    }
                }
                if let Some((kty, vty)) = rty.map_kv() {
                    let known_arity = match method.as_str() {
                        "len" | "is_empty" | "keys" | "clear" | "clone" => Some(0),
                        "get" | "has" | "del" => Some(1),
                        "insert" | "set" => Some(2),
                        _ => None,
                    };
                    if let Some(exp) = known_arity {
                        if args.len() != exp {
                            for a in args { self.infer_expr(a, line, col); }
                            self.err("E0203", line, col,
                                format!("{}.{} expects {} args, got {}", rty.label(), method, exp, args.len()),
                                &format!("pass {} args", exp));
                            return Ty::Any;
                        }
                    }
                    match method.as_str() {
                        "len" => return Ty::Int,
                        "is_empty" => return Ty::Bool,
                        "insert" | "set" if args.len() == 2 => {
                            self.check_arg_ty(&kty, &args[0], "HashMap key", line, col);
                            self.check_arg_ty(&vty, &args[1], "HashMap value", line, col);
                            return Ty::Bool;
                        }
                        "get" if args.len() == 1 => {
                            self.check_arg_ty(&kty, &args[0], "HashMap key", line, col);
                            return Ty::Enum("Option".to_string(), vec![vty]);
                        }
                        "has" | "del" if args.len() == 1 => {
                            self.check_arg_ty(&kty, &args[0], "HashMap key", line, col);
                            return Ty::Bool;
                        }
                        "keys" if args.is_empty() => {
                            // Owned snapshot: str keys become String so
                            // they cannot dangle after map mutation.
                            let kt = if kty == Ty::Str { Ty::OwnedString } else { kty };
                            return Ty::Struct("Vec".to_string(), vec![kt]);
                        }
                        "clear" if args.is_empty() => return Ty::Void,
                        "clone" if args.is_empty() => {
                            if !self.cloneable(&vty) {
                                self.err("E0205", line, col,
                                    format!("HashMap clone needs {}: Clone", vty.label()),
                                    "add @derive(Clone)");
                            }
                            return rty;
                        }
                        _ => {
                            for a in args { self.infer_expr(a, line, col); }
                            self.err("E0202", line, col,
                                format!("unknown method {} on {}", method, rty.label()),
                                "use len/insert/set/get/has/del/keys/clear/clone");
                            return Ty::Any;
                        }
                    }
                }
                // Contextual closure parameter inference for `.map` / `.filter` / `.fold`
                // VecStr map/filter/fold have no runtime backing
                // (they lowered to silent `0`); they are rejected
                // as unknown methods by the builtin table below.
                let elem_ty = match rty {
                    Ty::VecI64 => Some(Ty::Int),
                    Ty::VecF64 => Some(Ty::Float),
                    _ => None,
                };
                if let Some(et) = elem_ty {
                    if (method == "map" || method == "filter") && args.len() == 1 {
                        let cty = if let Expr::Closure { param_types, return_type, body, line: cll, col: clc, .. } = &args[0] {
                            self.check_closure_expr(param_types, return_type, body, Some(&[et]), *cll, *clc)
                        } else {
                            self.infer_expr(&args[0], line, col)
                        };
                        if method == "filter" {
                            if let Ty::Fn(_, ref crt, _) = cty {
                                if !crt.compat_with(&Ty::Bool, &self.c_like_enums) {
                                    self.err("E0201", line, col, format!("filter closure must return bool, got {}", crt.label()), "return bool");
                                }
                            }
                        }
                        return rty;
                    }
                    if method == "fold" && args.len() == 2 {
                        let acc_ty = self.infer_expr(&args[0], line, col);
                        if let Expr::Closure { param_types, return_type, body, line: cll, col: clc, .. } = &args[1] {
                            self.check_closure_expr(param_types, return_type, body, Some(&[acc_ty.clone(), et]), *cll, *clc);
                        } else {
                            self.infer_expr(&args[1], line, col);
                        }
                        return acc_ty;
                    }
                }
                for a in args {
                    self.infer_expr(a, line, col);
                }
                // Unknown method / wrong arity on a builtin receiver
                // is a compile error (E0202/E0203), never silent `0`
                // with unevaluated arguments. `any`/type-parameter
                // receivers skip this: not statically checkable.
                if is_builtin_receiver(&rty) {
                    match builtin_method_arity(&rty, method) {
                        Some(exp) if args.len() != exp => {
                            self.err("E0203", line, col,
                                format!("{}.{} expects {} args, got {}", rty.label(), method, exp, args.len()),
                                &format!("pass {} args", exp));
                            return Ty::Any;
                        }
                        Some(_) => {}
                        None => {
                            if !has_builtin_dispatch(&rty) {
                                if let Some(sig) = self
                                    .method_sigs
                                    .get(&(rty.label(), method.clone()))
                                {
                                    return sig.ret.clone();
                                }
                            }
                            if matches!(method.as_str(), "enumerate" | "skip" | "take" | "zip")
                                && matches!(rty, Ty::VecI64 | Ty::VecF64 | Ty::VecStr)
                            {
                                self.err("E0202", line, col,
                                    format!("iterator adapter {} on {} is only usable directly in a for loop", method, rty.label()),
                                    "use it in a for-each head");
                            } else {
                                self.err("E0202", line, col,
                                    format!("unknown method {} on {}", method, rty.label()),
                                    "fix the method name");
                            }
                            return Ty::Any;
                        }
                    }
                }
                match rty {
                    Ty::VecI64 => match method.as_str() {
                        "len" | "get" | "pop" | "sum" | "min" | "max" | "fold" => Ty::Int,
                        "is_empty" | "contains" => Ty::Bool,
                        "map" | "filter" | "clone" => Ty::VecI64,
                        "push" | "set" | "clear" | "free" => Ty::Void,
                        _ => Ty::Any,
                    },
                    Ty::VecF64 => match method.as_str() {
                        "len" => Ty::Int,
                        "get" | "pop" | "sum" | "min" | "max" | "fold" => Ty::Float,
                        "is_empty" | "contains" => Ty::Bool,
                        "map" | "filter" | "clone" => Ty::VecF64,
                        "push" | "set" | "clear" | "free" => Ty::Void,
                        _ => Ty::Any,
                    },
                    Ty::VecStr => match method.as_str() {
                        "len" => Ty::Int,
                        "is_empty" => Ty::Bool,
                        "get" | "pop" => Ty::Str,
                        "clone" => Ty::VecStr,
                        "push" | "set" | "clear" | "free" => Ty::Void,
                        _ => Ty::Any,
                    },
                    Ty::MapI64 => match method.as_str() {
                        "len" | "get" => Ty::Int,
                        "set" | "has" | "del" | "is_empty" => Ty::Bool,
                        "clone" => Ty::MapI64,
                        "keys" => Ty::VecStr,
                        "clear" | "free" => Ty::Void,
                        _ => Ty::Any,
                    },
                    Ty::OwnedString => match method.as_str() {
                        "len" => Ty::Int,
                        "is_empty" | "eq" => Ty::Bool,
                        "as_str" => Ty::Str,
                        "clone" => Ty::OwnedString,
                        "push_str" | "clear" | "free" => Ty::Void,
                        _ => Ty::Any,
                    },
                    Ty::Str => match method.as_str() {
                        "len" | "find" => Ty::Int,
                        "is_empty" | "eq" | "starts_with" => Ty::Bool,
                        "as_str" | "slice" => Ty::Str,
                        "clone" | "to_string" => Ty::OwnedString,
                        _ => Ty::Any,
                    },
                    Ty::Tensor => match method.as_str() {
                        "sum" | "mean" | "get" => Ty::Float,
                        "clone" | "relu" | "tanh" | "sigmoid" | "transpose" => Ty::Tensor,
                        "print" | "set" | "free" => Ty::Void,
                        _ => Ty::Any,
                    },
                    Ty::Struct(ref sname, ref targs) => {
                        // Field-call: `h.run(x)` where run: fn(P) -> R.
                        let field_ty = self.struct_defs.get(sname).and_then(|sd| {
                            sd.fields.iter().find(|(fnm, _)| fnm == method).map(|(_, fty)| {
                                let stp: HashSet<String> =
                                    sd.type_params.iter().map(|g| g.name.clone()).collect();
                                let mut env = HashMap::new();
                                for (gp, ta) in sd.type_params.iter().zip(targs.iter()) {
                                    env.insert(gp.name.clone(), ta.clone());
                                }
                                parse_ty(fty, &self.struct_names, &self.enum_names, &stp, Some(sname))
                                    .substitute(&env)
                            })
                        });
                        if let Some(Ty::Fn(_, ref fret, _)) = field_ty {
                            (**fret).clone()
                        } else if let Some(sig) = self.method_sigs.get(&(sname.clone(), method.clone())) {
                            sig.ret.clone()
                        } else if self.struct_names.contains(sname) {
                            self.err(
                                "E0202",
                                line,
                                col,
                                format!("unknown method {} on {}", method, sname),
                                "declare method or fix name",
                            );
                            Ty::Any
                        } else {
                            Ty::Any
                        }
                    }
                    Ty::Enum(ref sname, ref targs) => {
                        // Builtin Option/Result methods (codegen has
                        // always lowered these; typeck used to reject
                        // them all as unknown). Wrong arity is E0203.
                        let builtin_arity = match (sname.as_str(), method.as_str()) {
                            ("Option", "is_some" | "is_none" | "unwrap") => Some(0),
                            ("Option", "unwrap_or") => Some(1),
                            ("Result", "is_ok" | "is_err" | "unwrap") => Some(0),
                            ("Result", "unwrap_or") => Some(1),
                            _ => None,
                        };
                        if let Some(exp) = builtin_arity {
                            if args.len() != exp {
                                self.err("E0203", line, col,
                                    format!("{}.{} expects {} args, got {}", sname, method, exp, args.len()),
                                    &format!("pass {} args", exp));
                                Ty::Any
                            } else if method.starts_with("is_") {
                                Ty::Bool
                            } else {
                                targs.first().cloned().unwrap_or(Ty::Any)
                            }
                        } else if let Some(sig) = self.method_sigs.get(&(sname.clone(), method.clone())) {
                            sig.ret.clone()
                        } else if self.struct_names.contains(sname) || self.enum_names.contains(sname) {
                            self.err(
                                "E0202",
                                line,
                                col,
                                format!("unknown method {} on {}", method, sname),
                                "declare method or fix name",
                            );
                            Ty::Any
                        } else {
                            Ty::Any
                        }
                    }
                    _ => Ty::Any,
                }
            }
            Expr::Index { object, index } => {
                let ot = self.infer_expr(object, line, col);
                self.infer_expr(index, line, col);
                match ot {
                    Ty::VecI64 => Ty::Int,
                    Ty::VecF64 => Ty::Float,
                    Ty::VecStr => Ty::Str,
                    Ty::Ptr(inner) => *inner,
                    ref t if t.vec_elem().is_some() => t.vec_elem().unwrap(),
                    ref t if t.map_kv().is_some() => {
                        Ty::Enum("Option".to_string(), vec![t.map_kv().unwrap().1])
                    }
                    _ => Ty::Any,
                }
            }
            Expr::ArrayLit(els) => {
                let mut first = Ty::Any;
                for (i, el) in els.iter().enumerate() {
                    let t = self.infer_expr(el, line, col);
                    if i == 0 { first = t; }
                }
                match first {
                    Ty::Int => Ty::VecI64,
                    Ty::Float => Ty::VecF64,
                    Ty::Str => Ty::VecStr,
                    Ty::Any => Ty::Any,
                    other => Ty::Struct("Vec".to_string(), vec![other]),
                }
            }
            Expr::TupleLit(els) => {
                for el in els { self.infer_expr(el, line, col); }
                Ty::Any
            }
            Expr::Try(inner) => {
                let it = self.infer_expr(inner, line, col);
                match it {
                    Ty::Enum(ref ename, ref targs) if ename == "Option" => {
                        let ok = matches!(&self.cur_ret, Ty::Any)
                            || matches!(&self.cur_ret, Ty::Enum(r, _) if r == "Option");
                        if !ok {
                            self.err(
                                "E0201",
                                line,
                                col,
                                format!("? on Option requires Option return, got {}", self.cur_ret.label()),
                                "return Option",
                            );
                        }
                        targs.first().cloned().unwrap_or(Ty::Any)
                    }
                    Ty::Enum(ref ename, ref targs) if ename == "Result" => {
                        let ok = matches!(&self.cur_ret, Ty::Any)
                            || matches!(&self.cur_ret, Ty::Enum(r, _) if r == "Result");
                        if !ok {
                            self.err(
                                "E0201",
                                line,
                                col,
                                format!("? on Result requires Result return, got {}", self.cur_ret.label()),
                                "return Result",
                            );
                        }
                        targs.first().cloned().unwrap_or(Ty::Any)
                    }
                    Ty::Any | Ty::TypeParam(_) => Ty::Any,
                    other => {
                        self.err(
                            "E0201",
                            line,
                            col,
                            format!("? requires Option or Result, got {}", other.label()),
                            "use ? on Option/Result",
                        );
                        Ty::Any
                    }
                }
            }
            Expr::Launch { cfg_args, args, line: ll, col: lc, .. } => {
                for a in cfg_args { self.infer_expr(a, *ll, *lc); }
                for a in args { self.infer_expr(a, *ll, *lc); }
                Ty::Void
            }
            Expr::IfExpr { cond, then_e, else_e } => {
                self.infer_expr(cond, line, col);
                let tt = self.infer_expr(then_e, line, col);
                let _et = self.infer_expr(else_e, line, col);
                tt
            }
            Expr::Match { scrutinee, arm_patterns, arm_bodies, line: ml, col: mc, .. } => {
                let st = self.infer_expr(scrutinee, *ml, *mc);
                self.check_match_exhaustiveness(&st, arm_patterns, *ml, *mc);
                let mut result_ty = Ty::Any;
                for (i, ab) in arm_bodies.iter().enumerate() {
                    self.push_scope();
                    if let Some(pat) = arm_patterns.get(i) {
                        self.bind_match_pattern(&st, pat);
                    }
                    let arm_ty = self.check_stmts(ab, false, *ml, *mc, true);
                    if result_ty == Ty::Any && arm_ty != Ty::Any {
                        result_ty = arm_ty;
                    }
                    self.pop_scope();
                }
                result_ty
            }
            Expr::Closure { param_types, return_type, body, line: cl, col: cc, .. } => {
                self.check_closure_expr(param_types, return_type, body, None, *cl, *cc)
            }
        }
    }

    fn check_match_exhaustiveness(&mut self, scrutinee_ty: &Ty, patterns: &[MatchPattern], line: usize, col: usize) {
        if patterns.iter().any(|p| p.is_wildcard) {
            return;
        }
        if matches!(scrutinee_ty, Ty::Bool) {
            let has_true = patterns.iter().any(|p| {
                matches!(&p.literal, Some((_, v)) if v == "true")
            });
            let has_false = patterns.iter().any(|p| {
                matches!(&p.literal, Some((_, v)) if v == "false")
            });
            if !has_true || !has_false {
                let missing = if !has_true && !has_false {
                    "true, false"
                } else if !has_true {
                    "true"
                } else {
                    "false"
                };
                self.err(
                    "E0204",
                    line,
                    col,
                    format!("non-exhaustive match on bool: missing {}", missing),
                    "add missing bool arm or _",
                );
            }
            return;
        }
        let ename = match scrutinee_ty {
            Ty::Enum(n, _) => n.as_str(),
            _ => return,
        };
        let edecl = match self.enum_defs.get(ename) {
            Some(ed) => *ed,
            None => return,
        };
        let covered: HashSet<&str> = patterns
            .iter()
            .filter_map(|p| p.variant_name.as_deref())
            .collect();
        let missing: Vec<&str> = edecl
            .variants
            .iter()
            .map(|v| v.name.as_str())
            .filter(|vn| !covered.contains(vn))
            .collect();
        if !missing.is_empty() {
            let mlist = missing.join(", ");
            self.err(
                "E0204",
                line,
                col,
                format!("non-exhaustive match on {}: missing {}", ename, mlist),
                &format!("add {} or _", missing[0]),
            );
        }
    }

    fn bind_match_pattern(&mut self, scrutinee_ty: &Ty, pat: &MatchPattern) {
        if pat.bindings.is_empty() {
            return;
        }
        if pat.is_wildcard {
            for b in &pat.bindings {
                self.def(b, scrutinee_ty.clone());
            }
            return;
        }
        if let Ty::Enum(ename, targs) = scrutinee_ty {
            if let Some(edecl) = self.enum_defs.get(ename).copied() {
                if let Some(ref vname) = pat.variant_name {
                    if let Some(variant) = edecl.variants.iter().find(|v| &v.name == vname) {
                        let mut env = HashMap::new();
                        for (gp, ta) in edecl.type_params.iter().zip(targs.iter()) {
                            env.insert(gp.name.clone(), ta.clone());
                        }
                        let etp: HashSet<String> = edecl.type_params.iter().map(|g| g.name.clone()).collect();
                        for (idx, bname) in pat.bindings.iter().enumerate() {
                            let bty = variant
                                .payload_types
                                .get(idx)
                                .map(|raw| {
                                    parse_ty(raw, &self.struct_names, &self.enum_names, &etp, Some(ename))
                                        .substitute(&env)
                                })
                                .unwrap_or(Ty::Any);
                            self.def(bname, bty);
                        }
                        return;
                    }
                }
            }
        }
        for b in &pat.bindings {
            self.def(b, Ty::Any);
        }
    }

    fn check_closure_escape(&mut self, _expr: &Expr, _line: usize, _col: usize) {
        // Phase 3 slice 3: capturing closures heap-allocate their env
        // and may escape (return/store/pass). The fn(P) -> R handle is
        // owned and RAII-dropped exactly once.
    }

    fn check_stmts(&mut self, stmts: &[Stmt], is_fn_body: bool, fn_line: usize, fn_col: usize, return_tail: bool) -> Ty {
        let len = stmts.len();
        let mut last_ty = Ty::Void;
        for (idx, st) in stmts.iter().enumerate() {
            let is_tail = idx + 1 == len;
            match st {
                Stmt::Let { name, ty, value, line, col, .. } => {
                    if ty.is_none() {
                        if let Expr::Call { callee, .. } = value {
                            if let Expr::Path(segs) = callee.as_ref() {
                                if segs.len() == 2
                                    && segs[1] == "new"
                                    && (segs[0] == "Vec" || segs[0] == "HashMap")
                                {
                                    self.err("E0201", *line, *col,
                                        format!("{}::new() needs a type annotation", segs[0]),
                                        "let mut v: Vec<T> = Vec::new();");
                                }
                            }
                        }
                    }
                    let is_cl = matches!(value, Expr::Closure { .. });
                    let vt = self.infer_expr(value, *line, *col);
                    if let Some(ref raw_ty) = ty {
                        self.validate_ty(raw_ty, *line, *col);
                    }
                    let final_ty = if let Some(ref raw_ty) = ty {
                        let ann = parse_ty(raw_ty, &self.struct_names, &self.enum_names, &self.cur_type_params, self.cur_self.as_deref());
                        // Catch generic-instantiated return type mismatches that Stage 4 treated as Any
                        if !self.compat2(&ann, &vt) && !matches!(vt, Ty::Any) {
                            // Only emit when generic/parametrized type adds new info over Stage 4
                            if matches!(vt, Ty::Struct(_, ref a) | Ty::Enum(_, ref a) if !a.is_empty())
                                || matches!(ann, Ty::Struct(_, ref a) | Ty::Enum(_, ref a) if !a.is_empty())
                                || matches!(ann, Ty::Dyn(_))
                                || matches!(value, Expr::Call { .. })
                            {
                                self.err(
                                    "E0201",
                                    *line,
                                    *col,
                                    format!("let {} expected {}, got {}", name, ann.label(), vt.label()),
                                    &format!("give {} type {} or change its annotation", name, ann.label()),
                                );
                            }
                        }
                        if ann != Ty::Any { ann } else { vt }
                    } else {
                        vt
                    };
                    // Tensor shape: annotation vs initializer (E0301),
                    // then record the known shape for later binops.
                    let ann_shape = ty.as_ref().and_then(|t| parse_tensor_shape(t));
                    let init_shape = self.shape_of(value);
                    if let (Some(a), Some(b)) = (&ann_shape, &init_shape) {
                        if a != b {
                            self.err(
                                "E0301",
                                *line,
                                *col,
                                format!("tensor annotation {} != initializer {}", shape_label(a), shape_label(b)),
                                "match tensor shape",
                            );
                        }
                    }
                    if name.starts_with('(') && name.ends_with(')') {
                        for part in name[1..name.len() - 1].split(',') {
                            let p = part.trim();
                            if !p.is_empty() { self.def(p, Ty::Any); }
                        }
                    } else {
                        self.def(name, final_ty);
                        if let Some(sh) = ann_shape.or(init_shape) {
                            self.def_shape(name, sh);
                        }
                        if is_cl {
                            self.closure_vars.insert(name.clone());
                            if let Expr::Closure { params, body, .. } = value {
                                if self.closure_captures_outer(params, body) {
                                    self.closure_capturing.insert(name.clone());
                                }
                            }
                        }
                    }
                    last_ty = Ty::Void;
                }
                Stmt::Assign { target, target_expr, value, line, col, .. } => {
                    // FnMut: mutating a captured var mutates the closure
                    // env (persisting across calls), never the outer
                    // binding, which was moved/copied at capture time.
                    let rhs_ty = self.infer_expr(value, *line, *col);
                    if matches!(target_expr, Expr::Ident(_)) {
                        // Assigning to an undeclared variable is E0202, not
                        // an implicit declaration.
                        self.check_defined(target, *line, *col);
                    } else {
                        // Field/index targets: check the object/index exprs.
                        self.infer_expr(target_expr, *line, *col);
                    }
                    if matches!(target_expr, Expr::Ident(_)) {
                        let lhs_ty = self.lookup(target);
                        if lhs_ty != Ty::Any && rhs_ty != Ty::Any && !self.compat2(&lhs_ty, &rhs_ty) {
                            self.err(
                                "E0201",
                                *line,
                                *col,
                                format!("assign {} expected {}, got {}", target, lhs_ty.label(), rhs_ty.label()),
                                &format!("assign a {} to {}", lhs_ty.label(), target),
                            );
                        }
                    }
                    last_ty = Ty::Void;
                }
                Stmt::Return { value, line, col } => {
                    if let Some(v) = value {
                        if is_fn_body {
                            self.check_closure_escape(v, *line, *col);
                        }
                        last_ty = self.infer_expr(v, *line, *col);
                        if matches!(self.cur_ret, Ty::Dyn(_))
                            || matches!(&self.cur_ret, Ty::Enum(_, a) if a.iter().any(|x| matches!(x, Ty::Dyn(_))))
                        {
                            let cur = self.cur_ret.clone();
                            if !matches!(last_ty, Ty::Any) && !self.compat2(&cur, &last_ty) {
                                self.err("E0201", *line, *col,
                                    format!("return expected {}, got {}", cur.label(), last_ty.label()),
                                    "impl the trait or fix return type");
                            }
                        }
                    } else {
                        last_ty = Ty::Void;
                    }
                }
                Stmt::If { cond, then_body, else_body } => {
                    self.infer_expr(cond, fn_line, fn_col);
                    self.push_scope();
                    self.check_stmts(then_body, false, fn_line, fn_col, false);
                    self.pop_scope();
                    self.push_scope();
                    self.check_stmts(else_body, false, fn_line, fn_col, false);
                    self.pop_scope();
                    last_ty = Ty::Void;
                }
                Stmt::While { cond, body } => {
                    self.infer_expr(cond, fn_line, fn_col);
                    self.push_scope();
                    self.loop_depth += 1;
                    self.check_stmts(body, false, fn_line, fn_col, false);
                    self.loop_depth -= 1;
                    self.pop_scope();
                    last_ty = Ty::Void;
                }
                Stmt::For { var, start, end, body, .. } => {
                    self.infer_expr(start, fn_line, fn_col);
                    self.infer_expr(end, fn_line, fn_col);
                    self.push_scope();
                    self.def(var, Ty::Int);
                    self.loop_depth += 1;
                    self.check_stmts(body, false, fn_line, fn_col, false);
                    self.loop_depth -= 1;
                    self.pop_scope();
                    last_ty = Ty::Void;
                }
                Stmt::ForEach { vars, iter, body, line, col } => {
                    let item_tys = self.iter_item_types(iter, *line, *col);
                    if item_tys.len() != vars.len() {
                        self.err("E0201", *line, *col,
                            format!("for-each binds {} vars but iterator yields {}", vars.len(), item_tys.len()),
                            "match binding count to iterator");
                    }
                    self.push_scope();
                    for (i, v) in vars.iter().enumerate() {
                        self.def(v, item_tys.get(i).cloned().unwrap_or(Ty::Any));
                    }
                    self.loop_depth += 1;
                    self.check_stmts(body, false, fn_line, fn_col, false);
                    self.loop_depth -= 1;
                    self.pop_scope();
                    last_ty = Ty::Void;
                }
                Stmt::Loop { body } => {
                    self.push_scope();
                    self.loop_depth += 1;
                    self.check_stmts(body, false, fn_line, fn_col, false);
                    self.loop_depth -= 1;
                    self.pop_scope();
                    last_ty = Ty::Void;
                }
                Stmt::Spawn { body } => {
                    self.push_scope();
                    let saved_loop = self.loop_depth;
                    self.loop_depth = 0;
                    self.check_stmts(body, false, fn_line, fn_col, false);
                    self.loop_depth = saved_loop;
                    self.pop_scope();
                    last_ty = Ty::Void;
                }
                Stmt::Break => {
                    if self.loop_depth == 0 {
                        self.err("E0201", fn_line, fn_col, "break outside loop".to_string(), "move inside loop");
                    }
                    last_ty = Ty::Void;
                }
                Stmt::Continue => {
                    if self.loop_depth == 0 {
                        self.err("E0201", fn_line, fn_col, "continue outside loop".to_string(), "move inside loop");
                    }
                    last_ty = Ty::Void;
                }
                Stmt::Expr(e) => {
                    if is_fn_body && is_tail {
                        self.check_closure_escape(e, fn_line, fn_col);
                    }
                    let et = self.infer_expr(e, fn_line, fn_col);
                    if is_tail && return_tail {
                        last_ty = et;
                    } else {
                        last_ty = Ty::Void;
                    }
                }
            }
        }
        last_ty
    }


    /// Item types yielded by a for-each head, unwrapping the
    /// enumerate/take/skip/zip combinators. Errors are E0201.
    fn iter_item_types(&mut self, iter: &Expr, line: usize, col: usize) -> Vec<Ty> {
        if let Expr::MethodCall { receiver, method, args } = iter {
            match method.as_str() {
                "enumerate" if args.is_empty() => {
                    let mut inner = self.iter_item_types(receiver, line, col);
                    let mut out = vec![Ty::Int];
                    out.append(&mut inner);
                    return out;
                }
                "take" | "skip" if args.len() == 1 => {
                    let at = self.infer_expr(&args[0], line, col);
                    if at != Ty::Any && !at.compat_with(&Ty::Int, &self.c_like_enums) {
                        self.err("E0201", line, col,
                            format!("{} count expected i64, got {}", method, at.label()),
                            "use i64 count");
                    }
                    return self.iter_item_types(receiver, line, col);
                }
                "zip" if args.len() == 1 => {
                    let a = self.iter_item_types(receiver, line, col);
                    let b = self.iter_item_types(&args[0], line, col);
                    if a.len() != 1 || b.len() != 1 {
                        self.err("E0201", line, col,
                            "zip needs two single-item iterables".to_string(),
                            "zip vecs or strings");
                        return vec![Ty::Any, Ty::Any];
                    }
                    return vec![a[0].clone(), b[0].clone()];
                }
                "enumerate" | "take" | "skip" | "zip" => {
                    self.err("E0201", line, col,
                        format!("bad {} arguments in for-each head", method),
                        "enumerate() take(n) skip(n) zip(other)");
                    return vec![Ty::Any];
                }
                _ => {}
            }
        }
        // `for x in &v` / `&mut v` iterate the pointee.
        let inner = match iter {
            Expr::Unary { op, operand } if op == "&" || op == "&mut" => operand.as_ref(),
            other => other,
        };
        match self.infer_expr(inner, line, col) {
            Ty::VecI64 => vec![Ty::Int],
            Ty::VecF64 => vec![Ty::Float],
            Ty::VecStr => vec![Ty::Str],
            Ty::Str | Ty::OwnedString => vec![Ty::Str],
            Ty::MapI64 => vec![Ty::Str, Ty::Int],
            ref t if t.vec_elem().is_some() => vec![t.vec_elem().unwrap()],
            ref t if t.map_kv().is_some() => {
                let (k, v) = t.map_kv().unwrap();
                vec![k, v]
            }
            Ty::Any => vec![Ty::Any],
            other => {
                self.err("E0201", line, col,
                    format!("{} is not iterable", other.label()),
                    "iterate Vec<T>/HashMap<K,V>/VecI64/VecF64/VecStr/String/str/MapI64");
                vec![Ty::Any]
            }
        }
    }

    fn check_contracts(&mut self, f: &FnDecl, ret_ty: &Ty) {
        for (expr, line, col) in &f.pre_conds {
            let ct = self.infer_expr(expr, *line, *col);
            if !ct.compat_with(&Ty::Bool, &self.c_like_enums) {
                self.err(
                    "E0201",
                    *line,
                    *col,
                    format!("@pre in {} must be bool, got {}", f.name, ct.label()),
                    "use bool in @pre",
                );
            }
        }
        if !f.post_conds.is_empty() {
            self.push_scope();
            self.def("result", ret_ty.clone());
            for (expr, line, col) in &f.post_conds {
                let ct = self.infer_expr(expr, *line, *col);
                if !ct.compat_with(&Ty::Bool, &self.c_like_enums) {
                    self.err(
                        "E0201",
                        *line,
                        *col,
                        format!("@post in {} must be bool, got {}", f.name, ct.label()),
                        "use bool in @post",
                    );
                }
            }
            self.pop_scope();
        }
    }
}

/// Does this statement list guarantee a return value? A top-level
/// `return`, a trailing expression statement (AIL trailing-expr return),
/// or an if/else whose branches both guarantee one. Used for the
/// missing-return diagnostic (E0201, v2 Phase 2) that the auto-fixer
/// repairs by inserting `return`.
fn stmts_guarantee_return(stmts: &[Stmt]) -> bool {
    match stmts.last() {
        None => false,
        Some(Stmt::Return { value: Some(_), .. }) => true,
        Some(Stmt::Expr(_)) => true,
        Some(Stmt::If {
            then_body,
            else_body,
            ..
        }) => {
            !else_body.is_empty()
                && stmts_guarantee_return(then_body)
                && stmts_guarantee_return(else_body)
        }
        Some(_) => stmts
            .iter()
            .any(|s| matches!(s, Stmt::Return { value: Some(_), .. })),
    }
}

fn check_missing_return(tc: &mut TypeChecker, f: &FnDecl, ret_ty: &Ty) {
    if f.body.is_empty() {
        return;
    }
    if matches!(ret_ty, Ty::Void | Ty::Any) {
        return;
    }
    if !stmts_guarantee_return(&f.body) {
        tc.err(
            "E0201",
            f.line,
            f.col,
            format!(
                "function '{}' may exit without returning {}",
                f.name,
                ret_ty.label()
            ),
            "add return",
        );
    }
}

pub fn check_program(prog: &ProgramSummary) -> TypeckResult {
    let struct_names: HashSet<String> = prog.structs.iter().map(|s| s.name.clone()).collect();
    let enum_names: HashSet<String> = prog.enums.iter().map(|e| e.name.clone()).collect();
    let c_like_enums: HashSet<String> = prog
        .enums
        .iter()
        .filter(|e| e.variants.iter().all(|v| v.payload_types.is_empty()))
        .map(|e| e.name.clone())
        .collect();

    let mut struct_defs = HashMap::new();
    for s in &prog.structs {
        struct_defs.insert(s.name.clone(), s);
    }
    let mut enum_defs = HashMap::new();
    for e in &prog.enums {
        enum_defs.insert(e.name.clone(), e);
    }
    let mut trait_defs = HashMap::new();
    for t in &prog.traits {
        trait_defs.insert(t.name.clone(), t);
    }
    let mut trait_impls = HashSet::new();
    for imp in &prog.impls {
        if let Some(ref tn) = imp.trait_name {
            trait_impls.insert((tn.clone(), imp.target.clone()));
        }
    }

    let mut fn_sigs = HashMap::new();
    for (f, is_extern) in prog
        .functions
        .iter()
        .map(|f| (f, false))
        .chain(prog.extern_fns.iter().map(|f| (f, true)))
    {
        let tp_set: HashSet<String> = f.type_params.iter().map(|g| g.name.clone()).collect();
        let params: Vec<Ty> = f
            .param_types
            .iter()
            .map(|(_, t)| parse_ty(t, &struct_names, &enum_names, &tp_set, None))
            .collect();
        let ret = parse_ty(&f.return_type, &struct_names, &enum_names, &tp_set, None);
        fn_sigs.insert(
            f.name.clone(),
            FnSig {
                type_params: f.type_params.clone(),
                params,
                ret,
                // Unannotated extern "C" is @unsafe by default.
                effects: if is_extern && f.effects.is_empty() {
                    vec!["unsafe".to_string()]
                } else {
                    f.effects.clone()
                },
            },
        );
    }

    let mut method_sigs = HashMap::new();
    for imp in &prog.impls {
        for m in &imp.methods {
            let tp_set: HashSet<String> = m.type_params.iter().map(|g| g.name.clone()).collect();
            let params: Vec<Ty> = m
                .param_types
                .iter()
                .map(|(_, t)| parse_ty(t, &struct_names, &enum_names, &tp_set, Some(&imp.target)))
                .collect();
            let ret = parse_ty(&m.return_type, &struct_names, &enum_names, &tp_set, Some(&imp.target));
            method_sigs.insert(
                (imp.target.clone(), m.name.clone()),
                FnSig {
                    type_params: m.type_params.clone(),
                    params,
                    ret,
                    effects: m.effects.clone(),
                },
            );
        }
    }

    for tr in &prog.traits {
        for m in &tr.methods {
            let tp_set: HashSet<String> = m.type_params.iter().map(|g| g.name.clone()).collect();
            let params: Vec<Ty> = m
                .param_types
                .iter()
                .map(|(_, t)| parse_ty(t, &struct_names, &enum_names, &tp_set, None))
                .collect();
            let ret = parse_ty(&m.return_type, &struct_names, &enum_names, &tp_set, None);
            method_sigs
                .entry((tr.name.clone(), m.name.clone()))
                .or_insert(FnSig {
                    type_params: m.type_params.clone(),
                    params,
                    ret,
                    effects: m.effects.clone(),
                });
        }
    }

    let mut const_tys = HashMap::new();
    let empty_tp = HashSet::new();
    for c in &prog.consts {
        const_tys.insert(
            c.name.clone(),
            parse_ty(&c.ty, &struct_names, &enum_names, &empty_tp, None),
        );
    }

    let mut variant_names: HashSet<String> = ["None", "Some", "Ok", "Err"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for en in &prog.enums {
        for v in &en.variants {
            variant_names.insert(v.name.clone());
        }
    }

    let mut tc = TypeChecker {
        struct_defs,
        enum_defs,
        trait_defs,
        trait_impls,
        fn_sigs,
        method_sigs,
        struct_names,
        enum_names,
        variant_names,
        c_like_enums,
        const_tys,
        builtin_names: ailc_parser::builtin_names().into_iter().collect(),
        scopes: Vec::new(),
        shape_scopes: Vec::new(),
        loop_depth: 0,
        closure_vars: HashSet::new(),
        closure_capturing: HashSet::new(),
        closure_start_scopes: Vec::new(),
        cur_ret: Ty::Void,
        cur_self: None,
        cur_type_params: HashSet::new(),
        instantiations: HashSet::new(),
        diags: Vec::new(),
    };

    // Cyclic by-value struct containment (E0201): A { b: B }, B { a: A }
    // has infinite size. References and heap containers break the cycle.
    {
        fn base_of(raw: &str) -> Option<String> {
            let t = raw.trim();
            if t.starts_with('&') {
                return None;
            }
            let base = t.split('<').next().unwrap_or(t).trim();
            Some(base.to_string())
        }
        let mut state: HashMap<String, u8> = HashMap::new(); // 1=visiting 2=done
        fn visit(
            name: &str,
            defs: &HashMap<String, &StructDecl>,
            state: &mut HashMap<String, u8>,
            stack: &mut Vec<String>,
        ) -> Option<Vec<String>> {
            match state.get(name).copied().unwrap_or(0) {
                2 => return None,
                1 => {
                    let mut cyc = stack.clone();
                    cyc.push(name.to_string());
                    return Some(cyc);
                }
                _ => {}
            }
            state.insert(name.to_string(), 1);
            stack.push(name.to_string());
            if let Some(sd) = defs.get(name) {
                for (_, fty) in &sd.fields {
                    if let Some(b) = base_of(fty) {
                        if defs.contains_key(&b) {
                            if let Some(c) = visit(&b, defs, state, stack) {
                                return Some(c);
                            }
                        }
                    }
                }
            }
            stack.pop();
            state.insert(name.to_string(), 2);
            None
        }
        let mut reported = HashSet::new();
        for sd in &prog.structs {
            let mut stack = Vec::new();
            if let Some(cyc) = visit(&sd.name, &tc.struct_defs, &mut state, &mut stack) {
                let key = cyc.join("->");
                if reported.insert(key.clone()) {
                    tc.err(
                        "E0201",
                        1,
                        1,
                        format!("cyclic value struct: {}", key),
                        "box one field via Vec or reference",
                    );
                }
            }
        }
    }
    // Declared-type validation: struct fields, enum payloads, consts.
    for sd in &prog.structs {
        tc.cur_type_params = sd.type_params.iter().map(|g| g.name.clone()).collect();
        tc.cur_self = Some(sd.name.clone());
        for (_, fty) in &sd.fields {
            tc.validate_ty(fty, 1, 1);
        }
    }
    for en in &prog.enums {
        tc.cur_type_params = en.type_params.iter().map(|g| g.name.clone()).collect();
        tc.cur_self = Some(en.name.clone());
        for v in &en.variants {
            for pt in &v.payload_types {
                tc.validate_ty(pt, 1, 1);
            }
        }
    }
    tc.cur_type_params.clear();
    tc.cur_self = None;
    for c in &prog.consts {
        tc.validate_ty(&c.ty, 1, 1);
    }

    tc.check_trait_impls(prog);

    // Const initializers: undefined names are E0202 like anywhere else.
    tc.push_scope();
    for c in &prog.consts {
        tc.infer_expr(&c.value, 1, 1);
    }
    tc.pop_scope();

    for f in &prog.functions {
        if f.body.is_empty() && f.pre_conds.is_empty() && f.post_conds.is_empty() {
            continue;
        }
        tc.cur_self = None;
        tc.cur_type_params = f.type_params.iter().map(|g| g.name.clone()).collect();
        let ret_ty = parse_ty(&f.return_type, &tc.struct_names, &tc.enum_names, &tc.cur_type_params, None);
        tc.cur_ret = ret_ty.clone();
        tc.closure_vars.clear();
        tc.closure_capturing.clear();
        tc.push_scope();
        for (pn, pt) in &f.param_types {
            let sty = parse_ty(pt, &tc.struct_names, &tc.enum_names, &tc.cur_type_params, None);
            tc.def(pn, sty);
            if let Some(sh) = parse_tensor_shape(pt) {
                tc.def_shape(pn, sh);
            }
            tc.validate_ty(pt, f.line, f.col);
        }
        tc.validate_ty(&f.return_type, f.line, f.col);
        tc.check_contracts(f, &ret_ty);
        check_missing_return(&mut tc, f, &ret_ty);
        if !f.body.is_empty() {
            tc.check_stmts(&f.body, true, f.line, f.col, true);
        }
        tc.pop_scope();
    }

    for imp in &prog.impls {
        for m in &imp.methods {
            if m.body.is_empty() && m.pre_conds.is_empty() && m.post_conds.is_empty() {
                continue;
            }
            tc.cur_self = Some(imp.target.clone());
            tc.cur_type_params = m.type_params.iter().map(|g| g.name.clone()).collect();
            // Impl on generic type: its type params (T) are in scope.
            if let Some(sd) = tc.struct_defs.get(&imp.target).copied() {
                for g in &sd.type_params {
                    tc.cur_type_params.insert(g.name.clone());
                }
            }
            if let Some(ed) = tc.enum_defs.get(&imp.target).copied() {
                for g in &ed.type_params {
                    tc.cur_type_params.insert(g.name.clone());
                }
            }
            let ret_ty = parse_ty(&m.return_type, &tc.struct_names, &tc.enum_names, &tc.cur_type_params, Some(&imp.target));
            tc.cur_ret = ret_ty.clone();
            tc.closure_vars.clear();
        tc.closure_capturing.clear();
            tc.push_scope();
            for (pn, pt) in &m.param_types {
                let sty = parse_ty(pt, &tc.struct_names, &tc.enum_names, &tc.cur_type_params, Some(&imp.target));
                tc.def(pn, sty);
                if let Some(sh) = parse_tensor_shape(pt) {
                    tc.def_shape(pn, sh);
                }
                tc.validate_ty(pt, m.line, m.col);
            }
            tc.validate_ty(&m.return_type, m.line, m.col);
            tc.check_contracts(m, &ret_ty);
            check_missing_return(&mut tc, m, &ret_ty);
            if !m.body.is_empty() {
                tc.check_stmts(&m.body, true, m.line, m.col, true);
            }
            tc.pop_scope();
        }
    }

    let mut insts: Vec<String> = tc.instantiations.into_iter().collect();
    insts.sort();
    TypeckResult {
        diags: tc.diags,
        instantiations: insts,
    }
}
