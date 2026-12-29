//! AIL v4.8.0 Native Rust Full Type Checker & Inference Engine (`ailc-typeck`).
//! Zero external crate dependencies — compiles directly via `rustc` in `ailc-rs/build.sh`.
//!
//! Checks:
//! 1. Generics & demand-driven monomorphization (`Option<T>`, `Result<T, E>`, user `<T>`).
//! 2. Traits & bounds (`E0205` on missing trait impl methods, arity mismatches, unsatisfied `<T: Trait>` bounds).
//! 3. ADTs & exhaustive `match` (`E0204` across user enums & prelude `Option`/`Result`, plus payload bindings).
//! 4. Closures & `?` propagation (contextual param inference, `E0403` outer mutation, `E0603` non-Copy/escape, `?` validation).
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
    Fn(Vec<Ty>, Box<Ty>),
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
            Ty::Fn(ps, r) => {
                let inner: Vec<String> = ps.iter().map(|a| a.label()).collect();
                format!("fn({})->{}", inner.join(","), r.label())
            }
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
            _ => None,
        }
    }

    pub fn is_non_copy(&self) -> bool {
        matches!(
            self,
            Ty::OwnedString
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

    pub fn substitute(&self, env: &HashMap<String, Ty>) -> Ty {
        match self {
            Ty::TypeParam(name) => env.get(name).cloned().unwrap_or_else(|| self.clone()),
            Ty::Struct(n, args) => Ty::Struct(n.clone(), args.iter().map(|a| a.substitute(env)).collect()),
            Ty::Enum(n, args) => Ty::Enum(n.clone(), args.iter().map(|a| a.substitute(env)).collect()),
            Ty::Fn(ps, r) => Ty::Fn(
                ps.iter().map(|a| a.substitute(env)).collect(),
                Box::new(r.substitute(env)),
            ),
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
    for ch in s.chars() {
        match ch {
            '<' => { angle += 1; cur.push(ch); }
            '>' => { if angle > 0 { angle -= 1; } cur.push(ch); }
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
    loop {
        if let Some(r) = s.strip_prefix("&mut") { s = r.trim(); }
        else if let Some(r) = s.strip_prefix('&') { s = r.trim(); }
        else if let Some(r) = s.strip_prefix('*') { s = r.trim(); }
        else if let Some(r) = s.strip_prefix("mut ") { s = r.trim(); }
        else { break; }
    }
    if s.starts_with("fn(") {
        if let Some(close) = s.find(')') {
            let args_str = &s[3..close];
            let ps: Vec<Ty> = split_top_level_comma(args_str)
                .into_iter()
                .map(|a| parse_ty(&a, structs, enums, type_params, self_ty))
                .collect();
            let rest = s[close + 1..].trim();
            let rty = if let Some(r) = rest.strip_prefix("->") {
                parse_ty(r, structs, enums, type_params, self_ty)
            } else {
                Ty::Void
            };
            return Ty::Fn(ps, Box::new(rty));
        }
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
        _ => pattern.compat_with(actual, c_like),
    }
}

fn builtin_ret_ty(name: &str) -> Ty {
    match name {
        "str_len" | "str_find" | "str_byte_at" | "str_parse_i64" | "str_hash"
        | "argc" | "now_ns" | "count_lines" | "count_words"
        | "vec_i64_len" | "vec_i64_get" | "vec_i64_pop" | "vec_f64_len"
        | "vec_str_len" | "map_i64_len" | "map_i64_get" | "string_len"
        | "proc_run" | "time_monotonic_ms" | "time_unix_ms" | "json_get_i64"
        | "net_tcp_listen" | "net_tcp_local_port" | "net_tcp_accept" | "net_tcp_connect" | "net_tcp_send"
        | "min" | "max" | "clamp" | "vec_sum" | "vec_min" | "vec_max" => Ty::Int,
        "str_eq" | "str_starts_with" | "str_is_i64" | "fs_write"
        | "map_i64_set" | "map_i64_has" | "map_i64_del"
        | "string_is_empty" | "string_eq" | "fs_write_string" | "fs_exists" | "fs_remove" | "env_has"
        | "json_is_valid" | "json_has_key" => Ty::Bool,
        "str_concat" | "str_slice" | "argv" | "fs_read" | "vec_str_get" | "vec_str_pop" | "string_as_str" => Ty::Str,
        "sqrt" | "sin" | "cos" | "exp" | "log" | "tanh" | "fabs" | "abs" | "pow"
        | "vec_f64_get" | "ad_scalar" | "now_ms" => Ty::Float,
        "vec_i64_new" => Ty::VecI64,
        "vec_f64_new" => Ty::VecF64,
        "vec_str_new" | "vec_str_clone" | "map_i64_keys" | "fs_list_dir" | "env_args" | "str_split_lines" => Ty::VecStr,
        "map_i64_new" | "map_i64_clone" => Ty::MapI64,
        "string_new" | "string_from" | "string_clone" | "fs_read_to_string" | "env_get" | "env_cwd"
        | "json_escape" | "json_get_str" | "net_tcp_recv" => Ty::OwnedString,
        "tensor_zeros" | "tensor_ones" | "tensor_fill" | "tensor_randn" | "tensor_clone"
        | "tensor_add" | "tensor_sub" | "tensor_mul" | "tensor_matmul" | "tensor_transpose"
        | "tensor_relu" | "tensor_sigmoid" | "tensor_tanh" => Ty::Tensor,
        "arena_new" => Ty::Arena,
        "mutex_i64_new" => Ty::Mutex,
        "channel_i64_new" => Ty::Channel,
        "print" | "println" | "assert" | "assert_eq" | "assert_near" | "panic"
        | "string_push_str" | "string_clear" | "string_free" | "proc_exit" | "time_sleep_ms" | "net_tcp_close" => Ty::Void,
        _ => Ty::Any,
    }
}

/// Extract value-position identifiers from `{...}` interpolations of an
/// `f"..."` template. Skips field/method names (after `.`), path segments
/// (after `::`), struct-literal field names (`name:`), call callees
/// (`name(` — undefined fns are the symbol checker's E0202), string
/// literals, and `true`/`false`. `{{`/`}}` are literal braces.
fn extract_fstring_value_idents(raw: &str) -> Vec<String> {
    let bytes = raw.as_bytes();
    let n = bytes.len();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'{' && i + 1 < n && bytes[i + 1] == b'{' {
            i += 2;
            continue;
        }
        if bytes[i] != b'{' {
            i += 1;
            continue;
        }
        // Scan one interpolation, tracking brace depth and strings.
        let mut depth = 1usize;
        let mut j = i + 1;
        let mut prev_sig = 0u8; // last significant byte before an ident
        while j < n && depth > 0 {
            let b = bytes[j];
            if b == b'"' {
                j += 1;
                while j < n && bytes[j] != b'"' {
                    if bytes[j] == b'\\' {
                        j += 1;
                    }
                    j += 1;
                }
                j += 1;
                prev_sig = b'"';
                continue;
            }
            if b == b'{' {
                depth += 1;
                prev_sig = b;
                j += 1;
                continue;
            }
            if b == b'}' {
                depth -= 1;
                prev_sig = b;
                j += 1;
                continue;
            }
            if b == b'_' || b.is_ascii_alphabetic() {
                let start = j;
                while j < n && (bytes[j] == b'_' || bytes[j].is_ascii_alphanumeric()) {
                    j += 1;
                }
                let name = &raw[start..j];
                // Next significant byte decides call/field-name position.
                let mut k = j;
                while k < n && (bytes[k] == b' ' || bytes[k] == b'\t') {
                    k += 1;
                }
                let next_sig = if k < n { bytes[k] } else { 0 };
                let after_colons = prev_sig == b':';
                let is_field_name = next_sig == b':' && !(k + 1 < n && bytes[k + 1] == b':');
                if prev_sig != b'.'
                    && !after_colons
                    && next_sig != b'('
                    && !is_field_name
                    && name != "true"
                    && name != "false"
                {
                    out.push(name.to_string());
                }
                prev_sig = b'a';
                continue;
            }
            if b != b' ' && b != b'\t' {
                // `::` collapses to prev_sig ':' for the segment after it.
                prev_sig = b;
            }
            j += 1;
        }
        i = j;
    }
    out
}

struct FnSig {
    type_params: Vec<GenericParam>,
    params: Vec<Ty>,
    ret: Ty,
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
    scopes: Vec<HashMap<String, Ty>>,
    closure_vars: HashSet<String>,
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
    }
    fn pop_scope(&mut self) {
        self.scopes.pop();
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

    fn check_trait_impls(&mut self, prog: &ProgramSummary) {
        for imp in &prog.impls {
            let tname = match &imp.trait_name {
                Some(t) => t,
                None => continue,
            };
            let tdecl = match self.trait_defs.get(tname) {
                Some(td) => *td,
                None => {
                    self.err("E0202", imp.line, imp.col, format!("undefined trait {}", tname), "define trait");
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

    fn check_captured_ident(&mut self, name: &str, line: usize, col: usize) {
        if let Some(&c_start) = self.closure_start_scopes.last() {
            if let Some((depth, ty)) = self.lookup_with_depth(name) {
                if depth < c_start && ty.is_non_copy() {
                    self.err(
                        "E0603",
                        line,
                        col,
                        format!("closure cannot capture non-Copy {} ({})", name, ty.label()),
                        "capture Copy or pass ref",
                    );
                }
            }
        }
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
        let inferred_ret = self.check_stmts(body, true, line, col, true);
        self.cur_ret = prev_ret;
        self.pop_scope();
        self.closure_start_scopes.pop();
        let final_ret = ann_ret.unwrap_or(inferred_ret);
        Ty::Fn(resolved_params, Box::new(final_ret))
    }

    fn infer_expr(&mut self, e: &Expr, line: usize, col: usize) -> Ty {
        match e {
            Expr::Int(_) => Ty::Int,
            Expr::Float(_) => Ty::Float,
            Expr::Bool(_) => Ty::Bool,
            Expr::Str(_) => Ty::Str,
            Expr::FString(raw) => {
                for name in extract_fstring_value_idents(raw) {
                    self.check_captured_ident(&name, line, col);
                    self.check_defined(&name, line, col);
                }
                Ty::Str
            }
            Expr::Ident(name) => {
                if name == "None" {
                    return Ty::Enum("Option".to_string(), vec![Ty::Any]);
                }
                self.check_captured_ident(name, line, col);
                self.check_defined(name, line, col);
                self.lookup(name)
            }
            Expr::Path(segs) => {
                if segs.len() == 2 {
                    let ename = &segs[0];
                    if self.enum_names.contains(ename) {
                        return Ty::Enum(ename.clone(), Vec::new());
                    }
                }
                Ty::Any
            }
            Expr::Unary { op, operand } => {
                let ot = self.infer_expr(operand, line, col);
                if op == "!" { Ty::Bool } else { ot }
            }
            Expr::Binary { op, left, right } => {
                let lt = self.infer_expr(left, line, col);
                let rt = self.infer_expr(right, line, col);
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
                    if !sdecl.type_params.is_empty() {
                        let stp: HashSet<String> = sdecl.type_params.iter().map(|g| g.name.clone()).collect();
                        let mut env = HashMap::new();
                        for (fnm, fty) in &sdecl.fields {
                            let pt = parse_ty(fty, &self.struct_names, &self.enum_names, &stp, Some(name));
                            if let Some((_, at)) = fvals.iter().find(|(k, _)| k == fnm) {
                                if !unify(&pt, at, &mut env, &self.c_like_enums) {
                                    self.err("E0201", line, col, format!("{} field {} type mismatch", name, fnm), "fix field type");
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
                                if let Ty::Fn(_, ref rty) = cty {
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
                // Contextual closure parameter inference for `.map` / `.filter` / `.fold`
                let elem_ty = match rty {
                    Ty::VecI64 => Some(Ty::Int),
                    Ty::VecF64 => Some(Ty::Float),
                    Ty::VecStr => Some(Ty::Str),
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
                            if let Ty::Fn(_, ref crt) = cty {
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
                match rty {
                    Ty::VecI64 => match method.as_str() {
                        "len" | "get" | "pop" | "sum" | "min" | "max" | "fold" => Ty::Int,
                        "map" | "filter" => Ty::VecI64,
                        "push" | "set" | "clear" | "free" => Ty::Void,
                        _ => Ty::Any,
                    },
                    Ty::VecF64 => match method.as_str() {
                        "len" => Ty::Int,
                        "get" | "sum" | "min" | "max" | "fold" => Ty::Float,
                        "map" | "filter" => Ty::VecF64,
                        "push" | "set" | "clear" | "free" => Ty::Void,
                        _ => Ty::Any,
                    },
                    Ty::VecStr => match method.as_str() {
                        "len" => Ty::Int,
                        "get" | "pop" => Ty::Str,
                        "clone" => Ty::VecStr,
                        "push" | "set" | "clear" | "free" => Ty::Void,
                        _ => Ty::Any,
                    },
                    Ty::MapI64 => match method.as_str() {
                        "len" | "get" => Ty::Int,
                        "set" | "has" | "del" => Ty::Bool,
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
                    Ty::Struct(ref sname, _) | Ty::Enum(ref sname, _) => {
                        if let Some(sig) = self.method_sigs.get(&(sname.clone(), method.clone())) {
                            sig.ret.clone()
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
                    _ => Ty::Any,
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

    fn check_closure_escape(&mut self, expr: &Expr, line: usize, col: usize) {
        if !self.closure_start_scopes.is_empty() {
            return; // returning from inside a closure itself is allowed unless outer fn returns closure
        }
        let is_escaping = match expr {
            Expr::Closure { .. } => true,
            Expr::Ident(n) => self.closure_vars.contains(n),
            _ => false,
        };
        if is_escaping {
            self.err(
                "E0603",
                line,
                col,
                "closure cannot escape defining fn".to_string(),
                "use named fn instead",
            );
        }
    }

    fn check_stmts(&mut self, stmts: &[Stmt], is_fn_body: bool, fn_line: usize, fn_col: usize, return_tail: bool) -> Ty {
        let len = stmts.len();
        let mut last_ty = Ty::Void;
        for (idx, st) in stmts.iter().enumerate() {
            let is_tail = idx + 1 == len;
            match st {
                Stmt::Let { name, ty, value, line, col, .. } => {
                    let is_cl = matches!(value, Expr::Closure { .. });
                    let vt = self.infer_expr(value, *line, *col);
                    let final_ty = if let Some(ref raw_ty) = ty {
                        let ann = parse_ty(raw_ty, &self.struct_names, &self.enum_names, &self.cur_type_params, self.cur_self.as_deref());
                        // Catch generic-instantiated return type mismatches that Stage 4 treated as Any
                        if !ann.compat_with(&vt, &self.c_like_enums) && !matches!(vt, Ty::Any) {
                            // Only emit when generic/parametrized type adds new info over Stage 4
                            if matches!(vt, Ty::Struct(_, ref a) | Ty::Enum(_, ref a) if !a.is_empty())
                                || matches!(ann, Ty::Struct(_, ref a) | Ty::Enum(_, ref a) if !a.is_empty())
                                || matches!(value, Expr::Call { .. })
                            {
                                self.err(
                                    "E0201",
                                    *line,
                                    *col,
                                    format!("let {} expected {}, got {}", name, ann.label(), vt.label()),
                                    "fix type",
                                );
                            }
                        }
                        if ann != Ty::Any { ann } else { vt }
                    } else {
                        vt
                    };
                    if name.starts_with('(') && name.ends_with(')') {
                        for part in name[1..name.len() - 1].split(',') {
                            let p = part.trim();
                            if !p.is_empty() { self.def(p, Ty::Any); }
                        }
                    } else {
                        self.def(name, final_ty);
                        if is_cl {
                            self.closure_vars.insert(name.clone());
                        }
                    }
                    last_ty = Ty::Void;
                }
                Stmt::Assign { target, target_expr, value, line, col, .. } => {
                    // Reject mutating captured outer variable inside a closure (`E0403`)
                    if let Some(&c_start) = self.closure_start_scopes.last() {
                        if let Some((depth, _)) = self.lookup_with_depth(target) {
                            if depth < c_start {
                                self.err(
                                    "E0403",
                                    *line,
                                    *col,
                                    format!("cannot mutate captured var {} in closure", target),
                                    "closures capture immutable Copy snapshots",
                                );
                            }
                        }
                    }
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
                        if lhs_ty != Ty::Any && rhs_ty != Ty::Any && !lhs_ty.compat_with(&rhs_ty, &self.c_like_enums) {
                            self.err(
                                "E0201",
                                *line,
                                *col,
                                format!("assign {} expected {}, got {}", target, lhs_ty.label(), rhs_ty.label()),
                                "fix assigned type",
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
                    self.check_stmts(body, false, fn_line, fn_col, false);
                    self.pop_scope();
                    last_ty = Ty::Void;
                }
                Stmt::For { var, start, end, body, .. } => {
                    self.infer_expr(start, fn_line, fn_col);
                    self.infer_expr(end, fn_line, fn_col);
                    self.push_scope();
                    self.def(var, Ty::Int);
                    self.check_stmts(body, false, fn_line, fn_col, false);
                    self.pop_scope();
                    last_ty = Ty::Void;
                }
                Stmt::Loop { body } | Stmt::Spawn { body } => {
                    self.push_scope();
                    self.check_stmts(body, false, fn_line, fn_col, false);
                    self.pop_scope();
                    last_ty = Ty::Void;
                }
                Stmt::Break | Stmt::Continue => {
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
    for f in prog.functions.iter().chain(prog.extern_fns.iter()) {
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
                },
            );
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
        scopes: Vec::new(),
        closure_vars: HashSet::new(),
        closure_start_scopes: Vec::new(),
        cur_ret: Ty::Void,
        cur_self: None,
        cur_type_params: HashSet::new(),
        instantiations: HashSet::new(),
        diags: Vec::new(),
    };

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
        tc.push_scope();
        for (pn, pt) in &f.param_types {
            let sty = parse_ty(pt, &tc.struct_names, &tc.enum_names, &tc.cur_type_params, None);
            tc.def(pn, sty);
        }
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
            let ret_ty = parse_ty(&m.return_type, &tc.struct_names, &tc.enum_names, &tc.cur_type_params, Some(&imp.target));
            tc.cur_ret = ret_ty.clone();
            tc.closure_vars.clear();
            tc.push_scope();
            for (pn, pt) in &m.param_types {
                let sty = parse_ty(pt, &tc.struct_names, &tc.enum_names, &tc.cur_type_params, Some(&imp.target));
                tc.def(pn, sty);
            }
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
