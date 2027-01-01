//! AIL v4.9.0 Native Rust Ownership, Move, NLL Borrow & Send/Sync Checker + Auto-Fixer (`ailc-borrow`).
//! Zero external crate dependencies — compiles directly via `rustc` in `ailc-rs/build.sh`.
//!
//! Checks:
//! 1. Move tracking (`E0401`) across let/assign/by-value calls and ALL compound expressions,
//!    including `f"{v.len()}"` (`Expr::FString`), tuples, arrays, structs, if/match, and `?`.
//! 2. Loop-carried move detection (`E0401`) for non-Copy outer variables moved inside loops.
//! 3. Aliasing & NLL borrow checking (`E0402`) with last-use borrow expiry.
//! 4. Mutability (`E0403`) on immutable bindings, fields, and mutating methods, plus
//!    `Send`/`Sync` capture checking (`E0603`) across `spawn` boundaries.
//! 5. Native idempotent auto-fixer (`fix_source`) preserving comments and `\r\n` line endings.

extern crate ailc_lexer;
extern crate ailc_parser;
extern crate ailc_typeck;

use ailc_parser::{Diag, Expr, FnDecl, ProgramSummary, Stmt};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
struct VarInfo {
    ty_name: String,
    is_mut: bool,
    is_non_copy: bool,
    is_non_send: bool,
    is_ref: bool,
    // FnOnce closure binding: body moves a captured owned value out.
    is_once: bool,
    once_called: bool,
    moved: bool,
    // Lifetime annotation on a reference binding (`&'a T`), if any.
    lifetime: Option<String>,
    // For `let r = &x`: the borrowed local (dangling-return check).
    borrow_origin: Option<String>,
    is_param: bool,
}

#[derive(Debug, Clone)]
struct ActiveBorrow {
    target: String,
    is_mut: bool,
    last_use_stmt: usize,
}

fn strip_ref_prefix(raw: &str) -> (&str, bool, bool) {
    let mut s = raw.trim();
    let mut is_ref = false;
    let mut is_mut_ref = false;
    loop {
        if let Some(r) = s.strip_prefix("&mut") {
            is_ref = true;
            is_mut_ref = true;
            s = r.trim();
        } else if let Some(r) = s.strip_prefix('&') {
            is_ref = true;
            s = r.trim();
            if let Some(lt) = s.strip_prefix('\'') {
                let end = lt.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(lt.len());
                s = lt[end..].trim();
            }
        } else if let Some(r) = s.strip_prefix("mut ") {
            is_mut_ref = true;
            s = r.trim();
        } else if let Some(r) = s.strip_prefix("*mut") {
            is_ref = true;
            is_mut_ref = true;
            s = r.trim();
        } else if let Some(r) = s.strip_prefix('*') {
            is_ref = true;
            s = r.trim();
        } else {
            break;
        }
    }
    // Effect-row fn types `@fs fn(T) -> R` are handles like `fn(T) -> R`.
    let mut row_stripped = s;
    loop {
        let t = row_stripped.trim_start();
        match t.strip_prefix('@') {
            Some(rest) => {
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                if matches!(&rest[..end], "fs" | "net" | "proc" | "env" | "unsafe") {
                    row_stripped = rest[end..].trim_start();
                    continue;
                }
                break;
            }
            None => break,
        }
    }
    if row_stripped.starts_with("fn(") || row_stripped.starts_with("fn (") {
        return ("fn", is_ref, is_mut_ref);
    }
    if s.starts_with("dyn ") {
        return ("dyn", is_ref, is_mut_ref);
    }
    let base = s.split('<').next().unwrap_or(s).trim();
    (base, is_ref, is_mut_ref)
}

/// Lifetime name in `&'a T` / `&'a mut T`, if present.
fn lifetime_of(raw: &str) -> Option<String> {
    let t = raw.trim().strip_prefix('&')?.trim();
    let lt = t.strip_prefix('\'')?;
    let end = lt.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(lt.len());
    if end == 0 { None } else { Some(format!("'{}", &lt[..end])) }
}

/// Root identifier of a place expression (`a`, `a.b`, `a[i]`, `a.m()`).
fn root_ident(e: &Expr) -> Option<String> {
    match e {
        Expr::Ident(n) => Some(n.clone()),
        Expr::Field { object, .. } => root_ident(object),
        Expr::Index { object, .. } => root_ident(object),
        Expr::MethodCall { receiver, .. } => root_ident(receiver),
        Expr::Unary { operand, .. } => root_ident(operand),
        _ => None,
    }
}

fn is_builtin_non_copy(base: &str) -> bool {
    matches!(
        base,
        "VecI64" | "VecF64" | "VecStr" | "MapI64" | "Vec" | "HashMap" | "String" | "Tensor" | "Arena" | "fn" | "dyn"
    )
}

fn is_builtin_non_send(base: &str) -> bool {
    // Mutex and Channel are Send/Sync; raw heap collections, String, Tensor, Arena, Tape are non-Send.
    matches!(
        base,
        "VecI64" | "VecF64" | "VecStr" | "MapI64" | "Vec" | "HashMap" | "String" | "Tensor" | "Arena" | "Tape" | "fn" | "dyn"
    )
}

fn is_borrowing_builtin(name: &str) -> bool {
    matches!(
        name,
        "print" | "println" | "assert" | "assert_eq" | "assert_near" | "panic"
            | "vec_sum" | "vec_min" | "vec_max" | "vec_map" | "vec_filter" | "vec_fold"
            | "safetensors_save" | "gguf_save_header"
    ) || name.starts_with("vec_") && !name.ends_with("_free")
        || name.starts_with("map_") && !name.ends_with("_free")
        || name.starts_with("string_") && !name.ends_with("_free")
        || name.starts_with("tensor_") && !name.ends_with("_free")
        || name.starts_with("ad_")
        || name.starts_with("arena_") && !name.ends_with("_free")
        || name.starts_with("tape_") && !name.ends_with("_free")
        || name.starts_with("mutex_") && !name.ends_with("_free")
        || name.starts_with("channel_") && !name.ends_with("_free")
}

fn is_free_builtin(name: &str) -> bool {
    matches!(
        name,
        "vec_i64_free"
            | "vec_f64_free"
            | "vec_str_free"
            | "map_i64_free"
            | "string_free"
            | "tensor_free"
            | "tensor_f32_free"
            | "arena_free"
            | "tape_free"
            | "mutex_i64_free"
            | "channel_i64_free"
    )
}

fn is_mutating_method(name: &str) -> bool {
    matches!(name, "push" | "push_str" | "clear" | "set" | "del" | "pop" | "insert" | "sort")
}

fn infer_expr_type_name(e: &Expr, scopes: &[HashMap<String, VarInfo>], fn_rets: &HashMap<String, String>) -> String {
    match e {
        Expr::Ident(n) => {
            for s in scopes.iter().rev() {
                if let Some(v) = s.get(n) {
                    return v.ty_name.clone();
                }
            }
            String::new()
        }
        Expr::ArrayLit(els) => {
            if let Some(first) = els.first() {
                match first {
                    Expr::Int(_) => "VecI64".to_string(),
                    Expr::Float(_) => "VecF64".to_string(),
                    Expr::Str(_) | Expr::FString(_) => "VecStr".to_string(),
                    _ => "VecI64".to_string(),
                }
            } else {
                "VecI64".to_string()
            }
        }
        Expr::Closure { .. } => "fn".to_string(),
        Expr::StructLit { name, .. } => name.clone(),
        Expr::Path(segs) if segs.len() == 2 => segs[0].clone(),
        Expr::Call { callee, .. } => match callee.as_ref() {
            Expr::Ident(fname) => match fname.as_str() {
                "vec_i64_new" | "vec_i64_clone" | "vec_map" | "vec_filter" => "VecI64".to_string(),
                "vec_f64_new" => "VecF64".to_string(),
                "vec_str_new" | "vec_str_clone" | "map_i64_keys" | "fs_list_dir" | "fs_try_list_dir" | "env_args" => "VecStr".to_string(),
                "map_i64_new" | "map_i64_clone" => "MapI64".to_string(),
                "string_new" | "string_from" | "string_clone" | "fs_read_to_string" | "fs_try_read_to_string" | "env_get" | "env_cwd"
                | "hex_encode" | "hex_decode" | "base64_encode" | "base64_decode"
                | "json_escape" | "json_get_str" | "net_tcp_recv" => "String".to_string(),
                "tensor_zeros" | "tensor_ones" | "tensor_fill" | "tensor_randn" | "tensor_clone"
                | "tensor_add" | "tensor_sub" | "tensor_mul" | "tensor_matmul" | "tensor_transpose"
                | "tensor_relu" | "tensor_sigmoid" | "tensor_tanh" => "Tensor".to_string(),
                "arena_new" => "Arena".to_string(),
                "arena_alloc" => "*mut i64".to_string(),
                "tape_new" => "Tape".to_string(),
                "mutex_i64_new" => "MutexI64".to_string(),
                "channel_i64_new" => "ChannelI64".to_string(),
                other => fn_rets.get(other).cloned().unwrap_or_default(),
            },
            Expr::Path(segs) if segs.len() == 2 => segs[0].clone(),
            _ => String::new(),
        },
        Expr::MethodCall { receiver, method, .. } => {
            if method == "clone" || method == "map" || method == "filter" {
                return infer_expr_type_name(receiver, scopes, fn_rets);
            }
            if method == "keys" {
                return "VecStr".to_string();
            }
            String::new()
        }
        _ => String::new(),
    }
}

/// Extract identifier tokens appearing inside `{...}` interpolations of an `f"..."` string.
fn extract_fstring_idents(raw: &str) -> Vec<String> {
    let mut idents = Vec::new();
    let bytes = raw.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'{' {
            if i + 1 < n && bytes[i + 1] == b'{' {
                i += 2;
                continue;
            }
            let start = i + 1;
            let mut depth = 1usize;
            let mut j = start;
            let mut in_quote: Option<u8> = None;
            while j < n && depth > 0 {
                let b = bytes[j];
                if let Some(q) = in_quote {
                    if b == b'\\' && j + 1 < n {
                        j += 2;
                        continue;
                    }
                    if b == q {
                        in_quote = None;
                    }
                } else {
                    if b == b'"' || b == b'\'' {
                        in_quote = Some(b);
                    } else if b == b'{' {
                        depth += 1;
                    } else if b == b'}' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
                j += 1;
            }
            if depth == 0 && j > start {
                let snippet = &raw[start..j];
                if let Ok(toks) = ailc_lexer::tokenize(snippet) {
                    let mut prev_was_dot = false;
                    for t in &toks {
                        if t.kind == "DOT" {
                            prev_was_dot = true;
                            continue;
                        }
                        if t.kind == "IDENT" && !prev_was_dot {
                            idents.push(t.value.clone());
                        }
                        // Nested f-string: its interpolations are uses
                        // too (move/borrow checks must see them).
                        if t.kind == "FSTRING" {
                            idents.extend(extract_fstring_idents(&t.value));
                        }
                        prev_was_dot = false;
                    }
                }
                i = j + 1;
                continue;
            }
        } else if bytes[i] == b'}' && i + 1 < n && bytes[i + 1] == b'}' {
            i += 2;
            continue;
        }
        i += 1;
    }
    idents
}

/// Collect all identifier names referenced in an expression (for NLL last-use analysis).
fn collect_expr_idents(e: &Expr, out: &mut HashSet<String>) {
    match e {
        Expr::Ident(n) => { out.insert(n.clone()); }
        Expr::FString(raw) => {
            for id in extract_fstring_idents(raw) {
                out.insert(id);
            }
        }
        Expr::Unary { operand, .. } | Expr::Try(operand) => collect_expr_idents(operand, out),
        Expr::Cast { expr, .. } => collect_expr_idents(expr, out),
        Expr::Binary { left, right, .. } => {
            collect_expr_idents(left, out);
            collect_expr_idents(right, out);
        }
        Expr::Call { callee, args, .. } => {
            collect_expr_idents(callee, out);
            for a in args { collect_expr_idents(a, out); }
        }
        Expr::Launch { cfg_args, args, .. } => {
            for a in cfg_args { collect_expr_idents(a, out); }
            for a in args { collect_expr_idents(a, out); }
        }
        Expr::MethodCall { receiver, args, .. } => {
            collect_expr_idents(receiver, out);
            for a in args { collect_expr_idents(a, out); }
        }
        Expr::Field { object, .. } => collect_expr_idents(object, out),
        Expr::Index { object, index } => {
            collect_expr_idents(object, out);
            collect_expr_idents(index, out);
        }
        Expr::StructLit { fields, .. } => {
            for (_, v) in fields { collect_expr_idents(v, out); }
        }
        Expr::ArrayLit(els) | Expr::TupleLit(els) => {
            for el in els { collect_expr_idents(el, out); }
        }
        Expr::IfExpr { cond, then_e, else_e } => {
            collect_expr_idents(cond, out);
            collect_expr_idents(then_e, out);
            collect_expr_idents(else_e, out);
        }
        Expr::Match { scrutinee, arm_bodies, .. } => {
            collect_expr_idents(scrutinee, out);
            for ab in arm_bodies { collect_stmts_idents(ab, out); }
        }
        Expr::Closure { body, .. } => collect_stmts_idents(body, out),
        Expr::Int(_) | Expr::Float(_) | Expr::Bool(_) | Expr::Str(_) | Expr::Path(_) => {}
    }
}

fn collect_stmts_idents(stmts: &[Stmt], out: &mut HashSet<String>) {
    for st in stmts {
        match st {
            Stmt::Let { value, .. } | Stmt::Expr(value) => collect_expr_idents(value, out),
            Stmt::Assign { target, value, .. } => {
                out.insert(target.clone());
                collect_expr_idents(value, out);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value { collect_expr_idents(v, out); }
            }
            Stmt::If { cond, then_body, else_body } => {
                collect_expr_idents(cond, out);
                collect_stmts_idents(then_body, out);
                collect_stmts_idents(else_body, out);
            }
            Stmt::While { cond, body } => {
                collect_expr_idents(cond, out);
                collect_stmts_idents(body, out);
            }
            Stmt::For { start, end, body, .. } => {
                collect_expr_idents(start, out);
                collect_expr_idents(end, out);
                collect_stmts_idents(body, out);
            }
            Stmt::ForEach { iter, body, .. } => {
                collect_expr_idents(iter, out);
                collect_stmts_idents(body, out);
            }
            Stmt::Loop { body } | Stmt::Spawn { body } => collect_stmts_idents(body, out),
            Stmt::Break | Stmt::Continue => {}
        }
    }
}


/// Root collection idents borrowed by a for-each head, unwrapping
/// enumerate/take/skip/zip combinators.
fn iter_root_idents(e: &Expr, out: &mut Vec<String>) {
    match e {
        Expr::Ident(n) => out.push(n.clone()),
        Expr::Unary { operand, .. } => iter_root_idents(operand, out),
        Expr::MethodCall { receiver, method, args }
            if matches!(method.as_str(), "enumerate" | "take" | "skip" | "zip") =>
        {
            iter_root_idents(receiver, out);
            if method == "zip" {
                for a in args { iter_root_idents(a, out); }
            }
        }
        Expr::Field { object, .. } => iter_root_idents(object, out),
        _ => {}
    }
}

/// Idents mutated anywhere in stmts: assign targets, mutating method
/// receivers, and `&mut` borrows.
fn collect_mutated_idents(stmts: &[Stmt], out: &mut HashSet<String>) {
    fn scan_expr(e: &Expr, out: &mut HashSet<String>) {
        match e {
            Expr::Unary { op, operand } => {
                if op == "&mut" {
                    if let Expr::Ident(n) = operand.as_ref() { out.insert(n.clone()); }
                }
                scan_expr(operand, out);
            }
            Expr::MethodCall { receiver, method, args } => {
                if is_mutating_method(method) {
                    if let Expr::Ident(n) = receiver.as_ref() { out.insert(n.clone()); }
                }
                scan_expr(receiver, out);
                for a in args { scan_expr(a, out); }
            }
            Expr::Call { callee, args, .. } => {
                scan_expr(callee, out);
                for a in args { scan_expr(a, out); }
            }
            Expr::Binary { left, right, .. } => { scan_expr(left, out); scan_expr(right, out); }
            Expr::Field { object, .. } => scan_expr(object, out),
            Expr::Index { object, index } => { scan_expr(object, out); scan_expr(index, out); }
            Expr::StructLit { fields, .. } => { for (_, v) in fields { scan_expr(v, out); } }
            Expr::ArrayLit(els) | Expr::TupleLit(els) => { for el in els { scan_expr(el, out); } }
            Expr::Closure { body, .. } => collect_mutated_idents(body, out),
            Expr::Match { scrutinee, arm_bodies, .. } => {
                scan_expr(scrutinee, out);
                for b in arm_bodies { collect_mutated_idents(b, out); }
            }
            Expr::IfExpr { cond, then_e, else_e } => {
                scan_expr(cond, out); scan_expr(then_e, out); scan_expr(else_e, out);
            }
            Expr::Try(inner) => scan_expr(inner, out),
            _ => {}
        }
    }
    for st in stmts {
        match st {
            Stmt::Assign { target, value, .. } => {
                out.insert(target.clone());
                scan_expr(value, out);
            }
            Stmt::Let { value, .. } | Stmt::Expr(value) => scan_expr(value, out),
            Stmt::Return { value, .. } => { if let Some(v) = value { scan_expr(v, out); } }
            Stmt::If { cond, then_body, else_body } => {
                scan_expr(cond, out);
                collect_mutated_idents(then_body, out);
                collect_mutated_idents(else_body, out);
            }
            Stmt::While { cond, body } => { scan_expr(cond, out); collect_mutated_idents(body, out); }
            Stmt::For { start, end, body, .. } => {
                scan_expr(start, out); scan_expr(end, out); collect_mutated_idents(body, out);
            }
            Stmt::ForEach { iter, body, .. } => { scan_expr(iter, out); collect_mutated_idents(body, out); }
            Stmt::Loop { body } | Stmt::Spawn { body } => collect_mutated_idents(body, out),
            Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn compute_last_uses(stmts: &[Stmt]) -> HashMap<String, usize> {
    let mut last_use = HashMap::new();
    for (idx, st) in stmts.iter().enumerate() {
        let mut ids = HashSet::new();
        collect_stmts_idents(std::slice::from_ref(st), &mut ids);
        for id in ids {
            last_use.insert(id, idx);
        }
    }
    last_use
}


/// Free variables of a closure body (captures): idents referenced but
/// not bound by params, lets, for-vars, or match bindings inside.
fn closure_free_vars(params: &[String], body: &[Stmt]) -> Vec<String> {
    fn expr(e: &Expr, bound: &HashSet<String>, free: &mut Vec<String>) {
        match e {
            Expr::Ident(n) => {
                if !bound.contains(n) && !free.contains(n) {
                    free.push(n.clone());
                }
            }
            Expr::FString(raw) => {
                for id in extract_fstring_idents(raw) {
                    if !bound.contains(&id) && !free.contains(&id) {
                        free.push(id);
                    }
                }
            }
            Expr::Unary { operand, .. } | Expr::Try(operand) => expr(operand, bound, free),
            Expr::Cast { expr: inner, .. } => expr(inner, bound, free),
            Expr::Binary { left, right, .. } => {
                expr(left, bound, free);
                expr(right, bound, free);
            }
            Expr::Call { callee, args, .. } => {
                expr(callee, bound, free);
                for a in args { expr(a, bound, free); }
            }
            Expr::Launch { cfg_args, args, .. } => {
                for a in cfg_args.iter().chain(args.iter()) { expr(a, bound, free); }
            }
            Expr::MethodCall { receiver, args, .. } => {
                expr(receiver, bound, free);
                for a in args { expr(a, bound, free); }
            }
            Expr::Field { object, .. } => expr(object, bound, free),
            Expr::Index { object, index } => {
                expr(object, bound, free);
                expr(index, bound, free);
            }
            Expr::StructLit { fields, .. } => {
                for (_, v) in fields { expr(v, bound, free); }
            }
            Expr::ArrayLit(es) | Expr::TupleLit(es) => {
                for x in es { expr(x, bound, free); }
            }
            Expr::IfExpr { cond, then_e, else_e } => {
                expr(cond, bound, free);
                expr(then_e, bound, free);
                expr(else_e, bound, free);
            }
            Expr::Match { scrutinee, arm_patterns, arm_bodies, .. } => {
                expr(scrutinee, bound, free);
                for (i, ab) in arm_bodies.iter().enumerate() {
                    let mut b = bound.clone();
                    if let Some(pat) = arm_patterns.get(i) {
                        for bn in &pat.bindings { b.insert(bn.clone()); }
                    }
                    stmts(ab, &mut b, free);
                }
            }
            Expr::Closure { params, body, .. } => {
                let mut b = bound.clone();
                for pn in params { b.insert(pn.clone()); }
                stmts(body, &mut b, free);
            }
            Expr::Int(_) | Expr::Float(_) | Expr::Bool(_) | Expr::Str(_) | Expr::Path(_) => {}
        }
    }
    fn stmts(list: &[Stmt], bound: &mut HashSet<String>, free: &mut Vec<String>) {
        for st in list {
            match st {
                Stmt::Let { name, value, .. } => {
                    expr(value, bound, free);
                    if name.starts_with('(') && name.ends_with(')') {
                        for part in name[1..name.len() - 1].split(',') {
                            let part = part.trim();
                            if !part.is_empty() { bound.insert(part.to_string()); }
                        }
                    } else {
                        bound.insert(name.clone());
                    }
                }
                Stmt::Assign { target, target_expr, value, .. } => {
                    if !bound.contains(target) && !free.contains(target) {
                        free.push(target.clone());
                    }
                    expr(target_expr, bound, free);
                    expr(value, bound, free);
                }
                Stmt::Return { value, .. } => {
                    if let Some(v) = value { expr(v, bound, free); }
                }
                Stmt::Expr(e) => expr(e, bound, free),
                Stmt::If { cond, then_body, else_body } => {
                    expr(cond, bound, free);
                    let mut b1 = bound.clone();
                    stmts(then_body, &mut b1, free);
                    let mut b2 = bound.clone();
                    stmts(else_body, &mut b2, free);
                }
                Stmt::While { cond, body } => {
                    expr(cond, bound, free);
                    let mut b = bound.clone();
                    stmts(body, &mut b, free);
                }
                Stmt::For { var, start, end, body, .. } => {
                    expr(start, bound, free);
                    expr(end, bound, free);
                    let mut b = bound.clone();
                    b.insert(var.clone());
                    stmts(body, &mut b, free);
                }
                Stmt::ForEach { vars, iter, body, .. } => {
                    expr(iter, bound, free);
                    let mut b = bound.clone();
                    for v in vars { b.insert(v.clone()); }
                    stmts(body, &mut b, free);
                }
                Stmt::Loop { body } | Stmt::Spawn { body } => {
                    let mut b = bound.clone();
                    stmts(body, &mut b, free);
                }
                Stmt::Break | Stmt::Continue => {}
            }
        }
    }
    let mut bound: HashSet<String> = params.iter().cloned().collect();
    let mut free = Vec::new();
    stmts(body, &mut bound, &mut free);
    free
}

/// Idents in move positions inside a closure body (FnOnce detection):
/// a captured owned var appearing here is consumed by the call.
fn closure_move_idents(params: &[String], body: &[Stmt]) -> HashSet<String> {
    fn ident_move(e: &Expr, bound: &HashSet<String>, out: &mut HashSet<String>) {
        if let Expr::Ident(n) = e {
            if !bound.contains(n) {
                out.insert(n.clone());
            }
        } else {
            expr(e, bound, out);
        }
    }
    fn expr(e: &Expr, bound: &HashSet<String>, out: &mut HashSet<String>) {
        match e {
            Expr::Call { callee, args, .. } => {
                let borrowing = matches!(callee.as_ref(), Expr::Ident(n) if is_borrowing_builtin(n));
                for a in args {
                    if borrowing {
                        expr(a, bound, out);
                    } else {
                        ident_move(a, bound, out);
                    }
                }
            }
            Expr::MethodCall { receiver, method, args } => {
                if method == "free" {
                    ident_move(receiver, bound, out);
                } else {
                    expr(receiver, bound, out);
                }
                for (i, a) in args.iter().enumerate() {
                    if method == "push" || ((method == "set" || method == "insert") && i == 1) {
                        ident_move(a, bound, out);
                    } else {
                        expr(a, bound, out);
                    }
                }
            }
            Expr::StructLit { fields, .. } => {
                for (_, v) in fields { ident_move(v, bound, out); }
            }
            Expr::ArrayLit(es) | Expr::TupleLit(es) => {
                for x in es { ident_move(x, bound, out); }
            }
            Expr::IfExpr { cond, then_e, else_e } => {
                expr(cond, bound, out);
                ident_move(then_e, bound, out);
                ident_move(else_e, bound, out);
            }
            Expr::Match { scrutinee, arm_patterns, arm_bodies, .. } => {
                ident_move(scrutinee, bound, out);
                for (i, ab) in arm_bodies.iter().enumerate() {
                    let mut b = bound.clone();
                    if let Some(pat) = arm_patterns.get(i) {
                        for bn in &pat.bindings { b.insert(bn.clone()); }
                    }
                    stmts(ab, &mut b, out);
                }
            }
            Expr::Closure { params, body, .. } => {
                // Inner closure captures move outer captures into it.
                for fv in closure_free_vars(params, body) {
                    if !bound.contains(&fv) {
                        out.insert(fv);
                    }
                }
            }
            Expr::Unary { operand, .. } | Expr::Try(operand) => expr(operand, bound, out),
            Expr::Binary { left, right, .. } => {
                expr(left, bound, out);
                expr(right, bound, out);
            }
            Expr::Field { object, .. } => expr(object, bound, out),
            Expr::Index { object, index } => {
                expr(object, bound, out);
                expr(index, bound, out);
            }
            _ => {}
        }
    }
    fn stmts(list: &[Stmt], bound: &mut HashSet<String>, out: &mut HashSet<String>) {
        let n = list.len();
        for (i, st) in list.iter().enumerate() {
            match st {
                Stmt::Let { name, value, .. } => {
                    ident_move(value, bound, out);
                    bound.insert(name.clone());
                }
                Stmt::Assign { value, .. } => ident_move(value, bound, out),
                Stmt::Return { value, .. } => {
                    if let Some(v) = value { ident_move(v, bound, out); }
                }
                Stmt::Expr(e) => {
                    if i + 1 == n {
                        ident_move(e, bound, out);
                    } else {
                        expr(e, bound, out);
                    }
                }
                Stmt::If { cond, then_body, else_body } => {
                    expr(cond, bound, out);
                    let mut b1 = bound.clone();
                    stmts(then_body, &mut b1, out);
                    let mut b2 = bound.clone();
                    stmts(else_body, &mut b2, out);
                }
                Stmt::While { cond, body } => {
                    expr(cond, bound, out);
                    let mut b = bound.clone();
                    stmts(body, &mut b, out);
                }
                Stmt::For { var, start, end, body, .. } => {
                    expr(start, bound, out);
                    expr(end, bound, out);
                    let mut b = bound.clone();
                    b.insert(var.clone());
                    stmts(body, &mut b, out);
                }
                Stmt::ForEach { vars, iter, body, .. } => {
                    expr(iter, bound, out);
                    let mut b = bound.clone();
                    for v in vars { b.insert(v.clone()); }
                    stmts(body, &mut b, out);
                }
                Stmt::Loop { body } | Stmt::Spawn { body } => {
                    let mut b = bound.clone();
                    stmts(body, &mut b, out);
                }
                Stmt::Break | Stmt::Continue => {}
            }
        }
    }
    let mut bound: HashSet<String> = params.iter().cloned().collect();
    let mut out = HashSet::new();
    stmts(body, &mut bound, &mut out);
    out
}

struct BorrowChecker {
    non_copy_types: HashSet<String>,
    non_send_types: HashSet<String>,
    fn_param_is_ref: HashMap<String, Vec<bool>>,
    fn_rets: HashMap<String, String>,
    scopes: Vec<HashMap<String, VarInfo>>,
    loop_scope_depths: Vec<usize>,
    spawn_scope_depths: Vec<usize>,
    closure_scope_depths: Vec<usize>,
    // (trait, method) -> self kind: "ref" | "mut" | "value"
    trait_self_kinds: HashMap<(String, String), String>,
    cur_ret_ty: String,
    cur_params: Vec<(String, String)>,
    diags: Vec<Diag>,
}

impl BorrowChecker {
    fn new(prog: &ProgramSummary) -> Self {
        let mut non_copy_types: HashSet<String> = [
            "VecI64", "VecF64", "VecStr", "MapI64", "Vec", "HashMap", "String", "Tensor", "Arena", "fn", "dyn",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let mut non_send_types = non_copy_types.clone();
        non_send_types.insert("Tape".to_string());

        // Fixed-point propagation for structs/enums containing non-Copy / non-Send fields
        let mut changed = true;
        while changed {
            changed = false;
            for st in &prog.structs {
                for (_, fty) in &st.fields {
                    let (base, is_ref, _) = strip_ref_prefix(fty);
                    if !is_ref && (is_builtin_non_copy(base) || non_copy_types.contains(base)) {
                        if non_copy_types.insert(st.name.clone()) {
                            changed = true;
                        }
                    }
                    if !is_ref && (is_builtin_non_send(base) || non_send_types.contains(base)) {
                        if non_send_types.insert(st.name.clone()) {
                            changed = true;
                        }
                    }
                }
            }
            for en in &prog.enums {
                for v in &en.variants {
                    for pty in &v.payload_types {
                        let (base, is_ref, _) = strip_ref_prefix(pty);
                        if !is_ref && (is_builtin_non_copy(base) || non_copy_types.contains(base)) {
                            if non_copy_types.insert(en.name.clone()) {
                                changed = true;
                            }
                        }
                        if !is_ref && (is_builtin_non_send(base) || non_send_types.contains(base)) {
                            if non_send_types.insert(en.name.clone()) {
                                changed = true;
                            }
                        }
                    }
                }
            }
        }

        let mut fn_param_is_ref = HashMap::new();
        let mut fn_rets = HashMap::new();
        for f in prog.functions.iter().chain(prog.extern_fns.iter()) {
            let refs: Vec<bool> = f.param_types.iter().map(|(_, t)| strip_ref_prefix(t).1).collect();
            fn_param_is_ref.insert(f.name.clone(), refs);
            let (rbase, is_ref, _) = strip_ref_prefix(&f.return_type);
            if !is_ref && !rbase.is_empty() {
                fn_rets.insert(f.name.clone(), rbase.to_string());
            }
        }

        Self {
            non_copy_types,
            non_send_types,
            fn_param_is_ref,
            fn_rets,
            scopes: Vec::new(),
            loop_scope_depths: Vec::new(),
            spawn_scope_depths: Vec::new(),
            closure_scope_depths: Vec::new(),
            trait_self_kinds: {
                let mut m = HashMap::new();
                for td in &prog.traits {
                    for meth in &td.methods {
                        let kind = match meth.param_types.first() {
                            Some((pn, pt)) if pn == "self" && pt.starts_with("&mut") => "mut",
                            Some((pn, pt)) if pn == "self" && pt.starts_with('&') => "ref",
                            Some((pn, _)) if pn == "self" => "value",
                            _ => "none",
                        };
                        m.insert((td.name.clone(), meth.name.clone()), kind.to_string());
                    }
                }
                m
            },
            cur_ret_ty: String::new(),
            cur_params: Vec::new(),
            diags: Vec::new(),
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

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn def_var(&mut self, name: &str, ty_name: String, is_mut: bool, is_ref_type: bool) {
        let is_non_copy = !is_ref_type
            && (self.non_copy_types.contains(&ty_name) || ty_name.starts_with("dyn "));
        let is_non_send = !is_ref_type
            && (self.non_send_types.contains(&ty_name) || ty_name.starts_with("dyn "));
        if let Some(top) = self.scopes.last_mut() {
            top.insert(
                name.to_string(),
                VarInfo {
                    ty_name,
                    is_mut,
                    is_non_copy,
                    is_non_send,
                    is_ref: is_ref_type,
                    is_once: false,
                    once_called: false,
                    moved: false,
                    lifetime: None,
                    borrow_origin: None,
                    is_param: false,
                },
            );
        }
    }

    fn find_var_depth(&self, name: &str) -> Option<usize> {
        for (idx, s) in self.scopes.iter().enumerate().rev() {
            if s.contains_key(name) {
                return Some(idx);
            }
        }
        None
    }

    fn check_ident_use(&mut self, name: &str, line: usize, col: usize) {
        if let Some(depth) = self.find_var_depth(name) {
            let info = self.scopes[depth][name].clone();
            if info.moved {
                self.err(
                    "E0401",
                    line,
                    col,
                    format!("use of moved value {} ({})", name, info.ty_name),
                    &format!("use {}.clone()", name),
                );
            }
            if let Some(&spawn_depth) = self.spawn_scope_depths.last() {
                if depth < spawn_depth && info.is_non_send {
                    // Python parity: Tape thread-safety is E0501; heap
                    // capture of Tensor/Vec/String is E0603.
                    let code = if info.ty_name == "Tape" { "E0501" } else { "E0603" };
                    self.err(
                        code,
                        line,
                        col,
                        format!("cannot capture non-Send {} ({}) in spawn", name, info.ty_name),
                        "use Mutex or Channel",
                    );
                }
            }
        }
    }

    fn move_var_if_non_copy(&mut self, name: &str, line: usize, col: usize) {
        if let Some(depth) = self.find_var_depth(name) {
            let info = self.scopes[depth][name].clone();
            if info.moved {
                self.err(
                    "E0401",
                    line,
                    col,
                    format!("use of moved value {} ({})", name, info.ty_name),
                    &format!("use {}.clone()", name),
                );
                return;
            }
            if info.is_non_copy {
                if let Some(v) = self.scopes[depth].get_mut(name) {
                    v.moved = true;
                }
            }
        }
    }

    fn check_expr(&mut self, e: &Expr, line: usize, col: usize, active_borrows: &[ActiveBorrow]) {
        match e {
            Expr::Ident(name) => {
                self.check_ident_use(name, line, col);
            }
            Expr::FString(raw) => {
                for id in extract_fstring_idents(raw) {
                    self.check_ident_use(&id, line, col);
                }
            }
            Expr::Unary { op, operand } => {
                if op == "&" || op == "&mut" {
                    if let Expr::Ident(ref name) = operand.as_ref() {
                        self.check_ident_use(name, line, col);
                        // &mut x while x is borrowed (e.g. by a
                        // borrowed-view struct) conflicts.
                        if op == "&mut" && active_borrows.iter().any(|b| b.target == *name) {
                            self.err("E0402", line, col,
                                format!("cannot mut-borrow {} while borrowed", name),
                                "end borrow before mutation");
                        }
                        return;
                    }
                }
                self.check_expr(operand, line, col, active_borrows);
            }
            Expr::Try(operand) => {
                self.check_expr(operand, line, col, active_borrows);
            }
            Expr::Cast { expr, .. } => {
                self.check_expr(expr, line, col, active_borrows);
            }
            Expr::Binary { left, right, .. } => {
                self.check_expr(left, line, col, active_borrows);
                self.check_expr(right, line, col, active_borrows);
            }
            Expr::Call { callee, args, line: cl, col: cc } => {
                let callee_name = match callee.as_ref() {
                    Expr::Ident(n) => Some(n.as_str()),
                    _ => None,
                };
                // FnOnce: second statically-known call (or a call in a
                // loop, which repeats) is E0401. Aliased calls are
                // caught by the runtime consumed-env guard.
                if let Some(cn) = callee_name {
                    if let Some(depth) = self.find_var_depth(cn) {
                        let info = self.scopes[depth][cn].clone();
                        if info.is_once {
                            if info.once_called || !self.loop_scope_depths.is_empty() {
                                self.err(
                                    "E0401",
                                    *cl,
                                    *cc,
                                    format!("FnOnce closure {} called more than once", cn),
                                    "it moves a captured value out; call it once",
                                );
                            } else if let Some(v) = self.scopes[depth].get_mut(cn) {
                                v.once_called = true;
                            }
                        }
                    }
                }
                if callee_name.is_none() {
                    self.check_expr(callee, *cl, *cc, active_borrows);
                } else if let Some(cn) = callee_name {
                    // Handle-variable call: use-after-move is E0401.
                    if self.find_var_depth(cn).is_some() {
                        self.check_ident_use(cn, *cl, *cc);
                    }
                }
                for (i, a) in args.iter().enumerate() {
                    if let Expr::Ident(ref aname) = a {
                        let is_move_arg = match callee_name {
                            Some(fnm) if is_free_builtin(fnm) => true,
                            Some(fnm) if is_borrowing_builtin(fnm) => false,
                            Some(fnm) => {
                                let is_ref = self
                                    .fn_param_is_ref
                                    .get(fnm)
                                    .and_then(|v| v.get(i))
                                    .copied()
                                    .unwrap_or(false);
                                !is_ref
                            }
                            None => false,
                        };
                        if is_move_arg {
                            self.move_var_if_non_copy(aname, *cl, *cc);
                        } else {
                            self.check_ident_use(aname, *cl, *cc);
                        }
                    } else {
                        self.check_expr(a, *cl, *cc, active_borrows);
                    }
                }
            }
            Expr::Launch { cfg_args, args, line: ll, col: lc, .. } => {
                for a in cfg_args { self.check_expr(a, *ll, *lc, active_borrows); }
                for a in args { self.check_expr(a, *ll, *lc, active_borrows); }
            }
            Expr::MethodCall { receiver, method, args } => {
                if let Expr::Ident(ref rname) = receiver.as_ref() {
                    self.check_ident_use(rname, line, col);
                    if is_mutating_method(method) {
                        if let Some(depth) = self.find_var_depth(rname) {
                            let is_mut = self.scopes[depth][rname].is_mut;
                            if !is_mut {
                                self.err(
                                    "E0403",
                                    line,
                                    col,
                                    format!("cannot call .{}() on immutable {}", method, rname),
                                    &format!("declare let mut {}", rname),
                                );
                            }
                            if active_borrows.iter().any(|b| b.target == *rname) {
                                self.err(
                                    "E0402",
                                    line,
                                    col,
                                    format!("cannot mutate {} while borrowed", rname),
                                    "end borrow before mutation",
                                );
                            }
                        }
                    }
                    if method == "free" {
                        self.move_var_if_non_copy(rname, line, col);
                    }
                    // dyn Trait dispatch: value-self consumes the box,
                    // &mut-self needs a mut binding.
                    if let Some(depth) = self.find_var_depth(rname) {
                        let info = self.scopes[depth][rname].clone();
                        if let Some(tname) = info.ty_name.strip_prefix("dyn ") {
                            let kind = self
                                .trait_self_kinds
                                .get(&(tname.trim().to_string(), method.clone()))
                                .cloned()
                                .unwrap_or_default();
                            if kind == "value" {
                                self.move_var_if_non_copy(rname, line, col);
                            } else if kind == "mut" && !info.is_mut {
                                self.err("E0403", line, col,
                                    format!("cannot call .{}() (&mut self) on immutable {}", method, rname),
                                    &format!("declare let mut {}", rname));
                            }
                        }
                    }
                } else {
                    self.check_expr(receiver, line, col, active_borrows);
                }
                for (ai, a) in args.iter().enumerate() {
                    // Generic collection value arguments move into the
                    // collection: push(v), set(i, v), insert(k, v).
                    let moves = matches!(method.as_str(), "push")
                        || (matches!(method.as_str(), "set" | "insert") && ai == 1);
                    if moves {
                        if let Expr::Ident(ref aname) = a {
                            self.move_var_if_non_copy(aname, line, col);
                            continue;
                        }
                    }
                    self.check_expr(a, line, col, active_borrows);
                }
            }
            Expr::Field { object, .. } => {
                self.check_expr(object, line, col, active_borrows);
            }
            Expr::Index { object, index } => {
                self.check_expr(object, line, col, active_borrows);
                self.check_expr(index, line, col, active_borrows);
            }
            Expr::StructLit { fields, .. } => {
                for (_, fv) in fields {
                    if let Expr::Ident(ref fnm) = fv {
                        self.move_var_if_non_copy(fnm, line, col);
                    } else {
                        self.check_expr(fv, line, col, active_borrows);
                    }
                }
            }
            Expr::ArrayLit(els) | Expr::TupleLit(els) => {
                for el in els {
                    if let Expr::Ident(ref n) = el {
                        self.move_var_if_non_copy(n, line, col);
                    } else {
                        self.check_expr(el, line, col, active_borrows);
                    }
                }
            }
            Expr::IfExpr { cond, then_e, else_e } => {
                self.check_expr(cond, line, col, active_borrows);
                let snap = self.scopes.clone();
                self.check_expr(then_e, line, col, active_borrows);
                let after_then = self.scopes.clone();
                self.scopes = snap;
                self.check_expr(else_e, line, col, active_borrows);
                // Merge moved flags conservatively (moved if moved in either branch)
                for (s_cur, s_then) in self.scopes.iter_mut().zip(after_then.iter()) {
                    for (k, v_then) in s_then {
                        if v_then.moved {
                            if let Some(v_cur) = s_cur.get_mut(k) {
                                v_cur.moved = true;
                            }
                        }
                    }
                }
            }
            Expr::Match { scrutinee, arm_patterns, arm_bodies, line: ml, col: mc, .. } => {
                self.check_expr(scrutinee, *ml, *mc, active_borrows);
                let snap = self.scopes.clone();
                let mut merged_moved: Vec<HashSet<String>> = vec![HashSet::new(); snap.len()];
                for (i, ab) in arm_bodies.iter().enumerate() {
                    self.scopes = snap.clone();
                    self.push_scope();
                    if let Some(pat) = arm_patterns.get(i) {
                        for b in &pat.bindings {
                            self.def_var(b, String::new(), false, false);
                        }
                    }
                    self.check_block(ab, *ml, *mc);
                    self.pop_scope();
                    for (d, sc) in self.scopes.iter().enumerate() {
                        for (k, v) in sc {
                            if v.moved {
                                merged_moved[d].insert(k.clone());
                            }
                        }
                    }
                }
                self.scopes = snap;
                for (d, mset) in merged_moved.iter().enumerate() {
                    for k in mset {
                        if let Some(v) = self.scopes[d].get_mut(k) {
                            v.moved = true;
                        }
                    }
                }
            }
            Expr::Closure { params, body, line: cl, col: cc, .. } => {
                // Capturing a var that is currently &mut-borrowed: E0402
                // (Python mir.py closure capture check).
                let captures = closure_free_vars(params, body);
                for b in active_borrows {
                    if b.is_mut && captures.contains(&b.target) {
                        self.err(
                            "E0402",
                            *cl,
                            *cc,
                            format!("cannot capture {} in closure while mut-borrowed", b.target),
                            "end &mut borrow before closure",
                        );
                    }
                }
                // Capture semantics (Phase 3 slice 3): owned captures
                // MOVE into the heap env, Copy captures copy. Borrowed
                // captures would dangle once the closure escapes, so
                // they are rejected; clone or move an owned value.
                let outer_depth = self.scopes.len();
                for cap in &captures {
                    if let Some(depth) = self.find_var_depth(cap) {
                        if depth < outer_depth {
                            let info = self.scopes[depth][cap].clone();
                            if info.is_ref {
                                self.err(
                                    "E0603",
                                    *cl,
                                    *cc,
                                    format!("closure cannot capture borrowed {} ({})", cap, info.ty_name),
                                    "clone it or capture an owned value",
                                );
                            }
                            if info.moved {
                                self.err(
                                    "E0401",
                                    *cl,
                                    *cc,
                                    format!("use of moved value {} ({})", cap, info.ty_name),
                                    &format!("use {}.clone()", cap),
                                );
                            }
                        }
                    }
                }
                self.closure_scope_depths.push(self.scopes.len());
                self.push_scope();
                for p in params {
                    self.def_var(p, String::new(), false, false);
                }
                self.check_block(body, *cl, *cc);
                self.pop_scope();
                self.closure_scope_depths.pop();
                // Owned captures are moved at creation: later outer use
                // is E0401. (Body checking may already have marked some
                // moved via move positions; that is the FnOnce signal,
                // not a creation-time error.)
                for cap in &captures {
                    if let Some(depth) = self.find_var_depth(cap) {
                        if depth < outer_depth && self.scopes[depth][cap].is_non_copy {
                            self.scopes[depth].get_mut(cap).unwrap().moved = true;
                        }
                    }
                }
            }
            Expr::Int(_) | Expr::Float(_) | Expr::Bool(_) | Expr::Str(_) | Expr::Path(_) => {}
        }
    }

    /// Lifetimes-lite (Phase 3 slice 4): a reference return must be
    /// tied to an input. `-> &'a T` may only return a place rooted at
    /// a param annotated `&'a ...` (or a local bound to one); plain
    /// `-> &T` may not return `&local` or a local bound to one.
    /// Struct returns containing `&local` fields are likewise rejected.
    fn check_return_lifetime(&mut self, e: &Expr, line: usize, col: usize) {
        // If/match branches each return.
        match e {
            Expr::IfExpr { then_e, else_e, .. } => {
                self.check_return_lifetime(then_e, line, col);
                self.check_return_lifetime(else_e, line, col);
                return;
            }
            Expr::Match { arm_bodies, .. } => {
                for ab in arm_bodies {
                    if let Some(Stmt::Return { value: Some(v), .. }) = ab.last() {
                        self.check_return_lifetime(v, line, col);
                    } else if let Some(Stmt::Expr(v)) = ab.last() {
                        self.check_return_lifetime(v, line, col);
                    }
                }
                return;
            }
            _ => {}
        }
        let ret_lt = lifetime_of(&self.cur_ret_ty);
        let ret_is_ref = self.cur_ret_ty.trim().starts_with('&');
        // Struct literal return: any `&local` field dangles.
        if let Expr::StructLit { fields, .. } = e {
            for (_, fv) in fields {
                if let Expr::Unary { op, operand } = fv {
                    if op == "&" || op == "&mut" {
                        if let Some(root) = root_ident(operand) {
                            let ok = self.find_var_depth(&root).map_or(false, |d| {
                                let info = &self.scopes[d][&root];
                                info.is_param
                                    && match (&ret_lt, &info.lifetime) {
                                        (Some(want), Some(have)) => want == have,
                                        (Some(_), None) => false,
                                        _ => true,
                                    }
                            });
                            // Returning a view of a param by value also
                            // dangles: param storage dies at return.
                            let param_by_value = self.cur_params.iter().any(|(pn, pt)| {
                                pn == &root && !pt.trim().starts_with('&')
                            });
                            if !ok || param_by_value {
                                self.err("E0402", line, col,
                                    format!("returned view borrows {} which does not live long enough", root),
                                    "tie it to a &'a parameter");
                            }
                        }
                    }
                }
            }
            return;
        }
        if !ret_is_ref {
            return;
        }
        // Direct `&place` return.
        if let Expr::Unary { op, operand } = e {
            if op == "&" || op == "&mut" {
                // `&*param` reborrows an input reference: fine if tied.
                if let Expr::Unary { op: inner_op, operand: inner } = operand.as_ref() {
                    if inner_op == "*" {
                        if let Some(root) = root_ident(inner) {
                            self.check_ref_root(&root, &ret_lt, line, col);
                            return;
                        }
                    }
                }
                let root = root_ident(operand).unwrap_or_default();
                // `&v[0]` / `&self.field` through a reference param
                // reborrows the input: allowed when tied.
                let through_ref_param = self.find_var_depth(&root).map_or(false, |d| {
                    let info = &self.scopes[d][&root];
                    info.is_param && info.is_ref
                });
                if through_ref_param {
                    self.check_ref_root(&root, &ret_lt, line, col);
                    return;
                }
                self.err("E0402", line, col,
                    format!("cannot return reference to {}: it does not live long enough", root),
                    "return an owned value or tie to a &'a parameter");
                return;
            }
        }
        if let Some(root) = root_ident(e) {
            self.check_ref_root(&root, &ret_lt, line, col);
        }
        // Calls returning references are trusted to their signature.
    }

    fn check_ref_root(&mut self, root: &str, ret_lt: &Option<String>, line: usize, col: usize) {
        if let Some(depth) = self.find_var_depth(root) {
            let info = self.scopes[depth][root].clone();
            if info.is_param {
                if let Some(want) = ret_lt {
                    if info.lifetime.as_deref() != Some(want.as_str()) {
                        self.err("E0402", line, col,
                            format!("returned reference must have lifetime {} but {} is not tied to it", want, root),
                            "annotate the parameter with the return lifetime");
                    }
                }
                return;
            }
            if let Some(origin) = &info.borrow_origin {
                self.err("E0402", line, col,
                    format!("cannot return {}: it borrows local {}", root, origin),
                    "return an owned value or tie to a &'a parameter");
                return;
            }
            if info.is_ref {
                // Local reference from a call/param reborrow: tied only
                // if annotated with the return lifetime.
                if let Some(want) = ret_lt {
                    if info.lifetime.as_deref() != Some(want.as_str()) {
                        self.err("E0402", line, col,
                            format!("returned reference must have lifetime {}", want),
                            "annotate the binding with the return lifetime");
                    }
                }
                return;
            }
            // Returning a non-reference local as &T: typeck's problem,
            // but a place rooted at a local still dangles.
            if ret_lt.is_some() {
                self.err("E0402", line, col,
                    format!("returned reference to local {} does not live long enough", root),
                    "tie it to a &'a parameter");
            }
        }
    }

    fn check_block(&mut self, stmts: &[Stmt], fn_line: usize, fn_col: usize) {
        let last_uses = compute_last_uses(stmts);
        let mut active_borrows: Vec<ActiveBorrow> = Vec::new();

        for (idx, st) in stmts.iter().enumerate() {
            // NLL expiry: drop borrows whose borrower's last use was before this statement
            active_borrows.retain(|b| b.last_use_stmt >= idx);

            match st {
                Stmt::Let { name, is_mut, ty, value, line, col } => {
                    // Check borrow creation: `let r = &x;` or `let r = &mut x;`
                    let mut new_borrow: Option<ActiveBorrow> = None;
                    if let Expr::Unary { op, operand } = value {
                        if op == "&" || op == "&mut" {
                            if let Expr::Ident(ref target) = operand.as_ref() {
                                self.check_ident_use(target, *line, *col);
                                let want_mut = op == "&mut";
                                if want_mut {
                                    if let Some(depth) = self.find_var_depth(target) {
                                        if !self.scopes[depth][target].is_mut {
                                            self.err(
                                                "E0403",
                                                *line,
                                                *col,
                                                format!("cannot mut-borrow immutable {}", target),
                                                &format!("declare let mut {}", target),
                                            );
                                        }
                                    }
                                    if active_borrows.iter().any(|b| b.target == *target) {
                                        self.err(
                                            "E0402",
                                            *line,
                                            *col,
                                            format!("cannot mut-borrow {} while already borrowed", target),
                                            "end prior borrow before &mut",
                                        );
                                    }
                                } else if active_borrows.iter().any(|b| b.target == *target && b.is_mut) {
                                    self.err(
                                        "E0402",
                                        *line,
                                        *col,
                                        format!("cannot borrow {} while mut-borrowed", target),
                                        "end &mut borrow first",
                                    );
                                }
                                // Python NLL parity: a borrow whose
                                // borrower is never used stays active to
                                // scope end; only used borrows expire
                                // after their last use.
                                let lu = match last_uses.get(name) {
                                    Some(&u) if u > idx => u,
                                    _ => usize::MAX,
                                };
                                new_borrow = Some(ActiveBorrow {
                                    target: target.clone(),
                                    is_mut: want_mut,
                                    last_use_stmt: lu,
                                });
                            }
                        }
                    }

                    if new_borrow.is_none() {
                        if let Expr::Ident(ref src_name) = value {
                            self.move_var_if_non_copy(src_name, *line, *col);
                        } else {
                            self.check_expr(value, *line, *col, &active_borrows);
                        }
                    }

                    let (ty_name, is_ref_type) = if let Some(ref raw_t) = ty {
                        let (b, r, _) = strip_ref_prefix(raw_t);
                        if raw_t.trim().starts_with("dyn ") {
                            (raw_t.trim().to_string(), r)
                        } else {
                            (b.to_string(), r)
                        }
                    } else if new_borrow.is_some() {
                        (String::new(), true)
                    } else {
                        (infer_expr_type_name(value, &self.scopes, &self.fn_rets), false)
                    };

                    if name.starts_with('(') && name.ends_with(')') {
                        for part in name[1..name.len() - 1].split(',') {
                            let p = part.trim();
                            if !p.is_empty() {
                                self.def_var(p, String::new(), *is_mut, false);
                            }
                        }
                    } else {
                        let let_is_once = match value {
                            Expr::Closure { params, body, .. } => {
                                let moves = closure_move_idents(params, body);
                                closure_free_vars(params, body).iter().any(|c| {
                                    moves.contains(c)
                                        && self.find_var_depth(c).map_or(false, |d| {
                                            self.scopes[d][c].is_non_copy
                                        })
                                })
                            }
                            _ => false,
                        };
                        let is_raw_mut_ptr = matches!(
                            value,
                            Expr::Call { callee, .. } if matches!(callee.as_ref(), Expr::Ident(fnm) if fnm == "arena_alloc")
                        ) || ty.as_ref().map_or(false, |t| t.trim().starts_with("*mut"));
                        self.def_var(name, ty_name, *is_mut || is_raw_mut_ptr, is_ref_type);
                        {
                            let lt = ty.as_ref().and_then(|t| lifetime_of(t));
                            let origin = match value {
                                Expr::Unary { op, operand }
                                    if op == "&" || op == "&mut" =>
                                {
                                    root_ident(operand).filter(|r| {
                                        self.find_var_depth(r).map_or(false, |d| {
                                            !self.scopes[d][r].is_param
                                        })
                                    })
                                }
                                _ => None,
                            };
                            if let Some(top) = self.scopes.last_mut() {
                                if let Some(v) = top.get_mut(name) {
                                    v.lifetime = lt;
                                    v.borrow_origin = origin;
                                }
                            }
                        }
                        if let_is_once {
                            if let Some(top) = self.scopes.last_mut() {
                                if let Some(v) = top.get_mut(name) {
                                    v.is_once = true;
                                }
                            }
                        }
                    }
                    if let Some(b) = new_borrow {
                        active_borrows.push(b);
                    }
                    // Borrowed-view struct literal: `let view = View
                    // { data: &v }` borrows v for view's lifetime, so
                    // mutating v while view is live is E0402.
                    if let Expr::StructLit { fields, .. } = value {
                        for (_, fv) in fields {
                            if let Expr::Unary { op, operand } = fv {
                                if op == "&" || op == "&mut" {
                                    if let Some(root) = root_ident(operand) {
                                        let lu = match last_uses.get(name) {
                                            Some(&u) if u > idx => u,
                                            _ => usize::MAX,
                                        };
                                        active_borrows.push(ActiveBorrow {
                                            target: root,
                                            is_mut: op == "&mut",
                                            last_use_stmt: lu,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                Stmt::Assign { target, value, line, col, .. } => {
                    // Data race: assigning an outer variable inside spawn.
                    if let Some(&spawn_depth) = self.spawn_scope_depths.last() {
                        if let Some(depth) = self.find_var_depth(target) {
                            if depth < spawn_depth {
                                self.err(
                                    "E0501",
                                    *line,
                                    *col,
                                    format!("data race: cannot mutate outer {} inside spawn without synchronization", target),
                                    "wrap shared state in MutexI64",
                                );
                            }
                        }
                    }
                    if let Expr::Ident(ref src_name) = value {
                        self.move_var_if_non_copy(src_name, *line, *col);
                    } else {
                        self.check_expr(value, *line, *col, &active_borrows);
                    }
                    if target != "<lvalue>" {
                        if let Some(depth) = self.find_var_depth(target) {
                            let in_closure_outer = self
                                .closure_scope_depths
                                .last()
                                .map_or(false, |&cd| depth < cd);
                            if !in_closure_outer {
                                let is_mut = self.scopes[depth][target].is_mut;
                                if !is_mut {
                                    self.err(
                                        "E0403",
                                        *line,
                                        *col,
                                        format!("cannot assign to immutable {}", target),
                                        &format!("declare let mut {}", target),
                                    );
                                }
                                if active_borrows.iter().any(|b| b.target == *target) {
                                    self.err(
                                        "E0402",
                                        *line,
                                        *col,
                                        format!("cannot assign to {} while borrowed", target),
                                        "end borrow first",
                                    );
                                }
                                // Re-assigning restores ownership
                                let new_once = match value {
                                    Expr::Closure { params, body, .. } => {
                                        let moves = closure_move_idents(params, body);
                                        closure_free_vars(params, body).iter().any(|c| {
                                            moves.contains(c)
                                                && self.find_var_depth(c).map_or(false, |d| {
                                                    self.scopes[d][c].is_non_copy
                                                })
                                        })
                                    }
                                    _ => false,
                                };
                                if let Some(v) = self.scopes[depth].get_mut(target) {
                                    v.moved = false;
                                    v.is_once = new_once;
                                    v.once_called = false;
                                }
                            }
                        }
                    }
                }
                Stmt::Return { value, line, col } => {
                    if let Some(v) = value {
                        self.check_expr(v, *line, *col, &active_borrows);
                        self.check_return_lifetime(v, *line, *col);
                    }
                }
                Stmt::If { cond, then_body, else_body } => {
                    self.check_expr(cond, fn_line, fn_col, &active_borrows);
                    let snap = self.scopes.clone();
                    self.push_scope();
                    self.check_block(then_body, fn_line, fn_col);
                    self.pop_scope();
                    let after_then = self.scopes.clone();
                    self.scopes = snap;
                    self.push_scope();
                    self.check_block(else_body, fn_line, fn_col);
                    self.pop_scope();
                    for (s_cur, s_then) in self.scopes.iter_mut().zip(after_then.iter()) {
                        for (k, v_then) in s_then {
                            if v_then.moved {
                                if let Some(v_cur) = s_cur.get_mut(k) {
                                    v_cur.moved = true;
                                }
                            }
                        }
                    }
                }
                Stmt::While { cond, body } => {
                    self.check_expr(cond, fn_line, fn_col, &active_borrows);
                    let outer_len = self.scopes.len();
                    let was_moved: Vec<HashSet<String>> = self.scopes.iter()
                        .map(|s| s.iter().filter(|(_, v)| v.moved).map(|(k, _)| k.clone()).collect())
                        .collect();
                    self.loop_scope_depths.push(outer_len);
                    self.push_scope();
                    self.check_block(body, fn_line, fn_col);
                    self.pop_scope();
                    self.loop_scope_depths.pop();
                    for d in 0..outer_len {
                        let newly_moved: Vec<String> = self.scopes[d].iter()
                            .filter(|(k, v)| v.moved && !was_moved[d].contains(*k))
                            .map(|(k, _)| k.clone())
                            .collect();
                        for nm in newly_moved {
                            self.err("E0401", fn_line, fn_col, format!("moved outer var {} in loop", nm), &format!("use {}.clone() in loop", nm));
                        }
                    }
                }
                Stmt::For { var, start, end, body, .. } => {
                    self.check_expr(start, fn_line, fn_col, &active_borrows);
                    self.check_expr(end, fn_line, fn_col, &active_borrows);
                    let outer_len = self.scopes.len();
                    let was_moved: Vec<HashSet<String>> = self.scopes.iter()
                        .map(|s| s.iter().filter(|(_, v)| v.moved).map(|(k, _)| k.clone()).collect())
                        .collect();
                    self.loop_scope_depths.push(outer_len);
                    self.push_scope();
                    self.def_var(var, "i64".to_string(), false, false);
                    self.check_block(body, fn_line, fn_col);
                    self.pop_scope();
                    self.loop_scope_depths.pop();
                    for d in 0..outer_len {
                        let newly_moved: Vec<String> = self.scopes[d].iter()
                            .filter(|(k, v)| v.moved && !was_moved[d].contains(*k))
                            .map(|(k, _)| k.clone())
                            .collect();
                        for nm in newly_moved {
                            self.err("E0401", fn_line, fn_col, format!("moved outer var {} in loop", nm), &format!("use {}.clone() in loop", nm));
                        }
                    }
                }
                Stmt::ForEach { vars, iter, body, line, col } => {
                    self.check_expr(iter, fn_line, fn_col, &active_borrows);
                    // Iterating borrows the collection: mutating or
                    // reassigning it inside the loop is E0402.
                    let mut roots = Vec::new();
                    iter_root_idents(iter, &mut roots);
                    let mut mutated = HashSet::new();
                    collect_mutated_idents(body, &mut mutated);
                    for r in &roots {
                        if mutated.contains(r) {
                            self.err("E0402", *line, *col,
                                format!("cannot mutate {} while iterating over it", r),
                                "collect changes and apply after the loop");
                        }
                    }
                    let outer_len = self.scopes.len();
                    let was_moved: Vec<HashSet<String>> = self.scopes.iter()
                        .map(|s| s.iter().filter(|(_, v)| v.moved).map(|(k, _)| k.clone()).collect())
                        .collect();
                    self.loop_scope_depths.push(outer_len);
                    self.push_scope();
                    for v in vars {
                        self.def_var(v, "i64".to_string(), false, false);
                    }
                    self.check_block(body, fn_line, fn_col);
                    self.pop_scope();
                    self.loop_scope_depths.pop();
                    for d in 0..outer_len {
                        let newly_moved: Vec<String> = self.scopes[d].iter()
                            .filter(|(k, v)| v.moved && !was_moved[d].contains(*k))
                            .map(|(k, _)| k.clone())
                            .collect();
                        for nm in newly_moved {
                            self.err("E0401", fn_line, fn_col, format!("moved outer var {} in loop", nm), &format!("use {}.clone() in loop", nm));
                        }
                    }
                }
                Stmt::Loop { body } => {
                    let outer_len = self.scopes.len();
                    let was_moved: Vec<HashSet<String>> = self.scopes.iter()
                        .map(|s| s.iter().filter(|(_, v)| v.moved).map(|(k, _)| k.clone()).collect())
                        .collect();
                    self.loop_scope_depths.push(outer_len);
                    self.push_scope();
                    self.check_block(body, fn_line, fn_col);
                    self.pop_scope();
                    self.loop_scope_depths.pop();
                    for d in 0..outer_len {
                        let newly_moved: Vec<String> = self.scopes[d].iter()
                            .filter(|(k, v)| v.moved && !was_moved[d].contains(*k))
                            .map(|(k, _)| k.clone())
                            .collect();
                        for nm in newly_moved {
                            self.err("E0401", fn_line, fn_col, format!("moved outer var {} in loop", nm), &format!("use {}.clone() in loop", nm));
                        }
                    }
                }
                Stmt::Spawn { body } => {
                    self.spawn_scope_depths.push(self.scopes.len());
                    self.push_scope();
                    self.check_block(body, fn_line, fn_col);
                    self.pop_scope();
                    self.spawn_scope_depths.pop();
                }
                Stmt::Expr(e) => {
                    self.check_expr(e, fn_line, fn_col, &active_borrows);
                    if idx + 1 == stmts.len() && self.scopes.len() == 1 {
                        self.check_return_lifetime(e, fn_line, fn_col);
                    }
                }
                Stmt::Break | Stmt::Continue => {}
            }
        }
    }

    fn check_fn(&mut self, f: &FnDecl) {
        if f.body.is_empty() {
            return;
        }
        let saved_ret = std::mem::replace(&mut self.cur_ret_ty, f.return_type.clone());
        let saved_params = std::mem::replace(&mut self.cur_params, f.param_types.clone());
        self.push_scope();
        for (pn, raw_ty) in &f.param_types {
            let (base, is_ref, is_mut_flag) = strip_ref_prefix(raw_ty);
            let is_mut = is_mut_flag;
            // Keep full `dyn Trait` as ty_name for dispatch checks.
            let ty_name = if raw_ty.trim().starts_with("dyn ") {
                raw_ty.trim().to_string()
            } else {
                base.to_string()
            };
            self.def_var(pn, ty_name, is_mut, is_ref);
            if let Some(top) = self.scopes.last_mut() {
                if let Some(v) = top.get_mut(pn) {
                    v.lifetime = lifetime_of(raw_ty);
                    v.is_param = true;
                }
            }
        }
        self.check_block(&f.body, f.line, f.col);
        self.pop_scope();
        self.cur_ret_ty = saved_ret;
        self.cur_params = saved_params;
    }
}

pub fn check_borrows(prog: &ProgramSummary) -> Vec<Diag> {
    let mut bc = BorrowChecker::new(prog);
    for f in &prog.functions {
        bc.check_fn(f);
    }
    for imp in &prog.impls {
        for m in &imp.methods {
            bc.check_fn(m);
        }
    }
    bc.diags
}

// ---------------------------------------------------------------------------
// WS2: Native Idempotent Auto-Fixer (`ailc-rs fix <file> --all --json`)
// Preserves inline/block comments and `\r\n` vs `\n` line endings.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct AppliedFix {
    pub code: String,
    pub action: String,
}

#[derive(Debug, Clone)]
pub struct FixOutcome {
    pub fixed_source: String,
    pub fixes_applied: Vec<AppliedFix>,
    pub changed: bool,
}

fn split_code_and_comment(line: &str) -> (&str, &str) {
    let bytes = line.as_bytes();
    let mut in_str = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
        } else {
            if b == b'"' {
                in_str = true;
            } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                return (&line[..i], &line[i..]);
            }
        }
        i += 1;
    }
    (line, "")
}

fn extract_missing_mut_var(msg: &str) -> Option<String> {
    if let Some(rest) = msg.strip_prefix("cannot assign to immutable ") {
        return Some(rest.trim().to_string());
    }
    if let Some(rest) = msg.strip_prefix("cannot mut-borrow immutable ") {
        return Some(rest.trim().to_string());
    }
    if let Some(pos) = msg.find(" on immutable ") {
        return Some(msg[pos + 14..].trim().to_string());
    }
    None
}

fn add_mut_to_let(lines: &mut [String], var_name: &str, err_line: usize) -> bool {
    let pat = format!("let {} ", var_name);
    let pat_colon = format!("let {}:", var_name);
    let pat_eq = format!("let {}=", var_name);
    let max_idx = err_line.min(lines.len());
    for i in (0..max_idx).rev() {
        let (code, comment) = split_code_and_comment(&lines[i]);
        if code.contains(&format!("let mut {}", var_name)) {
            return false;
        }
        for pat_s in [&pat, &pat_colon, &pat_eq] {
            if let Some(idx) = code.find(pat_s.as_str()) {
                let mut new_code = String::with_capacity(code.len() + 4);
                new_code.push_str(&code[..idx + 4]); // "let "
                new_code.push_str("mut ");
                new_code.push_str(&code[idx + 4..]);
                lines[i] = format!("{}{}", new_code, comment);
                return true;
            }
        }
    }
    false
}

fn find_unmutated_mut_vars(source: &str) -> Vec<(usize, String)> {
    let toks = match ailc_lexer::tokenize(source) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let prog = match ailc_parser::parse(&toks) {
        Ok(p) => p,
        Err(_) => return Vec::new(),
    };
    // Collect all mutated variable names across the entire file
    let mut mutated: HashSet<String> = HashSet::new();
    fn scan_stmts(stmts: &[Stmt], mutated: &mut HashSet<String>) {
        for s in stmts {
            match s {
                Stmt::Assign { target, value, .. } => {
                    mutated.insert(target.clone());
                    scan_expr(value, mutated);
                }
                Stmt::Let { value, .. } | Stmt::Expr(value) => scan_expr(value, mutated),
                Stmt::Return { value, .. } => {
                    if let Some(v) = value { scan_expr(v, mutated); }
                }
                Stmt::If { cond, then_body, else_body } => {
                    scan_expr(cond, mutated);
                    scan_stmts(then_body, mutated);
                    scan_stmts(else_body, mutated);
                }
                Stmt::While { cond, body } => {
                    scan_expr(cond, mutated);
                    scan_stmts(body, mutated);
                }
                Stmt::For { start, end, body, .. } => {
                    scan_expr(start, mutated);
                    scan_expr(end, mutated);
                    scan_stmts(body, mutated);
                }
                Stmt::ForEach { iter, body, .. } => {
                    scan_expr(iter, mutated);
                    scan_stmts(body, mutated);
                }
                Stmt::Loop { body } | Stmt::Spawn { body } => scan_stmts(body, mutated),
                Stmt::Break | Stmt::Continue => {}
            }
        }
    }
    fn scan_expr(e: &Expr, mutated: &mut HashSet<String>) {
        match e {
            Expr::Unary { op, operand } => {
                if op == "&mut" {
                    if let Expr::Ident(n) = operand.as_ref() {
                        mutated.insert(n.clone());
                    }
                }
                scan_expr(operand, mutated);
            }
            Expr::MethodCall { receiver, method, args } => {
                if is_mutating_method(method) {
                    if let Expr::Ident(n) = receiver.as_ref() {
                        mutated.insert(n.clone());
                    }
                }
                scan_expr(receiver, mutated);
                for a in args { scan_expr(a, mutated); }
            }
            Expr::Call { callee, args, .. } => {
                // Any builtin/function call taking a variable by pointer (e.g., vec_i64_push(v, 1))
                if let Expr::Ident(fnm) = callee.as_ref() {
                    if fnm.ends_with("_push") || fnm.ends_with("_push_str") || fnm.ends_with("_set")
                        || fnm.ends_with("_clear") || fnm.ends_with("_del") || fnm.ends_with("_pop")
                    {
                        if let Some(Expr::Ident(n)) = args.first() {
                            mutated.insert(n.clone());
                        }
                    }
                }
                scan_expr(callee, mutated);
                for a in args { scan_expr(a, mutated); }
            }
            Expr::Binary { left, right, .. } => {
                scan_expr(left, mutated);
                scan_expr(right, mutated);
            }
            Expr::Field { object, .. } | Expr::Try(object) => scan_expr(object, mutated),
            Expr::Cast { expr, .. } => scan_expr(expr, mutated),
            Expr::Index { object, index } => {
                scan_expr(object, mutated);
                scan_expr(index, mutated);
            }
            Expr::StructLit { fields, .. } => {
                for (_, v) in fields { scan_expr(v, mutated); }
            }
            Expr::ArrayLit(es) | Expr::TupleLit(es) => {
                for el in es { scan_expr(el, mutated); }
            }
            Expr::IfExpr { cond, then_e, else_e } => {
                scan_expr(cond, mutated);
                scan_expr(then_e, mutated);
                scan_expr(else_e, mutated);
            }
            Expr::Match { scrutinee, arm_bodies, .. } => {
                scan_expr(scrutinee, mutated);
                for ab in arm_bodies { scan_stmts(ab, mutated); }
            }
            Expr::Closure { body, .. } => scan_stmts(body, mutated),
            Expr::Launch { cfg_args, args, .. } => {
                for a in cfg_args { scan_expr(a, mutated); }
                for a in args { scan_expr(a, mutated); }
            }
            Expr::Int(_) | Expr::Float(_) | Expr::Bool(_) | Expr::Str(_) | Expr::FString(_) | Expr::Ident(_) | Expr::Path(_) => {}
        }
    }

    let mut let_muts: Vec<(usize, String)> = Vec::new();
    fn collect_let_muts(stmts: &[Stmt], out: &mut Vec<(usize, String)>) {
        for s in stmts {
            match s {
                Stmt::Let { name, is_mut, line, .. } => {
                    if *is_mut && !name.starts_with('(') {
                        out.push((*line, name.clone()));
                    }
                }
                Stmt::If { then_body, else_body, .. } => {
                    collect_let_muts(then_body, out);
                    collect_let_muts(else_body, out);
                }
                Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::ForEach { body, .. } | Stmt::Loop { body } | Stmt::Spawn { body } => {
                    collect_let_muts(body, out);
                }
                _ => {}
            }
        }
    }

    for f in &prog.functions {
        scan_stmts(&f.body, &mut mutated);
        collect_let_muts(&f.body, &mut let_muts);
    }
    for imp in &prog.impls {
        for m in &imp.methods {
            scan_stmts(&m.body, &mut mutated);
            collect_let_muts(&m.body, &mut let_muts);
        }
    }

    let_muts
        .into_iter()
        .filter(|(_, name)| !mutated.contains(name))
        .collect()
}

// ---------------------------------------------------------------------------
// v2 Phase 2: widened auto-fix classes (Python `ailc/agent_tools.py`
// fix_source parity). Classes now: missing `;`, missing `mut`, redundant
// `mut`, use-after-move -> `.clone()`, missing return, non-exhaustive
// match arm stubs, missing struct field, typo rename (Levenshtein <= 2,
// fn + field), missing stdlib import.
// ---------------------------------------------------------------------------

fn levenshtein(a: &str, b: &str) -> usize {
    if a == b {
        return 0;
    }
    if a.len().abs_diff(b.len()) > 2 {
        return 3;
    }
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut curr = vec![i + 1];
        for (j, cb) in b_chars.iter().enumerate() {
            let cost = if ca == *cb { 0 } else { 1 };
            curr.push((prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost));
        }
        prev = curr;
    }
    prev[b_chars.len()]
}

fn closest_match<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut best: Option<String> = None;
    let mut best_d = 3usize;
    let mut sorted: Vec<&str> = candidates.collect();
    sorted.sort();
    sorted.dedup();
    for cand in sorted {
        if cand == name {
            continue;
        }
        let d = levenshtein(name, cand);
        if d < best_d {
            best_d = d;
            best = Some(cand.to_string());
        }
    }
    if best_d <= 2 {
        best
    } else {
        None
    }
}

/// Stdlib symbol -> module index for missing-import fixes, same table as
/// Python `STDLIB_SYMBOL_INDEX` in `ailc/agent_tools.py`.
fn stdlib_module_for(symbol: &str) -> Option<&'static str> {
    Some(match symbol {
        "min_i64" | "max_i64" | "clamp_i64" | "abs_i64" => "core",
        "make_arena" => "alloc",
        "sum_vec_i64" | "mean_vec_f64" => "collections",
        "print_metric_i64" | "print_metric_f64" => "io",
        "file_line_count" | "file_word_count" => "fs",
        "http_health_body" => "net",
        "async_now_ms" => "async",
        "counter_new" | "counter_inc" | "counter_get" => "sync",
        "pi" | "sigmoid_f64" | "relu_f64" | "sq_f64" => "math",
        "tensor_frobenius_sq" => "tensor",
        "new_tape" => "autodiff",
        "linear_tanh" | "linear_sigmoid" | "linear_relu" => "nn",
        "json_quote" => "serde",
        "check" => "test",
        "elapsed_ms" => "bench",
        "numpy_eval" => "interop",
        _ => return None,
    })
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Replace the first whole-word occurrence of `old` with `new` in the code
/// part of a line (comments preserved). Returns true if replaced.
fn replace_word_in_line(line: &mut String, old: &str, new: &str) -> bool {
    let (code, comment) = split_code_and_comment(line);
    let code = code.to_string();
    let comment = comment.to_string();
    let mut search_from = 0usize;
    while let Some(pos) = code[search_from..].find(old) {
        let start = search_from + pos;
        let end = start + old.len();
        let before_ok = start == 0
            || !is_word_char(old.chars().next().unwrap())
            || !is_word_char(code[..start].chars().last().unwrap());
        let after_ok = end >= code.len() || !is_word_char(code[end..].chars().next().unwrap());
        // Skip occurrences inside string literals (odd quote count before).
        let quotes_before = code[..start].matches('"').count();
        if before_ok && after_ok && quotes_before % 2 == 0 {
            *line = format!("{}{}{}{}", &code[..start], new, &code[end..], comment);
            return true;
        }
        search_from = start + 1;
        if search_from >= code.len() {
            break;
        }
    }
    false
}

/// Net brace delta of a line's code part, ignoring braces in strings.
fn brace_delta(line: &str) -> i64 {
    let (code, _) = split_code_and_comment(line);
    let mut delta = 0i64;
    let mut in_str = false;
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        if in_str {
            if c == '\\' {
                chars.next();
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
        } else if c == '{' {
            delta += 1;
        } else if c == '}' {
            delta -= 1;
        }
    }
    delta
}

/// Index of the line closing the brace block that opens at/after `start`.
fn find_block_close(lines: &[String], start: usize) -> Option<usize> {
    let mut depth = 0i64;
    let mut seen_open = false;
    for (i, line) in lines.iter().enumerate().skip(start) {
        let d = brace_delta(line);
        if d > 0 {
            seen_open = true;
        }
        depth += d;
        if seen_open && depth <= 0 {
            return Some(i);
        }
    }
    None
}

fn default_value_for_type(ty: &str, prog: &ProgramSummary) -> String {
    match ty.trim() {
        "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8" | "usize" | "isize" => "0".to_string(),
        "f64" | "f32" => "0.0".to_string(),
        "bool" => "false".to_string(),
        "str" => "\"\"".to_string(),
        "String" => "string_new(\"\")".to_string(),
        "VecI64" => "vec_i64_new()".to_string(),
        "VecF64" => "vec_f64_new()".to_string(),
        "VecStr" => "vec_str_new()".to_string(),
        "MapI64" => "map_i64_new()".to_string(),
        other => {
            if let Some(st) = prog.structs.iter().find(|s| s.name == other) {
                let fields: Vec<String> = st
                    .fields
                    .iter()
                    .map(|(n, t)| format!("{}: {}", n, default_value_for_type(t, prog)))
                    .collect();
                format!("{} {{ {} }}", other, fields.join(", "))
            } else if let Some(en) = prog.enums.iter().find(|e| e.name == other) {
                match en.variants.first() {
                    Some(v) if v.payload_types.is_empty() => format!("{}::{}", other, v.name),
                    Some(v) => {
                        let args: Vec<String> = v
                            .payload_types
                            .iter()
                            .map(|t| default_value_for_type(t, prog))
                            .collect();
                        format!("{}::{}({})", other, v.name, args.join(", "))
                    }
                    None => "0".to_string(),
                }
            } else {
                "0".to_string()
            }
        }
    }
}

/// Apply one widened-class fix for the first applicable diagnostic.
/// Returns the applied fix, if any. One fix per call so the caller can
/// re-parse between fixes (idempotence + accurate line numbers).
fn apply_widened_fix(
    lines: &mut Vec<String>,
    prog: &ProgramSummary,
    diags: &[Diag],
) -> Option<AppliedFix> {
    for d in diags {
        let msg = d.msg.as_str();
        // Use-after-move (E0401) -> insert `.clone()` at the move site.
        if d.code == "E0401" {
            let var = msg
                .strip_prefix("use of moved value ")
                .and_then(|r| r.split_whitespace().next())
                .or_else(|| {
                    msg.strip_prefix("moved outer var ")
                        .and_then(|r| r.split_whitespace().next())
                });
            if let Some(var) = var {
                let err_idx = d.line.saturating_sub(1).min(lines.len());
                // Search backwards from the error for `= var;` / `= var,` /
                // `(var,` / `, var)` move sites, skipping the error line.
                for i in (0..err_idx).rev() {
                    let (code, _) = split_code_and_comment(&lines[i]);
                    let code = code.to_string();
                    for pat in [
                        format!("= {};", var),
                        format!("= {},", var),
                        format!("= {})", var),
                        format!("return {};", var),
                    ] {
                        if let Some(pos) = code.find(&pat) {
                            let insert_at = pos + pat.len() - 1;
                            let (c, comment) = split_code_and_comment(&lines[i]);
                            let (c, comment) = (c.to_string(), comment.to_string());
                            lines[i] = format!(
                                "{}.clone(){}{}",
                                &c[..insert_at],
                                &c[insert_at..],
                                comment
                            );
                            return Some(AppliedFix {
                                code: d.code.to_string(),
                                action: format!("Inserted `.clone()` on move of `{}`", var),
                            });
                        }
                    }
                }
            }
            continue;
        }
        // Missing return (E0201).
        if d.code == "E0201" && msg.contains("may exit without returning") {
            let fname = msg
                .split('\'')
                .nth(1)
                .unwrap_or("")
                .to_string();
            if fname.is_empty() {
                continue;
            }
            let fn_idx = lines.iter().position(|l| {
                let (code, _) = split_code_and_comment(l);
                code.contains(&format!("fn {}(", fname)) || code.contains(&format!("fn {}<", fname))
            });
            if let Some(fn_idx) = fn_idx {
                if let Some(close_idx) = find_block_close(lines, fn_idx) {
                    // Last meaningful line inside the body.
                    let mut last_idx: Option<usize> = None;
                    for i in (fn_idx + 1..close_idx).rev() {
                        let (code, _) = split_code_and_comment(&lines[i]);
                        if !code.trim().is_empty() {
                            last_idx = Some(i);
                            break;
                        }
                    }
                    let indent = "    ".to_string();
                    if let Some(li) = last_idx {
                        let (code, _) = split_code_and_comment(&lines[li]);
                        let trimmed = code.trim().to_string();
                        // `let x = ...;` -> append `return x;`
                        if let Some(rest) = trimmed.strip_prefix("let ") {
                            let rest = rest.strip_prefix("mut ").unwrap_or(rest);
                            if let Some(vname) = rest
                                .split(|c: char| c == ' ' || c == ':' || c == '=')
                                .next()
                                .filter(|s| !s.is_empty())
                            {
                                lines.insert(li + 1, format!("{}return {};", indent, vname));
                                return Some(AppliedFix {
                                    code: d.code.to_string(),
                                    action: format!(
                                        "Added missing `return {};` in `{}`",
                                        vname, fname
                                    ),
                                });
                            }
                        }
                        // Assignment `x = ...;` -> append `return x;`
                        if !trimmed.starts_with("return")
                            && trimmed.ends_with(';')
                            && trimmed.contains('=')
                            && !trimmed.contains("==")
                        {
                            if let Some(vname) = trimmed
                                .split('=')
                                .next()
                                .map(|s| s.trim())
                                .filter(|s| {
                                    !s.is_empty()
                                        && s.chars().all(|c| is_word_char(c) || c == '.')
                                })
                            {
                                lines.insert(li + 1, format!("{}return {};", indent, vname));
                                return Some(AppliedFix {
                                    code: d.code.to_string(),
                                    action: format!(
                                        "Added missing `return {};` in `{}`",
                                        vname, fname
                                    ),
                                });
                            }
                        }
                    }
                    // Fallback: default value for the declared return type.
                    let ret_ty = prog
                        .functions
                        .iter()
                        .find(|f| f.name == fname)
                        .map(|f| f.return_type.clone())
                        .unwrap_or_else(|| "i64".to_string());
                    let dv = default_value_for_type(&ret_ty, prog);
                    lines.insert(close_idx, format!("{}return {};", indent, dv));
                    return Some(AppliedFix {
                        code: d.code.to_string(),
                        action: format!("Added missing `return {};` in `{}`", dv, fname),
                    });
                }
            }
            continue;
        }
        // Missing struct field (E0201): "{Struct} missing field {field}".
        if d.code == "E0201" && msg.contains(" missing field ") {
            let mut parts = msg.splitn(2, " missing field ");
            let st_name = parts.next().unwrap_or("").trim().to_string();
            let field = parts.next().unwrap_or("").trim().to_string();
            if st_name.is_empty() || field.is_empty() {
                continue;
            }
            let fty = prog
                .structs
                .iter()
                .find(|s| s.name == st_name)
                .and_then(|s| s.fields.iter().find(|(n, _)| n == &field))
                .map(|(_, t)| t.clone())
                .unwrap_or_else(|| "i64".to_string());
            let dv = default_value_for_type(&fty, prog);
            // Struct literal starts near the diagnostic line; find its
            // closing brace (same line or block close).
            let start = d.line.saturating_sub(1).min(lines.len().saturating_sub(1));
            for i in start..lines.len() {
                let (code, comment) = split_code_and_comment(&lines[i]);
                let (code, comment) = (code.to_string(), comment.to_string());
                if let Some(rbrace) = code.rfind('}') {
                    // Only insert if this literal does not already set it.
                    let literal_so_far: String = lines[start..=i].join("\n");
                    if literal_so_far.contains(&format!("{}:", field)) {
                        break;
                    }
                    let before = code[..rbrace].trim_end().to_string();
                    let sep = if before.ends_with('{') || before.ends_with(',') {
                        " "
                    } else {
                        ", "
                    };
                    lines[i] = format!(
                        "{}{}{}: {} {}{}",
                        before,
                        sep,
                        field,
                        dv,
                        &code[rbrace..],
                        comment
                    );
                    return Some(AppliedFix {
                        code: d.code.to_string(),
                        action: format!(
                            "Inserted missing field `{}: {}` in `{}` literal",
                            field, dv, st_name
                        ),
                    });
                }
                if i > start + 20 {
                    break;
                }
            }
            continue;
        }
        // Non-exhaustive match (E0204): insert stub arms.
        if d.code == "E0204" {
            // "non-exhaustive match on {Enum|bool}: missing A, B"
            let rest = msg.strip_prefix("non-exhaustive match on ");
            if let Some(rest) = rest {
                if let Some((ename, missing)) = rest.split_once(": missing ") {
                    let ename = ename.trim();
                    let missing: Vec<String> = missing
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    // Locate the match block at/after the diagnostic line.
                    let start = d.line.saturating_sub(1).min(lines.len().saturating_sub(1));
                    let mut match_idx: Option<usize> = None;
                    for i in start..lines.len() {
                        let (code, _) = split_code_and_comment(&lines[i]);
                        if code.contains("match ") || code.contains("match(") {
                            match_idx = Some(i);
                            break;
                        }
                        if i > start + 5 {
                            break;
                        }
                    }
                    if let Some(mi) = match_idx {
                        if let Some(close_idx) = find_block_close(lines, mi) {
                            // Ensure previous arm ends with a comma.
                            for prev in (mi + 1..close_idx).rev() {
                                let (code, comment) = split_code_and_comment(&lines[prev]);
                                let (code, comment) =
                                    (code.to_string(), comment.to_string());
                                if code.trim().is_empty() {
                                    continue;
                                }
                                if !code.trim_end().ends_with(',')
                                    && !code.trim_end().ends_with('{')
                                {
                                    lines[prev] =
                                        format!("{},{}", code.trim_end(), comment);
                                }
                                break;
                            }
                            let indent = {
                                let close_line = &lines[close_idx];
                                let base: String = close_line
                                    .chars()
                                    .take_while(|c| *c == ' ' || *c == '\t')
                                    .collect();
                                format!("{}    ", base)
                            };
                            let mut arms: Vec<String> = Vec::new();
                            for mv in &missing {
                                if ename == "bool" {
                                    arms.push(format!("{}{} => 0,", indent, mv));
                                } else {
                                    let arity = prog
                                        .enums
                                        .iter()
                                        .find(|e| e.name == ename)
                                        .and_then(|e| {
                                            e.variants.iter().find(|v| &v.name == mv)
                                        })
                                        .map(|v| v.payload_types.len())
                                        .unwrap_or(0);
                                    if arity > 0 {
                                        let binds: Vec<String> =
                                            (0..arity).map(|k| format!("_p{}", k)).collect();
                                        arms.push(format!(
                                            "{}{}::{}({}) => 0,",
                                            indent,
                                            ename,
                                            mv,
                                            binds.join(", ")
                                        ));
                                    } else {
                                        arms.push(format!(
                                            "{}{}::{} => 0,",
                                            indent, ename, mv
                                        ));
                                    }
                                }
                            }
                            for (off, arm) in arms.iter().enumerate() {
                                lines.insert(close_idx + off, arm.clone());
                            }
                            return Some(AppliedFix {
                                code: d.code.to_string(),
                                action: format!(
                                    "Inserted missing match arm(s) for `{}`: {}",
                                    ename,
                                    missing.join(", ")
                                ),
                            });
                        }
                    }
                }
            }
            continue;
        }
        // Undefined fn (E0202): missing stdlib import, else typo rename.
        if d.code == "E0202" {
            if let Some(name) = msg.strip_prefix("undefined fn ") {
                let name = name.trim();
                if let Some(module) = stdlib_module_for(name) {
                    let imp = format!("use std::{};", module);
                    if !lines.iter().any(|l| l.trim() == imp) {
                        lines.insert(0, imp.clone());
                        return Some(AppliedFix {
                            code: d.code.to_string(),
                            action: format!("Added missing import `{}` for `{}`", imp, name),
                        });
                    }
                    continue;
                }
                let mut cands: Vec<&str> = prog.functions.iter().map(|f| f.name.as_str()).collect();
                cands.extend([
                    "print", "println", "assert", "assert_eq", "assert_near", "min", "max",
                    "clamp", "abs", "sqrt", "exp", "log", "sin", "cos", "pow",
                ]);
                if let Some(guess) = closest_match(name, cands.into_iter()) {
                    let idx = d.line.saturating_sub(1);
                    if idx < lines.len() && replace_word_in_line(&mut lines[idx], name, &guess) {
                        return Some(AppliedFix {
                            code: d.code.to_string(),
                            action: format!("Renamed typo `{}` -> `{}`", name, guess),
                        });
                    }
                }
                continue;
            }
            // Field typo (E0202): "{Struct} has no field {field}".
            if let Some((st_name, bad)) = msg.split_once(" has no field ") {
                let bad = bad.trim();
                if let Some(st) = prog.structs.iter().find(|s| s.name == st_name.trim()) {
                    let cands: Vec<&str> = st.fields.iter().map(|(n, _)| n.as_str()).collect();
                    if let Some(guess) = closest_match(bad, cands.into_iter()) {
                        let idx = d.line.saturating_sub(1);
                        if idx < lines.len()
                            && replace_word_in_line(
                                &mut lines[idx],
                                &format!(".{}", bad),
                                &format!(".{}", guess),
                            )
                        {
                            return Some(AppliedFix {
                                code: d.code.to_string(),
                                action: format!(
                                    "Renamed struct field typo `.{}` -> `.{}`",
                                    bad, guess
                                ),
                            });
                        }
                        // Struct-literal field form `bad:`.
                        if idx < lines.len()
                            && replace_word_in_line(
                                &mut lines[idx],
                                &format!("{}:", bad),
                                &format!("{}:", guess),
                            )
                        {
                            return Some(AppliedFix {
                                code: d.code.to_string(),
                                action: format!(
                                    "Renamed struct field typo `{}:` -> `{}:`",
                                    bad, guess
                                ),
                            });
                        }
                    }
                }
                continue;
            }
        }
    }
    None
}

/// Deterministic, idempotent auto-fixer preserving comments and `\r\n` vs `\n` line endings.
pub fn fix_source(source: &str) -> FixOutcome {
    let has_crlf = source.contains("\r\n");
    let eol = if has_crlf { "\r\n" } else { "\n" };
    let has_trailing_nl = source.ends_with('\n');
    let mut lines: Vec<String> = source
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect();
    if has_trailing_nl && lines.last().map_or(false, |l| l.is_empty()) {
        lines.pop();
    }

    let mut fixes_applied = Vec::new();
    let mut any_changed = false;

    for _pass in 0..10 {
        let cur_src = {
            let mut s = lines.join(eol);
            if has_trailing_nl {
                s.push_str(eol);
            }
            s
        };
        let mut pass_changed = false;

        // 1. Parse-level missing semicolon fix (`Expected SEMI ... at L:C`)
        let toks = match ailc_lexer::tokenize(&cur_src) {
            Ok(t) => t,
            Err(_) => break,
        };
        match ailc_parser::parse(&toks) {
            Err(emsg) => {
                if emsg.contains("Expected SEMI") {
                    if let Some(at_pos) = emsg.rfind(" at ") {
                        let loc = &emsg[at_pos + 4..];
                        if let Some(line_num) = loc.split(':').next().and_then(|s| s.parse::<usize>().ok()) {
                            let target_idx = line_num.saturating_sub(2);
                            if target_idx < lines.len() {
                                let (code, comment) = split_code_and_comment(&lines[target_idx]);
                                let trimmed = code.trim_end();
                                if !trimmed.is_empty() && !trimmed.ends_with(';') && !trimmed.ends_with('{') && !trimmed.ends_with('}') {
                                    let ws_after = &code[trimmed.len()..];
                                    lines[target_idx] = format!("{};{}{}", trimmed, ws_after, comment);
                                    fixes_applied.push(AppliedFix {
                                        code: "E0002".to_string(),
                                        action: format!("Inserted missing `;` on line {}", target_idx + 1),
                                    });
                                    pass_changed = true;
                                }
                            }
                        }
                    }
                }
            }
            Ok(prog) => {
                // 2. Borrow-level E0403 missing `mut` fix
                let bdiags = check_borrows(&prog);
                for d in &bdiags {
                    if d.code == "E0403" {
                        if let Some(var_name) = extract_missing_mut_var(&d.msg) {
                            if add_mut_to_let(&mut lines, &var_name, d.line) {
                                fixes_applied.push(AppliedFix {
                                    code: "E0403".to_string(),
                                    action: format!("Added `mut` to `{}`", var_name),
                                });
                                pass_changed = true;
                            }
                        }
                    }
                }

                // 3. Widened classes (v2 Phase 2): one fix per pass, then
                // re-parse so line numbers stay accurate.
                if !pass_changed {
                    let mut diags = ailc_parser::check_symbols_and_arity(&prog);
                    diags.extend(ailc_typeck::check_program(&prog).diags);
                    diags.extend(bdiags.iter().cloned());
                    if let Some(fx) = apply_widened_fix(&mut lines, &prog, &diags) {
                        fixes_applied.push(fx);
                        pass_changed = true;
                    }
                }

                // 4. Redundant `mut` cleanup (only when no other fixes were just applied in this pass)
                if !pass_changed {
                    let redundant = find_unmutated_mut_vars(&cur_src);
                    for (line_no, var_name) in redundant {
                        let idx = line_no.saturating_sub(1);
                        if idx < lines.len() {
                            let (code, comment) = split_code_and_comment(&lines[idx]);
                            let target = format!("let mut {}", var_name);
                            if let Some(pos) = code.find(&target) {
                                let mut new_code = String::with_capacity(code.len());
                                new_code.push_str(&code[..pos]);
                                new_code.push_str("let ");
                                new_code.push_str(&code[pos + 8..]);
                                lines[idx] = format!("{}{}", new_code, comment);
                                fixes_applied.push(AppliedFix {
                                    code: "W0403".to_string(),
                                    action: format!("Removed redundant `mut` on `{}`", var_name),
                                });
                                pass_changed = true;
                            }
                        }
                    }
                }
            }
        }

        if pass_changed {
            any_changed = true;
        } else {
            break;
        }
    }

    let mut fixed_source = lines.join(eol);
    if has_trailing_nl {
        fixed_source.push_str(eol);
    }

    FixOutcome {
        fixed_source,
        fixes_applied,
        changed: any_changed,
    }
}
