//! AIL v4.10.0 Native Rust MIR + Strict ISO C11 Backend (`ailc-codegen`).
//! Zero external crate dependencies — compiles directly via `rustc` in `ailc-rs/build.sh`.
//!
//! Emits strict ISO C11 (zero GNU extensions, zero warnings under `gcc -std=c11 -Wall -Wextra -Werror`,
//! zero leaks / zero UB under ASan/LSan/UBSan) directly from `ProgramSummary`.

extern crate ailc_hir;
extern crate ailc_lexer;
extern crate ailc_parser;

use ailc_parser::{
    strip_effect_rows, ConstDecl, EnumDecl, Expr, FnDecl, MatchPattern, ProgramSummary, Stmt,
    StructDecl, KNOWN_EFFECTS,
};
use std::collections::{HashMap, HashSet};

/// Compilation target. `Native` is the full runtime; `Wasm32Wasi` is
/// the freestanding WASI layer (`runtime/wasi/`, docs/wasi.md): the same
/// emitted C11, compiled with `clang --target=wasm32 -nostdlib` against
/// a runtime subset implemented directly over `wasi_snapshot_preview1`
/// imports. Capabilities the layer does not provide are rejected with
/// E0603 diagnostics during codegen — never emitted as stubs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Native,
    Wasm32Wasi,
}

impl Target {
    pub fn parse(s: &str) -> Option<Target> {
        match s {
            "native" => Some(Target::Native),
            "wasm32-wasi" => Some(Target::Wasm32Wasi),
            _ => None,
        }
    }
    pub fn name(&self) -> &'static str {
        match self {
            Target::Native => "native",
            Target::Wasm32Wasi => "wasm32-wasi",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CodegenOptions {
    pub release: bool,
    pub source_file: String,
    pub target: Target,
    /// Emit the `@test`/`@prop` runner as the C entrypoint instead of `main`
    /// (v2 Phase 2, `ailc-rs test`). Test/prop fns are always emitted as
    /// ordinary functions; in normal mode they are simply never called by
    /// the entrypoint, matching the Python compiler's exe mode.
    pub test_mode: bool,
    /// Emit the `@bench` runner as the C entrypoint instead of `main`
    /// (v2 Phase 2, `ailc-rs bench`). Bench fns are always emitted as
    /// ordinary functions; in normal mode they are never called.
    pub bench_mode: bool,
}

impl Default for CodegenOptions {
    fn default() -> Self {
        Self {
            release: false,
            source_file: "<input>.ail".to_string(),
            target: Target::Native,
            test_mode: false,
            bench_mode: false,
        }
    }
}

/// Builtins the WASI layer implements (`runtime/wasi/ail_wasi.c`).
/// Anything else in `ailc_parser::builtin_names()` is rejected with
/// E0603 on `Target::Wasm32Wasi`: deny-by-default, no stubs. Keep this
/// list and docs/wasi.md in sync with the runtime.
const WASI_BUILTINS: &[&str] = &[
    // I/O + assertions (stdout/stderr via fd_write)
    "print", "println", "assert", "assert_eq", "assert_near", "panic",
    // scalar math (sqrt/fabs are wasm instructions; no libm)
    "abs", "min", "max", "clamp", "sqrt", "fabs",
    "wrapping_add", "wrapping_sub", "wrapping_mul", "wrapping_shl", "wrapping_shr",
    // strings
    "str_len", "str_eq", "str_concat", "str_slice", "str_starts_with",
    "str_find", "str_byte_at", "str_hash", "str_is_i64", "str_parse_i64",
    "str_split_lines", "count_lines", "count_words",
    "string_new", "string_from", "string_len", "string_is_empty",
    "string_push_str", "string_as_str", "string_clone", "string_clear",
    "string_eq", "string_free",
    // collections
    "vec_i64_new", "vec_i64_push", "vec_i64_get", "vec_i64_set",
    "vec_i64_len", "vec_i64_pop", "vec_i64_clear", "vec_i64_clone",
    "vec_f64_new", "vec_f64_push", "vec_f64_get", "vec_f64_set",
    "vec_f64_len", "vec_f64_pop", "vec_f64_clear", "vec_f64_clone",
    "vec_str_new", "vec_str_push", "vec_str_get", "vec_str_set",
    "vec_str_len", "vec_str_pop", "vec_str_clear", "vec_str_clone", "vec_str_free",
    "vec_map", "vec_filter", "vec_fold", "vec_sum", "vec_min", "vec_max",
    "map_i64_new", "map_i64_set", "map_i64_has", "map_i64_get",
    "map_i64_del", "map_i64_len", "map_i64_clear", "map_i64_clone",
    "map_i64_keys", "map_i64_free",
    // filesystem over host-granted preopen (path_open under preopen fd)
    "fs_read", "fs_read_to_string", "fs_read_string", "fs_write_string",
    "fs_exists", "fs_remove", "fs_list_dir",
    "fs_try_read_to_string", "fs_try_write_string", "fs_try_remove",
    "fs_try_list_dir", "fs_last_error",
    // environment + process exit (args/environ/proc_exit imports)
    "argc", "argv", "env_args", "env_get", "env_has", "proc_exit",
    // time (clock_time_get; sleep via poll_oneoff)
    "now_ms", "now_ns", "time_monotonic_ms", "time_unix_ms", "time_sleep_ms",
    // deterministic rand + encoding + json (pure compute)
    "rand_next", "rand_below", "rand_range", "rand_f64", "rand_bool",
    "hex_encode", "hex_decode", "hex_is_valid",
    "base64_encode", "base64_decode", "base64_is_valid",
    "json_is_valid", "json_escape", "json_has_key", "json_get_str",
    "json_get_i64", "json_get_f64", "json_get_bool", "json_count_objects",
    // Option/Result constructors
    "Some", "Ok", "Err", "Option::Some", "Result::Ok", "Result::Err",
];

/// Types with no WASI runtime representation.
const WASI_UNSUPPORTED_TYPES: &[&str] = &[
    "Tensor", "TensorF32", "Tape", "Arena", "MutexI64", "ChannelI64",
];

/// One structured E0603 diagnostic from WASI capability validation.
/// `check_wasi_supported` renders these to the CLI's text lines; the
/// playground consumes the structured form directly, so both surfaces
/// report identical code/line/col/msg/fix.
#[derive(Debug, Clone)]
pub struct WasiDiag {
    pub code: &'static str,
    pub line: usize,
    pub col: usize,
    pub msg: String,
    pub fix: String,
}

impl WasiDiag {
    pub fn render(&self) -> String {
        format!("{} {}:{}: {} (fix: {})", self.code, self.line, self.col, self.msg, self.fix)
    }
}

/// Effects -> WASI authority mapping (docs/wasi.md), as
/// (effect, mapping, status). Single source for the playground's
/// capability panel; keep in sync with `check_wasi_supported_diags`
/// and docs/wasi.md.
pub const WASI_CAPABILITY_MAP: &[(&str, &str, &str)] = &[
    ("(pure)", "no imports beyond memory (stdout/stderr/clock always available)", "supported"),
    ("@env", "args_sizes_get/args_get, environ_sizes_get/environ_get", "supported"),
    ("@fs", "host-granted preopen only (path_open under first preopened dir; relative paths, no .. or absolute)", "supported"),
    ("@proc", "proc_exit only", "reduced: proc_run/proc_exec denied (E0603)"),
    ("@unsafe", "no arena/slab, no extern \"C\"", "reduced: arena_*/extern denied (E0603)"),
    ("@net", "preview1 has no sockets", "denied (E0603)"),
];

fn wasi_diag(line: usize, col: usize, msg: String, fix: &str) -> WasiDiag {
    WasiDiag { code: "E0603", line, col, msg, fix: fix.to_string() }
}

fn wasi_check_type(ty: &str, line: usize, col: usize, errs: &mut Vec<WasiDiag>) {
    for bad in WASI_UNSUPPORTED_TYPES {
        // Whole-word match so `TensorF32` does not also trip `Tensor`,
        // and user types merely containing the name are left alone.
        let hit = ty.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|w| w == *bad);
        if hit {
            errs.push(wasi_diag(line, col,
                format!("type `{}` is not supported on target wasm32-wasi", bad),
                "use the supported subset in docs/wasi.md, or build for native"));
            return;
        }
    }
}

fn wasi_check_expr(e: &Expr, builtins: &HashSet<String>, errs: &mut Vec<WasiDiag>) {
    match e {
        Expr::Call { callee, args, line, col } => {
            let name = match &**callee {
                Expr::Ident(n) => Some(n.clone()),
                Expr::Path(parts) => Some(parts.join("::")),
                _ => None,
            };
            if let Some(name) = name {
                if builtins.contains(&name) && !WASI_BUILTINS.contains(&name.as_str()) {
                    errs.push(wasi_diag(*line, *col,
                        format!("builtin `{}` is not supported on target wasm32-wasi", name),
                        "see the supported subset in docs/wasi.md, or build for native"));
                }
            }
            wasi_check_expr(callee, builtins, errs);
            for a in args { wasi_check_expr(a, builtins, errs); }
        }
        Expr::Launch { kernel, line, col, .. } => {
            errs.push(wasi_diag(*line, *col,
                format!("GPU kernel launch `{}` is not supported on target wasm32-wasi", kernel),
                "remove the @kernel launch, or build for native"));
        }
        Expr::Unary { operand, .. } => wasi_check_expr(operand, builtins, errs),
        Expr::Binary { left, right, .. } => {
            wasi_check_expr(left, builtins, errs);
            wasi_check_expr(right, builtins, errs);
        }
        Expr::MethodCall { receiver, args, .. } => {
            wasi_check_expr(receiver, builtins, errs);
            for a in args { wasi_check_expr(a, builtins, errs); }
        }
        Expr::Field { object, .. } => wasi_check_expr(object, builtins, errs),
        Expr::Index { object, index } => {
            wasi_check_expr(object, builtins, errs);
            wasi_check_expr(index, builtins, errs);
        }
        Expr::StructLit { fields, .. } => {
            for (_, v) in fields { wasi_check_expr(v, builtins, errs); }
        }
        Expr::ArrayLit(items) | Expr::TupleLit(items) => {
            for i in items { wasi_check_expr(i, builtins, errs); }
        }
        Expr::Try(inner) => wasi_check_expr(inner, builtins, errs),
        Expr::Cast { expr, ty } => {
            wasi_check_type(ty, 1, 1, errs);
            wasi_check_expr(expr, builtins, errs);
        }
        Expr::IfExpr { cond, then_e, else_e } => {
            wasi_check_expr(cond, builtins, errs);
            wasi_check_expr(then_e, builtins, errs);
            wasi_check_expr(else_e, builtins, errs);
        }
        Expr::Match { scrutinee, arm_bodies, .. } => {
            wasi_check_expr(scrutinee, builtins, errs);
            for body in arm_bodies { wasi_check_stmts(body, builtins, errs); }
        }
        Expr::Closure { body, .. } => wasi_check_stmts(body, builtins, errs),
        _ => {}
    }
}

fn wasi_check_stmts(stmts: &[Stmt], builtins: &HashSet<String>, errs: &mut Vec<WasiDiag>) {
    for s in stmts {
        match s {
            Stmt::Let { value, ty, line, col, .. } => {
                if let Some(t) = ty { wasi_check_type(t, *line, *col, errs); }
                wasi_check_expr(value, builtins, errs);
            }
            Stmt::Assign { value, target_expr, .. } => {
                wasi_check_expr(target_expr, builtins, errs);
                wasi_check_expr(value, builtins, errs);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value { wasi_check_expr(v, builtins, errs); }
            }
            Stmt::If { cond, then_body, else_body } => {
                wasi_check_expr(cond, builtins, errs);
                wasi_check_stmts(then_body, builtins, errs);
                wasi_check_stmts(else_body, builtins, errs);
            }
            Stmt::While { cond, body } => {
                wasi_check_expr(cond, builtins, errs);
                wasi_check_stmts(body, builtins, errs);
            }
            Stmt::For { start, end, body, .. } => {
                wasi_check_expr(start, builtins, errs);
                wasi_check_expr(end, builtins, errs);
                wasi_check_stmts(body, builtins, errs);
            }
            Stmt::ForEach { iter, body, .. } => {
                wasi_check_expr(iter, builtins, errs);
                wasi_check_stmts(body, builtins, errs);
            }
            Stmt::Loop { body } => wasi_check_stmts(body, builtins, errs),
            Stmt::Spawn { body } => {
                errs.push(wasi_diag(1, 1,
                    "`spawn` threads are not supported on target wasm32-wasi (single-threaded WASI command module)".to_string(),
                    "run the work inline, or build for native"));
                wasi_check_stmts(body, builtins, errs);
            }
            Stmt::Expr(e) => wasi_check_expr(e, builtins, errs),
            Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn wasi_check_fn(f: &FnDecl, builtins: &HashSet<String>, errs: &mut Vec<WasiDiag>) {
    // Capability mapping (docs/wasi.md, WASI_CAPABILITY_MAP): @env maps
    // to args/environ imports; @fs maps to the host-granted preopen;
    // @proc is reduced to proc_exit and @unsafe has no arena, both
    // enforced by the builtin allowlist. @net has no mapping (preview1
    // has no sockets), so declaring it is denied outright, including
    // via std::net imports (deny-by-default).
    for eff in &f.effects {
        if eff == "net" {
            errs.push(wasi_diag(f.line, f.col,
                format!("capability @{} (fn `{}`) is not available on target wasm32-wasi", eff, f.name),
                "remove the @net dependency, or build for native"));
        }
    }
    if f.is_diff {
        errs.push(wasi_diag(f.line, f.col,
            format!("@diff autodiff (fn `{}`) is not supported on target wasm32-wasi", f.name),
            "compute derivatives manually, or build for native"));
    }
    for (_, pt) in &f.param_types { wasi_check_type(pt, f.line, f.col, errs); }
    wasi_check_type(&f.return_type, f.line, f.col, errs);
    for (pre, _, _) in &f.pre_conds { wasi_check_expr(pre, builtins, errs); }
    for (post, _, _) in &f.post_conds { wasi_check_expr(post, builtins, errs); }
    wasi_check_stmts(&f.body, builtins, errs);
}

/// Validate `prog` against the WASI layer subset. Returns structured
/// E0603 diagnostics (empty = supported). Runs over every fn in the
/// merged program, including imported stdlib modules: importing
/// std::net/std::process-style capabilities is denied even if unused,
/// because codegen emits every merged fn. (`use std::fs` is supported:
/// @fs resolves under the host-granted preopen.)
pub fn check_wasi_supported_diags(prog: &ProgramSummary) -> Vec<WasiDiag> {
    let builtins: HashSet<String> = ailc_parser::builtin_names().into_iter().collect();
    let mut errs = Vec::new();
    for f in &prog.extern_fns {
        errs.push(wasi_diag(f.line, f.col,
            format!("extern \"C\" fn `{}` is not supported on target wasm32-wasi (no host FFI beyond WASI imports)", f.name),
            "remove the extern declaration, or build for native"));
    }
    for s in &prog.structs {
        for (_, ty) in &s.fields { wasi_check_type(ty, 1, 1, &mut errs); }
    }
    for e in &prog.enums {
        for v in &e.variants {
            for ty in &v.payload_types { wasi_check_type(ty, 1, 1, &mut errs); }
        }
    }
    for c in &prog.consts { wasi_check_expr(&c.value, &builtins, &mut errs); }
    for f in &prog.functions { wasi_check_fn(f, &builtins, &mut errs); }
    for imp in &prog.impls {
        for m in &imp.methods { wasi_check_fn(m, &builtins, &mut errs); }
    }
    for t in &prog.traits {
        for m in &t.methods { wasi_check_fn(m, &builtins, &mut errs); }
    }
    errs.truncate(10);
    errs
}

/// Text-line form of `check_wasi_supported_diags` for the CLI.
pub fn check_wasi_supported(prog: &ProgramSummary) -> Vec<String> {
    check_wasi_supported_diags(prog).iter().map(|d| d.render()).collect()
}

/// Entry point: emit a complete, strict ISO C11 translation unit for `prog`.
pub fn emit_c(prog: &ProgramSummary, opts: &CodegenOptions) -> Result<String, String> {
    if opts.target == Target::Wasm32Wasi {
        let errs = check_wasi_supported(prog);
        if !errs.is_empty() {
            return Err(errs.join("\n"));
        }
    }
    let mut cg = Codegen::new(prog, opts.clone());
    cg.generate()
}

/// Strip parentheses that wrap the whole C expression. Generated
/// conditions are fully parenthesized (`((a) == (b))`); embedding one in
/// `if (...)` trips clang's -Wparentheses-equality under -Werror on
/// macOS, where cc is clang. Only strips when the first '(' matches the
/// final ')' (string/char literals respected).
fn strip_outer_parens(mut s: &str) -> &str {
    loop {
        let t = s.trim();
        let b = t.as_bytes();
        if b.len() < 2 || b[0] != b'(' || b[b.len() - 1] != b')' {
            return t;
        }
        let mut depth = 0i32;
        let mut in_str = false;
        let mut in_chr = false;
        let mut esc = false;
        let mut wraps = true;
        for (i, &c) in b.iter().enumerate() {
            if esc {
                esc = false;
                continue;
            }
            match c {
                b'\\' if in_str || in_chr => esc = true,
                b'"' if !in_chr => in_str = !in_str,
                b'\'' if !in_str => in_chr = !in_chr,
                b'(' if !in_str && !in_chr => depth += 1,
                b')' if !in_str && !in_chr => {
                    depth -= 1;
                    if depth == 0 && i != b.len() - 1 {
                        wraps = false;
                        break;
                    }
                }
                _ => {}
            }
        }
        if !wraps || depth != 0 {
            return t;
        }
        s = &t[1..t.len() - 1];
    }
}

// ── Type Helpers ────────────────────────────────────────────────────────

fn is_primitive_type(ty: &str) -> bool {
    matches!(
        ty,
        "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8" | "usize" | "isize" | "f64"
            | "f32" | "bool" | "str" | "void" | "()" | ""
    )
}

// ── Checked Integer Arithmetic ──────────────────────────────────────────
// Integer +, -, *, /, %, <<, >>, compound assignment, and unary - lower
// to ail_<ty>_<op> helpers in ail_runtime.h, which trap (AIL PANIC,
// exit 1) on overflow, division/modulo by zero, and shift counts
// outside 0 <= n < width instead of invoking C UB or wrapping. The
// explicit wrapping_add/sub/mul/shl/shr builtins are the only wrapping
// arithmetic. `usize`/`isize` share the int64_t representation, so they
// use the i64 helpers (usize therefore traps at INT64_MAX, not
// UINT64_MAX). Rank mimics C usual arithmetic conversions for mixed
// widths; shifts are the exception — the result type and the count
// limit come from the left operand alone, like Rust.
fn checked_int_rank(ty: &str) -> Option<u8> {
    match ty {
        "i8" => Some(1),
        "u8" => Some(2),
        "i16" => Some(3),
        "u16" => Some(4),
        "i32" => Some(5),
        "u32" => Some(6),
        "i64" | "usize" | "isize" => Some(7),
        "u64" => Some(8),
        _ => None,
    }
}

/// Canonical checked-arithmetic type name for an AIL integer type.
fn checked_int_ty(ty: &str) -> Option<&'static str> {
    match ty {
        "i8" => Some("i8"),
        "u8" => Some("u8"),
        "i16" => Some("i16"),
        "u16" => Some("u16"),
        "i32" => Some("i32"),
        "u32" => Some("u32"),
        "i64" | "usize" | "isize" => Some("i64"),
        "u64" => Some("u64"),
        _ => None,
    }
}

fn checked_int_c_ty(ty: &str) -> &'static str {
    match ty {
        "i8" => "int8_t",
        "u8" => "uint8_t",
        "i16" => "int16_t",
        "u16" => "uint16_t",
        "i32" => "int32_t",
        "u32" => "uint32_t",
        "u64" => "uint64_t",
        _ => "int64_t",
    }
}

/// (min, max, width) of a canonical checked integer type, as i128.
fn checked_int_range(ty: &str) -> (i128, i128, u32) {
    match ty {
        "i8" => (i8::MIN as i128, i8::MAX as i128, 8),
        "u8" => (0, u8::MAX as i128, 8),
        "i16" => (i16::MIN as i128, i16::MAX as i128, 16),
        "u16" => (0, u16::MAX as i128, 16),
        "i32" => (i32::MIN as i128, i32::MAX as i128, 32),
        "u32" => (0, u32::MAX as i128, 32),
        "u64" => (0, u64::MAX as i128, 64),
        _ => (i64::MIN as i128, i64::MAX as i128, 64),
    }
}

/// Helper name for a binary/compound arithmetic op, e.g. ail_i64_add.
/// Shift helpers take the count as int64_t (callers cast), so `<<=` and
/// `<<` share this table.
fn checked_binop_helper(ty: &str, op: &str) -> Option<String> {
    let name = match op {
        "+" | "+=" => "add",
        "-" | "-=" => "sub",
        "*" | "*=" => "mul",
        "/" | "/=" => "div",
        "%" | "%=" => "mod",
        "<<" | "<<=" => "shl",
        ">>" | ">>=" => "shr",
        _ => return None,
    };
    Some(format!("ail_{}_{}", ty, name))
}

/// Dereference a borrowed integer operand for arithmetic: `v[0] + 1`
/// where index yields `&i64` must pass the value, not the pointer, to
/// the checked helpers. Non-ref and non-integer operands pass through.
fn deref_int_operand(c: String, ty: &str) -> String {
    let (is_ref, _, inner) = strip_ref(ty);
    if is_ref && checked_int_ty(inner).is_some() {
        format!("(*({}))", c)
    } else {
        c
    }
}

/// Parse an integer literal token (decimal/hex/octal/binary, `_` separators)
/// as u128 magnitude. Returns None for non-literal text.
fn parse_int_literal_mag(s: &str) -> Option<u128> {
    let cleaned: String = s.chars().filter(|c| *c != '_').collect();
    let (radix, digits) = if let Some(d) = cleaned.strip_prefix("0x").or_else(|| cleaned.strip_prefix("0X")) {
        (16, d)
    } else if let Some(d) = cleaned.strip_prefix("0b").or_else(|| cleaned.strip_prefix("0B")) {
        (2, d)
    } else if let Some(d) = cleaned.strip_prefix("0o").or_else(|| cleaned.strip_prefix("0O")) {
        (8, d)
    } else {
        (10, cleaned.as_str())
    };
    u128::from_str_radix(digits, radix).ok()
}

/// Wrap an i128 to a canonical checked integer type's two's-complement
/// range (the `wrapping_*` / shift-bit-pattern / cast semantics).
fn wrap_to_int_ty(v: i128, ty: &str) -> i128 {
    let (lo, _, width) = checked_int_range(ty);
    let mask: u128 = if width >= 128 { u128::MAX } else { (1u128 << width) - 1 };
    let u = (v as u128) & mask;
    if lo < 0 && u >= (1u128 << (width - 1)) {
        u as i128 - (1i128 << width)
    } else {
        u as i128
    }
}

fn const_range_check(v: i128, ty: &str) -> Result<i128, &'static str> {
    let (lo, hi, _) = checked_int_range(ty);
    if v < lo || v > hi {
        Err("constant integer overflow")
    } else {
        Ok(v)
    }
}

/// Wider of two optional operand types (None = untyped literal subtree,
/// which adapts to the other side or to the const's declared type).
fn combine_const_ty(
    a: Option<&'static str>,
    b: Option<&'static str>,
) -> Option<&'static str> {
    match (a, b) {
        (Some(x), Some(y)) => {
            if checked_int_rank(x) >= checked_int_rank(y) {
                Some(x)
            } else {
                Some(y)
            }
        }
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    }
}

/// Evaluate an integer const expression with the same checked semantics
/// as runtime code: `+ - * / %` and unary `-` are range-checked at
/// every step against the effective type width, shift counts must
/// satisfy 0 <= n < width ("shift out of range"), and only
/// `wrapping_*`, shift bit patterns, bitwise ops, and `as` casts wrap.
/// References to other integer consts fold recursively (depth-capped,
/// so cycles are a compile error, not a hang). Returns the value and
/// the subtree's type if it has one (None = pure literals, which adapt
/// to `ctx_ty`, the enclosing const's canonical type). None overall =
/// not const-evaluable (caller keeps the raw C constant-expression
/// path, e.g. float/str consts); Some(Err) = a checked-arithmetic
/// violation that must be a compile error.
fn eval_const_int(
    e: &Expr,
    ctx_ty: &'static str,
    consts: &HashMap<String, &ConstDecl>,
    depth: usize,
) -> Option<Result<(i128, Option<&'static str>), &'static str>> {
    if depth > 64 {
        return Some(Err("constant reference cycle or nesting too deep"));
    }
    match e {
        Expr::Int(s) => parse_int_literal_mag(s).map(|m| {
            i128::try_from(m)
                .map(|v| (v, None))
                .map_err(|_| "constant integer overflow")
        }),
        Expr::Ident(name) => {
            let decl = consts.get(name)?;
            let decl_ty = if decl.ty.is_empty() {
                "i64"
            } else {
                checked_int_ty(&decl.ty)?
            };
            match eval_const_int(&decl.value, decl_ty, consts, depth + 1)? {
                Ok((v, _)) => Some(const_range_check(v, decl_ty).map(|v| (v, Some(decl_ty)))),
                Err(err) => Some(Err(err)),
            }
        }
        Expr::Cast { expr, ty } => {
            let target = checked_int_ty(ty.trim())?;
            match eval_const_int(expr, ctx_ty, consts, depth + 1)? {
                Ok((v, _)) => Some(Ok((wrap_to_int_ty(v, target), Some(target)))),
                Err(err) => Some(Err(err)),
            }
        }
        Expr::Unary { op, operand } if op == "-" || op == "~" => {
            let (v, ty) = match eval_const_int(operand, ctx_ty, consts, depth + 1)? {
                Ok(pair) => pair,
                Err(err) => return Some(Err(err)),
            };
            let eff = ty.unwrap_or(ctx_ty);
            let res = if op == "~" {
                Ok(wrap_to_int_ty(!v, eff))
            } else {
                match v.checked_neg() {
                    Some(nv) => const_range_check(nv, eff),
                    None => Err("constant integer overflow"),
                }
            };
            Some(res.map(|v| (v, ty)))
        }
        Expr::Binary { op, left, right } => {
            let (l, lty) = match eval_const_int(left, ctx_ty, consts, depth + 1)? {
                Ok(pair) => pair,
                Err(err) => return Some(Err(err)),
            };
            let (r, rty) = match eval_const_int(right, ctx_ty, consts, depth + 1)? {
                Ok(pair) => pair,
                Err(err) => return Some(Err(err)),
            };
            let combined = combine_const_ty(lty, rty);
            let eff = combined.unwrap_or(ctx_ty);
            let res: Result<(i128, Option<&'static str>), &'static str> = match op.as_str() {
                "+" => l
                    .checked_add(r)
                    .ok_or("constant integer overflow")
                    .and_then(|v| const_range_check(v, eff))
                    .map(|v| (v, combined)),
                "-" => l
                    .checked_sub(r)
                    .ok_or("constant integer overflow")
                    .and_then(|v| const_range_check(v, eff))
                    .map(|v| (v, combined)),
                "*" => l
                    .checked_mul(r)
                    .ok_or("constant integer overflow")
                    .and_then(|v| const_range_check(v, eff))
                    .map(|v| (v, combined)),
                "/" => {
                    if r == 0 {
                        Err("constant integer division by zero")
                    } else {
                        l.checked_div(r)
                            .ok_or("constant integer overflow")
                            .and_then(|v| const_range_check(v, eff))
                            .map(|v| (v, combined))
                    }
                }
                "%" => {
                    if r == 0 {
                        Err("constant integer modulo by zero")
                    } else {
                        l.checked_rem(r)
                            .ok_or("constant integer overflow")
                            .and_then(|v| const_range_check(v, eff))
                            .map(|v| (v, combined))
                    }
                }
                "&" => Ok((wrap_to_int_ty(l & r, eff), combined)),
                "|" => Ok((wrap_to_int_ty(l | r, eff), combined)),
                "^" => Ok((wrap_to_int_ty(l ^ r, eff), combined)),
                "<<" | ">>" => {
                    // Width and result type come from the left operand.
                    let lhs_ty = lty.unwrap_or(ctx_ty);
                    let (_, _, width) = checked_int_range(lhs_ty);
                    if r < 0 || r >= width as i128 {
                        Err("constant integer overflow: shift out of range")
                    } else if op == "<<" {
                        // Bit-pattern result, matching runtime `<<`:
                        // 1i64 << 63 == INT64_MIN, not an overflow.
                        Ok((wrap_to_int_ty(l << (r as u32), lhs_ty), lty))
                    } else {
                        // i128 >> is arithmetic; for unsigned lhs_ty the
                        // value is non-negative, so it is logical too.
                        Ok((l >> (r as u32), lty))
                    }
                }
                _ => return None,
            };
            Some(res)
        }
        Expr::Call { callee, args, .. } => {
            let name = match callee.as_ref() {
                Expr::Ident(n) => n.as_str(),
                _ => return None,
            };
            if !matches!(
                name,
                "wrapping_add" | "wrapping_sub" | "wrapping_mul" | "wrapping_shl"
                    | "wrapping_shr"
            ) || args.len() != 2
            {
                return None;
            }
            let (l, lty) = match eval_const_int(&args[0], ctx_ty, consts, depth + 1)? {
                Ok(pair) => pair,
                Err(err) => return Some(Err(err)),
            };
            let (r, rty) = match eval_const_int(&args[1], ctx_ty, consts, depth + 1)? {
                Ok(pair) => pair,
                Err(err) => return Some(Err(err)),
            };
            let combined = combine_const_ty(lty, rty);
            let eff = combined.unwrap_or(ctx_ty);
            let (lo, _, width) = checked_int_range(eff);
            let v = match name {
                "wrapping_add" => wrap_to_int_ty(l.wrapping_add(r), eff),
                "wrapping_sub" => wrap_to_int_ty(l.wrapping_sub(r), eff),
                "wrapping_mul" => wrap_to_int_ty(l.wrapping_mul(r), eff),
                "wrapping_shl" => {
                    let m = ((r as u128) & ((width as u128) - 1)) as u32;
                    wrap_to_int_ty(l << m, eff)
                }
                _ => {
                    let m = ((r as u128) & ((width as u128) - 1)) as u32;
                    if lo < 0 {
                        wrap_to_int_ty(l, eff) >> m
                    } else {
                        (wrap_to_int_ty(l, eff) as u128 >> m) as i128
                    }
                }
            };
            Some(Ok((v, combined)))
        }
        _ => None,
    }
}

fn is_builtin_owned_type(ty: &str) -> bool {
    matches!(
        ty,
        "String" | "VecI64" | "VecF64" | "VecStr" | "MapI64" | "Tensor" | "Arena" | "Tape" | "MutexI64" | "ChannelI64"
    ) || ty.starts_with("Tensor<")
}

/// Skip leading effect rows (`@fs @net fn(..)`) in a borrowed type
/// string. Rows are a compile-time audit only and are erased before C
/// lowering, so `@fs fn(i64) -> i64` and `fn(i64) -> i64` are the same
/// C handle type. `strip_effect_rows` returns an owned string; this
/// borrowed-slice variant skips the prefix using the same
/// `KNOWN_EFFECTS` set. Rows nested inside the type (generic args,
/// tuple elements, fn params/returns) are erased by `resolve_ty`,
/// `parse_fn_ty`, `split_generic`, and `parse_tuple_ty`.
fn strip_row_prefix(mut ty: &str) -> &str {
    loop {
        let t = ty.trim_start();
        let Some(rest) = t.strip_prefix('@') else {
            return t;
        };
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if !KNOWN_EFFECTS.contains(&&rest[..end]) {
            return t;
        }
        ty = &rest[end..];
    }
}

fn strip_ref(ty: &str) -> (bool, bool, &str) {
    let t = strip_row_prefix(ty.trim());
    if let Some(rest) = t.strip_prefix('&') {
        let mut rest = rest.trim();
        // Lifetime `&'a T` / `&'a mut T` (erased in C).
        if let Some(lt) = rest.strip_prefix('\'') {
            let end = lt
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(lt.len());
            rest = lt[end..].trim();
        }
        if let Some(r) = rest.strip_prefix("mut ") {
            return (true, true, strip_row_prefix(r.trim()));
        }
        if let Some(r) = rest.strip_prefix("mut") {
            let r = r.trim();
            if !r.is_empty() {
                return (true, true, strip_row_prefix(r));
            }
        }
        return (true, false, strip_row_prefix(rest));
    }
    (false, false, t)
}

/// Trait name of a `dyn Trait` type (refs stripped), if any.
fn dyn_trait_of(ty: &str) -> Option<String> {
    let (_, _, inner) = strip_ref(ty);
    inner
        .strip_prefix("dyn ")
        .map(|r| r.trim().split('<').next().unwrap_or(r).trim().to_string())
}

fn dyn_c_name(trait_name: &str) -> String {
    format!("__ail_dyn_{}", sanitize_ident(trait_name))
}

/// Address-of for a lowered (C expr, AIL type) pair: references pass
/// through, values get `&(…)`. Blind `&{}` formatting produced `&(&(a))`
/// and `(&(arr)).len` invalid C (v2 slice 5).
fn addr_of(c: &str, ty: &str) -> String {
    if strip_ref(ty).0 { c.to_string() } else { format!("&({})", c) }
}

fn is_tensor_ty(ty: &str) -> bool {
    let inner = strip_ref(ty).2;
    inner == "Tensor" || inner.starts_with("Tensor<")
}

/// Builtin method table by receiver type string: `Some(arity)` for a
/// known builtin method on a builtin receiver, `None` otherwise.
/// Mirrors `builtin_method_arity` in ailc-typeck; codegen re-checks
/// so an unknown/wrong-arity builtin method call is an error at
/// lowering too, never a silent `0` with unevaluated arguments
/// (and never an index-past-args panic on a missing argument).
fn builtin_method_arity(inner: &str, method: &str) -> Option<usize> {
    let table: &[(&str, usize)] = if is_tensor_ty(inner) {
        &[
            ("sum", 0), ("mean", 0), ("clone", 0), ("relu", 0),
            ("tanh", 0), ("sigmoid", 0), ("transpose", 0),
            ("print", 0), ("get", 2), ("set", 3), ("free", 0),
        ]
    } else {
        match inner {
            "str" => &[
                ("as_str", 0), ("clone", 0), ("to_string", 0),
                ("len", 0), ("is_empty", 0), ("eq", 1),
                ("starts_with", 1), ("find", 1), ("slice", 2),
            ],
            "String" => &[
                ("len", 0), ("is_empty", 0), ("as_str", 0),
                ("clear", 0), ("clone", 0), ("push_str", 1),
                ("eq", 1), ("free", 0),
            ],
            "VecI64" | "VecF64" => &[
                ("len", 0), ("is_empty", 0), ("push", 1), ("pop", 0),
                ("get", 1), ("set", 2), ("clear", 0), ("sum", 0),
                ("min", 0), ("max", 0), ("contains", 1), ("clone", 0),
                ("free", 0), ("map", 1), ("filter", 1), ("fold", 2),
            ],
            "VecStr" => &[
                ("len", 0), ("is_empty", 0), ("push", 1), ("pop", 0),
                ("get", 1), ("set", 2), ("clear", 0), ("clone", 0),
                ("free", 0),
            ],
            "MapI64" => &[
                ("len", 0), ("is_empty", 0), ("set", 2), ("get", 1),
                ("has", 1), ("del", 1), ("clear", 0), ("keys", 0),
                ("clone", 0), ("free", 0),
            ],
            _ => return None,
        }
    };
    table.iter().find(|(m, _)| *m == method).map(|(_, a)| *a)
}

/// Receiver type strings with a fixed builtin method set (possibly
/// empty, e.g. scalars). User `impl` methods on the scalar/handle
/// types stay reachable through the user-impl lookup below.
fn is_builtin_receiver_ty(inner: &str) -> bool {
    is_tensor_ty(inner)
        || matches!(
            inner,
            "str" | "String" | "VecI64" | "VecF64" | "VecStr"
                | "MapI64" | "Arena" | "Mutex" | "Channel" | "bool"
                | "char" | "void" | "i8" | "i16" | "i32" | "i64"
                | "isize" | "u8" | "u16" | "u32" | "u64" | "usize"
                | "f32" | "f64"
        )
        || inner.starts_with('*')
        || inner.starts_with("fn(")
}

fn split_generic(ty: &str) -> Option<(String, Vec<String>)> {
    // Erase effect rows first: `Vec<@fs fn(i64) -> i64>` splits like the
    // rowless form, and `@fs fn(..) -> ..` is not mistaken for a generic.
    let erased = strip_effect_rows(ty);
    let t = erased.trim();
    // fn(P) -> R: the `->` must not be mistaken for a generic close.
    if t.starts_with("fn(") || t.starts_with("fn (") {
        return None;
    }
    let lt = t.find('<')?;
    if !t.ends_with('>') {
        return None;
    }
    let base = t[..lt].trim().to_string();
    let inner = &t[lt + 1..t.len() - 1];
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut depth = 0usize;
    let mut paren = 0usize;
    for ch in inner.chars() {
        match ch {
            '<' => { depth += 1; cur.push(ch); }
            '>' => {
                if !cur.ends_with('-') {
                    depth = depth.saturating_sub(1);
                }
                cur.push(ch);
            }
            '(' => { paren += 1; cur.push(ch); }
            ')' => { paren = paren.saturating_sub(1); cur.push(ch); }
            ',' if depth == 0 && paren == 0 => {
                let s = cur.trim().to_string();
                if !s.is_empty() { args.push(s); }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let s = cur.trim().to_string();
    if !s.is_empty() { args.push(s); }
    Some((base, args))
}

/// CRC-32 (IEEE) matching Python `zlib.crc32`, used to seed `@prop` state
/// per function name exactly as the Python compiler did.
fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn sanitize_ident(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    out
}

fn mangle_type_name(ty: &str) -> String {
    let erased = strip_effect_rows(ty);
    let (is_ref, is_mut, inner) = strip_ref(&erased);
    if is_ref {
        let p = if is_mut { "mutref_" } else { "ref_" };
        return format!("{}{}", p, mangle_type_name(inner));
    }
    if let Some((base, args)) = split_generic(inner) {
        let mut parts = vec![format!("Ail_{}", sanitize_ident(&base))];
        for a in args {
            parts.push(mangle_type_name(&a));
        }
        return parts.join("__");
    }
    sanitize_ident(inner)
}

fn split_commas_depth(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut a, mut pa, mut br) = (0i32, 0i32, 0i32);
    for ch in s.chars() {
        match ch {
            '<' => a += 1,
            '>' => a -= 1,
            '(' => pa += 1,
            ')' => pa -= 1,
            '[' => br += 1,
            ']' => br -= 1,
            ',' if a == 0 && pa == 0 && br == 0 => {
                let t = cur.trim().to_string();
                if !t.is_empty() { out.push(t); }
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    let t = cur.trim().to_string();
    if !t.is_empty() { out.push(t); }
    out
}

/// Parse `fn(P, ...) -> R` (return optional, defaults void). Effect
/// rows (`@fs fn(P) -> R`, including nested rows in params/returns)
/// are erased first, so a row-typed handle parses exactly like the
/// rowless form.
fn parse_fn_ty(ty: &str) -> Option<(Vec<String>, String)> {
    let erased = strip_effect_rows(ty);
    let t = erased.trim();
    let rest = t.strip_prefix("fn(")?;
    // find matching close paren
    let mut depth = 1i32;
    let mut close = None;
    for (i, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 { close = Some(i); break; }
            }
            _ => {}
        }
    }
    let close = close?;
    let params = split_commas_depth(&rest[..close]);
    let tail = rest[close + 1..].trim();
    let ret = tail.strip_prefix("->").map(|r| r.trim().to_string()).unwrap_or_else(|| "void".to_string());
    Some((params, ret))
}

fn parse_tuple_ty(ty: &str) -> Option<Vec<String>> {
    let erased = strip_effect_rows(ty);
    let t = erased.trim();
    if t.starts_with('(') && t.ends_with(')') && t.len() > 2 {
        let elems = split_commas_depth(&t[1..t.len() - 1]);
        if elems.len() >= 2 { return Some(elems); }
    }
    None
}

fn fn_handle_c_name(sig: &str) -> String {
    format!("__ail_cl_{}", sanitize_ident(&strip_effect_rows(sig)))
}

fn tuple_c_name(ty: &str) -> String {
    format!("__ail_tup_{}", sanitize_ident(&strip_effect_rows(ty)))
}

fn subst_type(ty: &str, map: &HashMap<String, String>) -> String {
    let (is_ref, is_mut, inner) = strip_ref(ty);
    if is_ref {
        let s = subst_type(inner, map);
        return if is_mut {
            format!("&mut {}", s)
        } else {
            format!("&{}", s)
        };
    }
    if let Some(rep) = map.get(inner) {
        return strip_effect_rows(rep);
    }
    if let Some((base, args)) = split_generic(inner) {
        let new_args: Vec<String> = args.iter().map(|a| subst_type(a, map)).collect();
        return format!("{}<{}>", base, new_args.join(", "));
    }
    if let Some(elems) = parse_tuple_ty(inner) {
        let new: Vec<String> = elems.iter().map(|a| subst_type(a, map)).collect();
        return format!("({})", new.join(", "));
    }
    if let Some((params, ret)) = parse_fn_ty(inner) {
        let new: Vec<String> = params.iter().map(|a| subst_type(a, map)).collect();
        return format!("fn({}) -> {}", new.join(", "), subst_type(&ret, map));
    }
    inner.to_string()
}

fn c_escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn is_c_std_header_fn(name: &str) -> bool {
    matches!(
        name,
        "puts"
            | "printf"
            | "fprintf"
            | "snprintf"
            | "strlen"
            | "strcmp"
            | "memcpy"
            | "memset"
            | "malloc"
            | "free"
            | "calloc"
            | "realloc"
            | "exit"
            | "abort"
            | "atoi"
            | "atof"
            | "abs"
            | "llabs"
            | "labs"
            | "div"
            | "rand"
            | "srand"
            | "qsort"
            | "bsearch"
            | "sin"
            | "cos"
            | "tan"
            | "exp"
            | "log"
            | "sqrt"
            | "pow"
            | "fabs"
            | "floor"
            | "ceil"
            | "tanh"
            | "atan2"
            | "fmod"
    ) || name.starts_with("ail_")
}

fn is_c_keyword(name: &str) -> bool {
    matches!(
        name,
        "auto"
            | "break"
            | "case"
            | "char"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extern"
            | "float"
            | "for"
            | "goto"
            | "if"
            | "inline"
            | "int"
            | "long"
            | "register"
            | "restrict"
            | "return"
            | "short"
            | "signed"
            | "sizeof"
            | "static"
            | "struct"
            | "switch"
            | "typedef"
            | "union"
            | "unsigned"
            | "void"
            | "volatile"
            | "while"
    )
}

fn c_var_name(name: &str) -> String {
    if is_c_keyword(name) {
        format!("__ail_v_{}", name)
    } else {
        name.to_string()
    }
}


/// Address of an iterated base value: refs already are pointers.
fn iter_addr(c: &str, ty: &str) -> String {
    if strip_ref(ty).0 { c.to_string() } else { format!("&{}", c) }
}

/// (len_fn, get_fn, elem_type) for iterable vec types.
fn vec_iter_parts(ty: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match ty {
        "VecI64" => Some(("ail_vec_i64_len", "ail_vec_i64_get", "i64")),
        "VecF64" => Some(("ail_vec_f64_len", "ail_vec_f64_get", "f64")),
        "VecStr" => Some(("ail_vec_str_len", "ail_vec_str_get", "str")),
        _ => None,
    }
}

/// Generic collection shape: `Vec<T>` / `HashMap<K, V>` (Phase 3 slice 2).
#[derive(Debug, Clone)]
enum CollKind {
    Vec(String),
    Map(String, String),
}

fn coll_parts(ty: &str) -> Option<CollKind> {
    let (_, _, inner) = strip_ref(ty);
    let (base, args) = split_generic(inner)?;
    match (base.as_str(), args.len()) {
        ("Vec", 1) => Some(CollKind::Vec(args[0].clone())),
        ("HashMap", 2) => Some(CollKind::Map(args[0].clone(), args[1].clone())),
        _ => None,
    }
}

fn is_generic_coll(ty: &str) -> bool {
    coll_parts(ty).is_some()
}

/// Element types that copy by value in iteration/get contexts. Owned
/// elements (String, structs, enums, collections) yield `&T` instead.
fn is_copy_elem(ty: &str) -> bool {
    matches!(
        strip_ref(ty).2,
        "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8" | "usize" | "isize" | "f64"
            | "f32" | "bool" | "str"
    )
}

fn item_ty_of(elem: &str) -> String {
    if is_copy_elem(elem) {
        elem.to_string()
    } else {
        format!("&{}", elem)
    }
}

// ── Closure Metadata ────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct ClosureInfo {
    env_struct: String,
    fn_name: String,
    captures: Vec<(String, String)>, // (var_name, ail_type)
    params: Vec<(String, String)>,   // (param_name, ail_type)
    ret_ty: String,
    body_code: String,
}

#[derive(Debug, Clone)]
struct OwnedLocal {
    c_name: String,
    live_flag: String,
    ail_ty: String,
}

#[derive(Debug, Clone)]
struct MonoEnum {
    c_name: String,
    ail_name: String,
    is_c_like: bool,
    variants: Vec<(String, Vec<String>)>, // (variant_name, concrete_payload_ail_types)
    discriminants: Vec<i64>, // C-like explicit/auto values, parallel to variants
}

#[derive(Debug, Clone)]
struct MonoColl {
    c_name: String,
    kind: CollKind,
}

#[derive(Debug, Clone)]
struct MonoStruct {
    c_name: String,
    ail_name: String,
    fields: Vec<(String, String)>,
}

// ── Main Codegen Context ────────────────────────────────────────────────

struct Codegen<'a> {
    prog: &'a ProgramSummary,
    opts: CodegenOptions,

    // Lookup tables
    struct_defs: HashMap<String, &'a StructDecl>,
    enum_defs: HashMap<String, &'a EnumDecl>,
    fn_defs: HashMap<String, &'a FnDecl>,
    extern_defs: HashMap<String, &'a FnDecl>,
    const_defs: HashMap<String, &'a ConstDecl>,
    // (type_name, method_name) -> FnDecl
    method_defs: HashMap<(String, String), &'a FnDecl>,
    // variant_name -> enum_name (for unambiguous unit/payload variants)
    variant_to_enum: HashMap<String, String>,

    // Monomorphized concrete structs & enums
    mono_structs: Vec<MonoStruct>,
    mono_struct_map: HashMap<String, usize>, // c_name -> index
    mono_enums: Vec<MonoEnum>,
    mono_enum_map: HashMap<String, usize>,   // c_name -> index
    mono_colls: Vec<MonoColl>,
    mono_coll_map: HashMap<String, usize>,   // c_name -> index
    registering: HashSet<String>,            // cycle guard for ensure_type_registered
    clone_needed: Vec<String>,               // ail types needing __ail_clone_* helpers
    eq_needed: Vec<String>,                  // ail types needing __ail_eq_* helpers

    // Monomorphized generic functions: (base_name, concrete_type_args) -> (mangled_c_name, FnDecl, subst_map)
    mono_fns: Vec<(String, FnDecl, HashMap<String, String>)>,
    mono_fn_seen: HashSet<String>,

    // Emitted closures (hoisted at file scope)
    closures: Vec<ClosureInfo>,
    next_closure_id: usize,
    // Fat closure handle signatures `fn(..) -> ..` needing typedefs
    fn_handle_sigs: Vec<String>,
    // Tuple types `(A, B)` needing typedefs
    tuple_tys: Vec<String>,
    // Named fns used as closure values: trampoline wrappers needed
    trampolines: Vec<String>,
    // dyn Trait objects (Phase 3 slice 4): traits needing typedefs and
    // (trait, concrete) pairs needing vtable + box constructor.
    dyn_traits: Vec<String>,
    dyn_boxes: Vec<(String, String)>,
    // Spawn helper fns (env struct + body), like closures
    spawn_helpers: Vec<ClosureInfo>,
    next_spawn_id: usize,
    cur_task_group: Option<String>,
    spawn_pending: bool,
    spawn_loop_depth: usize,
    next_tmp_id: usize,

    // Per-function state
    cur_fn_name: String,
    cur_fn_ret_ty: String,
    cur_fn_post_conds: Vec<(Expr, usize, usize)>,
    var_types: HashMap<String, String>,          // ail var -> ail type
    var_c_names: HashMap<String, String>,        // ail var -> c var name
    closure_vars: HashMap<String, usize>,        // ail var -> closure id
    cur_closure_captures: HashSet<String>,       // captures of closure being lowered
    scopes: Vec<Vec<OwnedLocal>>,                // active RAII scopes
    loop_scope_depths: Vec<usize>,               // scope depth at loop entry (for break/continue drops)
    type_subst: HashMap<String, String>,         // active generic type param subst
    stmts_buf: Vec<String>,                      // hoisted statements before current expression
    indent: usize,
    // Set only while lowering the literal operand of unary `-`, so
    // -128i8 / -9223372036854775808i64 are accepted even though the
    // positive magnitude alone does not fit the signed type.
    neg_min_literal_ok: bool,
}

impl<'a> Codegen<'a> {
    fn new(prog: &'a ProgramSummary, opts: CodegenOptions) -> Self {
        let mut struct_defs = HashMap::new();
        for s in &prog.structs {
            struct_defs.insert(s.name.clone(), s);
        }
        let mut enum_defs = HashMap::new();
        let mut variant_to_enum = HashMap::new();
        for e in &prog.enums {
            enum_defs.insert(e.name.clone(), e);
            for v in &e.variants {
                variant_to_enum
                    .entry(v.name.clone())
                    .or_insert_with(|| e.name.clone());
            }
        }
        let mut fn_defs = HashMap::new();
        for f in &prog.functions {
            fn_defs.insert(f.name.clone(), f);
        }
        let mut extern_defs = HashMap::new();
        for f in &prog.extern_fns {
            extern_defs.insert(f.name.clone(), f);
        }
        let mut const_defs = HashMap::new();
        for c in &prog.consts {
            const_defs.insert(c.name.clone(), c);
        }
        let mut method_defs = HashMap::new();
        for imp in &prog.impls {
            for m in &imp.methods {
                method_defs.insert((imp.target.clone(), m.name.clone()), m);
            }
        }

        Self {
            prog,
            opts,
            struct_defs,
            enum_defs,
            fn_defs,
            extern_defs,
            const_defs,
            method_defs,
            variant_to_enum,
            mono_structs: Vec::new(),
            mono_struct_map: HashMap::new(),
            mono_enums: Vec::new(),
            mono_enum_map: HashMap::new(),
            mono_colls: Vec::new(),
            mono_coll_map: HashMap::new(),
            registering: HashSet::new(),
            clone_needed: Vec::new(),
            eq_needed: Vec::new(),
            mono_fns: Vec::new(),
            mono_fn_seen: HashSet::new(),
            closures: Vec::new(),
            next_closure_id: 1,
            fn_handle_sigs: Vec::new(),
            tuple_tys: Vec::new(),
            trampolines: Vec::new(),
            dyn_traits: Vec::new(),
            dyn_boxes: Vec::new(),
            spawn_helpers: Vec::new(),
            next_spawn_id: 1,
            cur_task_group: None,
            spawn_pending: false,
            spawn_loop_depth: 0,
            next_tmp_id: 1,
            cur_fn_name: String::new(),
            cur_fn_ret_ty: "void".to_string(),
            cur_fn_post_conds: Vec::new(),
            var_types: HashMap::new(),
            var_c_names: HashMap::new(),
            closure_vars: HashMap::new(),
            cur_closure_captures: HashSet::new(),
            scopes: Vec::new(),
            loop_scope_depths: Vec::new(),
            type_subst: HashMap::new(),
            stmts_buf: Vec::new(),
            indent: 1,
            neg_min_literal_ok: false,
        }
    }

    fn fresh_tmp(&mut self, prefix: &str) -> String {
        let id = self.next_tmp_id;
        self.next_tmp_id += 1;
        format!("__ail_{}_{}", prefix, id)
    }

    fn pad(&self) -> String {
        "    ".repeat(self.indent)
    }

    fn resolve_ty(&self, ty: &str) -> String {
        let t = ty.trim();
        if t.is_empty() || t == "()" {
            return "void".to_string();
        }
        // Effect rows are erased before C lowering: `@fs fn(i64) -> i64`
        // and `fn(i64) -> i64` are the same C handle type. Erase before
        // substitution (a row would hide type params from subst_type)
        // and after (a substitution may introduce a row-typed handle).
        let erased = strip_effect_rows(t);
        if self.type_subst.is_empty() {
            erased
        } else {
            strip_effect_rows(&subst_type(&erased, &self.type_subst))
        }
    }

    fn c_type(&mut self, ail_ty: &str) -> String {
        let t = self.resolve_ty(ail_ty);
        // Raw pointers: `*mut T` -> `T*`, `*const T` -> `const T*`
        // (arena_alloc returns *mut i64; previously fell through to a
        // mangled struct name / scalar i64 and invalid C).
        if let Some(rest) = t.trim().strip_prefix("*mut") {
            let base_c = self.c_type(rest.trim());
            return format!("{}*", base_c);
        }
        if let Some(rest) = t.trim().strip_prefix("*const") {
            let base_c = self.c_type(rest.trim());
            return format!("const {}*", base_c);
        }
        let (is_ref, is_mut, inner) = strip_ref(&t);
        if is_ref {
            let base_c = self.c_type(inner);
            return if is_mut {
                format!("{}*", base_c)
            } else {
                format!("const {}*", base_c)
            };
        }
        if let Some(tname) = dyn_trait_of(inner) {
            if !self.dyn_traits.contains(&tname) {
                self.dyn_traits.push(tname.clone());
            }
            return dyn_c_name(&tname);
        }
        if let Some((params, ret)) = parse_fn_ty(inner) {
            // Canonicalize spacing so `fn(i64)->i64` and `fn(i64) -> i64`
            // are the same handle type.
            let sig = format!("fn({}) -> {}", params.join(", "), ret);
            if !self.fn_handle_sigs.contains(&sig) {
                self.fn_handle_sigs.push(sig.clone());
            }
            return fn_handle_c_name(&sig);
        }
        if let Some(elems) = parse_tuple_ty(inner) {
            let tt = format!("({})", elems.join(", "));
            if !self.tuple_tys.contains(&tt) {
                self.tuple_tys.push(tt.clone());
            }
            return tuple_c_name(&tt);
        }
        match inner {
            "i64" | "usize" | "isize" => "int64_t".to_string(),
            "i32" => "int32_t".to_string(),
            "i16" => "int16_t".to_string(),
            "i8" => "int8_t".to_string(),
            "u64" => "uint64_t".to_string(),
            "u32" => "uint32_t".to_string(),
            "u16" => "uint16_t".to_string(),
            "u8" => "uint8_t".to_string(),
            "f64" => "double".to_string(),
            "f32" => "float".to_string(),
            "bool" => "bool".to_string(),
            "str" => "const char*".to_string(),
            "void" | "()" | "" => "void".to_string(),
            "String" => "AilString".to_string(),
            "VecI64" => "AilVecI64".to_string(),
            "VecF64" => "AilVecF64".to_string(),
            "VecStr" => "AilVecStr".to_string(),
            "MapI64" => "AilMapI64".to_string(),
            "Tensor" => "AilTensor".to_string(),
            "Arena" => "AilArena".to_string(),
            "Tape" => "AilTape*".to_string(),
            "MutexI64" => "AilMutexI64*".to_string(),
            "ChannelI64" => "AilChannelI64*".to_string(),
            "TensorF32" => "AilTensorF32".to_string(),
            t if t.starts_with("Tensor<") => "AilTensor".to_string(),
            _ => {
                self.ensure_type_registered(inner);
                mangle_type_name(inner)
            }
        }
    }

    fn ensure_type_registered(&mut self, ty: &str) {
        let resolved = self.resolve_ty(ty);
        let (_, _, inner_owned) = strip_ref(&resolved);
        let inner = inner_owned;
        // Cycle guard: struct S { v: Vec<S> } registers S -> Vec<S> -> S.
        if !self.registering.insert(inner.to_string()) {
            return;
        }
        self.ensure_type_registered_inner(inner);
        self.registering.remove(inner);
    }

    fn ensure_type_registered_inner(&mut self, inner: &str) {
        if inner.starts_with("*mut") || inner.starts_with("*const") {
            return;
        }
        if let Some(tname) = dyn_trait_of(inner) {
            if !self.dyn_traits.contains(&tname) {
                self.dyn_traits.push(tname);
            }
            return;
        }
        if is_primitive_type(inner) || is_builtin_owned_type(inner) {
            return;
        }
        if parse_fn_ty(inner).is_some() {
            let _ = self.c_type(inner);
            return;
        }
        if let Some(elems) = parse_tuple_ty(inner) {
            let _ = self.c_type(inner);
            for e in &elems {
                self.ensure_type_registered(e);
            }
            return;
        }
        // Generic collections Vec<T> / HashMap<K, V>: monomorphized
        // C structs with generated ops (Phase 3 slice 2).
        if let Some(kind) = coll_parts(inner) {
            let c_name = mangle_type_name(inner);
            if self.mono_coll_map.contains_key(&c_name) {
                return;
            }
            let idx = self.mono_colls.len();
            self.mono_coll_map.insert(c_name.clone(), idx);
            self.mono_colls.push(MonoColl {
                c_name,
                kind: kind.clone(),
            });
            match &kind {
                CollKind::Vec(e) => self.ensure_type_registered(e),
                CollKind::Map(k, v) => {
                    self.ensure_type_registered(k);
                    self.ensure_type_registered(v);
                    // keys() returns Vec<K>
                    self.ensure_type_registered(&format!("Vec<{}>", k));
                }
            }
            return;
        }
        // Generic instantiation e.g. Option<i64>, Result<Cmd, StoreError>, Pair<i64>
        if let Some((base, args)) = split_generic(inner) {
            // Skip uninstantiated type variables
            for a in &args {
                if a.len() == 1 && a.chars().next().map_or(false, |c| c.is_ascii_uppercase()) {
                    return;
                }
            }
            for a in &args {
                self.ensure_type_registered(a);
            }
            if let Some(ed) = self.enum_defs.get(&base).copied() {
                let c_name = mangle_type_name(inner);
                if self.mono_enum_map.contains_key(&c_name) {
                    return;
                }
                let mut map = HashMap::new();
                for (tp, arg) in ed.type_params.iter().zip(args.iter()) {
                    map.insert(tp.name.clone(), arg.clone());
                }
                let mut variants = Vec::new();
                for v in &ed.variants {
                    let pts: Vec<String> = v
                        .payload_types
                        .iter()
                        .map(|p| subst_type(p, &map))
                        .collect();
                    for p in &pts {
                        self.ensure_type_registered(p);
                    }
                    variants.push((v.name.clone(), pts));
                }
                let idx = self.mono_enums.len();
                self.mono_enum_map.insert(c_name.clone(), idx);
                let discriminants = (0..variants.len() as i64).collect();
                self.mono_enums.push(MonoEnum {
                    c_name,
                    ail_name: inner.to_string(),
                    is_c_like: false,
                    variants,
                    discriminants,
                });
                return;
            }
            if let Some(sd) = self.struct_defs.get(&base).copied() {
                let c_name = mangle_type_name(inner);
                if self.mono_struct_map.contains_key(&c_name) {
                    return;
                }
                let mut map = HashMap::new();
                for (tp, arg) in sd.type_params.iter().zip(args.iter()) {
                    map.insert(tp.name.clone(), arg.clone());
                }
                let mut fields = Vec::new();
                for (fnm, fty) in &sd.fields {
                    let cf = subst_type(fty, &map);
                    self.ensure_type_registered(&cf);
                    fields.push((fnm.clone(), cf));
                }
                let idx = self.mono_structs.len();
                self.mono_struct_map.insert(c_name.clone(), idx);
                self.mono_structs.push(MonoStruct {
                    c_name,
                    ail_name: inner.to_string(),
                    fields,
                });
                return;
            }
            return;
        }

        // Non-generic enum
        if let Some(ed) = self.enum_defs.get(inner).copied() {
            if !ed.type_params.is_empty() {
                return;
            }
            let c_name = mangle_type_name(inner);
            if self.mono_enum_map.contains_key(&c_name) {
                return;
            }
            let is_c_like = ed.variants.iter().all(|v| v.payload_types.is_empty());
            let mut variants = Vec::new();
            let mut discriminants = Vec::new();
            let mut next_disc: i64 = 0;
            for v in &ed.variants {
                for p in &v.payload_types {
                    self.ensure_type_registered(p);
                }
                variants.push((v.name.clone(), v.payload_types.clone()));
                let d = v.value.unwrap_or(next_disc);
                discriminants.push(d);
                next_disc = d + 1;
            }
            let idx = self.mono_enums.len();
            self.mono_enum_map.insert(c_name.clone(), idx);
            self.mono_enums.push(MonoEnum {
                c_name,
                ail_name: inner.to_string(),
                is_c_like,
                variants,
                discriminants,
            });
            return;
        }

        // Non-generic struct
        if let Some(sd) = self.struct_defs.get(inner).copied() {
            if !sd.type_params.is_empty() {
                return;
            }
            let c_name = mangle_type_name(inner);
            if self.mono_struct_map.contains_key(&c_name) {
                return;
            }
            let mut fields = Vec::new();
            for (fnm, fty) in &sd.fields {
                self.ensure_type_registered(fty);
                fields.push((fnm.clone(), fty.clone()));
            }
            let idx = self.mono_structs.len();
            self.mono_struct_map.insert(c_name.clone(), idx);
            self.mono_structs.push(MonoStruct {
                c_name,
                ail_name: inner.to_string(),
                fields,
            });
        }
    }

    fn is_owned_type(&self, ty: &str) -> bool {
        self.is_owned_type_rec(ty, &mut HashSet::new())
    }

    fn is_owned_type_rec(&self, ty: &str, seen: &mut HashSet<String>) -> bool {
        let t = self.resolve_ty(ty);
        let (is_ref, _, inner) = strip_ref(&t);
        if is_ref {
            return false;
        }
        if is_builtin_owned_type(inner) || is_generic_coll(inner) {
            return true;
        }
        if parse_fn_ty(inner).is_some() {
            // Escaping closure handle owns its heap env (slice 3).
            return true;
        }
        if dyn_trait_of(inner).is_some() {
            // Trait object owns its heap box (slice 4).
            return true;
        }
        if is_primitive_type(inner) {
            return false;
        }
        let c_name = mangle_type_name(inner);
        if !seen.insert(c_name.clone()) {
            return false;
        }
        if let Some(&idx) = self.mono_struct_map.get(&c_name) {
            let ms = &self.mono_structs[idx];
            let base = split_generic(inner).map(|(b, _)| b).unwrap_or_else(|| inner.to_string());
            return ms.fields.iter().any(|(_, fty)| self.is_owned_type_rec(fty, seen))
                || self.method_defs.contains_key(&(base, "drop".to_string()));
        }
        if let Some(&idx) = self.mono_enum_map.get(&c_name) {
            let me = &self.mono_enums[idx];
            if me.is_c_like {
                return false;
            }
            return me.variants.iter().any(|(_, pts)| {
                pts.iter().any(|p| self.is_owned_type_rec(p, seen))
            });
        }
        false
    }

    fn drop_call_for_type(&self, ail_ty: &str, ptr_expr: &str) -> Option<String> {
        let t = self.resolve_ty(ail_ty);
        let (is_ref, _, inner) = strip_ref(&t);
        if is_ref {
            return None;
        }
        match inner {
            "String" => Some(format!("ail_string_free({});", ptr_expr)),
            "VecI64" => Some(format!("ail_vec_i64_free({});", ptr_expr)),
            "VecF64" => Some(format!("ail_vec_f64_free({});", ptr_expr)),
            "VecStr" => Some(format!("ail_vec_str_free({});", ptr_expr)),
            "MapI64" => Some(format!("ail_map_i64_free({});", ptr_expr)),
            "Tensor" => Some(format!("ail_tensor_free({});", ptr_expr)),
            t if t.starts_with("Tensor<") => Some(format!("ail_tensor_free({});", ptr_expr)),
            "Tape" => Some(format!("ail_tape_free(*({}));", ptr_expr)),
            "Arena" => Some(format!("ail_arena_free({});", ptr_expr)),
            // Copy-handle types: locally-created handles are RAII-freed;
            // params are excluded in emit_function (caller keeps ownership).
            "MutexI64" => Some(format!("ail_mutex_i64_free(*({}));", ptr_expr)),
            "ChannelI64" => Some(format!("ail_channel_i64_free(*({}));", ptr_expr)),
            t if dyn_trait_of(t).is_some() => Some(format!(
                "if (({0})->vt && ({0})->data) {{ ({0})->vt->__drop(({0})->data); ({0})->data = NULL; }}",
                ptr_expr
            )),
            t if is_generic_coll(t) => {
                Some(format!("__ail_coll_{}_drop({});", mangle_type_name(t), ptr_expr))
            }
            t if parse_fn_ty(t).is_some() => Some(format!(
                "if (({0})->drop) ({0})->drop(({0})->env);",
                ptr_expr
            )),
            _ => {
                if self.is_owned_type(inner) {
                    Some(format!("__ail_drop_{}({});", mangle_type_name(inner), ptr_expr))
                } else {
                    None
                }
            }
        }
    }

    // ── Top-Level Generation ────────────────────────────────────────────

    // ── Generic collection helpers (Phase 3 slice 2) ────────────────────

    fn need_clone(&mut self, ty: &str) {
        let t = self.resolve_ty(ty);
        if !self.clone_needed.contains(&t) {
            self.clone_needed.push(t);
        }
    }

    fn need_eq(&mut self, ty: &str) {
        let t = self.resolve_ty(ty);
        if !self.eq_needed.contains(&t) {
            self.eq_needed.push(t);
        }
    }

    /// Deep-clone expression for `*ptr` of type `ty`. Errors when an
    /// owned struct/enum has no clone method (typeck reports E0205;
    /// this is the codegen backstop so we never emit a shallow copy).
    fn clone_expr(&mut self, ty: &str, ptr: &str) -> Result<String, String> {
        let t = self.resolve_ty(ty);
        let (_, _, inner) = strip_ref(&t);
        let inner = inner.to_string();
        match inner.as_str() {
            "String" => return Ok(format!("ail_string_clone({})", ptr)),
            "VecI64" => return Ok(format!("ail_vec_i64_clone({})", ptr)),
            "VecF64" => return Ok(format!("ail_vec_f64_clone({})", ptr)),
            "VecStr" => return Ok(format!("ail_vec_str_clone({})", ptr)),
            "MapI64" => return Ok(format!("ail_map_i64_clone({})", ptr)),
            "Tensor" => return Ok(format!("ail_tensor_clone({})", ptr)),
            _ => {}
        }
        if is_generic_coll(&inner) {
            self.ensure_type_registered(&inner);
            return Ok(format!(
                "__ail_coll_{}_clone({})",
                mangle_type_name(&inner),
                ptr
            ));
        }
        if dyn_trait_of(&inner).is_some() {
            return Ok(format!(
                "(ail_panic(\"dyn Trait values are not Clone\"), (*({})))",
                ptr
            ));
        }
        if parse_fn_ty(&inner).is_some() {
            // Typeck rejects .clone() on handles (E0205); generated
            // collection clone helpers still reference this, so panic
            // loudly instead of shallow-copying the env pointer.
            return Ok(format!(
                "(ail_panic(\"closure handles are not Clone\"), (*({})))",
                ptr
            ));
        }
        if is_copy_elem(&inner) {
            return Ok(format!("(*({}))", ptr));
        }
        if let Some((base, args)) = split_generic(&inner) {
            if base == "Option" || base == "Result" || self.struct_defs.contains_key(&base)
                || self.enum_defs.contains_key(&base)
            {
                let _ = args;
                self.ensure_type_registered(&inner);
                self.need_clone(&inner);
                return Ok(format!("__ail_clone_{}({})", mangle_type_name(&inner), ptr));
            }
        }
        if parse_tuple_ty(&inner).is_some() {
            self.need_clone(&inner);
            return Ok(format!("__ail_clone_{}({})", mangle_type_name(&inner), ptr));
        }
        if self.struct_defs.contains_key(&inner) || self.enum_defs.contains_key(&inner) {
            if self
                .method_defs
                .contains_key(&(inner.clone(), "clone".to_string()))
            {
                return Ok(format!(
                    "__ail_fn_{}__clone({})",
                    sanitize_ident(&inner),
                    ptr
                ));
            }
            if !self.is_owned_type(&inner) {
                return Ok(format!("(*({}))", ptr));
            }
            return Err(format!(
                "E0205: {} clone needs @derive(Clone) on {}",
                inner, inner
            ));
        }
        Ok(format!("(*({}))", ptr))
    }

    /// Equality expression comparing `*a` and `*b` of type `ty`.
    fn eq_expr(&mut self, ty: &str, a: &str, b: &str) -> String {
        let t = self.resolve_ty(ty);
        let (_, _, inner) = strip_ref(&t);
        let inner = inner.to_string();
        match inner.as_str() {
            "str" => return format!("ail_str_eq(*({}), *({}))", a, b),
            "String" => return format!("ail_string_eq({}, {})", a, b),
            _ => {}
        }
        if dyn_trait_of(&inner).is_some() {
            // Trait-object identity: same box.
            return format!("(({0})->data == ({1})->data)", a, b);
        }
        if parse_fn_ty(&inner).is_some() {
            // Handle identity: same code + same env.
            return format!(
                "(({0})->fn == ({1})->fn && ({0})->env == ({1})->env)",
                a, b
            );
        }
        if is_copy_elem(&inner) {
            return format!("(*({}) == *({}))", a, b);
        }
        self.ensure_type_registered(&inner);
        self.need_eq(&inner);
        format!("__ail_eq_{}({}, {})", mangle_type_name(&inner), a, b)
    }

    /// Transitive closure of clone/eq helper needs, run after body
    /// emission and before assembly so prototypes cover every helper
    /// a definition may call.
    fn expand_clone_eq_needed(&mut self) {
        // Generated collection ops reference element clone/eq helpers
        // (contains/clone) even when user code never calls them.
        for mc in &self.mono_colls.clone() {
            match &mc.kind {
                CollKind::Vec(elem) => {
                    let _ = self.clone_expr(elem, "p");
                    let _ = self.eq_expr(elem, "a", "b");
                }
                CollKind::Map(_, v) => {
                    let _ = self.clone_expr(v, "p");
                    let _ = self.eq_expr(v, "a", "b");
                }
            }
        }
        let mut i = 0;
        while i < self.clone_needed.len() {
            let ty = self.clone_needed[i].clone();
            i += 1;
            let mut subs: Vec<String> = Vec::new();
            if let Some((base, args)) = split_generic(&ty) {
                if base == "Option" || base == "Result" {
                    subs.extend(args);
                } else if let Some(&idx) = self.mono_struct_map.get(&mangle_type_name(&ty)) {
                    subs.extend(self.mono_structs[idx].fields.iter().map(|(_, f)| f.clone()));
                } else if let Some(&idx) = self.mono_enum_map.get(&mangle_type_name(&ty)) {
                    for (_, pts) in &self.mono_enums[idx].variants {
                        subs.extend(pts.iter().cloned());
                    }
                }
            } else if let Some(elems) = parse_tuple_ty(&ty) {
                subs.extend(elems);
            }
            for st in subs {
                // Register nested helpers only where clone_expr would.
                let _ = self.clone_expr(&st, "p");
            }
        }
        let mut i = 0;
        while i < self.eq_needed.len() {
            let ty = self.eq_needed[i].clone();
            i += 1;
            let mut subs: Vec<String> = Vec::new();
            match coll_parts(&ty) {
                Some(CollKind::Vec(e)) => subs.push(e),
                Some(CollKind::Map(_, v)) => subs.push(v),
                None => {}
            }
            if let Some((base, args)) = split_generic(&ty) {
                if base == "Option" || base == "Result" {
                    subs.extend(args);
                } else if let Some(&idx) = self.mono_struct_map.get(&mangle_type_name(&ty)) {
                    subs.extend(self.mono_structs[idx].fields.iter().map(|(_, f)| f.clone()));
                } else if let Some(&idx) = self.mono_enum_map.get(&mangle_type_name(&ty)) {
                    for (_, pts) in &self.mono_enums[idx].variants {
                        subs.extend(pts.iter().cloned());
                    }
                }
            } else if let Some(elems) = parse_tuple_ty(&ty) {
                subs.extend(elems);
            } else if let Some(&idx) = self.mono_struct_map.get(&mangle_type_name(&ty)) {
                subs.extend(self.mono_structs[idx].fields.iter().map(|(_, f)| f.clone()));
            } else if let Some(&idx) = self.mono_enum_map.get(&mangle_type_name(&ty)) {
                for (_, pts) in &self.mono_enums[idx].variants {
                    subs.extend(pts.iter().cloned());
                }
            }
            for st in subs {
                let _ = self.eq_expr(&st, "a", "b");
            }
        }
    }

    fn coll_prefix(mc: &MonoColl) -> String {
        format!("__ail_coll_{}", mc.c_name)
    }

    fn emit_coll_protos(&mut self) -> String {
        let mut out = String::new();
        for mc in &self.mono_colls.clone() {
            let p = Self::coll_prefix(mc);
            let c = &mc.c_name;
            match &mc.kind {
                CollKind::Vec(elem) => {
                    let ect = self.c_type(elem);
                    let opt = format!("Option<{}>", elem);
                    self.ensure_type_registered(&opt);
                    let oct = self.c_type(&opt);
                    out.push_str(&format!("static inline AIL_UNUSED_FN {} {}_new(void);\n", c, p));
                    out.push_str(&format!("static inline AIL_UNUSED_FN void {}_push({}* v, {} x);\n", p, c, ect));
                    out.push_str(&format!("static inline AIL_UNUSED_FN {}* {}_get(const {}* v, int64_t i);\n", ect, p, c));
                    out.push_str(&format!("static inline AIL_UNUSED_FN {} {}_pop({}* v);\n", oct, p, c));
                    out.push_str(&format!("static inline AIL_UNUSED_FN void {}_set({}* v, int64_t i, {} x);\n", p, c, ect));
                    out.push_str(&format!("static inline AIL_UNUSED_FN void {}_clear({}* v);\n", p, c));
                    out.push_str(&format!("static inline AIL_UNUSED_FN void {}_drop({}* v);\n", p, c));
                    let xct = if ect.starts_with("const ") { format!("{}*", ect) } else { format!("const {}*", ect) };
                    out.push_str(&format!("static inline AIL_UNUSED_FN bool {}_contains(const {}* v, {} x);\n", p, c, xct));
                    out.push_str(&format!("static inline AIL_UNUSED_FN void {}_sort({}* v);\n", p, c));
                    out.push_str(&format!("static inline AIL_UNUSED_FN {} {}_clone(const {}* v);\n", c, p, c));
                }
                CollKind::Map(k, v) => {
                    let kct = if k == "str" { "const char*".to_string() } else { self.c_type(k) };
                    let vct = self.c_type(v);
                    let opt = format!("Option<&{}>", v);
                    self.ensure_type_registered(&opt);
                    let oct = self.c_type(&opt);
                    let keys_ty = if k == "str" {
                        "Vec<String>".to_string()
                    } else {
                        format!("Vec<{}>", k)
                    };
                    self.ensure_type_registered(&keys_ty);
                    let keys_ct = self.c_type(&keys_ty);
                    out.push_str(&format!("static inline AIL_UNUSED_FN {} {}_new(void);\n", c, p));
                    out.push_str(&format!("static inline AIL_UNUSED_FN bool {}_insert({}* m, {} key, {} val);\n", p, c, kct, vct));
                    out.push_str(&format!("static inline AIL_UNUSED_FN {} {}_get(const {}* m, {} key);\n", oct, p, c, kct));
                    out.push_str(&format!("static inline AIL_UNUSED_FN bool {}_has(const {}* m, {} key);\n", p, c, kct));
                    out.push_str(&format!("static inline AIL_UNUSED_FN bool {}_del({}* m, {} key);\n", p, c, kct));
                    out.push_str(&format!("static inline AIL_UNUSED_FN void {}_clear({}* m);\n", p, c));
                    out.push_str(&format!("static inline AIL_UNUSED_FN {} {}_keys(const {}* m);\n", keys_ct, p, c));
                    out.push_str(&format!("static inline AIL_UNUSED_FN void {}_drop({}* m);\n", p, c));
                    out.push_str(&format!("static inline AIL_UNUSED_FN {} {}_clone(const {}* m);\n", c, p, c));
                }
            }
        }
        for ty in &self.clone_needed.clone() {
            let ct = self.c_type(ty);
            out.push_str(&format!(
                "static inline AIL_UNUSED_FN {} __ail_clone_{}(const {}* p);\n",
                ct,
                mangle_type_name(ty),
                ct
            ));
        }
        for ty in &self.eq_needed.clone() {
            let ct = self.c_type(ty);
            out.push_str(&format!(
                "static inline AIL_UNUSED_FN bool __ail_eq_{}(const {}* a, const {}* b);\n",
                mangle_type_name(ty),
                ct,
                ct
            ));
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    fn emit_coll_defs(&mut self) -> Result<String, String> {
        let mut out = String::new();
        for mc in &self.mono_colls.clone() {
            let p = Self::coll_prefix(mc);
            let c = mc.c_name.clone();
            match &mc.kind {
                CollKind::Vec(elem) => {
                    let ect = self.c_type(elem);
                    let opt = format!("Option<{}>", elem);
                    let oct = self.c_type(&opt);
                    let otag = mangle_type_name(&opt);
                    let drop_elem = self
                        .drop_call_for_type(elem, "&v->data[i]")
                        .unwrap_or_default();
                    // Clone op is generated for every Vec<T>; when T is
                    // not Clone the op panics (typeck E0205 rejects the
                    // call site) instead of breaking the whole build.
                    let clone_elem = self.clone_expr(elem, "&v->data[i]").unwrap_or_else(|_| {
                        format!("(ail_panic(\"E0205: element type is not Clone\"), ({}){{0}})", ect)
                    });
                    let eq_raw = self.eq_expr(elem, "&v->data[i]", "x");
                    let eq_elem = strip_outer_parens(&eq_raw).to_string();
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN {c} {p}_new(void) {{ {c} v = {{ NULL, 0, 0 }}; return v; }}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN void {p}_push({c}* v, {ect} x) {{\n    if (v->len == v->cap) {{\n        int64_t nc = v->cap > 0 ? v->cap * 2 : 8;\n        {ect}* nd = ({ect}*)realloc(v->data, (size_t)nc * sizeof({ect}));\n        if (!nd) ail_panic(\"Vec OOM\");\n        v->data = nd; v->cap = nc;\n    }}\n    v->data[v->len++] = x;\n}}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN {ect}* {p}_get(const {c}* v, int64_t i) {{\n    if (i < 0 || i >= v->len) ail_panic(\"Vec index out of bounds\");\n    return &v->data[i];\n}}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN {oct} {p}_pop({c}* v) {{\n    {oct} o = {{0}};\n    if (v->len > 0) {{ v->len--; o.tag = {otag}_TAG_Some; o.data.v_Some.f0 = v->data[v->len]; }} else {{ o.tag = {otag}_TAG_None; }}\n    return o;\n}}\n"
                    ));
                    let drop_old = self
                        .drop_call_for_type(elem, "&v->data[i]")
                        .unwrap_or_default();
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN void {p}_set({c}* v, int64_t i, {ect} x) {{\n    if (i < 0 || i >= v->len) ail_panic(\"Vec index out of bounds\");\n    {drop_old}\n    v->data[i] = x;\n}}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN void {p}_clear({c}* v) {{\n    for (int64_t i = 0; i < v->len; i++) {{ {drop_elem} }}\n    v->len = 0;\n}}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN void {p}_drop({c}* v) {{\n    if (!v) return;\n    {p}_clear(v);\n    free(v->data);\n    v->data = NULL; v->len = 0; v->cap = 0;\n}}\n"
                    ));
                    let xct = if ect.starts_with("const ") {
                        format!("{}*", ect)
                    } else {
                        format!("const {}*", ect)
                    };
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN bool {p}_contains(const {c}* v, {xct} x) {{\n    for (int64_t i = 0; i < v->len; i++) {{ if ({eq_elem}) return true; }}\n    return false;\n}}\n"
                    ));
                    // sort: scalar/str/String only (typeck enforces)
                    match elem.as_str() {
                        "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8" | "usize"
                        | "isize" | "bool" | "f64" | "f32" => {
                            out.push_str(&format!(
                                "static int {p}_cmp(const void* a, const void* b) {{ {ect} x = *(const {ect}*)a; {ect} y = *(const {ect}*)b; return (x > y) - (x < y); }}\n"
                            ));
                            out.push_str(&format!(
                                "static inline AIL_UNUSED_FN void {p}_sort({c}* v) {{ if (v->len > 1) qsort(v->data, (size_t)v->len, sizeof({ect}), {p}_cmp); }}\n"
                            ));
                        }
                        "str" => {
                            out.push_str(&format!(
                                "static int {p}_cmp(const void* a, const void* b) {{ return strcmp(*(const char* const*)a, *(const char* const*)b); }}\n"
                            ));
                            out.push_str(&format!(
                                "static inline AIL_UNUSED_FN void {p}_sort({c}* v) {{ if (v->len > 1) qsort(v->data, (size_t)v->len, sizeof({ect}), {p}_cmp); }}\n"
                            ));
                        }
                        "String" => {
                            out.push_str(&format!(
                                "static int {p}_cmp(const void* a, const void* b) {{ return strcmp(ail_string_as_str((const AilString*)a), ail_string_as_str((const AilString*)b)); }}\n"
                            ));
                            out.push_str(&format!(
                                "static inline AIL_UNUSED_FN void {p}_sort({c}* v) {{ if (v->len > 1) qsort(v->data, (size_t)v->len, sizeof({ect}), {p}_cmp); }}\n"
                            ));
                        }
                        _ => {
                            out.push_str(&format!(
                                "static inline AIL_UNUSED_FN void {p}_sort({c}* v) {{ (void)v; ail_panic(\"Vec sort needs scalar/str/String elements\"); }}\n"
                            ));
                        }
                    }
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN {c} {p}_clone(const {c}* v) {{\n    {c} out = {p}_new();\n    for (int64_t i = 0; i < v->len; i++) {p}_push(&out, {clone_elem});\n    return out;\n}}\n\n"
                    ));
                }
                CollKind::Map(k, v) => {
                    let is_str = k == "str";
                    let kct = if is_str { "const char*".to_string() } else { self.c_type(k) };
                    let vct = self.c_type(v);
                    let opt = format!("Option<&{}>", v);
                    let oct = self.c_type(&opt);
                    let otag = mangle_type_name(&opt);
                    let hash = if is_str {
                        "(uint64_t)ail_str_hash(key ? key : \"\")".to_string()
                    } else {
                        "((uint64_t)key * UINT64_C(0x9e3779b97f4a7c15)) >> 33".to_string()
                    };
                    let key_eq = if is_str {
                        "strcmp(m->entries[idx].key, key ? key : \"\") == 0".to_string()
                    } else {
                        "m->entries[idx].key == key".to_string()
                    };
                    let key_store = if is_str {
                        "{ const char* ks = key ? key : \"\"; size_t kn = strlen(ks) + 1; char* kd = (char*)malloc(kn); if (!kd) ail_panic(\"HashMap OOM\"); memcpy(kd, ks, kn); m->entries[dst].key = kd; }"
                            .to_string()
                    } else {
                        "m->entries[dst].key = key;".to_string()
                    };
                    let key_free = if is_str {
                        "free(m->entries[i].key); m->entries[i].key = NULL;"
                    } else {
                        ""
                    };
                    let key_free_slot = if is_str {
                        "free(m->entries[slot].key); m->entries[slot].key = NULL;"
                    } else {
                        ""
                    };
                    let drop_val = self
                        .drop_call_for_type(v, "&m->entries[i].val")
                        .unwrap_or_default();
                    let drop_val_slot = self
                        .drop_call_for_type(v, "&m->entries[slot].val")
                        .unwrap_or_default();
                    let clone_val = self.clone_expr(v, "&m->entries[i].val").unwrap_or_else(|_| {
                        format!("(ail_panic(\"E0205: value type is not Clone\"), ({}){{0}})", vct)
                    });
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN {c} {p}_new(void) {{ {c} m = {{ NULL, 0, 0, 0 }}; return m; }}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN int64_t {p}_find(const {c}* m, {kct} key) {{\n    if (!m || m->cap == 0 || m->len == 0) return -1;\n    uint64_t mask = (uint64_t)(m->cap - 1);\n    uint64_t idx = {hash} & mask;\n    for (int64_t step = 0; step < m->cap; step++) {{\n        uint8_t st = m->entries[idx].state;\n        if (st == 0) return -1;\n        if (st == 1 && {key_eq}) return (int64_t)idx;\n        idx = (idx + 1) & mask;\n    }}\n    return -1;\n}}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN void {p}_rehash({c}* m, int64_t ncap) {{\n    {c}_entry* ne = ({c}_entry*)calloc((size_t)ncap, sizeof({c}_entry));\n    if (!ne) ail_panic(\"HashMap OOM\");\n    uint64_t mask = (uint64_t)(ncap - 1);\n    for (int64_t i = 0; i < m->cap; i++) {{\n        if (m->entries[i].state == 1) {{\n            {kct} key = m->entries[i].key;\n            uint64_t idx = {hash} & mask;\n            while (ne[idx].state == 1) idx = (idx + 1) & mask;\n            ne[idx] = m->entries[i];\n        }}\n    }}\n    free(m->entries);\n    m->entries = ne; m->cap = ncap; m->used = m->len;\n}}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN bool {p}_insert({c}* m, {kct} key, {vct} val) {{\n    if (m->cap == 0) {p}_rehash(m, 16);\n    else if ((m->used + 1) * 10 >= m->cap * 7) {p}_rehash(m, m->len * 2 >= m->cap ? m->cap * 2 : m->cap);\n    int64_t slot = {p}_find(m, key);\n    if (slot >= 0) {{ {drop_val_slot} m->entries[slot].val = val; return false; }}\n    uint64_t mask = (uint64_t)(m->cap - 1);\n    uint64_t idx = {hash} & mask;\n    int64_t first_tomb = -1;\n    while (true) {{\n        uint8_t st = m->entries[idx].state;\n        if (st == 0) {{\n            int64_t dst = first_tomb >= 0 ? first_tomb : (int64_t)idx;\n            if (m->entries[dst].state == 0) m->used++;\n            {key_store}\n            m->entries[dst].val = val;\n            m->entries[dst].state = 1;\n            m->len++;\n            return true;\n        }}\n        if (st == 2 && first_tomb < 0) first_tomb = (int64_t)idx;\n        idx = (idx + 1) & mask;\n    }}\n}}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN {oct} {p}_get(const {c}* m, {kct} key) {{\n    {oct} o = {{0}};\n    int64_t slot = {p}_find(m, key);\n    if (slot >= 0) {{ o.tag = {otag}_TAG_Some; o.data.v_Some.f0 = &m->entries[slot].val; }} else {{ o.tag = {otag}_TAG_None; }}\n    return o;\n}}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN bool {p}_has(const {c}* m, {kct} key) {{ return {p}_find(m, key) >= 0; }}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN bool {p}_del({c}* m, {kct} key) {{\n    int64_t slot = {p}_find(m, key);\n    if (slot < 0) return false;\n    {key_free_slot}\n    {drop_val_slot}\n    m->entries[slot].state = 2;\n    m->len--;\n    return true;\n}}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN void {p}_clear({c}* m) {{\n    if (!m || !m->entries) return;\n    for (int64_t i = 0; i < m->cap; i++) {{\n        if (m->entries[i].state == 1) {{ {key_free} {drop_val} }}\n        m->entries[i].state = 0;\n    }}\n    m->len = 0; m->used = 0;\n}}\n"
                    ));
                    // keys(): Vec<String> for str keys (owned snapshot),
                    // Vec<i64> for i64 keys.
                    if is_str {
                        let keys_ct = self.c_type("Vec<String>");
                        let keys_p = format!("__ail_coll_{}", mangle_type_name("Vec<String>"));
                        out.push_str(&format!(
                            "static inline AIL_UNUSED_FN {keys_ct} {p}_keys(const {c}* m) {{\n    {keys_ct} out = {keys_p}_new();\n    for (int64_t i = 0; i < m->cap; i++) if (m->entries[i].state == 1) {keys_p}_push(&out, ail_string_from(m->entries[i].key));\n    return out;\n}}\n"
                        ));
                    } else {
                        let keys_ty = format!("Vec<{}>", k);
                        let keys_ct = self.c_type(&keys_ty);
                        let keys_p = format!("__ail_coll_{}", mangle_type_name(&keys_ty));
                        out.push_str(&format!(
                            "static inline AIL_UNUSED_FN {keys_ct} {p}_keys(const {c}* m) {{\n    {keys_ct} out = {keys_p}_new();\n    for (int64_t i = 0; i < m->cap; i++) if (m->entries[i].state == 1) {keys_p}_push(&out, m->entries[i].key);\n    return out;\n}}\n"
                        ));
                    }
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN void {p}_drop({c}* m) {{\n    if (!m) return;\n    {p}_clear(m);\n    free(m->entries);\n    m->entries = NULL; m->len = 0; m->cap = 0; m->used = 0;\n}}\n"
                    ));
                    out.push_str(&format!(
                        "static inline AIL_UNUSED_FN {c} {p}_clone(const {c}* m) {{\n    {c} out = {p}_new();\n    for (int64_t i = 0; i < m->cap; i++) if (m->entries[i].state == 1) {p}_insert(&out, m->entries[i].key, {clone_val});\n    return out;\n}}\n\n"
                    ));
                }
            }
        }
        Ok(out)
    }

    fn emit_clone_eq_defs(&mut self) -> Result<String, String> {
        let mut out = String::new();
        for ty in &self.clone_needed.clone() {
            let ct = self.c_type(ty);
            let name = format!("__ail_clone_{}", mangle_type_name(ty));
            out.push_str(&format!(
                "static inline AIL_UNUSED_FN {} {}(const {}* p) {{\n    {} out = {{0}};\n",
                ct, name, ct, ct
            ));
            if let Some((base, _)) = split_generic(ty) {
                if base == "Option" || base == "Result" {
                    if let Some(&idx) = self.mono_enum_map.get(&mangle_type_name(ty)) {
                        let me = self.mono_enums[idx].clone();
                        out.push_str("    out.tag = p->tag;\n    switch (p->tag) {\n");
                        for (vname, pts) in &me.variants {
                            if pts.is_empty() {
                                continue;
                            }
                            out.push_str(&format!(
                                "        case {}_TAG_{}:\n",
                                me.c_name, vname
                            ));
                            for (fi, pt) in pts.iter().enumerate() {
                                let ce = self.clone_expr(
                                    pt,
                                    &format!("&p->data.v_{}.f{}", vname, fi),
                                )?;
                                out.push_str(&format!(
                                    "            out.data.v_{}.f{} = {};\n",
                                    vname, fi, ce
                                ));
                            }
                            out.push_str("            break;\n");
                        }
                        out.push_str("        default: break;\n    }\n");
                    }
                } else if let Some(&idx) = self.mono_struct_map.get(&mangle_type_name(ty)) {
                    let ms = self.mono_structs[idx].clone();
                    for (fnm, fty) in &ms.fields {
                        let ce = self.clone_expr(fty, &format!("&p->{}", c_var_name(fnm)))?;
                        out.push_str(&format!(
                            "    out.{} = {};\n",
                            c_var_name(fnm),
                            ce
                        ));
                    }
                } else if let Some(&idx) = self.mono_enum_map.get(&mangle_type_name(ty)) {
                    let me = self.mono_enums[idx].clone();
                    out.push_str("    out.tag = p->tag;\n    switch (p->tag) {\n");
                    for (vname, pts) in &me.variants {
                        if pts.is_empty() {
                            continue;
                        }
                        out.push_str(&format!("        case {}_TAG_{}:\n", me.c_name, vname));
                        for (fi, pt) in pts.iter().enumerate() {
                            let ce =
                                self.clone_expr(pt, &format!("&p->data.v_{}.f{}", vname, fi))?;
                            out.push_str(&format!(
                                "            out.data.v_{}.f{} = {};\n",
                                vname, fi, ce
                            ));
                        }
                        out.push_str("            break;\n");
                    }
                    out.push_str("        default: break;\n    }\n");
                }
            } else if let Some(elems) = parse_tuple_ty(ty) {
                for (i, et) in elems.iter().enumerate() {
                    let ce = self.clone_expr(et, &format!("&p->_{}", i))?;
                    out.push_str(&format!("    out._{} = {};\n", i, ce));
                }
            }
            out.push_str("    return out;\n}\n\n");
        }
        for ty in &self.eq_needed.clone() {
            let ct = self.c_type(ty);
            let name = format!("__ail_eq_{}", mangle_type_name(ty));
            out.push_str(&format!(
                "static inline AIL_UNUSED_FN bool {}(const {}* a, const {}* b) {{\n",
                name, ct, ct
            ));
            match coll_parts(ty) {
                Some(CollKind::Vec(elem)) => {
                    let ee = self.eq_expr(&elem, "&a->data[i]", "&b->data[i]");
                    out.push_str(&format!(
                        "    if (a->len != b->len) return false;\n    for (int64_t i = 0; i < a->len; i++) if (!({})) return false;\n    return true;\n",
                        ee
                    ));
                }
                Some(CollKind::Map(k, v)) => {
                    let p = format!("__ail_coll_{}", mangle_type_name(ty));
                    let ve = self.eq_expr(&v, "&a->entries[i].val", "&b->entries[slot].val");
                    let _ = k;
                    out.push_str(&format!(
                        "    if (a->len != b->len) return false;\n    for (int64_t i = 0; i < a->cap; i++) {{\n        if (a->entries[i].state != 1) continue;\n        int64_t slot = {}_find(b, a->entries[i].key);\n        if (slot < 0) return false;\n        if (!({})) return false;\n    }}\n    return true;\n",
                        p, ve
                    ));
                }
                None => {
                    if ty == "VecI64" || ty == "VecF64" {
                        let elem = if ty == "VecI64" { "i64" } else { "f64" };
                        let ee = self.eq_expr(elem, "&a->data[i]", "&b->data[i]");
                        out.push_str(&format!(
                            "    if (a->len != b->len) return false;\n    for (int64_t i = 0; i < a->len; i++) if (!({})) return false;\n    return true;\n",
                            ee
                        ));
                    } else if ty == "VecStr" {
                        out.push_str(
                            "    if (a->len != b->len) return false;\n    for (int64_t i = 0; i < a->len; i++) if (!ail_str_eq(a->data[i], b->data[i])) return false;\n    return true;\n",
                        );
                    } else if ty == "MapI64" {
                        out.push_str(
                            "    if (a->len != b->len) return false;\n    for (int64_t i = 0; i < a->cap; i++) {\n        if (a->states[i] != 1) continue;\n        if (!ail_map_i64_has(b, a->keys[i])) return false;\n        if (ail_map_i64_get(b, a->keys[i]) != a->vals[i]) return false;\n    }\n    return true;\n",
                        );
                    } else if let Some(&idx) = self.mono_struct_map.get(&mangle_type_name(ty)) {
                        let ms = self.mono_structs[idx].clone();
                        let base = split_generic(ty)
                            .map(|(b, _)| b)
                            .unwrap_or_else(|| ty.clone());
                        if split_generic(ty).is_none()
                            && self.method_defs.contains_key(&(base.clone(), "eq".to_string()))
                        {
                            out.push_str(&format!(
                                "    return __ail_fn_{}__eq(a, b);\n",
                                sanitize_ident(&base)
                            ));
                        } else if ms.fields.is_empty() {
                            out.push_str("    (void)a; (void)b; return true;\n");
                        } else {
                            let mut conds = Vec::new();
                            for (fnm, fty) in &ms.fields {
                                conds.push(self.eq_expr(
                                    fty,
                                    &format!("&a->{}", c_var_name(fnm)),
                                    &format!("&b->{}", c_var_name(fnm)),
                                ));
                            }
                            out.push_str(&format!("    return {};\n", conds.join(" && ")));
                        }
                    } else if let Some(&idx) = self.mono_enum_map.get(&mangle_type_name(ty)) {
                        let me = self.mono_enums[idx].clone();
                        if me.is_c_like {
                            out.push_str("    return *a == *b;\n");
                        } else {
                            out.push_str(
                                "    if (a->tag != b->tag) return false;\n    switch (a->tag) {\n",
                            );
                            for (vname, pts) in &me.variants {
                                if pts.is_empty() {
                                    continue;
                                }
                                let mut conds = Vec::new();
                                for (fi, pt) in pts.iter().enumerate() {
                                    conds.push(self.eq_expr(
                                        pt,
                                        &format!("&a->data.v_{}.f{}", vname, fi),
                                        &format!("&b->data.v_{}.f{}", vname, fi),
                                    ));
                                }
                                out.push_str(&format!(
                                    "        case {}_TAG_{}: return {};\n",
                                    me.c_name,
                                    vname,
                                    conds.join(" && ")
                                ));
                            }
                            out.push_str("        default: return true;\n    }\n");
                        }
                    } else if let Some(elems) = parse_tuple_ty(ty) {
                        let mut conds = Vec::new();
                        for (i, et) in elems.iter().enumerate() {
                            conds.push(self.eq_expr(
                                et,
                                &format!("&a->_{}", i),
                                &format!("&b->_{}", i),
                            ));
                        }
                        out.push_str(&format!("    return {};\n", conds.join(" && ")));
                    } else {
                        out.push_str("    return *a == *b;\n");
                    }
                }
            }
            out.push_str("}\n\n");
        }
        Ok(out)
    }

    fn generate(&mut self) -> Result<String, String> {
        // 1. Pre-register all non-generic structs, enums, and concrete types referenced in signatures
        for e in &self.prog.enums {
            if e.type_params.is_empty() {
                self.ensure_type_registered(&e.name);
            }
        }
        for s in &self.prog.structs {
            if s.type_params.is_empty() {
                self.ensure_type_registered(&s.name);
            }
        }
        for f in &self.prog.functions {
            if f.type_params.is_empty() {
                for (_, pt) in &f.param_types {
                    self.ensure_type_registered(pt);
                }
                self.ensure_type_registered(&f.return_type);
                self.scan_stmts_for_types(&f.body);
            }
        }
        for imp in &self.prog.impls {
            self.ensure_type_registered(&imp.target);
            for m in &imp.methods {
                for (_, pt) in &m.param_types {
                    if pt != "Self" && pt != "&Self" && pt != "&mut Self" {
                        self.ensure_type_registered(pt);
                    }
                }
                if m.return_type != "Self" {
                    self.ensure_type_registered(&m.return_type);
                }
                self.scan_stmts_for_types(&m.body);
            }
        }

        // 2. Emit function bodies first (into a buffer) so all closures and monomorphized
        //    generic types/functions discovered during body lowering are collected before header emission!
        let mut fn_protos = Vec::new();
        let mut fn_bodies = Vec::new();
        let mut has_diff_fns = false;

        // Non-generic free functions
        let fns: Vec<FnDecl> = self.prog.functions.clone();
        for f in &fns {
            if !f.type_params.is_empty() {
                continue;
            }
            let (proto, body) = self.emit_function(f, &format!("__ail_fn_{}", f.name), None)?;
            fn_protos.push(proto);
            fn_bodies.push(body);
            if f.is_diff {
                has_diff_fns = true;
                let (d_protos, d_bodies) = self.emit_diff_derivatives(f)?;
                fn_protos.extend(d_protos);
                fn_bodies.extend(d_bodies);
            }
        }

        // Impl methods
        let impls = self.prog.impls.clone();
        for imp in &impls {
            // Generic impls instantiate per concrete receiver on demand
            // (emit_method_call); emitting them verbatim leaks literal T.
            if self.struct_defs.get(&imp.target).map_or(false, |sd| !sd.type_params.is_empty())
                || self.enum_defs.get(&imp.target).map_or(false, |ed| !ed.type_params.is_empty())
            {
                continue;
            }
            for m in &imp.methods {
                let c_name = format!("__ail_fn_{}__{}", sanitize_ident(&imp.target), m.name);
                let (proto, body) = self.emit_function(m, &c_name, Some(&imp.target))?;
                fn_protos.push(proto);
                fn_bodies.push(body);
            }
        }

        // Monomorphized generic functions (worklist loop in case a mono fn calls another generic fn)
        let mut mono_idx = 0;
        while mono_idx < self.mono_fns.len() {
            let (c_name, fdecl, subst) = self.mono_fns[mono_idx].clone();
            mono_idx += 1;
            let saved_subst = std::mem::replace(&mut self.type_subst, subst);
            let (proto, body) = self.emit_function(&fdecl, &c_name, None)?;
            self.type_subst = saved_subst;
            fn_protos.push(proto);
            fn_bodies.push(body);
        }

        // Generic collections: register Option<T>/Option<&V>/Vec<K>
        // shapes the generated ops reference, then close clone/eq
        // helper needs transitively (new colls may appear via keys()).
        loop {
            let before = self.mono_colls.len();
            for mc in &self.mono_colls.clone() {
                match &mc.kind {
                    CollKind::Vec(elem) => {
                        self.ensure_type_registered(&format!("Option<{}>", elem));
                    }
                    CollKind::Map(k, v) => {
                        self.ensure_type_registered(&format!("Option<&{}>", v));
                        if k == "str" {
                            self.ensure_type_registered("Vec<String>");
                        } else {
                            self.ensure_type_registered(&format!("Vec<{}>", k));
                        }
                    }
                }
            }
            if self.mono_colls.len() == before {
                break;
            }
        }
        self.expand_clone_eq_needed();

        // Register fn-handle signatures reachable only from type
        // declarations (struct fields, enum payloads, coll elements)
        // so handle typedefs precede topo-sorted definitions.
        {
            let mut decl_tys: Vec<String> = Vec::new();
            for ms in &self.mono_structs {
                for (_, fty) in &ms.fields {
                    decl_tys.push(fty.clone());
                }
            }
            for me in &self.mono_enums {
                for (_, pts) in &me.variants {
                    decl_tys.extend(pts.iter().cloned());
                }
            }
            for mc in &self.mono_colls {
                match &mc.kind {
                    CollKind::Vec(e) => decl_tys.push(e.clone()),
                    CollKind::Map(k, v) => {
                        decl_tys.push(k.clone());
                        decl_tys.push(v.clone());
                    }
                }
            }
            for f in &self.prog.functions {
                if !f.type_params.is_empty() {
                    continue;
                }
                decl_tys.extend(f.param_types.iter().map(|(_, t)| t.clone()));
                decl_tys.push(f.return_type.clone());
            }
            for ty in &decl_tys {
                let _ = self.c_type(ty);
                if let Some((_, args)) = split_generic(ty) {
                    for a in &args {
                        let _ = self.c_type(a);
                        if let Some((_, inner_args)) = split_generic(a) {
                            for ia in &inner_args {
                                let _ = self.c_type(ia);
                            }
                        }
                    }
                }
                if let Some((ps, r)) = parse_fn_ty(ty) {
                    for pt in &ps {
                        let _ = self.c_type(pt);
                    }
                    let _ = self.c_type(&r);
                }
            }
        }
        // 3. Assemble final strict ISO C11 file in dependency order
        let mut out = String::with_capacity(16384);
        out.push_str("/* Generated by ailc-rs v1.0.0 — strict ISO C11 */\n");
        out.push_str("#include <stdint.h>\n");
        out.push_str("#include <stdbool.h>\n");
        out.push_str("#include <stddef.h>\n");
        out.push_str("#include <stdio.h>\n");
        out.push_str("#include <stdlib.h>\n");
        out.push_str("#include <string.h>\n");
        out.push_str("#include <math.h>\n");
        out.push_str("#include \"ail_runtime.h\"\n");
        // clang warns on unused static inline AIL_UNUSED_FN helpers; gcc does not.
        out.push_str("#if defined(__GNUC__) || defined(__clang__)\n#define AIL_UNUSED_FN __attribute__((unused))\n#define AIL_UNUSED_VAR __attribute__((unused))\n#else\n#define AIL_UNUSED_FN\n#define AIL_UNUSED_VAR\n#endif\n\n");

        // Dual number helpers if @diff is used
        if has_diff_fns {
            out.push_str(DUAL_RUNTIME_C);
            out.push('\n');
        }

        // Extern "C" declarations
        for ex in &self.prog.extern_fns {
            if is_c_std_header_fn(&ex.name) {
                continue;
            }
            let ret_c = self.c_type(&ex.return_type);
            let params_c: Vec<String> = if ex.param_types.is_empty() {
                vec!["void".to_string()]
            } else {
                ex.param_types
                    .iter()
                    .map(|(pn, pt)| format!("{} {}", self.c_type(pt), c_var_name(pn)))
                    .collect()
            };
            out.push_str(&format!("extern {} {}({});\n", ret_c, ex.name, params_c.join(", ")));
        }

        // C-like enums first
        for me in &self.mono_enums {
            if !me.is_c_like {
                continue;
            }
            out.push_str("typedef enum {\n");
            for (i, (vname, _)) in me.variants.iter().enumerate() {
                let d = me.discriminants.get(i).copied().unwrap_or(i as i64);
                out.push_str(&format!("    {}_{} = {},\n", me.c_name, vname, d));
            }
            out.push_str(&format!("}} {};\n\n", me.c_name));
        }

        // Forward typedefs so recursive types (struct S { v: Vec<S> })
        // and collection element pointers resolve in any order.
        for ms in &self.mono_structs.clone() {
            out.push_str(&format!("typedef struct __ail_t_{} {};\n", ms.c_name, ms.c_name));
        }
        for me in &self.mono_enums.clone() {
            if !me.is_c_like {
                out.push_str(&format!("typedef struct __ail_t_{} {};\n", me.c_name, me.c_name));
            }
        }
        for mc in &self.mono_colls.clone() {
            out.push_str(&format!("typedef struct __ail_t_{} {};\n", mc.c_name, mc.c_name));
            if let CollKind::Map(_, _) = mc.kind {
                out.push_str(&format!(
                    "typedef struct __ail_t_{}_entry {}_entry;\n",
                    mc.c_name, mc.c_name
                ));
            }
        }
        if !self.mono_structs.is_empty() || !self.mono_colls.is_empty() {
            out.push('\n');
        }

        // dyn Trait handle + vtable typedefs (Phase 3 slice 4), early
        // so struct fields and Vec<dyn Trait> see complete types.
        {
            let mut dyn_names = self.dyn_traits.clone();
            dyn_names.sort();
            dyn_names.dedup();
            for tname in &dyn_names {
                let td = self.prog.traits.iter().find(|t| &t.name == tname).cloned();
                let Some(td) = td else { continue };
                out.push_str(&format!("typedef struct {}_vt {{\n", dyn_c_name(tname)));
                for m in &td.methods {
                    let ret_c = self.c_type(&m.return_type);
                    let mut ps = vec!["void*".to_string()];
                    for (_, pt) in m.param_types.iter().skip(1) {
                        ps.push(self.c_type(pt));
                    }
                    out.push_str(&format!(
                        "    {} (*{})({});\n",
                        ret_c,
                        c_var_name(&m.name),
                        ps.join(", ")
                    ));
                }
                out.push_str("    void (*__drop)(void*);\n");
                out.push_str(&format!("}} {}_vt;\n", dyn_c_name(tname)));
                out.push_str(&format!(
                    "typedef struct {{ void* data; const {}_vt* vt; }} {};\n\n",
                    dyn_c_name(tname),
                    dyn_c_name(tname)
                ));
            }
        }

        // Fat closure handles (Phase 3 slice 3): fn + heap env + env
        // drop (NULL for named-fn trampolines). Emitted before the
        // topo-sorted types so fn-typed fields/elements are complete;
        // fn-ptr params/returns may name incomplete structs legally.
        for sig in &self.fn_handle_sigs.clone() {
            if let Some((params, ret)) = parse_fn_ty(sig) {
                let ret_c = self.c_type(&ret);
                let mut ps = vec!["void*".to_string()];
                for pt in &params {
                    ps.push(self.c_type(pt));
                }
                out.push_str(&format!(
                    "typedef struct {{ {} (*fn)({}); void* env; void (*drop)(void*); }} {};\n\n",
                    ret_c,
                    ps.join(", "),
                    fn_handle_c_name(sig)
                ));
            }
        }
        // Topologically emit structs, tagged enums, and collections
        let type_order = self.topo_sort_types();
        for (kind, idx) in type_order {
            if kind == 1 {
                let me = self.mono_enums[idx].clone();
                if me.is_c_like {
                    continue;
                }
                for (i, (vname, _)) in me.variants.iter().enumerate() {
                    out.push_str(&format!("#define {}_TAG_{} {}\n", me.c_name, vname, i));
                }
                out.push_str(&format!("struct __ail_t_{} {{\n", me.c_name));
                out.push_str("    int32_t tag;\n");
                let has_any_payload = me.variants.iter().any(|(_, pts)| !pts.is_empty());
                if has_any_payload {
                    out.push_str("    union {\n");
                    for (vname, pts) in &me.variants {
                        if pts.is_empty() {
                            continue;
                        }
                        out.push_str("        struct { ");
                        for (fi, pt) in pts.iter().enumerate() {
                            let ct = self.c_type(pt);
                            out.push_str(&format!("{} f{}; ", ct, fi));
                        }
                        out.push_str(&format!("}} v_{};\n", vname));
                    }
                    out.push_str("    } data;\n");
                }
                out.push_str("};\n\n");
            } else if kind == 2 {
                let mc = self.mono_colls[idx].clone();
                match &mc.kind {
                    CollKind::Vec(elem) => {
                        let ect = self.c_type(elem);
                        out.push_str(&format!(
                            "struct __ail_t_{} {{ {}* data; int64_t len; int64_t cap; }};\n\n",
                            mc.c_name, ect
                        ));
                    }
                    CollKind::Map(k, v) => {
                        let kct = if k == "str" {
                            "char*".to_string()
                        } else {
                            self.c_type(k)
                        };
                        let vct = self.c_type(v);
                        out.push_str(&format!(
                            "struct __ail_t_{}_entry {{ {} key; {} val; uint8_t state; }};\n",
                            mc.c_name, kct, vct
                        ));
                        out.push_str(&format!(
                            "struct __ail_t_{} {{ {}_entry* entries; int64_t len; int64_t cap; int64_t used; }};\n\n",
                            mc.c_name, mc.c_name
                        ));
                    }
                }
            } else {
                let ms = self.mono_structs[idx].clone();
                out.push_str(&format!("struct __ail_t_{} {{\n", ms.c_name));
                if ms.fields.is_empty() {
                    out.push_str("    int32_t _empty;\n");
                } else {
                    for (fnm, fty) in &ms.fields {
                        let ct = self.c_type(fty);
                        out.push_str(&format!("    {} {};\n", ct, c_var_name(fnm)));
                    }
                }
                out.push_str("};\n\n");
            }
        }

        // Tuple typedefs (after handles: tuples may contain fn).
        for tt in &self.tuple_tys.clone() {
            if let Some(elems) = parse_tuple_ty(tt) {
                out.push_str("typedef struct {\n");
                for (i, e) in elems.iter().enumerate() {
                    out.push_str(&format!("    {} _{};\n", self.c_type(e), i));
                }
                out.push_str(&format!("}} {};\n\n", tuple_c_name(tt)));
            }
        }
        // Closure env typedefs + prototypes before any closure body, so
        // nested closures can reference inner env types (v2 slice 5).
        for (ci, cl) in self.closures.clone().iter().enumerate() {
            if cl.env_struct.is_empty() { continue; }
            out.push_str("typedef struct {\n");
            if cl.captures.is_empty() {
                out.push_str("    int32_t _empty;\n");
            } else {
                for (cn, cty) in &cl.captures {
                    out.push_str(&format!("    {} {};\n", self.c_type(cty), c_var_name(cn)));
                    if self.is_owned_type(cty) {
                        out.push_str(&format!(
                            "    bool __ail_consumed_{};\n",
                            c_var_name(cn)
                        ));
                    }
                }
            }
            out.push_str(&format!("}} {};\n", cl.env_struct));
            let ret_c = self.c_type(&cl.ret_ty);
            let mut ps = vec!["void* __env_ptr".to_string()];
            for (pn, pty) in &cl.params {
                ps.push(format!("{} {}", self.c_type(pty), c_var_name(pn)));
            }
            out.push_str(&format!("static {} {}({});\n", ret_c, cl.fn_name, ps.join(", ")));
            out.push_str(&format!(
                "static inline AIL_UNUSED_FN void __ail_env_clear_{}(void* __env_ptr);\n",
                ci + 1
            ));
            out.push_str(&format!(
                "static inline AIL_UNUSED_FN void __ail_env_drop_{}(void* __env_ptr);\n\n",
                ci + 1
            ));
        }

        for cl in &self.spawn_helpers.clone() {
            if cl.env_struct.is_empty() { continue; }
            out.push_str("typedef struct {\n");
            if cl.captures.is_empty() {
                out.push_str("    int32_t _empty;\n");
            } else {
                for (cn, cty) in &cl.captures {
                    out.push_str(&format!("    {} {};\n", self.c_type(cty), c_var_name(cn)));
                }
            }
            out.push_str(&format!("}} {};\n", cl.env_struct));
            out.push_str(&format!("static void* {}(void* __env_ptr);\n\n", cl.fn_name));
        }

        // Forward declarations for all user functions (so closures and mutual recursion work)
        for proto in &fn_protos {
            out.push_str(proto);
            out.push_str(";\n");
        }
        if !fn_protos.is_empty() {
            out.push('\n');
        }

        // Trampolines for named fns used as closure values
        for tname in &self.trampolines.clone() {
            if let Some(fd) = self.fn_defs.get(tname).copied() {
                let ret_c = self.c_type(&fd.return_type);
                let mut ps = vec!["void* __env_ptr".to_string()];
                let mut acs = Vec::new();
                for (pn, pt) in &fd.param_types {
                    ps.push(format!("{} {}", self.c_type(pt), c_var_name(pn)));
                    acs.push(c_var_name(pn));
                }
                out.push_str(&format!("static {} __ail_tramp_{}({}) {{\n", ret_c, tname, ps.join(", ")));
                out.push_str("    (void)__env_ptr;\n");
                if ret_c == "void" {
                    out.push_str(&format!("    __ail_fn_{}({});\n", tname, acs.join(", ")));
                } else {
                    out.push_str(&format!("    return __ail_fn_{}({});\n", tname, acs.join(", ")));
                }
                out.push_str("}\n\n");
            }
        }

        // Collection op + clone/eq prototypes (definitions below,
        // after drop helpers they may call)
        let coll_protos = self.emit_coll_protos();
        out.push_str(&coll_protos);
        // Drop helper prototypes (mutual recursion via collections)
        for ms in &self.mono_structs.clone() {
            let base = split_generic(&ms.ail_name).map(|(b, _)| b).unwrap_or_else(|| ms.ail_name.clone());
            if self.is_owned_type(&ms.ail_name)
                || self.method_defs.contains_key(&(base, "drop".to_string()))
            {
                out.push_str(&format!(
                    "static inline AIL_UNUSED_FN void __ail_drop_{}({}* p);\n",
                    ms.c_name, ms.c_name
                ));
            }
        }
        for me in &self.mono_enums.clone() {
            if !me.is_c_like && self.is_owned_type(&me.ail_name) {
                out.push_str(&format!(
                    "static inline AIL_UNUSED_FN void __ail_drop_{}({}* p);\n",
                    me.c_name, me.c_name
                ));
            }
        }
        out.push('\n');

        // Recursive RAII drop helpers for structs and tagged enums containing owned fields
        for ms in &self.mono_structs.clone() {
            let base = split_generic(&ms.ail_name).map(|(b, _)| b).unwrap_or_else(|| ms.ail_name.clone());
            if self.is_owned_type(&ms.ail_name)
                || self.method_defs.contains_key(&(base, "drop".to_string()))
            {
                out.push_str(&format!("static inline AIL_UNUSED_FN void __ail_drop_{}({}* p) {{\n", ms.c_name, ms.c_name));
                // User `fn drop(&mut self)` hook runs before field drops.
                let base = split_generic(&ms.ail_name).map(|(b, _)| b).unwrap_or_else(|| ms.ail_name.clone());
                if self.method_defs.contains_key(&(base.clone(), "drop".to_string())) {
                    out.push_str(&format!("    __ail_fn_{}__drop(p);\n", sanitize_ident(&base)));
                }
                for (fnm, fty) in ms.fields.iter().rev() {
                    if let Some(dc) = self.drop_call_for_type(fty, &format!("&p->{}", c_var_name(fnm))) {
                        out.push_str(&format!("    {}\n", dc));
                    }
                }
                out.push_str("}\n\n");
            }
        }
        for me in &self.mono_enums.clone() {
            if !me.is_c_like && self.is_owned_type(&me.ail_name) {
                out.push_str(&format!("static inline AIL_UNUSED_FN void __ail_drop_{}({}* p) {{\n", me.c_name, me.c_name));
                out.push_str("    switch (p->tag) {\n");
                for (vname, pts) in &me.variants {
                    let owned_fields: Vec<(usize, &String)> = pts
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| self.is_owned_type(p))
                        .collect();
                    if owned_fields.is_empty() {
                        continue;
                    }
                    out.push_str(&format!("        case {}_TAG_{}:\n", me.c_name, vname));
                    for (fi, pt) in owned_fields.into_iter().rev() {
                        if let Some(dc) = self.drop_call_for_type(pt, &format!("&p->data.v_{}.f{}", vname, fi)) {
                            out.push_str(&format!("            {}\n", dc));
                        }
                    }
                    out.push_str("            break;\n");
                }
                out.push_str("        default: break;\n");
                out.push_str("    }\n");
                out.push_str("}\n\n");
            }
        }

        // Generic collection op + clone/eq helper definitions
        let coll_defs = self.emit_coll_defs()?;
        out.push_str(&coll_defs);
        let clone_eq_defs = self.emit_clone_eq_defs()?;
        out.push_str(&clone_eq_defs);

        // dyn Trait vtables + box constructors (Phase 3 slice 4).
        {
            let boxes = self.dyn_boxes.clone();
            for (tname, concrete) in &boxes {
                let td = self
                    .prog
                    .traits
                    .iter()
                    .find(|t| &t.name == tname)
                    .cloned()
                    .ok_or_else(|| format!("E0202: unknown trait {} in dyn {}", tname, tname))?;
                let cct = self.c_type(concrete);
                let mangled = mangle_type_name(concrete);
                let mut vt_fields: Vec<String> = Vec::new();
                for m in &td.methods {
                    let has_method = self
                        .method_defs
                        .contains_key(&(concrete.clone(), m.name.clone()));
                    if !has_method {
                        return Err(format!(
                            "E0205: dyn {} needs an explicit impl of {} for {} (default trait methods are not dyn-dispatched yet)",
                            tname, m.name, concrete
                        ));
                    }
                    let wname = format!(
                        "__ail_vt_{}_{}_{}",
                        sanitize_ident(tname),
                        mangled,
                        c_var_name(&m.name)
                    );
                    let ret_c = self.c_type(&m.return_type);
                    let mut ps = vec!["void* __self".to_string()];
                    let mut acs: Vec<String> = Vec::new();
                    for (i, (_pn, pt)) in m.param_types.iter().enumerate().skip(1) {
                        let an = format!("__a{}", i);
                        ps.push(format!("{} {}", self.c_type(pt), an));
                        acs.push(an);
                    }
                    let self_kind = match m.param_types.first() {
                        Some((pn, pt)) if pn == "self" && pt.starts_with("&mut") => "mut",
                        Some((pn, pt)) if pn == "self" && pt.starts_with('&') => "ref",
                        _ => "value",
                    };
                    let call_args = if acs.is_empty() {
                        String::new()
                    } else {
                        format!(", {}", acs.join(", "))
                    };
                    let ret_prefix = if m.return_type.trim() == "void" {
                        ""
                    } else {
                        "return "
                    };
                    out.push_str(&format!(
                        "static {} {}({}) {{\n",
                        ret_c,
                        wname,
                        ps.join(", ")
                    ));
                    match self_kind {
                        "ref" => out.push_str(&format!(
                            "    {}__ail_fn_{}__{}((const {}*)__self{});\n",
                            ret_prefix,
                            sanitize_ident(concrete),
                            c_var_name(&m.name),
                            cct,
                            call_args
                        )),
                        "mut" => out.push_str(&format!(
                            "    {}__ail_fn_{}__{}(({}*)__self{});\n",
                            ret_prefix,
                            sanitize_ident(concrete),
                            c_var_name(&m.name),
                            cct,
                            call_args
                        )),
                        _ => {
                            out.push_str(&format!(
                                "    {} __v = *({}*)__self;\n    free(__self);\n",
                                cct, cct
                            ));
                            out.push_str(&format!(
                                "    {}__ail_fn_{}__{}(__v{});\n",
                                ret_prefix,
                                sanitize_ident(concrete),
                                c_var_name(&m.name),
                                call_args
                            ));
                        }
                    }
                    out.push_str("}\n");
                    vt_fields.push(wname);
                }
                let drop_name = format!(
                    "__ail_vt_{}_{}___drop",
                    sanitize_ident(tname),
                    mangled
                );
                out.push_str(&format!(
                    "static void {}(void* __p) {{ if (!__p) return; ",
                    drop_name
                ));
                if let Some(dc) = self.drop_call_for_type(concrete, &format!("({}*)__p", cct)) {
                    out.push_str(&dc);
                    out.push_str(" ");
                }
                out.push_str("free(__p); }\n");
                vt_fields.push(drop_name);
                out.push_str(&format!(
                    "static const {}_vt __ail_vt_{}_{} = {{ {} }};\n",
                    dyn_c_name(tname),
                    sanitize_ident(tname),
                    mangled,
                    vt_fields.join(", ")
                ));
                out.push_str(&format!(
                    "static {} __ail_box_{}_{}({} __v) {{ {}* __p = ({}*)malloc(sizeof({})); *__p = __v; {} __h; __h.data = __p; __h.vt = &__ail_vt_{}_{}; return __h; }}\n\n",
                    dyn_c_name(tname),
                    sanitize_ident(tname),
                    mangled,
                    cct,
                    cct,
                    cct,
                    cct,
                    dyn_c_name(tname),
                    sanitize_ident(tname),
                    mangled
                ));
            }
        }

        // Top-level constants. Integer const expressions (including
        // references to other integer consts and wrapping_* calls) are
        // folded here with checked arithmetic: overflow, division by
        // zero, and out-of-range shift counts are compile errors,
        // never wrapping or UB C constants.
        let const_map: HashMap<String, &ConstDecl> =
            self.prog.consts.iter().map(|c| (c.name.clone(), c)).collect();
        for c in &self.prog.consts.clone() {
            let ct = self.c_type(&c.ty);
            let ctx_ty = if c.ty.is_empty() {
                Some("i64")
            } else {
                checked_int_ty(&c.ty)
            };
            let cv = match ctx_ty {
                Some(ctx) => match eval_const_int(&c.value, ctx, &const_map, 0) {
                    Some(Ok((v, _))) => {
                        let (lo, hi, _) = checked_int_range(ctx);
                        if v < lo || v > hi {
                            return Err(format!(
                                "constant integer overflow in const {}: value {} does not fit {}",
                                c.name,
                                v,
                                if c.ty.is_empty() { "i64" } else { &c.ty }
                            ));
                        }
                        match ctx {
                            "i8" => format!("((int8_t){})", v),
                            "u8" => format!("((uint8_t){})", v),
                            "i16" => format!("((int16_t){})", v),
                            "u16" => format!("((uint16_t){})", v),
                            "i32" => format!("((int32_t){})", v),
                            "u32" => format!("UINT32_C({})", v),
                            "u64" => format!("UINT64_C({})", v),
                            _ if v == i64::MIN as i128 => "INT64_MIN".to_string(),
                            _ => format!("INT64_C({})", v),
                        }
                    }
                    Some(Err(kind)) => {
                        return Err(format!("{} in const {}", kind, c.name));
                    }
                    None => self.emit_const_expr(&c.value),
                },
                None => self.emit_const_expr(&c.value),
            };
            out.push_str(&format!(
                "static const {} __ail_const_{} AIL_UNUSED_VAR = {};\n",
                ct, c.name, cv
            ));
        }
        if !self.prog.consts.is_empty() {
            out.push('\n');
        }

        // Closure env clear/drop definitions: owned captures drop
        // exactly once (consumed FnOnce captures skipped); drop also
        // frees the heap env. Clear serves stack-env combinators.
        for (ci, cl) in self.closures.clone().iter().enumerate() {
            if cl.env_struct.is_empty() { continue; }
            out.push_str(&format!(
                "static inline AIL_UNUSED_FN void __ail_env_clear_{}(void* __env_ptr) {{\n",
                ci + 1
            ));
            out.push_str("    if (!__env_ptr) return;\n");
            out.push_str(&format!(
                "    {}* __env = ({}*)__env_ptr;\n",
                cl.env_struct, cl.env_struct
            ));
            out.push_str("    (void)__env;\n");
            for (cn, cty) in cl.captures.iter().rev() {
                if let Some(dc) =
                    self.drop_call_for_type(cty, &format!("&__env->{}", c_var_name(cn)))
                {
                    out.push_str(&format!(
                        "    if (!__env->__ail_consumed_{}) {{ {} }}\n",
                        c_var_name(cn),
                        dc
                    ));
                }
            }
            out.push_str("}\n");
            out.push_str(&format!(
                "static inline AIL_UNUSED_FN void __ail_env_drop_{}(void* __env_ptr) {{\n",
                ci + 1
            ));
            out.push_str(&format!("    __ail_env_clear_{}(__env_ptr);\n", ci + 1));
            out.push_str("    free(__env_ptr);\n");
            out.push_str("}\n\n");
        }

        // Hoisted closure bodies (env typedefs + protos emitted earlier)
        for cl in &self.closures.clone() {
            if cl.env_struct.is_empty() { continue; }
            let ret_c = self.c_type(&cl.ret_ty);
            let mut ps = vec!["void* __env_ptr".to_string()];
            for (pn, pty) in &cl.params {
                ps.push(format!("{} {}", self.c_type(pty), c_var_name(pn)));
            }
            out.push_str(&format!("static {} {}({}) {{\n", ret_c, cl.fn_name, ps.join(", ")));
            if cl.captures.is_empty() {
                out.push_str("    (void)__env_ptr;\n");
            } else {
                out.push_str(&format!("    {}* __env = ({}*)__env_ptr;\n", cl.env_struct, cl.env_struct));
                out.push_str("    (void)__env;\n");
                // FnOnce runtime guard: a consumed capture means this
                // closure already ran (aliased second call).
                for (cn, cty) in &cl.captures {
                    if self.is_owned_type(cty) {
                        out.push_str(&format!(
                            "    if (__env->__ail_consumed_{}) ail_panic(\"FnOnce closure called twice\");\n",
                            c_var_name(cn)
                        ));
                    }
                }
            }
            out.push_str(&cl.body_code);
            out.push_str("}\n\n");
        }

        // Spawn helper bodies
        for cl in &self.spawn_helpers.clone() {
            if cl.env_struct.is_empty() { continue; }
            out.push_str(&format!("static void* {}(void* __env_ptr) {{\n", cl.fn_name));
            if cl.captures.is_empty() {
                out.push_str("    (void)__env_ptr;\n");
            } else {
                out.push_str(&format!("    {}* __env = ({}*)__env_ptr;\n", cl.env_struct, cl.env_struct));
                for (cn, cty) in &cl.captures {
                    out.push_str(&format!(
                        "    {} {} = __env->{};\n    (void){};\n",
                        self.c_type(cty),
                        c_var_name(cn),
                        c_var_name(cn),
                        c_var_name(cn)
                    ));
                }
                out.push_str("    free(__env);\n");
            }
            out.push_str(&cl.body_code);
            out.push_str("    return NULL;\n}\n\n");
        }

        // Function definitions
        for body in &fn_bodies {
            out.push_str(body);
            out.push('\n');
        }

        // C entrypoint: `@test`/`@prop` runner in test mode, `@bench`
        // runner in bench mode, else `main`
        if self.opts.test_mode {
            out.push_str(&self.emit_test_runner());
        } else if self.opts.bench_mode {
            out.push_str(&self.emit_bench_runner());
        } else if let Some(mf) = self.fn_defs.get("main").copied() {
            out.push_str("int main(int argc, char** argv) {\n");
            out.push_str("    ail_init_args(argc, argv);\n");
            let ret = mf.return_type.trim();
            if ret.is_empty() || ret == "void" || ret == "()" {
                out.push_str("    __ail_fn_main();\n");
                out.push_str("    return 0;\n");
            } else {
                out.push_str("    return (int)__ail_fn_main();\n");
            }
            out.push_str("}\n");
        }

        Ok(out)
    }

    /// `@bench` runner entrypoint (v2 Phase 2). Python's bench mode ran
    /// each bench fn once and printed total ms; this runner does warmup
    /// iterations (iters/10, clamped 1..=1000) then timed iterations and
    /// prints one JSON line per bench:
    /// `{"name":...,"iters":N,"warmup":W,"ns_per_iter":X,"total_ns":T}`.
    /// `--ail-bench <name> <iters>` runs a single bench (process
    /// isolation per bench, like `ailc-rs test`); no args runs all with
    /// the default iteration count. Return values are folded into a
    /// volatile sink where the return type is numeric/bool so the call
    /// cannot be optimized away entirely.
    fn emit_bench_runner(&self) -> String {
        let bench_fns: Vec<&FnDecl> = self.prog.functions.iter().filter(|f| f.is_bench).collect();
        let mut out = String::new();
        for bfn in &bench_fns {
            let ret = bfn.return_type.trim();
            let call = if matches!(
                ret,
                "i64" | "i32" | "i16" | "i8" | "u64" | "u32" | "u16" | "u8" | "usize" | "isize"
                    | "bool"
            ) {
                format!("__sink += (int64_t)__ail_fn_{}();", bfn.name)
            } else if matches!(ret, "f64" | "f32") {
                format!("__sink += (int64_t)__ail_fn_{}();", bfn.name)
            } else {
                format!("__ail_fn_{}();", bfn.name)
            };
            out.push_str(&format!(
                "static void __ail_run_bench_{}(int64_t __iters) {{\n",
                bfn.name
            ));
            out.push_str("    if (__iters < 1) __iters = 1;\n");
            out.push_str("    int64_t __warmup = __iters / 10;\n");
            out.push_str("    if (__warmup < 1) __warmup = 1;\n");
            out.push_str("    if (__warmup > 1000) __warmup = 1000;\n");
            out.push_str("    volatile int64_t __sink = 0;\n");
            out.push_str("    for (int64_t __i = 0; __i < __warmup; ++__i) {\n");
            out.push_str(&format!("        {}\n", call));
            out.push_str("    }\n");
            out.push_str("    int64_t __t0 = ail_now_ns();\n");
            out.push_str("    for (int64_t __i = 0; __i < __iters; ++__i) {\n");
            out.push_str(&format!("        {}\n", call));
            out.push_str("    }\n");
            out.push_str("    int64_t __t1 = ail_now_ns();\n");
            out.push_str("    int64_t __total = __t1 - __t0;\n");
            out.push_str(&format!(
                "    printf(\"{{\\\"name\\\":\\\"{}\\\",\\\"iters\\\":%lld,\\\"warmup\\\":%lld,\\\"ns_per_iter\\\":%.1f,\\\"total_ns\\\":%lld,\\\"sink\\\":%lld}}\\n\", (long long)__iters, (long long)__warmup, (double)__total / (double)__iters, (long long)__total, (long long)__sink);\n",
                bfn.name
            ));
            out.push_str("    fflush(stdout);\n");
            out.push_str("}\n");
        }
        out.push_str("int main(int argc, char** argv) {\n");
        out.push_str("    ail_init_args(argc, argv);\n");
        out.push_str("    if (argc > 1 && strcmp(argv[1], \"--ail-list\") == 0) {\n");
        for bfn in &bench_fns {
            out.push_str(&format!("        printf(\"bench {}\\n\");\n", bfn.name));
        }
        out.push_str("        return 0;\n    }\n");
        out.push_str("    int64_t __iters = 10000;\n");
        out.push_str("    if (argc > 3 && strcmp(argv[1], \"--ail-bench\") == 0) {\n");
        out.push_str("        __iters = strtoll(argv[3], NULL, 10);\n");
        for bfn in &bench_fns {
            out.push_str(&format!(
                "        if (strcmp(argv[2], \"{}\") == 0) {{ __ail_run_bench_{}(__iters); return 0; }}\n",
                bfn.name, bfn.name
            ));
        }
        out.push_str("        return 1;\n    }\n");
        out.push_str("    if (argc > 1) __iters = strtoll(argv[1], NULL, 10);\n");
        for bfn in &bench_fns {
            out.push_str(&format!("    __ail_run_bench_{}(__iters);\n", bfn.name));
        }
        out.push_str("    return 0;\n}\n");
        out
    }

    /// `@test`/`@prop` runner entrypoint (v2 Phase 2), mirroring the Python
    /// compiler's test mode: splitmix64 generator, `AIL_TEST_SEED` env
    /// (default 20261220), edge values first (0,1,-1,2,-2,7,-7,42), then
    /// uniform -1000..=1000; per-prop state is seed XOR crc32(fn name);
    /// failure reports `{"prop_failure":{...}}` JSON on stderr via the
    /// runtime and exits 1. Extensions over Python: `--ail-list` prints
    /// `test|prop <name> [iters]` lines and `--ail-run <name>` runs one
    /// case, so `ailc-rs test` can report per-test pass/fail with process
    /// isolation (an assert failure cannot hide later tests).
    fn emit_test_runner(&self) -> String {
        let test_fns: Vec<&FnDecl> = self.prog.functions.iter().filter(|f| f.is_test).collect();
        let prop_fns: Vec<&FnDecl> = self
            .prog
            .functions
            .iter()
            .filter(|f| f.prop_iters.is_some())
            .collect();
        let total = test_fns.len() + prop_fns.len();
        let mut out = String::new();
        // Prop helpers only when @prop cases exist: a @test-only file
        // must not fail -Werror=unused-function/variable.
        if !prop_fns.is_empty() {
            out.push_str("static uint64_t __ail_prop_next(uint64_t* st) {\n");
            out.push_str("    uint64_t z = (*st += 0x9e3779b97f4a7c15ULL);\n");
            out.push_str("    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ULL;\n");
            out.push_str("    z = (z ^ (z >> 27)) * 0x94d049bb133111ebULL;\n");
            out.push_str("    return z ^ (z >> 31);\n");
            out.push_str("}\n");
        }
        // One runner fn per case so main can dispatch all / single.
        for tfn in &test_fns {
            out.push_str(&format!(
                "static void __ail_run_test_{}(void) {{\n    printf(\"  test {} ... \"); fflush(stdout);\n    __ail_fn_{}();\n    printf(\"ok\\n\");\n}}\n",
                tfn.name, tfn.name, tfn.name
            ));
        }
        for pfn in &prop_fns {
            let iters = pfn.prop_iters.unwrap_or(50);
            let arity = pfn.param_types.len();
            out.push_str(&format!(
                "static void __ail_run_prop_{}(int64_t __prop_seed) {{\n",
                pfn.name
            ));
            out.push_str(&format!(
                "    printf(\"  prop {} ({} iters) ... \"); fflush(stdout);\n",
                pfn.name, iters
            ));
            out.push_str("    static const int64_t __edges[8] = {0, 1, -1, 2, -2, 7, -7, 42};\n");
            out.push_str(&format!(
                "    uint64_t __st = (uint64_t)__prop_seed ^ 0x{:08x}ULL;\n",
                crc32(pfn.name.as_bytes())
            ));
            out.push_str(&format!(
                "    for (int64_t __it = 0; __it < {}; ++__it) {{\n",
                iters
            ));
            out.push_str(&format!(
                "        int64_t __raw_args[{}] = {{0}};\n",
                arity.max(1)
            ));
            let mut call_args: Vec<String> = Vec::new();
            for (pi, (_, pty)) in pfn.param_types.iter().enumerate() {
                out.push_str(&format!(
                    "        int64_t __v{} = (__it < 8) ? __edges[(__it + {}) & 7] : ((int64_t)(__ail_prop_next(&__st) % 2001ULL) - 1000LL);\n",
                    pi, pi
                ));
                out.push_str(&format!("        __raw_args[{}] = __v{};\n", pi, pi));
                call_args.push(match pty.trim() {
                    "bool" => format!("((__v{} & 1) != 0)", pi),
                    "f64" | "f32" => format!("((double)__v{} * 0.5)", pi),
                    "i32" => format!("((int32_t)__v{})", pi),
                    "u64" | "usize" => format!("((uint64_t)__v{})", pi),
                    _ => format!("__v{}", pi),
                });
            }
            out.push_str(&format!(
                "        if (!__ail_fn_{}({})) {{\n            ail_prop_fail_i64({}, __prop_seed, __it, __raw_args, {});\n        }}\n",
                pfn.name,
                call_args.join(", "),
                c_escape_str(&pfn.name),
                arity
            ));
            out.push_str("    }\n    printf(\"ok\\n\");\n}\n");
        }
        out.push_str("int main(int argc, char** argv) {\n");
        out.push_str("    ail_init_args(argc, argv);\n");
        if !prop_fns.is_empty() {
            out.push_str("    const char* __seed_env = getenv(\"AIL_TEST_SEED\");\n");
            out.push_str("    int64_t __prop_seed = (__seed_env && __seed_env[0]) ? strtoll(__seed_env, NULL, 10) : 20261220LL;\n");
        }
        out.push_str("    if (argc > 1 && strcmp(argv[1], \"--ail-list\") == 0) {\n");
        for tfn in &test_fns {
            out.push_str(&format!("        printf(\"test {}\\n\");\n", tfn.name));
        }
        for pfn in &prop_fns {
            out.push_str(&format!(
                "        printf(\"prop {} {}\\n\");\n",
                pfn.name,
                pfn.prop_iters.unwrap_or(50)
            ));
        }
        out.push_str("        return 0;\n    }\n");
        out.push_str("    if (argc > 2 && strcmp(argv[1], \"--ail-run\") == 0) {\n");
        for tfn in &test_fns {
            out.push_str(&format!(
                "        if (strcmp(argv[2], \"{}\") == 0) {{ __ail_run_test_{}(); return 0; }}\n",
                tfn.name, tfn.name
            ));
        }
        for pfn in &prop_fns {
            out.push_str(&format!(
                "        if (strcmp(argv[2], \"{}\") == 0) {{ __ail_run_prop_{}(__prop_seed); return 0; }}\n",
                pfn.name, pfn.name
            ));
        }
        out.push_str("        fprintf(stderr, \"unknown test: %s\\n\", argv[2]);\n        return 2;\n    }\n");
        out.push_str(&format!(
            "    printf(\"Running %d AIL tests...\\n\", {});\n",
            total
        ));
        for tfn in &test_fns {
            out.push_str(&format!("    __ail_run_test_{}();\n", tfn.name));
        }
        for pfn in &prop_fns {
            out.push_str(&format!("    __ail_run_prop_{}(__prop_seed);\n", pfn.name));
        }
        out.push_str(&format!(
            "    printf(\"test result: ok. {} passed; 0 failed\\n\");\n",
            total
        ));
        out.push_str("    return 0;\n}\n");
        out
    }

    fn scan_stmts_for_types(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            match s {
                Stmt::Let { ty, value, .. } => {
                    if let Some(t) = ty {
                        self.ensure_type_registered(t);
                    }
                    self.scan_expr_for_types(value);
                }
                Stmt::Assign { value, .. } | Stmt::Expr(value) => {
                    self.scan_expr_for_types(value);
                }
                Stmt::Return { value: Some(v), .. } => self.scan_expr_for_types(v),
                Stmt::If { cond, then_body, else_body } => {
                    self.scan_expr_for_types(cond);
                    self.scan_stmts_for_types(then_body);
                    self.scan_stmts_for_types(else_body);
                }
                Stmt::While { cond, body } => {
                    self.scan_expr_for_types(cond);
                    self.scan_stmts_for_types(body);
                }
                Stmt::For { start, end, body, .. } => {
                    self.scan_expr_for_types(start);
                    self.scan_expr_for_types(end);
                    self.scan_stmts_for_types(body);
                }
                Stmt::ForEach { iter, body, .. } => {
                    self.scan_expr_for_types(iter);
                    self.scan_stmts_for_types(body);
                }
                Stmt::Loop { body } | Stmt::Spawn { body } => self.scan_stmts_for_types(body),
                _ => {}
            }
        }
    }

    fn scan_expr_for_types(&mut self, e: &Expr) {
        match e {
            Expr::StructLit { name, fields } => {
                self.ensure_type_registered(name);
                for (_, v) in fields {
                    self.scan_expr_for_types(v);
                }
            }
            Expr::Call { callee, args, .. } => {
                self.scan_expr_for_types(callee);
                for a in args {
                    self.scan_expr_for_types(a);
                }
            }
            Expr::MethodCall { receiver, args, .. } => {
                self.scan_expr_for_types(receiver);
                for a in args {
                    self.scan_expr_for_types(a);
                }
            }
            Expr::Binary { left, right, .. } => {
                self.scan_expr_for_types(left);
                self.scan_expr_for_types(right);
            }
            Expr::Unary { operand, .. } | Expr::Try(operand) => self.scan_expr_for_types(operand),
            Expr::Cast { expr, .. } => self.scan_expr_for_types(expr),
            Expr::IfExpr { cond, then_e, else_e } => {
                self.scan_expr_for_types(cond);
                self.scan_expr_for_types(then_e);
                self.scan_expr_for_types(else_e);
            }
            Expr::Match { scrutinee, arm_bodies, .. } => {
                self.scan_expr_for_types(scrutinee);
                for b in arm_bodies {
                    self.scan_stmts_for_types(b);
                }
            }
            Expr::Closure { param_types, return_type, body, .. } => {
                for (_, pt) in param_types {
                    if !pt.is_empty() {
                        self.ensure_type_registered(pt);
                    }
                }
                if let Some(rt) = return_type {
                    self.ensure_type_registered(rt);
                }
                self.scan_stmts_for_types(body);
            }
            Expr::ArrayLit(es) | Expr::TupleLit(es) => {
                for x in es {
                    self.scan_expr_for_types(x);
                }
            }
            Expr::Field { object, .. } => self.scan_expr_for_types(object),
            Expr::Index { object, index } => {
                self.scan_expr_for_types(object);
                self.scan_expr_for_types(index);
            }
            _ => {}
        }
    }

    /// Nodes: (kind, idx) kind 0=struct 1=enum 2=collection.
    fn topo_sort_types(&self) -> Vec<(u8, usize)> {
        let mut nodes: Vec<(u8, usize)> = Vec::new();
        for i in 0..self.mono_structs.len() {
            nodes.push((0, i));
        }
        for i in 0..self.mono_enums.len() {
            if !self.mono_enums[i].is_c_like {
                nodes.push((1, i));
            }
        }
        for i in 0..self.mono_colls.len() {
            nodes.push((2, i));
        }
        let mut visited: HashSet<(u8, usize)> = HashSet::new();
        let mut order: Vec<(u8, usize)> = Vec::new();

        fn visit(
            cg: &Codegen,
            node: (u8, usize),
            visited: &mut HashSet<(u8, usize)>,
            order: &mut Vec<(u8, usize)>,
        ) {
            if !visited.insert(node) {
                return;
            }
            let dep_tys: Vec<String> = match node.0 {
                1 => {
                    let me = &cg.mono_enums[node.1];
                    me.variants
                        .iter()
                        .flat_map(|(_, pts)| pts.iter().cloned())
                        .collect()
                }
                2 => match &cg.mono_colls[node.1].kind {
                    // Vec data is a pointer: no complete-type dependency.
                    CollKind::Vec(_) => Vec::new(),
                    // Map entries embed key+value by value.
                    CollKind::Map(k, v) => vec![k.clone(), v.clone()],
                },
                _ => {
                    let ms = &cg.mono_structs[node.1];
                    ms.fields.iter().map(|(_, fty)| fty.clone()).collect()
                }
            };
            for dt in dep_tys {
                let (is_ref, _, inner) = strip_ref(&dt);
                if is_ref || is_primitive_type(inner) || is_builtin_owned_type(inner) {
                    continue;
                }
                let cn = mangle_type_name(inner);
                if let Some(&si) = cg.mono_struct_map.get(&cn) {
                    visit(cg, (0, si), visited, order);
                } else if let Some(&ei) = cg.mono_enum_map.get(&cn) {
                    if !cg.mono_enums[ei].is_c_like {
                        visit(cg, (1, ei), visited, order);
                    }
                } else if let Some(&ci) = cg.mono_coll_map.get(&cn) {
                    visit(cg, (2, ci), visited, order);
                }
            }
            order.push(node);
        }

        for n in nodes {
            visit(self, n, &mut visited, &mut order);
        }
        order
    }

    fn emit_const_expr(&self, e: &Expr) -> String {
        match e {
            Expr::Int(s) => format!("INT64_C({})", s),
            Expr::Float(s) => s.clone(),
            Expr::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Expr::Str(s) => c_escape_str(s),
            Expr::Unary { op, operand } if op == "await" => {
                format!("({})", self.emit_const_expr(operand))
            }
            Expr::Unary { op, operand } => format!("({}{})", op, self.emit_const_expr(operand)),
            Expr::Binary { op, left, right } => format!(
                "({} {} {})",
                self.emit_const_expr(left),
                op,
                self.emit_const_expr(right)
            ),
            _ => "0".to_string(),
        }
    }

    // ── Function Emission ───────────────────────────────────────────────

    /// Trailing statement in tail position of a non-void fn: a bare
    /// expression, or if/else whose branches end in tail position.
    fn is_tail_return_stmt(st: &Stmt) -> bool {
        match st {
            Stmt::Expr(_) => true,
            Stmt::If { then_body, else_body, .. } => {
                !else_body.is_empty()
                    && then_body.last().map(Self::is_tail_return_stmt).unwrap_or(false)
                    && else_body.last().map(Self::is_tail_return_stmt).unwrap_or(false)
            }
            _ => false,
        }
    }

    fn emit_tail_stmt(&mut self, st: &Stmt, out: &mut String) -> Result<(), String> {
        match st {
            Stmt::Expr(e) => self.emit_return_stmt(Some(e), out),
            Stmt::If { cond, then_body, else_body } => {
                let pad = self.pad();
                let (cc, _) = self.emit_expr(cond, Some("bool"))?;
                self.flush_hoisted(out);
                out.push_str(&format!("{}if ({}) {{\n", pad, strip_outer_parens(&cc)));
                self.emit_tail_block(then_body, out)?;
                out.push_str(&format!("{}}} else {{\n", pad));
                self.emit_tail_block(else_body, out)?;
                out.push_str(&format!("{}}}\n", pad));
                Ok(())
            }
            _ => self.emit_stmt(st, out),
        }
    }

    fn emit_tail_block(&mut self, stmts: &[Stmt], out: &mut String) -> Result<(), String> {
        let saved_types = self.var_types.clone();
        let saved_cnames = self.var_c_names.clone();
        let saved_closures = self.closure_vars.clone();
        self.indent += 1;
        self.scopes.push(Vec::new());
        let n = stmts.len();
        for (i, st) in stmts.iter().enumerate() {
            if i + 1 == n {
                self.emit_tail_stmt(st, out)?;
            } else {
                self.emit_stmt(st, out)?;
            }
        }
        self.scopes.pop();
        self.indent -= 1;
        self.var_types = saved_types;
        self.var_c_names = saved_cnames;
        self.closure_vars = saved_closures;
        Ok(())
    }

    fn emit_function(
        &mut self,
        f: &FnDecl,
        c_name: &str,
        self_type: Option<&str>,
    ) -> Result<(String, String), String> {
        self.cur_fn_name = f.name.clone();
        let ret_ty = self.resolve_self_ty(&f.return_type, self_type);
        self.cur_fn_ret_ty = ret_ty.clone();
        self.cur_fn_post_conds = f.post_conds.clone();
        self.var_types.clear();
        self.var_c_names.clear();
        self.closure_vars.clear();
        self.cur_task_group = None;
        self.spawn_pending = false;
        self.scopes.clear();
        self.loop_scope_depths.clear();
        self.stmts_buf.clear();
        self.indent = 1;

        let ret_c = self.c_type(&ret_ty);
        let mut param_strs = Vec::new();
        let mut owned_params = Vec::new();
        let mut all_param_c_names = Vec::new();

        for (pn, raw_pt) in &f.param_types {
            let pt = if pn == "self" && raw_pt.is_empty() {
                self_type.unwrap_or("i64").to_string()
            } else {
                self.resolve_self_ty(raw_pt, self_type)
            };
            let pt_c = self.c_type(&pt);
            let cv = c_var_name(pn);
            param_strs.push(format!("{} {}", pt_c, cv));
            self.var_types.insert(pn.clone(), pt.clone());
            self.var_c_names.insert(pn.clone(), cv.clone());
            all_param_c_names.push(cv.clone());
            if self.is_owned_type(&pt) && !matches!(pt.as_str(), "Tape" | "MutexI64" | "ChannelI64") {
                owned_params.push((cv, pt));
            }
        }
        let params_sig = if param_strs.is_empty() {
            "void".to_string()
        } else {
            param_strs.join(", ")
        };
        let proto = format!("{} {}({})", ret_c, c_name, params_sig);

        let mut body = String::new();
        body.push_str(&proto);
        body.push_str(" {\n");

        // Suppress unused-parameter warnings cleanly
        for cv in &all_param_c_names {
            body.push_str(&format!("    (void){};\n", cv));
        }

        // Push root scope and register owned params for RAII drop
        self.scopes.push(Vec::new());
        for (cv, pt) in owned_params {
            let lf = format!("__ail_live_{}", cv);
            body.push_str(&format!("    bool {} = true;\n", lf));
            if let Some(sc) = self.scopes.last_mut() {
                sc.push(OwnedLocal {
                    c_name: cv,
                    live_flag: lf,
                    ail_ty: pt,
                });
            }
        }

        // Emit @pre contracts (unless --release)
        if !self.opts.release {
            for (cond, line, _col) in &f.pre_conds {
                let (cc, _) = self.emit_expr(cond, Some("bool"))?;
                self.flush_hoisted(&mut body);
                body.push_str(&format!(
                    "    if (!({})) {{ ail_contract_fail(\"pre\", {}, {}, {}, {}); }}\n",
                    cc,
                    c_escape_str(&f.name),
                    c_escape_str(&expr_summary(cond)),
                    c_escape_str(&self.opts.source_file),
                    line
                ));
            }
        }

        if Self::stmts_contain_spawn(&f.body) {
            let tg = self.fresh_tmp("tg");
            body.push_str(&format!("    AilTaskGroup {} = ail_task_group_new();\n", tg));
            self.cur_task_group = Some(tg);
        }

        // Emit function body statements
        let n_stmts = f.body.len();
        let is_void = ret_ty == "void" || ret_ty == "()" || ret_ty.is_empty();
        let mut ended_with_return = false;

        for (idx, st) in f.body.iter().enumerate() {
            let is_last = idx + 1 == n_stmts;
            if is_last && !is_void && Self::is_tail_return_stmt(st) {
                self.emit_tail_stmt(st, &mut body)?;
                ended_with_return = true;
                continue;
            }
            if matches!(st, Stmt::Return { .. }) {
                ended_with_return = true;
            }
            self.emit_stmt(st, &mut body)?;
        }

        if self.spawn_pending {
            self.emit_spawn_join(&mut body);
        }
        // If void function didn't end with explicit return, drop root scope
        if !ended_with_return {
            if is_void {
                self.emit_drops_from_depth(0, &mut body);
            } else {
                // Defensive fallback return for C11 -Wreturn-type when all match/if branches returned
                self.emit_drops_from_depth(0, &mut body);
                body.push_str(&format!("    {} __ail_fallthrough = {{0}};\n", ret_c));
                body.push_str("    return __ail_fallthrough;\n");
            }
        }
        self.scopes.pop();

        body.push_str("}\n");
        Ok((proto, body))
    }

    fn resolve_self_ty(&self, ty: &str, self_type: Option<&str>) -> String {
        let t = self.resolve_ty(ty);
        if let Some(st) = self_type {
            if t == "Self" {
                return st.to_string();
            }
            if t == "&Self" {
                return format!("&{}", st);
            }
            if t == "&mut Self" {
                return format!("&mut {}", st);
            }
        }
        t
    }

    fn flush_hoisted(&mut self, out: &mut String) {
        if self.stmts_buf.is_empty() {
            return;
        }
        let buf = std::mem::take(&mut self.stmts_buf);
        for line in buf {
            out.push_str(&line);
        }
    }

    fn emit_drops_from_depth(&self, min_depth: usize, out: &mut String) {
        let pad = self.pad();
        for sc in self.scopes.iter().skip(min_depth).rev() {
            for loc in sc.iter().rev() {
                if let Some(dc) = self.drop_call_for_type(&loc.ail_ty, &format!("&{}", loc.c_name)) {
                    out.push_str(&format!(
                        "{}if ({}) {{ {} {} = false; }}\n",
                        pad, loc.live_flag, dc, loc.live_flag
                    ));
                }
            }
        }
    }

    fn mark_moved_if_ident(&mut self, e: &Expr, _out_or_buf: bool) {
        // Explicit frees pass `&a` / `&mut ar`; unwrap so the RAII live
        // flag is cleared and scope-exit does not double-free.
        let e = match e {
            Expr::Unary { op, operand } if op == "&" || op == "&mut" => operand.as_ref(),
            other => other,
        };
        if let Expr::Ident(name) = e {
            if self.cur_closure_captures.contains(name) {
                // Moving a captured owned value out (FnOnce): record
                // consumption so env drop skips it and a second call
                // hits the runtime guard.
                if let Some(ty) = self.var_types.get(name).cloned() {
                    if self.is_owned_type(&ty) {
                        let pad = self.pad();
                        self.stmts_buf.push(format!(
                            "{}__env->__ail_consumed_{} = true;\n",
                            pad,
                            c_var_name(name)
                        ));
                        return;
                    }
                }
            }
            if let Some(cv) = self.var_c_names.get(name).cloned() {
                let mut live_flag = None;
                for sc in self.scopes.iter().rev() {
                    if let Some(loc) = sc.iter().rev().find(|l| l.c_name == cv) {
                        live_flag = Some(loc.live_flag.clone());
                        break;
                    }
                }
                if let Some(lf) = live_flag {
                    let pad = self.pad();
                    self.stmts_buf.push(format!("{}{} = false;\n", pad, lf));
                }
            }
        }
    }

    /// Ownership of an owned argument value transfers to the callee
    /// (collection push/set/insert): clear the source live flag so
    /// scope-exit drop does not double-free. Covers idents and tracked
    /// owned temporaries (struct literals, clone results, ...).
    fn consume_owned(&mut self, e: &Expr, c_expr: &str, ty: &str) {
        if !self.is_owned_type(ty) {
            return;
        }
        self.mark_moved_if_ident(e, true);
        let mut lf_found = None;
        for sc in self.scopes.iter().rev() {
            if let Some(loc) = sc.iter().rev().find(|l| l.c_name == c_expr) {
                lf_found = Some(loc.live_flag.clone());
                break;
            }
        }
        if let Some(lf) = lf_found {
            let pad = self.pad();
            self.stmts_buf.push(format!("{}{} = false;\n", pad, lf));
        }
    }

    fn register_owned_tmp(&mut self, ty: &str, init_expr: String) -> String {
        let tmp = self.fresh_tmp("own");
        let ct = self.c_type(ty);
        let lf = format!("__ail_live_{}", tmp);
        let pad = self.pad();
        self.stmts_buf
            .push(format!("{}{} {} = {};\n", pad, ct, tmp, init_expr));
        self.stmts_buf.push(format!("{}bool {} = true;\n", pad, lf));
        if let Some(sc) = self.scopes.last_mut() {
            sc.push(OwnedLocal {
                c_name: tmp.clone(),
                live_flag: lf,
                ail_ty: ty.to_string(),
            });
        }
        tmp
    }

    // ── Statement Emission ──────────────────────────────────────────────

    fn stmts_contain_spawn(stmts: &[Stmt]) -> bool {
        stmts.iter().any(|st| match st {
            Stmt::Spawn { .. } => true,
            Stmt::If { then_body, else_body, .. } => {
                Self::stmts_contain_spawn(then_body) || Self::stmts_contain_spawn(else_body)
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::ForEach { body, .. } | Stmt::Loop { body } => {
                Self::stmts_contain_spawn(body)
            }
            _ => false,
        })
    }

    fn emit_spawn_join(&mut self, out: &mut String) {
        if self.spawn_pending {
            if let Some(tg) = self.cur_task_group.clone() {
                let pad = self.pad();
                out.push_str(&format!("{}ail_task_group_join_all(&{});\n", pad, tg));
                out.push_str(&format!("{}{} = ail_task_group_new();\n", pad, tg));
            }
            self.spawn_pending = false;
        }
    }

    fn lower_spawn(&mut self, body: &[Stmt]) -> Result<usize, String> {
        let sid = self.next_spawn_id;
        self.next_spawn_id += 1;
        let mut bound: HashSet<String> = HashSet::new();
        let mut free: Vec<String> = Vec::new();
        collect_free_vars_stmts(body, &mut bound, &mut free);
        let mut captures: Vec<(String, String)> = Vec::new();
        for fv in free {
            if let Some(ty) = self.var_types.get(&fv) {
                captures.push((fv, ty.clone()));
            }
        }
        let saved_fn_name = std::mem::replace(&mut self.cur_fn_name, format!("__ail_spawn_{}", sid));
        let saved_ret_ty = std::mem::replace(&mut self.cur_fn_ret_ty, "void".to_string());
        let saved_posts = std::mem::take(&mut self.cur_fn_post_conds);
        let saved_types = std::mem::take(&mut self.var_types);
        let saved_cnames = std::mem::take(&mut self.var_c_names);
        let saved_closures = std::mem::take(&mut self.closure_vars);
        let saved_scopes = std::mem::take(&mut self.scopes);
        let saved_loops = std::mem::take(&mut self.loop_scope_depths);
        let saved_buf = std::mem::take(&mut self.stmts_buf);
        let saved_indent = self.indent;
        let saved_tg = self.cur_task_group.take();
        let saved_pending = std::mem::replace(&mut self.spawn_pending, false);

        self.indent = 1;
        self.scopes.push(Vec::new());
        for (cn, cty) in &captures {
            self.var_types.insert(cn.clone(), cty.clone());
            self.var_c_names.insert(cn.clone(), c_var_name(cn));
        }
        let mut body_code = String::new();
        if Self::stmts_contain_spawn(body) {
            let tg = self.fresh_tmp("tg");
            body_code.push_str(&format!("    AilTaskGroup {} = ail_task_group_new();\n", tg));
            self.cur_task_group = Some(tg);
        }
        for st in body {
            self.emit_stmt(st, &mut body_code)?;
        }
        self.emit_spawn_join(&mut body_code);
        self.emit_drops_from_depth(0, &mut body_code);

        self.cur_fn_name = saved_fn_name;
        self.cur_fn_ret_ty = saved_ret_ty;
        self.cur_fn_post_conds = saved_posts;
        self.var_types = saved_types;
        self.var_c_names = saved_cnames;
        self.closure_vars = saved_closures;
        self.scopes = saved_scopes;
        self.loop_scope_depths = saved_loops;
        self.stmts_buf = saved_buf;
        self.indent = saved_indent;
        self.cur_task_group = saved_tg;
        self.spawn_pending = saved_pending;

        while self.spawn_helpers.len() < sid {
            self.spawn_helpers.push(ClosureInfo {
                env_struct: String::new(),
                fn_name: String::new(),
                captures: Vec::new(),
                params: Vec::new(),
                ret_ty: "void".to_string(),
                body_code: String::new(),
            });
        }
        self.spawn_helpers[sid - 1] = ClosureInfo {
            env_struct: format!("__ail_senv_{}", sid),
            fn_name: format!("__ail_spawn_{}", sid),
            captures,
            params: Vec::new(),
            ret_ty: "void".to_string(),
            body_code,
        };
        Ok(sid)
    }

    /// Materialize an iterated base expression. Idents (optionally behind
    /// `&`/`&mut`) are borrowed in place; anything else is evaluated once
    /// into a temp whose drop is registered in the current scope.
    /// Returns (c_expr_for_value, ail_type).
    fn materialize_iter_base(&mut self, e: &Expr, out: &mut String) -> Result<(String, String), String> {
        let inner = match e {
            Expr::Unary { op, operand } if op == "&" || op == "&mut" => operand.as_ref(),
            other => other,
        };
        if let Expr::Ident(name) = inner {
            if let (Some(cv), Some(ty)) = (
                self.var_c_names.get(name).cloned(),
                self.var_types.get(name).cloned(),
            ) {
                return Ok((cv, ty));
            }
        }
        let (val_c, ty) = self.emit_expr(inner, None)?;
        self.flush_hoisted(out);
        let pad = self.pad();
        let tmp = self.fresh_tmp("iter");
        let ct = self.c_type(&ty);
        out.push_str(&format!("{}{} {} = {};\n", pad, ct, tmp, val_c));
        if self.is_owned_type(&ty) {
            // Transfer ownership from a tracked temporary, if any.
            let mut transferred = None;
            for sc in self.scopes.iter().rev() {
                if let Some(loc) = sc.iter().rev().find(|l| l.c_name == val_c) {
                    transferred = Some(loc.live_flag.clone());
                    break;
                }
            }
            if let Some(lf) = transferred {
                out.push_str(&format!("{}{} = false;\n", pad, lf));
            }
            let lf = format!("__ail_live_{}", tmp);
            out.push_str(&format!("{}bool {} = true;\n", pad, lf));
            if let Some(sc) = self.scopes.last_mut() {
                sc.push(OwnedLocal { c_name: tmp.clone(), live_flag: lf, ail_ty: ty.clone() });
            }
        }
        Ok((tmp, ty))
    }

    /// (len_expr, item_ty, item_init_template with {idx}) for vec-like
    /// iteration: builtin vecs and generic Vec<T>.
    fn iter_side_parts(&mut self, ty: &str, addr: &str) -> Option<(String, String, String)> {
        let inner = strip_ref(ty).2;
        if let Some((len_fn, get_fn, elem)) = vec_iter_parts(inner) {
            return Some((
                format!("{}({})", len_fn, addr),
                elem.to_string(),
                format!("{}({}, {{idx}})", get_fn, addr),
            ));
        }
        if let Some(CollKind::Vec(elem)) = coll_parts(inner) {
            self.ensure_type_registered(inner);
            let init = if is_copy_elem(&elem) {
                format!("({})->data[{{idx}}]", addr)
            } else {
                format!("&({})->data[{{idx}}]", addr)
            };
            return Some((format!("({})->len", addr), item_ty_of(&elem), init));
        }
        None
    }

    fn emit_foreach(
        &mut self,
        vars: &[String],
        iter: &Expr,
        body: &[Stmt],
        out: &mut String,
    ) -> Result<(), String> {
        // Flatten combinators: [enumerate] (take|skip)* (base | zip(a, b)).
        // take/skip on zip sides are folded into the outer window.
        let mut enumerate = false;
        let mut skip_exprs: Vec<&Expr> = Vec::new();
        let mut take_exprs: Vec<&Expr> = Vec::new();
        let mut cur = iter;
        loop {
            match cur {
                Expr::MethodCall { receiver, method, args } if method == "enumerate" && args.is_empty() => {
                    enumerate = true;
                    cur = receiver;
                }
                Expr::MethodCall { receiver, method, args } if method == "skip" && args.len() == 1 => {
                    skip_exprs.push(&args[0]);
                    cur = receiver;
                }
                Expr::MethodCall { receiver, method, args } if method == "take" && args.len() == 1 => {
                    take_exprs.push(&args[0]);
                    cur = receiver;
                }
                _ => break,
            }
        }
        let zip_sides: Option<(&Expr, &Expr)> = match cur {
            Expr::MethodCall { receiver, method, args } if method == "zip" && args.len() == 1 => {
                Some((receiver.as_ref(), &args[0]))
            }
            _ => None,
        };

        let pad = self.pad();
        out.push_str(&format!("{}{{\n", pad));
        self.indent += 1;
        self.scopes.push(Vec::new());
        let wrap_depth = self.scopes.len();

        // Window bounds (skip/take counts, clamped at 0; take = min).
        let mut skip_c = "0".to_string();
        for e in &skip_exprs {
            let (c, _) = self.emit_expr(e, Some("i64"))?;
            self.flush_hoisted(out);
            skip_c = format!("({} + (({}) > 0 ? ({}) : 0))", skip_c, c, c);
        }
        let mut take_c: Option<String> = None;
        for e in &take_exprs {
            let (c, _) = self.emit_expr(e, Some("i64"))?;
            self.flush_hoisted(out);
            let clamped = format!("(({}) > 0 ? ({}) : 0)", c, c);
            take_c = Some(match take_c {
                None => clamped,
                Some(prev) => format!("({} < {} ? {} : {})", prev, clamped, prev, clamped),
            });
        }

        // Item declarations: (ail_type, c_initializer) per bound var,
        // filled once the loop shape is known. `idx` is the loop index
        // C name for indexed loops; string loops bind via slice.
        let idx = self.fresh_tmp("i");
        let mut item_decls: Vec<(String, String)> = Vec::new(); // (ail_ty, init_c)
        let loop_head: String;
        let mut loop_pre = String::new(); // inside loop, before item binding
        let mut loop_post = String::new(); // inside loop, after item binding

        if let Some((a_expr, b_expr)) = zip_sides {
            let (a_c, a_ty) = self.materialize_iter_base(a_expr, out)?;
            let (b_c, b_ty) = self.materialize_iter_base(b_expr, out)?;
            let a_addr = iter_addr(&a_c, &a_ty);
            let b_addr = iter_addr(&b_c, &b_ty);
            let (a_len_e, a_elem, a_init) = self
                .iter_side_parts(&a_ty, &a_addr)
                .ok_or_else(|| format!("E0201: zip side {} is not a vec", a_ty))?;
            let (b_len_e, b_elem, b_init) = self
                .iter_side_parts(&b_ty, &b_addr)
                .ok_or_else(|| format!("E0201: zip side {} is not a vec", b_ty))?;
            let end = self.fresh_tmp("end");
            let ipad = self.pad();
            out.push_str(&format!(
                "{}int64_t {} = {}; {{ int64_t __bl = {}; if (__bl < {}) {} = __bl; }}\n",
                ipad, end, a_len_e, b_len_e, end, end
            ));
            if let Some(t) = &take_c {
                out.push_str(&format!(
                    "{}if ({} + {} < {}) {} = {} + {};\n",
                    ipad, skip_c, t, end, end, skip_c, t
                ));
            }
            loop_head = format!(
                "{}for (int64_t {} = {}; {} < {}; {}++) {{\n",
                ipad, idx, skip_c, idx, end, idx
            );
            if enumerate {
                item_decls.push(("i64".to_string(), format!("{} - ({})", idx, skip_c)));
            }
            item_decls.push((a_elem, a_init.replace("{idx}", &idx)));
            item_decls.push((b_elem, b_init.replace("{idx}", &idx)));
        } else {
            let (base_c, base_ty) = self.materialize_iter_base(cur, out)?;
            let (_, _, inner_ty) = strip_ref(&base_ty);
            let base_addr = iter_addr(&base_c, &base_ty);
            let ipad = self.pad();
            match inner_ty {
                "VecI64" | "VecF64" | "VecStr" => {
                    let (len_fn, get_fn, elem) = vec_iter_parts(inner_ty).unwrap();
                    let end = self.fresh_tmp("end");
                    out.push_str(&format!("{}int64_t {} = {}({});\n", ipad, end, len_fn, base_addr));
                    if let Some(t) = &take_c {
                        out.push_str(&format!(
                            "{}if ({} + {} < {}) {} = {} + {};\n",
                            ipad, skip_c, t, end, end, skip_c, t
                        ));
                    }
                    loop_head = format!(
                        "{}for (int64_t {} = {}; {} < {}; {}++) {{\n",
                        ipad, idx, skip_c, idx, end, idx
                    );
                    if enumerate {
                        item_decls.push(("i64".to_string(), format!("{} - ({})", idx, skip_c)));
                    }
                    item_decls.push((elem.to_string(), format!("{}({}, {})", get_fn, base_addr, idx)));
                }
                other if matches!(coll_parts(other), Some(CollKind::Vec(_))) => {
                    let (len_e, elem, init) =
                        self.iter_side_parts(inner_ty, &base_addr).unwrap();
                    let end = self.fresh_tmp("end");
                    out.push_str(&format!("{}int64_t {} = {};\n", ipad, end, len_e));
                    if let Some(t) = &take_c {
                        out.push_str(&format!(
                            "{}if ({} + {} < {}) {} = {} + {};\n",
                            ipad, skip_c, t, end, end, skip_c, t
                        ));
                    }
                    loop_head = format!(
                        "{}for (int64_t {} = {}; {} < {}; {}++) {{\n",
                        ipad, idx, skip_c, idx, end, idx
                    );
                    if enumerate {
                        item_decls.push(("i64".to_string(), format!("{} - ({})", idx, skip_c)));
                    }
                    item_decls.push((elem, init.replace("{idx}", &idx)));
                }
                other if matches!(coll_parts(other), Some(CollKind::Map(_, _))) => {
                    // Snapshot keys (owned Vec<String>/Vec<i64>); values
                    // are read live per key via the get op.
                    let (k_ty, v_ty) = match coll_parts(other).unwrap() {
                        CollKind::Map(k, v) => (k, v),
                        _ => unreachable!(),
                    };
                    self.ensure_type_registered(inner_ty);
                    let keys_ty = if k_ty == "str" {
                        "Vec<String>".to_string()
                    } else {
                        format!("Vec<{}>", k_ty)
                    };
                    self.ensure_type_registered(&keys_ty);
                    let keys_ct = self.c_type(&keys_ty);
                    let p = format!("__ail_coll_{}", mangle_type_name(inner_ty));
                    let keys = self.fresh_tmp("keys");
                    out.push_str(&format!(
                        "{}{} {} = {}_keys({});\n",
                        ipad, keys_ct, keys, p, base_addr
                    ));
                    let lf = format!("__ail_live_{}", keys);
                    out.push_str(&format!("{}bool {} = true;\n", ipad, lf));
                    if let Some(sc) = self.scopes.last_mut() {
                        sc.push(OwnedLocal {
                            c_name: keys.clone(),
                            live_flag: lf,
                            ail_ty: keys_ty.clone(),
                        });
                    }
                    let end = self.fresh_tmp("end");
                    out.push_str(&format!("{}int64_t {} = {}.len;\n", ipad, end, keys));
                    if let Some(t) = &take_c {
                        out.push_str(&format!(
                            "{}if ({} + {} < {}) {} = {} + {};\n",
                            ipad, skip_c, t, end, end, skip_c, t
                        ));
                    }
                    loop_head = format!(
                        "{}for (int64_t {} = {}; {} < {}; {}++) {{\n",
                        ipad, idx, skip_c, idx, end, idx
                    );
                    if enumerate {
                        item_decls.push(("i64".to_string(), format!("{} - ({})", idx, skip_c)));
                    }
                    if k_ty == "str" {
                        item_decls.push((
                            "str".to_string(),
                            format!("ail_string_as_str(&{}.data[{}])", keys, idx),
                        ));
                    } else {
                        item_decls.push((
                            k_ty.clone(),
                            format!("{}.data[{}]", keys, idx),
                        ));
                    }
                    item_decls.push((
                        item_ty_of(&v_ty),
                        format!("\u{1}genmapval:{}:{}", p, base_addr),
                    ));
                }
                "MapI64" => {
                    // Snapshot keys once; values are read live per key.
                    let keys = self.fresh_tmp("keys");
                    out.push_str(&format!(
                        "{}AilVecStr {} = ail_map_i64_keys({});\n",
                        ipad, keys, base_addr
                    ));
                    let lf = format!("__ail_live_{}", keys);
                    out.push_str(&format!("{}bool {} = true;\n", ipad, lf));
                    if let Some(sc) = self.scopes.last_mut() {
                        sc.push(OwnedLocal {
                            c_name: keys.clone(),
                            live_flag: lf,
                            ail_ty: "VecStr".to_string(),
                        });
                    }
                    let end = self.fresh_tmp("end");
                    out.push_str(&format!("{}int64_t {} = ail_vec_str_len(&{});\n", ipad, end, keys));
                    if let Some(t) = &take_c {
                        out.push_str(&format!(
                            "{}if ({} + {} < {}) {} = {} + {};\n",
                            ipad, skip_c, t, end, end, skip_c, t
                        ));
                    }
                    loop_head = format!(
                        "{}for (int64_t {} = {}; {} < {}; {}++) {{\n",
                        ipad, idx, skip_c, idx, end, idx
                    );
                    if enumerate {
                        item_decls.push(("i64".to_string(), format!("{} - ({})", idx, skip_c)));
                    }
                    item_decls.push(("str".to_string(), format!("ail_vec_str_get(&{}, {})", keys, idx)));
                    // Value needs the key binding; resolved below via marker.
                    item_decls.push(("i64".to_string(), format!("\u{1}mapval:{}", base_addr)));
                }
                "str" | "String" => {
                    let ptr = if inner_ty == "String" {
                        format!("ail_string_as_str({})", base_addr)
                    } else {
                        base_c.clone()
                    };
                    let sp = self.fresh_tmp("sp");
                    let off = self.fresh_tmp("off");
                    let seen = self.fresh_tmp("seen");
                    out.push_str(&format!("{}const char* {} = {};\n", ipad, sp, ptr));
                    out.push_str(&format!("{}int64_t {} = 0;\n", ipad, off));
                    // Skip whole scalars before the loop.
                    out.push_str(&format!(
                        "{}for (int64_t __sk = 0; __sk < {} && {}[{}] != '\\0'; __sk++) {{ {} += ail_str_char_len({}, {}); }}\n",
                        ipad, skip_c, sp, off, off, sp, off
                    ));
                    out.push_str(&format!("{}int64_t {} = 0; (void){};\n", ipad, seen, seen));
                    let take_cond = match &take_c {
                        Some(t) => format!(" && {} < {}", seen, t),
                        None => String::new(),
                    };
                    loop_head = format!(
                        "{}while ({}[{}] != '\\0'{}) {{\n",
                        ipad, sp, off, take_cond
                    );
                    // Advance before the body so `continue` is safe.
                    let n = self.fresh_tmp("n");
                    loop_pre = format!(
                        "{}int64_t {} = ail_str_char_len({}, {});\n",
                        format!("{}    ", self.pad()), n, sp, off
                    );
                    // Item init uses n/off; offset advances right after binding.
                    if enumerate {
                        item_decls.push(("i64".to_string(), seen.clone()));
                    }
                    item_decls.push((
                        "str".to_string(),
                        format!("\u{1}charslice:{}:{}:{}", sp, off, n),
                    ));
                    loop_post = format!("{}    {} += {}; {}++;\n", self.pad(), off, n, seen);
                }
                other => {
                    return Err(format!("E0201: {} is not iterable", other));
                }
            }
        }

        if item_decls.len() != vars.len() {
            return Err(format!(
                "E0201: for-each binds {} vars but iterator yields {}",
                vars.len(),
                item_decls.len()
            ));
        }

        out.push_str(&loop_head);
        self.indent += 1;
        if !loop_pre.is_empty() {
            // loop_pre was formatted at the deeper indent already.
            out.push_str(&loop_pre);
        }
        // Bind item vars (unique C names; restore outer bindings after).
        let mut saved: Vec<(String, Option<String>, Option<String>)> = Vec::new();
        let mut key_cv: Option<String> = None;
        let mut last_cv: Option<String> = None;
        for (i, (var, (ty, init))) in vars.iter().zip(item_decls.iter()).enumerate() {
            let cv = format!("{}_{}", c_var_name(var), self.fresh_tmp("it"));
            let init_c = if let Some(rest) = init.strip_prefix('\u{1}') {
                if let Some(map_c) = rest.strip_prefix("mapval:") {
                    let k = key_cv.clone().unwrap_or_default();
                    format!("ail_map_i64_get({}, {})", map_c, k)
                } else if let Some(gm) = rest.strip_prefix("genmapval:") {
                    let (p, addr) = gm.split_once(':').unwrap_or((gm, ""));
                    let k = last_cv.clone().unwrap_or_default();
                    format!("{}_get({}, {}).data.v_Some.f0", p, addr, k)
                } else if let Some(parts) = rest.strip_prefix("charslice:") {
                    let p: Vec<&str> = parts.split(':').collect();
                    format!("ail_str_slice({}, {}, {} + {})", p[0], p[1], p[1], p[2])
                } else {
                    init.clone()
                }
            } else {
                init.clone()
            };
            if ty == "str" && key_cv.is_none() {
                key_cv = Some(cv.clone());
            }
            last_cv = Some(cv.clone());
            let ct = self.c_type(ty);
            out.push_str(&format!("{}{} {} = {};\n", self.pad(), ct, cv, init_c));
            out.push_str(&format!("{}(void){};\n", self.pad(), cv));
            saved.push((
                var.clone(),
                self.var_types.insert(var.clone(), ty.clone()),
                self.var_c_names.insert(var.clone(), cv),
            ));
            let _ = i;
        }
        // String loops: emit the advance step right after binding.
        if !loop_post.is_empty() {
            out.push_str(&loop_post);
        }
        self.scopes.push(Vec::new());
        let loop_depth = self.scopes.len();
        self.loop_scope_depths.push(loop_depth);
        for st in body {
            self.emit_stmt(st, out)?;
        }
        self.emit_drops_from_depth(loop_depth - 1, out);
        self.loop_scope_depths.pop();
        self.scopes.pop();
        self.indent -= 1;
        out.push_str(&format!("{}}}\n", self.pad()));
        for (var, prev_ty, prev_cv) in saved {
            match prev_ty {
                Some(v) => { self.var_types.insert(var.clone(), v); }
                None => { self.var_types.remove(&var); }
            }
            match prev_cv {
                Some(v) => { self.var_c_names.insert(var.clone(), v); }
                None => { self.var_c_names.remove(&var); }
            }
        }
        // Drop materialized bases / key snapshots.
        self.emit_drops_from_depth(wrap_depth - 1, out);
        self.scopes.pop();
        self.indent -= 1;
        out.push_str(&format!("{}}}\n", pad));
        Ok(())
    }

    fn emit_stmt(&mut self, stmt: &Stmt, out: &mut String) -> Result<(), String> {
        // Join pending spawns before the next non-spawn statement at the
        // same or shallower loop depth: consecutive spawns run
        // concurrently, results are visible to what follows.
        if self.spawn_pending
            && !matches!(stmt, Stmt::Spawn { .. })
            && self.loop_scope_depths.len() <= self.spawn_loop_depth
        {
            self.emit_spawn_join(out);
        }
        let pad = self.pad();
        match stmt {
            Stmt::Let { name, ty, value, .. } => {
                // Tuple destructuring: `let (a, b) = tup;`
                if name.starts_with('(') {
                    let names: Vec<String> = name
                        .trim_matches(|c| c == '(' || c == ')')
                        .split(',')
                        .map(|n| n.trim().to_string())
                        .filter(|n| !n.is_empty())
                        .collect();
                    let (val_c, val_ty) = self.emit_expr(value, None)?;
                    self.flush_hoisted(out);
                    let elems = parse_tuple_ty(strip_ref(&val_ty).2).unwrap_or_default();
                    let tmp = self.fresh_tmp("destr");
                    let ct = self.c_type(&val_ty);
                    out.push_str(&format!("{}{} {} = {};\n", pad, ct, tmp, val_c));
                    if self.is_owned_type(&val_ty) {
                        self.mark_moved_if_ident(value, true);
                        self.consume_owned(value, &val_c, &val_ty);
                        self.flush_hoisted(out);
                    }
                    for (i, nm) in names.iter().enumerate() {
                        let ety = elems.get(i).cloned().unwrap_or_else(|| "i64".to_string());
                        let ect = self.c_type(&ety);
                        let cv = c_var_name(nm);
                        out.push_str(&format!("{}{} {} = {}._{};\n", pad, ect, cv, tmp, i));
                        out.push_str(&format!("{}(void){};\n", pad, cv));
                        self.var_types.insert(nm.clone(), ety.clone());
                        self.var_c_names.insert(nm.clone(), cv.clone());
                        if self.is_owned_type(&ety) {
                            let lf = format!("__ail_live_{}", cv);
                            out.push_str(&format!("{}bool {} = true;\n", pad, lf));
                            if let Some(sc) = self.scopes.last_mut() {
                                sc.push(OwnedLocal {
                                    c_name: cv,
                                    live_flag: lf,
                                    ail_ty: ety,
                                });
                            }
                        }
                    }
                    return Ok(());
                }

                let hint_ty = ty.as_ref().map(|t| self.resolve_ty(t));
                let (val_c, inferred_ty) = self.emit_expr(value, hint_ty.as_deref())?;
                let final_ty = hint_ty.unwrap_or(inferred_ty);
                self.ensure_type_registered(&final_ty);

                // If the RHS was an owned variable or owned temporary, mark source moved
                if self.is_owned_type(&final_ty) {
                    self.mark_moved_if_ident(value, true);
                    // Also if val_c itself is a tracked __ail_own_* tmp, transfer ownership!
                    let mut transferred_lf = None;
                    for sc in self.scopes.iter().rev() {
                        if let Some(loc) = sc.iter().rev().find(|l| l.c_name == val_c) {
                            transferred_lf = Some(loc.live_flag.clone());
                            break;
                        }
                    }
                    if let Some(lf) = transferred_lf {
                        self.stmts_buf.push(format!("{}{} = false;\n", pad, lf));
                    }
                }
                self.flush_hoisted(out);

                if name == "_" {
                    if self.is_owned_type(&final_ty) {
                        let tmp = self.fresh_tmp("discard");
                        let ct = self.c_type(&final_ty);
                        out.push_str(&format!("{}{} {} = {};\n", pad, ct, tmp, val_c));
                        if let Some(dc) = self.drop_call_for_type(&final_ty, &format!("&{}", tmp)) {
                            out.push_str(&format!("{}{}\n", pad, dc));
                        }
                    } else {
                        out.push_str(&format!("{}(void)({});\n", pad, val_c));
                    }
                    return Ok(());
                }

                let ct = self.c_type(&final_ty);
                let cv = if self.var_c_names.contains_key(name) {
                    // Shadowing an existing variable in same/inner scope: give unique C name
                    format!("{}_{}", c_var_name(name), self.fresh_tmp("sh"))
                } else {
                    c_var_name(name)
                };
                out.push_str(&format!("{}{} {} = {};\n", pad, ct, cv, val_c));
                out.push_str(&format!("{}(void){};\n", pad, cv));
                self.var_types.insert(name.clone(), final_ty.clone());
                self.var_c_names.insert(name.clone(), cv.clone());

                if self.is_owned_type(&final_ty) {
                    let lf = format!("__ail_live_{}", cv);
                    out.push_str(&format!("{}bool {} = true;\n", pad, lf));
                    if let Some(sc) = self.scopes.last_mut() {
                        sc.push(OwnedLocal {
                            c_name: cv,
                            live_flag: lf,
                            ail_ty: final_ty,
                        });
                    }
                }
                Ok(())
            }
            Stmt::Assign { target, target_expr, op, value, .. } => {
                let (lhs_c, lhs_ty) = self.emit_lvalue(target, target_expr)?;
                let (rhs_c, _) = self.emit_expr(value, Some(&lhs_ty))?;
                let mut reassign_live_flag: Option<String> = None;
                if op == "=" && self.is_owned_type(&lhs_ty) {
                    self.mark_moved_if_ident(value, true);
                    // Transfer ownership if rhs_c is a tracked temporary
                    let mut rhs_lf = None;
                    for sc in self.scopes.iter().rev() {
                        if let Some(loc) = sc.iter().rev().find(|l| l.c_name == rhs_c) {
                            rhs_lf = Some(loc.live_flag.clone());
                            break;
                        }
                    }
                    if let Some(lf) = rhs_lf {
                        self.stmts_buf.push(format!("{}{} = false;\n", pad, lf));
                    }
                    // Drop old captured value on capture reassign
                    // (FnMut state replacement), unless consumed.
                    if let Expr::Ident(nm) = target_expr {
                        if self.cur_closure_captures.contains(nm) {
                            if let Some(dc) = self
                                .drop_call_for_type(&lhs_ty, &format!("&{}", lhs_c))
                            {
                                self.stmts_buf.push(format!(
                                    "{}if (!__env->__ail_consumed_{}) {{ {} }}\n",
                                    pad,
                                    c_var_name(nm),
                                    dc
                                ));
                            }
                        }
                    }
                    // Drop old element/field on v[i] = x / s.f = x
                    if matches!(target_expr, Expr::Index { .. } | Expr::Field { .. }) {
                        if let Some(dc) =
                            self.drop_call_for_type(&lhs_ty, &format!("&{}", lhs_c))
                        {
                            self.stmts_buf.push(format!("{}{}\n", pad, dc));
                        }
                    }
                    // Drop old value if target is an owned local
                    if let Expr::Ident(nm) = target_expr {
                        if let Some(cv) = self.var_c_names.get(nm).cloned() {
                            if let Some(dc) = self.drop_call_for_type(&lhs_ty, &format!("&{}", cv)) {
                                for sc in self.scopes.iter().rev() {
                                    if let Some(loc) = sc.iter().rev().find(|l| l.c_name == cv) {
                                        self.stmts_buf.push(format!(
                                            "{}if ({}) {{ {} {} = false; }}\n",
                                            pad, loc.live_flag, dc, loc.live_flag
                                        ));
                                        reassign_live_flag = Some(loc.live_flag.clone());
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                self.flush_hoisted(out);
                // Checked compound assignment on integers: x op= y lowers
                // to x = ail_<ty>_<op>(x, y) so overflow/div-by-zero trap.
                // A complex lvalue (index/deref call) is hoisted to a
                // pointer temp so it is evaluated exactly once.
                let checked_compound = checked_int_ty(&lhs_ty)
                    .and_then(|hty| checked_binop_helper(hty, op).map(|h| (hty, h)));
                if let Some((hty, helper)) = checked_compound {
                    // Shift helpers take the count as int64_t.
                    let rhs_c = if matches!(op.as_str(), "<<=" | ">>=") {
                        format!("(int64_t)({})", rhs_c)
                    } else {
                        rhs_c
                    };
                    if lhs_c.contains('(') {
                        let ptr = self.fresh_tmp("lhs");
                        out.push_str(&format!(
                            "{}{}* {} = &({});\n",
                            pad,
                            checked_int_c_ty(hty),
                            ptr,
                            lhs_c
                        ));
                        out.push_str(&format!(
                            "{}*{} = {}(*{}, {});\n",
                            pad, ptr, helper, ptr, rhs_c
                        ));
                    } else {
                        out.push_str(&format!(
                            "{}{} = {}({}, {});\n",
                            pad, lhs_c, helper, lhs_c, rhs_c
                        ));
                    }
                } else {
                    out.push_str(&format!("{}{} {} {};\n", pad, lhs_c, op, rhs_c));
                }
                if op == "=" {
                    if let Expr::Ident(nm) = target_expr {
                        if self.cur_closure_captures.contains(nm)
                            && self.is_owned_type(&lhs_ty)
                        {
                            out.push_str(&format!(
                                "{}__env->__ail_consumed_{} = false;\n",
                                pad,
                                c_var_name(nm)
                            ));
                        }
                    }
                }
                if let Some(lf) = reassign_live_flag {
                    out.push_str(&format!("{}{} = true;\n", pad, lf));
                }
                Ok(())
            }
            Stmt::Return { value, .. } => self.emit_return_stmt(value.as_ref(), out),
            Stmt::If { cond, then_body, else_body } => {
                let (cc, _) = self.emit_expr(cond, Some("bool"))?;
                self.flush_hoisted(out);
                out.push_str(&format!("{}if ({}) {{\n", pad, strip_outer_parens(&cc)));
                self.emit_block(then_body, out)?;
                if !else_body.is_empty() {
                    out.push_str(&format!("{}}} else {{\n", pad));
                    self.emit_block(else_body, out)?;
                }
                out.push_str(&format!("{}}}\n", pad));
                Ok(())
            }
            Stmt::While { cond, body } => {
                // Evaluate cond in loop header cleanly (support hoisted temps by using while(1))
                out.push_str(&format!("{}while (1) {{\n", pad));
                self.indent += 1;
                self.scopes.push(Vec::new());
                let loop_depth = self.scopes.len();
                self.loop_scope_depths.push(loop_depth);

                let (cc, _) = self.emit_expr(cond, Some("bool"))?;
                self.flush_hoisted(out);
                let ipad = self.pad();
                out.push_str(&format!("{}if (!({})) {{\n", ipad, strip_outer_parens(&cc)));
                self.indent += 1;
                self.emit_drops_from_depth(loop_depth - 1, out);
                out.push_str(&format!("{}break;\n", self.pad()));
                self.indent -= 1;
                out.push_str(&format!("{}}}\n", ipad));

                for st in body {
                    self.emit_stmt(st, out)?;
                }
                self.emit_drops_from_depth(loop_depth - 1, out);
                self.loop_scope_depths.pop();
                self.scopes.pop();
                self.indent -= 1;
                out.push_str(&format!("{}}}\n", pad));
                Ok(())
            }
            Stmt::For { var, start, end, inclusive, body } => {
                let (sc, _) = self.emit_expr(start, Some("i64"))?;
                let (ec, _) = self.emit_expr(end, Some("i64"))?;
                self.flush_hoisted(out);
                let end_tmp = self.fresh_tmp("end");
                let cv = if self.var_c_names.contains_key(var) {
                    format!("{}_{}", c_var_name(var), self.fresh_tmp("for"))
                } else {
                    c_var_name(var)
                };
                if *inclusive {
                    // Inclusive end may be INT64_MAX, where cv++ would be
                    // signed-overflow UB. A done flag set in the increment
                    // expression (so `continue` still works) ends the loop
                    // after the last value; the increment itself wraps via
                    // uint64_t, which is defined behavior.
                    let done_tmp = self.fresh_tmp("done");
                    out.push_str(&format!(
                        "{}for (int64_t {} = {}, {} = {}, {} = 0; !{} && {} <= {}; {} = ({} == {}), {} = (int64_t)((uint64_t){} + UINT64_C(1))) {{\n",
                        pad, cv, sc, end_tmp, ec, done_tmp, done_tmp, cv, end_tmp, done_tmp, cv, end_tmp, cv, cv
                    ));
                } else {
                    out.push_str(&format!(
                        "{}for (int64_t {} = {}, {} = {}; {} < {}; {}++) {{\n",
                        pad, cv, sc, end_tmp, ec, cv, end_tmp, cv
                    ));
                }
                let saved_ty = self.var_types.insert(var.clone(), "i64".to_string());
                let saved_cv = self.var_c_names.insert(var.clone(), cv.clone());
                self.indent += 1;
                out.push_str(&format!("{}(void){};\n", self.pad(), cv));
                self.scopes.push(Vec::new());
                let loop_depth = self.scopes.len();
                self.loop_scope_depths.push(loop_depth);
                for st in body {
                    self.emit_stmt(st, out)?;
                }
                self.emit_drops_from_depth(loop_depth - 1, out);
                self.loop_scope_depths.pop();
                self.scopes.pop();
                self.indent -= 1;
                match saved_ty {
                    Some(v) => { self.var_types.insert(var.clone(), v); }
                    None => { self.var_types.remove(var); }
                }
                match saved_cv {
                    Some(v) => { self.var_c_names.insert(var.clone(), v); }
                    None => { self.var_c_names.remove(var); }
                }
                out.push_str(&format!("{}}}\n", pad));
                Ok(())
            }
            Stmt::ForEach { vars, iter, body, .. } => {
                self.emit_foreach(vars, iter, body, out)
            }
            Stmt::Loop { body } => {
                out.push_str(&format!("{}while (1) {{\n", pad));
                self.indent += 1;
                self.scopes.push(Vec::new());
                let loop_depth = self.scopes.len();
                self.loop_scope_depths.push(loop_depth);
                for st in body {
                    self.emit_stmt(st, out)?;
                }
                self.emit_drops_from_depth(loop_depth - 1, out);
                self.loop_scope_depths.pop();
                self.scopes.pop();
                self.indent -= 1;
                out.push_str(&format!("{}}}\n", pad));
                Ok(())
            }
            Stmt::Break => {
                let d = self.loop_scope_depths.last().copied().unwrap_or(1).saturating_sub(1);
                self.emit_drops_from_depth(d, out);
                out.push_str(&format!("{}break;\n", pad));
                Ok(())
            }
            Stmt::Continue => {
                let d = self.loop_scope_depths.last().copied().unwrap_or(1).saturating_sub(1);
                self.emit_drops_from_depth(d, out);
                out.push_str(&format!("{}continue;\n", pad));
                Ok(())
            }
            Stmt::Spawn { body } => {
                // Real thread via task group (v2 slice 5). Captures are
                // copied into a heap env; join happens before the next
                // non-spawn statement / return / fn exit.
                let sid = self.lower_spawn(body)?;
                let cl = self.spawn_helpers[sid - 1].clone();
                if self.cur_task_group.is_none() {
                    let tg = self.fresh_tmp("tg");
                    out.push_str(&format!("{}AilTaskGroup {} = ail_task_group_new();\n", pad, tg));
                    self.cur_task_group = Some(tg);
                }
                let tg = self.cur_task_group.clone().unwrap();
                // Not "senv": fresh_tmp would mint __ail_senv_N, shadowing
                // the spawn env typedef __ail_senv_<sid> in C once a fn
                // has >=3 spawns (typedef hidden by the variable).
                let env_var = self.fresh_tmp("spawn_env");
                out.push_str(&format!(
                    "{}{}* {} = ({}*)malloc(sizeof({}));\n",
                    pad, cl.env_struct, env_var, cl.env_struct, cl.env_struct
                ));
                for (cn, _) in &cl.captures {
                    let ccv = self.var_c_names.get(cn).cloned().unwrap_or_else(|| c_var_name(cn));
                    out.push_str(&format!("{}{}->{} = {};\n", pad, env_var, c_var_name(cn), ccv));
                }
                out.push_str(&format!(
                    "{}ail_task_group_spawn(&{}, {}, {});\n",
                    pad, tg, cl.fn_name, env_var
                ));
                if !self.spawn_pending {
                    self.spawn_loop_depth = self.loop_scope_depths.len();
                }
                self.spawn_pending = true;
                Ok(())
            }
            Stmt::Expr(e) => {
                // Statement-position match can emit directly without result temp if void
                if let Expr::Match { .. } = e {
                    let (ec, ety) = self.emit_expr(e, Some("void"))?;
                    self.flush_hoisted(out);
                    if ety != "void" && !ec.is_empty() {
                        out.push_str(&format!("{}(void)({});\n", pad, ec));
                    }
                    return Ok(());
                }
                let (ec, ety) = self.emit_expr(e, None)?;
                self.flush_hoisted(out);
                if ety == "void" || ec.is_empty() {
                    if !ec.is_empty() {
                        out.push_str(&format!("{}{};\n", pad, ec));
                    }
                } else {
                    out.push_str(&format!("{}(void)({});\n", pad, ec));
                }
                Ok(())
            }
        }
    }

    fn emit_block(&mut self, stmts: &[Stmt], out: &mut String) -> Result<(), String> {
        let saved_types = self.var_types.clone();
        let saved_cnames = self.var_c_names.clone();
        let saved_closures = self.closure_vars.clone();
        self.indent += 1;
        self.scopes.push(Vec::new());
        let depth = self.scopes.len();
        let mut ended_with_jump = false;
        for st in stmts {
            if matches!(st, Stmt::Return { .. } | Stmt::Break | Stmt::Continue) {
                ended_with_jump = true;
            }
            self.emit_stmt(st, out)?;
        }
        if !ended_with_jump {
            self.emit_drops_from_depth(depth - 1, out);
        }
        self.scopes.pop();
        self.indent -= 1;
        self.var_types = saved_types;
        self.var_c_names = saved_cnames;
        self.closure_vars = saved_closures;
        Ok(())
    }

    fn emit_return_stmt(&mut self, val: Option<&Expr>, out: &mut String) -> Result<(), String> {
        self.emit_spawn_join(out);
        let pad = self.pad();
        let ret_ty = self.cur_fn_ret_ty.clone();
        if let Some(e) = val {
            let (ec, _) = self.emit_expr(e, Some(&ret_ty))?;
            if self.is_owned_type(&ret_ty) {
                self.mark_moved_if_ident(e, true);
                let mut transferred_lf = None;
                for sc in self.scopes.iter().rev() {
                    if let Some(loc) = sc.iter().rev().find(|l| l.c_name == ec) {
                        transferred_lf = Some(loc.live_flag.clone());
                        break;
                    }
                }
                if let Some(lf) = transferred_lf {
                    self.stmts_buf.push(format!("{}{} = false;\n", pad, lf));
                }
            }
            self.flush_hoisted(out);
            let ret_c = self.c_type(&ret_ty);
            let res_var = self.fresh_tmp("ret");
            out.push_str(&format!("{}{} {} = {};\n", pad, ret_c, res_var, ec));

            // Check @post contracts (unless --release)
            if !self.opts.release && !self.cur_fn_post_conds.is_empty() {
                let posts = self.cur_fn_post_conds.clone();
                let saved_r_ty = self.var_types.insert("result".to_string(), ret_ty.clone());
                let saved_r_cv = self.var_c_names.insert("result".to_string(), res_var.clone());
                for (cond, line, _) in &posts {
                    let (cc, _) = self.emit_expr(cond, Some("bool"))?;
                    self.flush_hoisted(out);
                    out.push_str(&format!(
                        "{}if (!({})) {{ ail_contract_fail(\"post\", {}, {}, {}, {}); }}\n",
                        pad,
                        cc,
                        c_escape_str(&self.cur_fn_name),
                        c_escape_str(&expr_summary(cond)),
                        c_escape_str(&self.opts.source_file),
                        line
                    ));
                }
                match saved_r_ty {
                    Some(v) => { self.var_types.insert("result".to_string(), v); }
                    None => { self.var_types.remove("result"); }
                }
                match saved_r_cv {
                    Some(v) => { self.var_c_names.insert("result".to_string(), v); }
                    None => { self.var_c_names.remove("result"); }
                }
            }

            self.emit_drops_from_depth(0, out);
            out.push_str(&format!("{}return {};\n", pad, res_var));
        } else {
            self.emit_drops_from_depth(0, out);
            out.push_str(&format!("{}return;\n", pad));
        }
        Ok(())
    }

    fn emit_lvalue(&mut self, target: &str, target_expr: &Expr) -> Result<(String, String), String> {
        match target_expr {
            Expr::Ident(nm) => {
                let cv = self.var_c_names.get(nm).cloned().unwrap_or_else(|| c_var_name(nm));
                let ty = self.var_types.get(nm).cloned().unwrap_or_else(|| "i64".to_string());
                Ok((cv, ty))
            }
            Expr::Field { object, field } => {
                let (oc, oty) = self.emit_expr(object, None)?;
                let (is_ref, _, inner) = strip_ref(&oty);
                let op = if is_ref { "->" } else { "." };
                let fty = self.lookup_field_type(inner, field).unwrap_or_else(|| "i64".to_string());
                Ok((format!("{}{}{}", oc, op, c_var_name(field)), fty))
            }
            Expr::Index { object, index } => {
                let (oc, oty) = self.emit_expr(object, None)?;
                let (ic, _) = self.emit_expr(index, Some("i64"))?;
                let (_, _, inner) = strip_ref(&oty);
                // Raw pointer (arena_alloc): ptr[i] is C pointer indexing.
                // Vec collections store elements in `.data`. Emitting
                // `.data[i]` unconditionally produced invalid C for ptr.
                if let Some(elem) = inner.strip_prefix("*mut").or_else(|| inner.strip_prefix("*const")) {
                    let elem_ty = elem.trim();
                    let elem_ty = if elem_ty.is_empty() { "i64" } else { elem_ty };
                    return Ok((format!("({}[{}])", oc, ic), elem_ty.to_string()));
                }
                if let Some(CollKind::Vec(elem)) = coll_parts(inner) {
                    self.ensure_type_registered(inner);
                    let p = format!("__ail_coll_{}", mangle_type_name(inner));
                    return Ok((
                        format!("(*{}_get({}, {}))", p, addr_of(&oc, &oty), ic),
                        elem,
                    ));
                }
                let elem_ty = match inner {
                    "VecF64" => "f64",
                    "VecStr" => "str",
                    _ => "i64",
                };
                let acc = if strip_ref(&oty).0 { "->" } else { "." };
                Ok((format!("{}{}data[{}]", oc, acc, ic), elem_ty.to_string()))
            }
            _ => {
                let cv = self.var_c_names.get(target).cloned().unwrap_or_else(|| c_var_name(target));
                let ty = self.var_types.get(target).cloned().unwrap_or_else(|| "i64".to_string());
                Ok((cv, ty))
            }
        }
    }

    fn lookup_field_type(&self, struct_ty: &str, field: &str) -> Option<String> {
        let cn = mangle_type_name(struct_ty);
        if let Some(&idx) = self.mono_struct_map.get(&cn) {
            for (fnm, fty) in &self.mono_structs[idx].fields {
                if fnm == field {
                    return Some(fty.clone());
                }
            }
        }
        if let Some(sd) = self.struct_defs.get(struct_ty) {
            for (fnm, fty) in &sd.fields {
                if fnm == field {
                    return Some(fty.clone());
                }
            }
        }
        None
    }

    // ── Expression Emission ─────────────────────────────────────────────

    /// Lower a closure literal to an owned fat handle value
    /// `{fn, heap_env, env_drop}` (Phase 3 slice 3). Owned captures
    /// move into the heap env; Copy captures copy. The handle is a
    /// tracked owned temporary: scope-exit drops it unless ownership
    /// transfers (let/return/field/push/arg).
    fn emit_closure_value(
        &mut self,
        expr: &Expr,
        expected_ty: Option<&str>,
    ) -> Result<(String, String), String> {
        let (hint_params, hint_ret) = expected_ty
            .and_then(|t| parse_fn_ty(strip_ref(t).2))
            .map(|(ps, r)| (Some(ps), Some(r)))
            .unwrap_or((None, None));
        let cid = self.lower_closure(expr, hint_params, hint_ret)?;
        let cl = self.closures[cid - 1].clone();
        let pad = self.pad();
        let env_var = self.fresh_tmp("cenv");
        self.stmts_buf.push(format!(
            "{}{}* {} = ({}*)calloc(1, sizeof({}));\n",
            pad, cl.env_struct, env_var, cl.env_struct, cl.env_struct
        ));
        self.stmts_buf.push(format!(
            "{}if (!{}) ail_panic(\"out of memory (closure env)\");\n",
            pad, env_var
        ));
        for (cn, cty) in &cl.captures {
            let ccv = self.var_c_names.get(cn).cloned().unwrap_or_else(|| c_var_name(cn));
            self.stmts_buf.push(format!(
                "{}{}->{} = {};\n",
                pad, env_var, c_var_name(cn), ccv
            ));
            // Owned capture moves into the env.
            self.consume_owned(&Expr::Ident(cn.clone()), &ccv, cty);
        }
        let sig = format!(
            "fn({}) -> {}",
            cl.params.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>().join(", "),
            cl.ret_ty
        );
        let handle_c = self.c_type(&sig);
        let handle = format!(
            "(({}){{{}, {}, __ail_env_drop_{}}})",
            handle_c, cl.fn_name, env_var, cid
        );
        let tmp = self.register_owned_tmp(&sig, handle);
        Ok((tmp, sig))
    }

    /// Expression emission with `dyn Trait` coercion at expected-type
    /// positions (let annotation, field, push/insert, arg, return,
    /// Option payload): a concrete impl value moves into a heap box.
    fn emit_expr(&mut self, expr: &Expr, expected_ty: Option<&str>) -> Result<(String, String), String> {
        if let Some(exp) = expected_ty {
            if let Some(tname) = dyn_trait_of(exp) {
                // Branching exprs coerce per-branch via expected_ty.
                if matches!(expr, Expr::IfExpr { .. } | Expr::Match { .. }) {
                    return self.emit_expr_inner(expr, expected_ty);
                }
                let (c, ty) = self.emit_expr_inner(expr, None)?;
                if dyn_trait_of(&ty).as_deref() == Some(tname.as_str()) {
                    return Ok((c, format!("dyn {}", tname)));
                }
                let concrete = strip_ref(&ty).2.to_string();
                let base = split_generic(&concrete)
                    .map(|(b, _)| b)
                    .unwrap_or_else(|| concrete.clone());
                let has_impl = self.prog.impls.iter().any(|imp| {
                    imp.trait_name.as_deref() == Some(tname.as_str()) && imp.target == base
                });
                if !has_impl {
                    return Err(format!(
                        "E0201: {} does not impl {} for dyn {} coercion",
                        concrete, tname, tname
                    ));
                }
                self.ensure_type_registered(&concrete);
                let pair = (tname.clone(), concrete.clone());
                if !self.dyn_boxes.contains(&pair) {
                    self.dyn_boxes.push(pair);
                }
                if !self.dyn_traits.contains(&tname) {
                    self.dyn_traits.push(tname.clone());
                }
                self.consume_owned(expr, &c, &ty);
                let boxed = format!(
                    "__ail_box_{}_{}({})",
                    sanitize_ident(&tname),
                    mangle_type_name(&concrete),
                    c
                );
                let tmp = self.register_owned_tmp(&format!("dyn {}", tname), boxed);
                return Ok((tmp, format!("dyn {}", tname)));
            }
        }
        self.emit_expr_inner(expr, expected_ty)
    }

    fn emit_expr_inner(&mut self, expr: &Expr, expected_ty: Option<&str>) -> Result<(String, String), String> {
        match expr {
            Expr::Int(s) => {
                // A literal in a typed integer context takes that type
                // and must fit it: `let x: u8 = 300;` is a compile
                // error, not a silent C truncation to 44. The sole
                // exception is the magnitude of a signed minimum under
                // unary `-` (neg_min_literal_ok), which the unary arm
                // folds to the negative literal.
                let ty = match expected_ty {
                    Some(t) if checked_int_ty(strip_ref(t).2).is_some() => {
                        strip_ref(t).2.to_string()
                    }
                    _ => "i64".to_string(),
                };
                let canon = checked_int_ty(&ty).unwrap();
                if let Some(mag) = parse_int_literal_mag(s) {
                    let (lo, hi, _) = checked_int_range(canon);
                    let min_mag = if lo < 0 { (-lo) as u128 } else { 0 };
                    if mag > hi as u128
                        && !(self.neg_min_literal_ok && lo < 0 && mag == min_mag)
                    {
                        return Err(format!(
                            "E0201: integer literal {} does not fit {} (range {}..={}); use an explicit `as` cast to truncate",
                            s, ty, lo, hi
                        ));
                    }
                }
                let lit = match canon {
                    "u64" => format!("UINT64_C({})", s),
                    "i64" => format!("INT64_C({})", s),
                    _ => format!("(({}){})", checked_int_c_ty(canon), s),
                };
                Ok((lit, ty))
            }
            Expr::Float(s) => {
                let ty = if expected_ty == Some("f32") { "f32" } else { "f64" };
                let lit = if ty == "f32" { format!("((float){})", s) } else { s.clone() };
                Ok((lit, ty.to_string()))
            }
            Expr::Bool(b) => Ok((if *b { "true" } else { "false" }.to_string(), "bool".to_string())),
            Expr::Str(s) => Ok((c_escape_str(s), "str".to_string())),
            Expr::FString(tmpl) => self.emit_fstring(tmpl),
            Expr::Ident(name) => {
                if name == "None" {
                    return self.emit_enum_ctor("Option", "None", &[], expected_ty);
                }
                if let Some(cv) = self.var_c_names.get(name).cloned() {
                    let ty = self.var_types.get(name).cloned().unwrap_or_else(|| "i64".to_string());
                    return Ok((cv, ty));
                }
                if let Some(cd) = self.const_defs.get(name) {
                    return Ok((format!("__ail_const_{}", name), cd.ty.clone()));
                }
                if let Some(en) = self.variant_to_enum.get(name).cloned() {
                    return self.emit_enum_ctor(&en, name, &[], expected_ty);
                }
                if let Some(fd) = self.fn_defs.get(name).copied() {
                    if !self.trampolines.contains(name) {
                        self.trampolines.push(name.clone());
                    }
                    let sig = format!(
                        "fn({}) -> {}",
                        fd.param_types.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>().join(", "),
                        if fd.return_type.trim().is_empty() { "void".to_string() } else { fd.return_type.clone() }
                    );
                    let handle_c = self.c_type(&sig);
                    return Ok((
                        format!("(({}){{__ail_tramp_{}, NULL, NULL}})", handle_c, name),
                        sig,
                    ));
                }
                Ok((c_var_name(name), "i64".to_string()))
            }
            Expr::Path(segs) => {
                if segs.len() == 2 {
                    let en = &segs[0];
                    let vn = &segs[1];
                    if self.enum_defs.contains_key(en) {
                        return self.emit_enum_ctor(en, vn, &[], expected_ty);
                    }
                    // Static associated function e.g. Type::new
                    return Ok((format!("__ail_fn_{}__{}", sanitize_ident(en), vn), "fn".to_string()));
                }
                let joined = segs.join("__");
                Ok((joined, "i64".to_string()))
            }
            Expr::Unary { op, operand } => {
                // `.await` is a synchronous no-op today (W0602, RFC 0001):
                // lower to the operand itself, never a C `await(...)` call.
                if op == "await" {
                    return self.emit_expr(operand, expected_ty);
                }
                if op == "&" || op == "&mut" {
                    let (oc, oty) = self.emit_expr(operand, None)?;
                    let (is_ref, _, _) = strip_ref(&oty);
                    if is_ref {
                        return Ok((oc, oty));
                    }
                    let rty = if op == "&mut" {
                        format!("&mut {}", oty)
                    } else {
                        format!("&{}", oty)
                    };
                    return Ok((format!("(&({}))", oc), rty));
                }
                let saved_neg_ok = self.neg_min_literal_ok;
                if op == "-" && matches!(operand.as_ref(), Expr::Int(_)) {
                    self.neg_min_literal_ok = true;
                }
                let emitted = self.emit_expr(operand, expected_ty);
                self.neg_min_literal_ok = saved_neg_ok;
                let (oc, oty) = emitted?;
                // Checked integer negation. A negated literal folds to a
                // negative literal (so -9223372036854775808 emits INT64_MIN
                // instead of an out-of-range positive constant); any other
                // integer operand goes through the trapping helper.
                if op == "-" {
                    if let Expr::Int(s) = operand.as_ref() {
                        if let Some(mag) = parse_int_literal_mag(s) {
                            if let Some(hty) = checked_int_ty(strip_ref(&oty).2) {
                                let (lo, _, _) = checked_int_range(hty);
                                if lo < 0 && mag <= (-lo) as u128 {
                                    if hty == "i64" && mag == 9223372036854775808 {
                                        return Ok(("INT64_MIN".to_string(), oty));
                                    }
                                    if hty == "i64" {
                                        return Ok((format!("INT64_C(-{})", mag), oty));
                                    }
                                    return Ok((
                                        format!(
                                            "(({})-{})",
                                            checked_int_c_ty(hty),
                                            mag
                                        ),
                                        oty,
                                    ));
                                }
                                if lo == 0 && mag != 0 {
                                    return Ok((
                                        format!(
                                            "ail_{}_neg(({} )({}))",
                                            hty,
                                            checked_int_c_ty(hty),
                                            oc
                                        ),
                                        oty,
                                    ));
                                }
                            }
                        }
                    }
                    let (_, _, inner) = strip_ref(&oty);
                    if let Some(hty) = checked_int_ty(inner) {
                        return Ok((
                            format!("ail_{}_neg({})", hty, deref_int_operand(oc, &oty)),
                            inner.to_string(),
                        ));
                    }
                }
                // Bitwise not on a narrow integer must stay narrow:
                // ~(255u8) is 0, not C's promoted -256.
                if op == "~" {
                    let (_, _, inner) = strip_ref(&oty);
                    if let Some(hty) = checked_int_ty(inner) {
                        return Ok((
                            format!(
                                "(({})~({}))",
                                checked_int_c_ty(hty),
                                deref_int_operand(oc, &oty)
                            ),
                            inner.to_string(),
                        ));
                    }
                }
                let cop = match op.as_str() {
                    "not" => "!",
                    _ => op.as_str(),
                };
                let rty = if cop == "!" {
                    "bool".to_string()
                } else if cop == "*" {
                    strip_ref(&oty).2.to_string()
                } else {
                    oty
                };
                Ok((format!("({}({}))", cop, oc), rty))
            }
            Expr::Binary { op, left, right } => {
                // Short-circuit: RHS hoisted pre-statements must run only
                // when the RHS actually evaluates (v2 slice 5).
                if matches!(op.as_str(), "&&" | "||" | "and" | "or") {
                    let (lc, _) = self.emit_expr(left, Some("bool"))?;
                    let saved_buf = std::mem::take(&mut self.stmts_buf);
                    let scope_lens: Vec<usize> = self.scopes.iter().map(|sc| sc.len()).collect();
                    self.indent += 1;
                    let (rc, _) = self.emit_expr(right, Some("bool"))?;
                    let rhs_buf = std::mem::take(&mut self.stmts_buf);
                    self.indent -= 1;
                    // Owned tmps registered while lowering RHS belong to
                    // the guarded block: drop them inside it, then remove
                    // them from outer scopes so later drops don't refer
                    // to block-scoped C vars.
                    let mut rhs_extra: Vec<OwnedLocal> = Vec::new();
                    for (si, sc) in self.scopes.iter_mut().enumerate() {
                        let keep = scope_lens.get(si).copied().unwrap_or(0);
                        if sc.len() > keep {
                            rhs_extra.extend(sc.drain(keep..));
                        }
                    }
                    let mut rhs_drops: Vec<String> = Vec::new();
                    for loc in rhs_extra.iter().rev() {
                        if let Some(dc) =
                            self.drop_call_for_type(&loc.ail_ty, &format!("&{}", loc.c_name))
                        {
                            rhs_drops.push(format!(
                                "{}if ({}) {{ {} {} = false; }}\n",
                                "    ".repeat(self.indent + 1),
                                loc.live_flag,
                                dc,
                                loc.live_flag
                            ));
                        }
                    }
                    self.stmts_buf = saved_buf;
                    if rhs_buf.is_empty() && rhs_drops.is_empty() {
                        let cop = if matches!(op.as_str(), "&&" | "and") { "&&" } else { "||" };
                        return Ok((format!("(({}) {} ({}))", lc, cop, rc), "bool".to_string()));
                    }
                    let pad = self.pad();
                    let res = self.fresh_tmp("sc");
                    self.stmts_buf.push(format!("{}bool {} = ({});\n", pad, res, lc));
                    let guard = if matches!(op.as_str(), "&&" | "and") {
                        res.clone()
                    } else {
                        format!("!{}", res)
                    };
                    self.stmts_buf.push(format!("{}if ({}) {{\n", pad, guard));
                    self.stmts_buf.extend(rhs_buf);
                    self.stmts_buf.push(format!("{}    {} = ({});\n", pad, res, rc));
                    self.stmts_buf.extend(rhs_drops);
                    self.stmts_buf.push(format!("{}}}\n", pad));
                    return Ok((res, "bool".to_string()));
                }
                // Shifts: result type and count limit come from the
                // left operand alone; the count is any integer, passed
                // as int64_t to the checked helper (a u64 count above
                // INT64_MAX converts negative and traps, which is the
                // correct outcome for an out-of-range count). Other
                // arithmetic propagates a typed integer expectation to
                // the left operand so `let x: u8 = 200 + 100;` checks
                // at u8 width instead of truncating an i64 result.
                let (lc, lty, rc, rty) = if matches!(op.as_str(), "<<" | ">>") {
                    let (lc, lty) = self.emit_expr(left, expected_ty)?;
                    let (rc, rty) = self.emit_expr(right, Some("i64"))?;
                    let li = strip_ref(&lty).2;
                    let ri = strip_ref(&rty).2;
                    if let (Some(hty), Some(_)) =
                        (checked_int_ty(li), checked_int_ty(ri))
                    {
                        let helper = checked_binop_helper(hty, op).unwrap();
                        return Ok((
                            format!(
                                "{}({}, (int64_t)({}))",
                                helper,
                                deref_int_operand(lc, &lty),
                                deref_int_operand(rc, &rty)
                            ),
                            strip_ref(&lty).2.to_string(),
                        ));
                    }
                    (lc, lty, rc, rty)
                } else {
                    let left_expected = expected_ty.filter(|t| {
                        checked_int_ty(strip_ref(t).2).is_some()
                            && matches!(
                                op.as_str(),
                                "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^"
                            )
                    });
                    let (lc, lty) = self.emit_expr(left, left_expected)?;
                    let (rc, rty) = self.emit_expr(right, Some(&lty))?;
                    (lc, lty, rc, rty)
                };
                // Borrowed integer operands (`v[0] + 1`, `&x < y`) deref
                // to values for numeric ops; structural equality and
                // owned types keep the reference for addr_of below.
                let (lc, rc) = if matches!(
                    op.as_str(),
                    "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "==" | "!=" | "<"
                        | "<=" | ">" | ">="
                ) {
                    (deref_int_operand(lc, &lty), deref_int_operand(rc, &rty))
                } else {
                    (lc, rc)
                };
                if (op == "==" || op == "!=") && (lty == "str" || rty == "str") {
                    let eq = format!("ail_str_eq({}, {})", lc, rc);
                    let res = if op == "!=" { format!("(!{})", eq) } else { eq };
                    return Ok((res, "bool".to_string()));
                }
                if (op == "==" || op == "!=") && (lty == "String" || rty == "String") {
                    let eq = format!("ail_string_eq({}, {})", addr_of(&lc, &lty), addr_of(&rc, &rty));
                    let res = if op == "!=" { format!("(!{})", eq) } else { eq };
                    return Ok((res, "bool".to_string()));
                }
                if op == "==" || op == "!=" {
                    let li = strip_ref(&lty).2.to_string();
                    let ri = strip_ref(&rty).2.to_string();
                    let structural = li == ri
                        && (is_generic_coll(&li)
                            || matches!(li.as_str(), "VecI64" | "VecF64" | "VecStr" | "MapI64")
                            || li.starts_with('(')
                            || split_generic(&li).map_or(false, |(b, _)| {
                                matches!(b.as_str(), "Option" | "Result")
                            })
                            || self.struct_defs.contains_key(split_generic(&li).map(|(b, _)| b).unwrap_or_else(|| li.clone()).as_str())
                            || self.enum_defs.contains_key(split_generic(&li).map(|(b, _)| b).unwrap_or_else(|| li.clone()).as_str()));
                    if structural {
                        self.ensure_type_registered(&li);
                        let eq = self.eq_expr(&li, &addr_of(&lc, &lty), &addr_of(&rc, &rty));
                        let res = if op == "!=" { format!("(!{})", eq) } else { eq };
                        return Ok((res, "bool".to_string()));
                    }
                }
                if is_tensor_ty(&lty) && is_tensor_ty(&rty) {
                    let f = match op.as_str() {
                        "+" => Some("ail_tensor_add"),
                        "-" => Some("ail_tensor_sub"),
                        "*" => Some("ail_tensor_mul"),
                        "@" => Some("ail_tensor_matmul"),
                        _ => None,
                    };
                    if let Some(f) = f {
                        let call = format!("{}({}, {})", f, addr_of(&lc, &lty), addr_of(&rc, &rty));
                        let tmp = self.register_owned_tmp("Tensor", call);
                        return Ok((tmp, "Tensor".to_string()));
                    }
                }
                if op == "+" && lty == "str" && rty == "str" {
                    return Ok((format!("ail_str_concat({}, {})", lc, rc), "str".to_string()));
                }
                // Bitwise ops on narrow integers cast back to the
                // result width (C would promote u8|u8 to int).
                if matches!(op.as_str(), "&" | "|" | "^") {
                    let li = strip_ref(&lty).2;
                    let ri = strip_ref(&rty).2;
                    if let (Some(lrank), Some(rrank)) =
                        (checked_int_rank(li), checked_int_rank(ri))
                    {
                        let res_ty = if lrank >= rrank { li } else { ri };
                        let ct = checked_int_c_ty(checked_int_ty(res_ty).unwrap());
                        return Ok((
                            format!("(({})(({}) {} ({})))", ct, lc, op, rc),
                            res_ty.to_string(),
                        ));
                    }
                }
                // Checked integer arithmetic: trap on overflow / div-by-zero
                // instead of C UB or silent wrapping (see ail_runtime.h).
                if matches!(op.as_str(), "+" | "-" | "*" | "/" | "%") {
                    let li = strip_ref(&lty).2;
                    let ri = strip_ref(&rty).2;
                    if let (Some(lrank), Some(rrank)) =
                        (checked_int_rank(li), checked_int_rank(ri))
                    {
                        let res_ty = if lrank >= rrank { li } else { ri };
                        let helper_ty = checked_int_ty(res_ty).unwrap();
                        let helper = checked_binop_helper(helper_ty, op).unwrap();
                        let ct = checked_int_c_ty(helper_ty);
                        let lc = if checked_int_ty(li) == Some(helper_ty) {
                            lc
                        } else {
                            format!("({})({})", ct, lc)
                        };
                        let rc = if checked_int_ty(ri) == Some(helper_ty) {
                            rc
                        } else {
                            format!("({})({})", ct, rc)
                        };
                        return Ok((format!("{}({}, {})", helper, lc, rc), res_ty.to_string()));
                    }
                }
                let cop = match op.as_str() {
                    "and" => "&&",
                    "or" => "||",
                    _ => op.as_str(),
                };
                let res_ty = if matches!(cop, "==" | "!=" | "<" | "<=" | ">" | ">=" | "&&" | "||") {
                    "bool".to_string()
                } else if lty == "f64" || rty == "f64" {
                    "f64".to_string()
                } else {
                    lty
                };
                Ok((format!("(({}) {} ({}))", lc, cop, rc), res_ty))
            }
            Expr::Field { object, field } => {
                let (oc, oty) = self.emit_expr(object, None)?;
                let (is_ref, _, inner) = strip_ref(&oty);
                let op = if is_ref { "->" } else { "." };
                if let Ok(idx) = field.parse::<usize>() {
                    if let Some(elems) = parse_tuple_ty(inner) {
                        let fty = elems.get(idx).cloned().unwrap_or_else(|| "i64".to_string());
                        return Ok((format!("({}{}_{})", oc, op, idx), fty));
                    }
                }
                let fty = self.lookup_field_type(inner, field).unwrap_or_else(|| "i64".to_string());
                Ok((format!("({}{}{})", oc, op, c_var_name(field)), fty))
            }
            Expr::Index { object, index } => {
                let (oc, oty) = self.emit_expr(object, None)?;
                let (_, _, inner) = strip_ref(&oty);
                if let Some(kind) = coll_parts(inner) {
                    self.ensure_type_registered(inner);
                    let p = format!("__ail_coll_{}", mangle_type_name(inner));
                    return match kind {
                        CollKind::Vec(elem) => {
                            let (ic, _) = self.emit_expr(index, Some("i64"))?;
                            Ok((
                                format!("{}_get({}, {})", p, addr_of(&oc, &oty), ic),
                                format!("&{}", elem),
                            ))
                        }
                        CollKind::Map(k, v) => {
                            let (kc, kt) = self.emit_expr(index, Some(&k))?;
                            let kc = self.coerce_str_arg(kc, &kt, &k);
                            Ok((
                                format!("{}_get({}, {})", p, addr_of(&oc, &oty), kc),
                                format!("Option<&{}>", v),
                            ))
                        }
                    };
                }
                let (ic, _) = self.emit_expr(index, Some("i64"))?;
                match inner {
                    "VecI64" => Ok((format!("ail_vec_i64_get({}, {})", addr_of(&oc, &oty), ic), "i64".to_string())),
                    "VecF64" => Ok((format!("ail_vec_f64_get({}, {})", addr_of(&oc, &oty), ic), "f64".to_string())),
                    "VecStr" => Ok((format!("ail_vec_str_get({}, {})", addr_of(&oc, &oty), ic), "str".to_string())),
                    _ => {
                        let elem_ty = inner
                            .strip_prefix("*mut")
                            .or_else(|| inner.strip_prefix("*const"))
                            .map(|e| e.trim())
                            .filter(|e| !e.is_empty())
                            .unwrap_or("i64");
                        Ok((format!("({}[{}])", oc, ic), elem_ty.to_string()))
                    }
                }
            }
            Expr::StructLit { name, fields } => {
                // Generic struct literal `Box { val: 42 }`: infer type
                // args from field value types vs declared field types.
                let generic_decl = self
                    .struct_defs
                    .get(name)
                    .filter(|sd| !sd.type_params.is_empty())
                    .copied();
                let mut pre_lowered: Option<Vec<(String, String)>> = None;
                let target_ty = if let Some(sd) = generic_decl {
                    if let Some(et) = expected_ty.filter(|et| et.contains('<')) {
                        et.to_string()
                    } else {
                        let mut lowered = Vec::new();
                        let mut subst: HashMap<String, String> = HashMap::new();
                        for (fnm, fval) in fields {
                            let (vc, vty) = self.emit_expr(fval, None)?;
                            if let Some((_, decl_ty)) = sd.fields.iter().find(|(n, _)| n == fnm) {
                                let (_, _, d_inner) = strip_ref(decl_ty);
                                if sd.type_params.iter().any(|tp| tp.name == d_inner) {
                                    subst.entry(d_inner.to_string()).or_insert_with(|| vty.clone());
                                }
                            }
                            lowered.push((vc, vty));
                        }
                        let targs: Vec<String> = sd
                            .type_params
                            .iter()
                            .map(|tp| subst.get(&tp.name).cloned().unwrap_or_else(|| "i64".to_string()))
                            .collect();
                        pre_lowered = Some(lowered);
                        format!("{}<{}>", name, targs.join(", "))
                    }
                } else {
                    expected_ty
                        .filter(|et| et.starts_with(name))
                        .unwrap_or(name)
                        .to_string()
                };
                self.ensure_type_registered(&target_ty);
                let ct = self.c_type(&target_ty);
                let tmp = self.fresh_tmp("st");
                let pad = self.pad();
                self.stmts_buf.push(format!("{}{} {} = {{0}};\n", pad, ct, tmp));
                for (fi, (fnm, fval)) in fields.iter().enumerate() {
                    let fty = self.lookup_field_type(&target_ty, fnm);
                    let (vc, vty) = if let Some(pre) = &pre_lowered {
                        pre[fi].clone()
                    } else {
                        self.emit_expr(fval, fty.as_deref())?
                    };
                    if self.is_owned_type(&vty) {
                        self.mark_moved_if_ident(fval, true);
                        let mut transferred_lf = None;
                        for sc in self.scopes.iter().rev() {
                            if let Some(loc) = sc.iter().rev().find(|l| l.c_name == vc) {
                                transferred_lf = Some(loc.live_flag.clone());
                                break;
                            }
                        }
                        if let Some(lf) = transferred_lf {
                            self.stmts_buf.push(format!("{}{} = false;\n", pad, lf));
                        }
                    }
                    self.stmts_buf
                        .push(format!("{}{}.{} = {};\n", pad, tmp, c_var_name(fnm), vc));
                }
                if self.is_owned_type(&target_ty) {
                    let lf = format!("__ail_live_{}", tmp);
                    self.stmts_buf.push(format!("{}bool {} = true;\n", pad, lf));
                    if let Some(sc) = self.scopes.last_mut() {
                        sc.push(OwnedLocal {
                            c_name: tmp.clone(),
                            live_flag: lf,
                            ail_ty: target_ty.clone(),
                        });
                    }
                }
                Ok((tmp, target_ty))
            }
            Expr::ArrayLit(elems) => {
                let expected_vec = expected_ty.and_then(|t| match coll_parts(t) {
                    Some(CollKind::Vec(e)) => Some((t.to_string(), e)),
                    _ => None,
                });
                if elems.is_empty() {
                    if let Some((vty, _)) = expected_vec {
                        self.ensure_type_registered(&vty);
                        let init = format!("__ail_coll_{}_new()", mangle_type_name(&vty));
                        let tmp = self.register_owned_tmp(&vty, init);
                        return Ok((tmp, vty));
                    }
                    let ty = expected_ty.unwrap_or("VecI64");
                    let init = match ty {
                        "VecF64" => "ail_vec_f64_new()".to_string(),
                        "VecStr" => "ail_vec_str_new()".to_string(),
                        _ => "ail_vec_i64_new()".to_string(),
                    };
                    let vty = match ty {
                        "VecF64" => "VecF64",
                        "VecStr" => "VecStr",
                        _ => "VecI64",
                    };
                    let tmp = self.register_owned_tmp(vty, init);
                    return Ok((tmp, vty.to_string()));
                }
                let hint = expected_vec.as_ref().map(|(_, e)| e.clone());
                let mut lowered = Vec::new();
                let mut elem_ty = String::new();
                for el in elems {
                    let (ec, et) = self.emit_expr(el, hint.as_deref())?;
                    if elem_ty.is_empty() {
                        elem_ty = et.clone();
                    }
                    lowered.push((ec, et));
                }
                let generic = expected_vec.is_some()
                    || !matches!(elem_ty.as_str(), "i64" | "f64" | "f32" | "str");
                if generic {
                    let elem = hint.unwrap_or_else(|| elem_ty.clone());
                    let vty = format!("Vec<{}>", elem);
                    self.ensure_type_registered(&vty);
                    let p = format!("__ail_coll_{}", mangle_type_name(&vty));
                    let tmp = self.register_owned_tmp(&vty, format!("{}_new()", p));
                    let pad = self.pad();
                    for (i, (ec, et)) in lowered.into_iter().enumerate() {
                        let ec = self.coerce_str_arg(ec, &et, &elem);
                        self.consume_owned(&elems[i], &ec, &et);
                        self.stmts_buf
                            .push(format!("{}{}_push(&{}, {});\n", pad, p, tmp, ec));
                    }
                    return Ok((tmp, vty));
                }
                let (vty, init_fn, push_fn) = match elem_ty.as_str() {
                    "f64" | "f32" => ("VecF64", "ail_vec_f64_new()", "ail_vec_f64_push"),
                    "str" => ("VecStr", "ail_vec_str_new()", "ail_vec_str_push"),
                    _ => ("VecI64", "ail_vec_i64_new()", "ail_vec_i64_push"),
                };
                let tmp = self.register_owned_tmp(vty, init_fn.to_string());
                let pad = self.pad();
                for (ec, _) in lowered {
                    self.stmts_buf.push(format!("{}{}(&{}, {});\n", pad, push_fn, tmp, ec));
                }
                Ok((tmp, vty.to_string()))
            }
            Expr::IfExpr { cond, then_e, else_e } => {
                let (cc, _) = self.emit_expr(cond, Some("bool"))?;
                let res_tmp = self.fresh_tmp("if");
                let pad = self.pad();

                // Lower both branches into separate buffers so hoisted statements stay inside each branch!
                let saved_buf = std::mem::take(&mut self.stmts_buf);
                self.indent += 1;
                let (tc, tty) = self.emit_expr(then_e, expected_ty)?;
                let then_buf = std::mem::take(&mut self.stmts_buf);
                let (ec, ety) = self.emit_expr(else_e, Some(&tty))?;
                let else_buf = std::mem::take(&mut self.stmts_buf);
                self.indent -= 1;
                self.stmts_buf = saved_buf;

                let rty = expected_ty
                    .filter(|t| *t != "void")
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| if tty != "void" { tty } else { ety });
                let ct = self.c_type(&rty);
                self.stmts_buf.push(format!("{}{} {} = {{0}};\n", pad, ct, res_tmp));
                self.stmts_buf.push(format!("{}if ({}) {{\n", pad, cc));
                self.stmts_buf.extend(then_buf);
                self.stmts_buf.push(format!("{}    {} = {};\n", pad, res_tmp, tc));
                self.stmts_buf.push(format!("{}}} else {{\n", pad));
                self.stmts_buf.extend(else_buf);
                self.stmts_buf.push(format!("{}    {} = {};\n", pad, res_tmp, ec));
                self.stmts_buf.push(format!("{}}}\n", pad));
                Ok((res_tmp, rty))
            }
            Expr::Try(inner) => self.emit_try_expr(inner),
            Expr::Cast { expr, ty } => {
                let target = self.resolve_ty(ty);
                let (ec, _ety) = self.emit_expr(expr, None)?;
                let c_ty = self.c_type(&target);
                Ok((format!("(({})({}))", c_ty, ec), target))
            }
            Expr::Match { scrutinee, arm_patterns, arm_bodies, .. } => {
                self.emit_match_expr(scrutinee, arm_patterns, arm_bodies, expected_ty)
            }
            Expr::Call { callee, args, .. } => self.emit_call_expr(callee, args, expected_ty),
            Expr::MethodCall { receiver, method, args } => {
                self.emit_method_call(receiver, method, args, expected_ty)
            }
            Expr::Closure { .. } => self.emit_closure_value(expr, expected_ty),
            Expr::TupleLit(elems) => {
                if elems.is_empty() {
                    return Ok(("0".to_string(), "void".to_string()));
                }
                let hint_elems = expected_ty.and_then(|t| parse_tuple_ty(strip_ref(t).2));
                let mut lowered = Vec::new();
                for (i, el) in elems.iter().enumerate() {
                    let hint = hint_elems.as_ref().and_then(|h| h.get(i)).map(|s| s.as_str());
                    lowered.push(self.emit_expr(el, hint)?);
                }
                let ty = format!(
                    "({})",
                    lowered.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>().join(", ")
                );
                let ct = self.c_type(&ty);
                let tmp = self.fresh_tmp("tup");
                let pad = self.pad();
                self.stmts_buf.push(format!("{}{} {} = {{0}};\n", pad, ct, tmp));
                for (i, (ec, _)) in lowered.iter().enumerate() {
                    self.stmts_buf.push(format!("{}{}._{} = {};\n", pad, tmp, i, ec));
                }
                Ok((tmp, ty))
            }
            Expr::Launch { .. } => Ok(("0".to_string(), "i64".to_string())),
        }
    }

    // ── FString Interpolation ───────────────────────────────────────────

    fn emit_fstring(&mut self, tmpl: &str) -> Result<(String, String), String> {
        let mut parts: Vec<String> = Vec::new();
        let mut cur_lit = String::new();
        let chars: Vec<char> = tmpl.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '{' {
                if i + 1 < chars.len() && chars[i + 1] == '{' {
                    cur_lit.push('{');
                    i += 2;
                    continue;
                }
                if !cur_lit.is_empty() {
                    parts.push(c_escape_str(&cur_lit));
                    cur_lit.clear();
                }
                i += 1;
                let mut depth = 1usize;
                let mut expr_src = String::new();
                // Quote-aware, mirroring validate_fstring: braces
                // inside string/char literals (including a nested
                // f-string's literal text) do not nest.
                let mut in_quote: Option<char> = None;
                while i < chars.len() && depth > 0 {
                    let c = chars[i];
                    if let Some(q) = in_quote {
                        expr_src.push(c);
                        if c == '\\' && i + 1 < chars.len() {
                            expr_src.push(chars[i + 1]);
                            i += 2;
                            continue;
                        }
                        if c == q {
                            in_quote = None;
                        }
                        i += 1;
                        continue;
                    }
                    if c == '"' || c == '\'' {
                        in_quote = Some(c);
                        expr_src.push(c);
                    } else if c == '{' {
                        depth += 1;
                        expr_src.push(c);
                    } else if c == '}' {
                        depth -= 1;
                        if depth > 0 {
                            expr_src.push(c);
                        }
                    } else {
                        expr_src.push(c);
                    }
                    i += 1;
                }
                // Parse interpolated expression via ailc_lexer + ailc_parser
                let wrapper = format!("fn __f() {{ {}; }}", expr_src.trim());
                let toks = ailc_lexer::tokenize(&wrapper)
                    .map_err(|e| format!("f-string lex error in '{}': {}", expr_src, e))?;
                let sub_prog = ailc_parser::parse(&toks)
                    .map_err(|e| format!("f-string parse error in '{}': {}", expr_src, e))?;
                if let Some(Stmt::Expr(sub_e)) = sub_prog.functions.first().and_then(|f| f.body.first()) {
                    let (ec, ety) = self.emit_expr(sub_e, None)?;
                    let fmt_expr = match ety.as_str() {
                        "str" => ec,
                        "String" => format!("ail_string_as_str(&{})", ec),
                        "&String" | "&mut String" => format!("ail_string_as_str({})", ec),
                        "f64" | "f32" => format!("ail_fmt_f64((double)({}))", ec),
                        "bool" => format!("ail_fmt_bool({})", ec),
                        "char" => format!("ail_fmt_char((int64_t)({}))", ec),
                        // Integer widths and untyped/any values format
                        // as i64; anything else (struct, enum, Vec,
                        // Map, Tensor, tuple) has no f-string form and
                        // must fail here with an AIL diagnostic instead
                        // of emitting C that does not compile.
                        "&str" => ec,
                        "i8" | "i16" | "i32" | "i64" | "isize" | "u8" | "u16" | "u32" | "u64"
                        | "usize" | "any" | "" => {
                            format!("ail_fmt_i64((int64_t)({}))", ec)
                        }
                        other if other.starts_with('*') => {
                            format!("ail_fmt_i64((int64_t)({}))", ec)
                        }
                        other => {
                            return Err(format!(
                                "E0201: cannot interpolate value of type {} in f-string; interpolate a field or convert it to str/i64/f64/bool/char first",
                                other
                            ));
                        }
                    };
                    parts.push(fmt_expr);
                }
            } else if chars[i] == '}' && i + 1 < chars.len() && chars[i + 1] == '}' {
                cur_lit.push('}');
                i += 2;
            } else {
                cur_lit.push(chars[i]);
                i += 1;
            }
        }
        if !cur_lit.is_empty() {
            parts.push(c_escape_str(&cur_lit));
        }
        if parts.is_empty() {
            return Ok(("\"\"".to_string(), "str".to_string()));
        }
        if parts.len() == 1 {
            return Ok((parts[0].clone(), "str".to_string()));
        }
        Ok((
            format!("ail_str_join_n({}, {})", parts.len(), parts.join(", ")),
            "str".to_string(),
        ))
    }

    // ── Enum Constructors, `?` Propagation, and `match` ─────────────────

    fn emit_enum_ctor(
        &mut self,
        enum_name: &str,
        variant_name: &str,
        args: &[Expr],
        expected_ty: Option<&str>,
    ) -> Result<(String, String), String> {
        // Resolve concrete enum type (especially for generic Option<T> / Result<T, E>)
        let concrete_enum_ty = if enum_name == "Option" || enum_name == "Result" {
            if let Some(et) = expected_ty {
                if et.starts_with(enum_name) && et.contains('<') {
                    et.to_string()
                } else if self.cur_fn_ret_ty.starts_with(enum_name) && self.cur_fn_ret_ty.contains('<') {
                    self.cur_fn_ret_ty.clone()
                } else if enum_name == "Option" {
                    if let Some(a0) = args.first() {
                        let (_, aty) = self.peek_expr_type(a0);
                        format!("Option<{}>", aty)
                    } else {
                        "Option<i64>".to_string()
                    }
                } else {
                    "Result<i64, str>".to_string()
                }
            } else if self.cur_fn_ret_ty.starts_with(enum_name) && self.cur_fn_ret_ty.contains('<') {
                self.cur_fn_ret_ty.clone()
            } else if enum_name == "Option" {
                if let Some(a0) = args.first() {
                    let (_, aty) = self.peek_expr_type(a0);
                    format!("Option<{}>", aty)
                } else {
                    "Option<i64>".to_string()
                }
            } else {
                "Result<i64, str>".to_string()
            }
        } else {
            enum_name.to_string()
        };

        self.ensure_type_registered(&concrete_enum_ty);
        let c_enum = mangle_type_name(&concrete_enum_ty);

        // C-like enum?
        if let Some(&idx) = self.mono_enum_map.get(&c_enum) {
            if self.mono_enums[idx].is_c_like {
                return Ok((format!("{}_{}", c_enum, variant_name), concrete_enum_ty));
            }
            let payload_tys: Vec<String> = self.mono_enums[idx]
                .variants
                .iter()
                .find(|(vn, _)| vn == variant_name)
                .map(|(_, pts)| pts.clone())
                .unwrap_or_default();

            let tmp = self.fresh_tmp("en");
            let pad = self.pad();
            self.stmts_buf.push(format!("{}{} {} = {{0}};\n", pad, c_enum, tmp));
            self.stmts_buf
                .push(format!("{}{}.tag = {}_TAG_{};\n", pad, tmp, c_enum, variant_name));
            for (i, a) in args.iter().enumerate() {
                let pty = payload_tys.get(i).map(|s| s.as_str());
                let (ac, aty) = self.emit_expr(a, pty)?;
                if self.is_owned_type(&aty) {
                    self.mark_moved_if_ident(a, true);
                    // Transfer tmp ownership into the enum payload, else
                    // both tmp and enum drop the same allocation.
                    let pad2 = self.pad();
                    let mut transferred_lf = None;
                    for sc in self.scopes.iter().rev() {
                        if let Some(loc) = sc.iter().rev().find(|l| l.c_name == ac) {
                            transferred_lf = Some(loc.live_flag.clone());
                            break;
                        }
                    }
                    if let Some(lf) = transferred_lf {
                        self.stmts_buf.push(format!("{}{} = false;\n", pad2, lf));
                    }
                }
                self.stmts_buf.push(format!(
                    "{}{}.data.v_{}.f{} = {};\n",
                    pad, tmp, variant_name, i, ac
                ));
            }
            if self.is_owned_type(&concrete_enum_ty) {
                let lf = format!("__ail_live_{}", tmp);
                self.stmts_buf.push(format!("{}bool {} = true;\n", pad, lf));
                if let Some(sc) = self.scopes.last_mut() {
                    sc.push(OwnedLocal {
                        c_name: tmp.clone(),
                        live_flag: lf,
                        ail_ty: concrete_enum_ty.clone(),
                    });
                }
            }
            return Ok((tmp, concrete_enum_ty));
        }

        Ok((format!("{}_{}", c_enum, variant_name), concrete_enum_ty))
    }

    fn peek_expr_type(&self, e: &Expr) -> (bool, String) {
        match e {
            Expr::Int(_) => (true, "i64".to_string()),
            Expr::Float(_) => (true, "f64".to_string()),
            Expr::Bool(_) => (true, "bool".to_string()),
            Expr::Str(_) | Expr::FString(_) => (true, "str".to_string()),
            Expr::Ident(n) => {
                if let Some(t) = self.var_types.get(n) {
                    (true, t.clone())
                } else {
                    (false, "i64".to_string())
                }
            }
            Expr::StructLit { name, .. } => (true, name.clone()),
            Expr::Field { object, field } => {
                let (known, oty) = self.peek_expr_type(object);
                if known {
                    if let Some(fty) = self.lookup_field_type(strip_ref(&oty).2, field) {
                        return (true, fty);
                    }
                }
                (false, "i64".to_string())
            }
            Expr::MethodCall { receiver, method, .. } => match method.as_str() {
                "len" => (true, "i64".to_string()),
                "is_empty" | "contains" | "has" => (true, "bool".to_string()),
                "clone" => self.peek_expr_type(receiver),
                _ => (false, "i64".to_string()),
            },
            Expr::Binary { left, .. } => self.peek_expr_type(left),
            Expr::Closure { .. } => (false, "i64".to_string()),
            _ => (false, "i64".to_string()),
        }
    }

    fn emit_try_expr(&mut self, inner: &Expr) -> Result<(String, String), String> {
        let (sc, sty) = self.emit_expr(inner, None)?;
        let tmp = self.fresh_tmp("try");
        let ct = self.c_type(&sty);
        let pad = self.pad();
        self.stmts_buf.push(format!("{}{} {} = {};\n", pad, ct, tmp, sc));

        if let Some((base, args)) = split_generic(&sty) {
            let ret_c = self.c_type(&self.cur_fn_ret_ty.clone());
            let c_enum = mangle_type_name(&sty);
            if base == "Option" && !args.is_empty() {
                let ok_ty = args[0].clone();
                let mut err_ret = String::new();
                err_ret.push_str(&format!("{}if ({}.tag == {}_TAG_None) {{\n", pad, tmp, c_enum));
                self.indent += 1;
                self.emit_drops_from_depth(0, &mut err_ret);
                err_ret.push_str(&format!(
                    "{}{} __ail_none = {{0}}; __ail_none.tag = {}_TAG_None; return __ail_none;\n",
                    self.pad(),
                    ret_c,
                    mangle_type_name(&self.cur_fn_ret_ty)
                ));
                self.indent -= 1;
                err_ret.push_str(&format!("{}}}\n", pad));
                self.stmts_buf.push(err_ret);
                return Ok((format!("{}.data.v_Some.f0", tmp), ok_ty));
            }
            if base == "Result" && args.len() >= 2 {
                let ok_ty = args[0].clone();
                let mut err_ret = String::new();
                err_ret.push_str(&format!("{}if ({}.tag == {}_TAG_Err) {{\n", pad, tmp, c_enum));
                self.indent += 1;
                err_ret.push_str(&format!(
                    "{}{} __ail_err = {{0}}; __ail_err.tag = {}_TAG_Err; __ail_err.data.v_Err.f0 = {}.data.v_Err.f0;\n",
                    self.pad(),
                    ret_c,
                    mangle_type_name(&self.cur_fn_ret_ty),
                    tmp
                ));
                self.emit_drops_from_depth(0, &mut err_ret);
                err_ret.push_str(&format!("{}return __ail_err;\n", self.pad()));
                self.indent -= 1;
                err_ret.push_str(&format!("{}}}\n", pad));
                self.stmts_buf.push(err_ret);
                return Ok((format!("{}.data.v_Ok.f0", tmp), ok_ty));
            }
        }
        Ok((tmp, sty))
    }

    fn emit_match_expr(
        &mut self,
        scrutinee: &Expr,
        arm_patterns: &[MatchPattern],
        arm_bodies: &[Vec<Stmt>],
        expected_ty: Option<&str>,
    ) -> Result<(String, String), String> {
        let (sc, sty) = self.emit_expr(scrutinee, None)?;
        let scrut_tmp = self.fresh_tmp("m");
        let scrut_c_ty = self.c_type(&sty);
        let pad = self.pad();
        self.stmts_buf
            .push(format!("{}{} {} = {};\n", pad, scrut_c_ty, scrut_tmp, sc));
        self.stmts_buf.push(format!("{}(void){};\n", pad, scrut_tmp));
        // Matching moves an owned scrutinee: bindings take ownership
        // of payloads, unbound payloads drop in the arm.
        if self.is_owned_type(&sty) {
            self.consume_owned(scrutinee, &sc, &sty);
        }

        let (_, _, inner_sty) = strip_ref(&sty);
        let c_enum = mangle_type_name(inner_sty);
        let mono_enum = self.mono_enum_map.get(&c_enum).map(|&i| self.mono_enums[i].clone());

        let is_void_match = expected_ty == Some("void");
        let res_tmp = self.fresh_tmp("mres");
        let mut inferred_res_ty: Option<String> = if is_void_match {
            Some("void".to_string())
        } else {
            expected_ty.map(|s| s.to_string())
        };

        let mut arms_code = Vec::new();
        for (idx, (pat, body)) in arm_patterns.iter().zip(arm_bodies.iter()).enumerate() {
            let cond = if pat.is_wildcard {
                None
            } else if let Some((ref lit_k, ref lit_v)) = pat.literal {
                if lit_k == "STR" {
                    Some(format!("ail_str_eq({}, {})", scrut_tmp, c_escape_str(lit_v)))
                } else {
                    Some(format!("({} == {})", scrut_tmp, lit_v))
                }
            } else if let Some(ref vn) = pat.variant_name {
                if let Some(ref me) = mono_enum {
                    if me.is_c_like {
                        Some(format!("({} == {}_{})", scrut_tmp, me.c_name, vn))
                    } else {
                        let mut c_str = format!("({}.tag == {}_TAG_{})", scrut_tmp, me.c_name, vn);
                        for (fi, nen, nvn) in &pat.nested_enum_pats {
                            let n_c = mangle_type_name(nen);
                            c_str.push_str(&format!(
                                " && ({}.data.v_{}.f{} == {}_{})",
                                scrut_tmp, vn, fi, n_c, nvn
                            ));
                        }
                        Some(c_str)
                    }
                } else {
                    Some(format!("({} == {}_{})", scrut_tmp, c_enum, vn))
                }
            } else {
                None
            };

            let mut arm_out = String::new();
            let saved_types = self.var_types.clone();
            let saved_cnames = self.var_c_names.clone();
            let saved_buf = std::mem::take(&mut self.stmts_buf);
            self.indent += 1;
            self.scopes.push(Vec::new());
            let depth = self.scopes.len();

            // Bind pattern variables
            if pat.is_wildcard && !pat.bindings.is_empty() {
                let b = &pat.bindings[0];
                if b != "_" {
                    let cv = format!("{}_{}", c_var_name(b), idx);
                    arm_out.push_str(&format!("{}{} {} = {};\n", self.pad(), scrut_c_ty, cv, scrut_tmp));
                    arm_out.push_str(&format!("{}(void){};\n", self.pad(), cv));
                    if self.is_owned_type(&sty) {
                        let lf = format!("__ail_live_{}", cv);
                        arm_out.push_str(&format!("{}bool {} = true;\n", self.pad(), lf));
                        if let Some(sc) = self.scopes.last_mut() {
                            sc.push(OwnedLocal {
                                c_name: cv.clone(),
                                live_flag: lf,
                                ail_ty: sty.clone(),
                            });
                        }
                    }
                    self.var_types.insert(b.clone(), sty.clone());
                    self.var_c_names.insert(b.clone(), cv);
                } else if self.is_owned_type(&sty) {
                    if let Some(dc) = self.drop_call_for_type(&sty, &format!("&{}", scrut_tmp)) {
                        arm_out.push_str(&format!("{}{}\n", self.pad(), dc));
                    }
                }
            } else if let (Some(ref vn), Some(ref me)) = (&pat.variant_name, &mono_enum) {
                if !me.is_c_like {
                    let pts: Vec<String> = me
                        .variants
                        .iter()
                        .find(|(n, _)| n == vn)
                        .map(|(_, ps)| ps.clone())
                        .unwrap_or_default();
                    for (bi, bty) in pts.iter().enumerate() {
                        let b = pat.bindings.get(bi).map(|s| s.as_str()).unwrap_or("_");
                        if b == "_" {
                            if self.is_owned_type(bty) {
                                if let Some(dc) = self.drop_call_for_type(
                                    bty,
                                    &format!("&{}.data.v_{}.f{}", scrut_tmp, vn, bi),
                                ) {
                                    arm_out.push_str(&format!("{}{}\n", self.pad(), dc));
                                }
                            }
                            continue;
                        }
                        let bct = self.c_type(bty);
                        let cv = format!("{}_{}_{}", c_var_name(b), idx, bi);
                        arm_out.push_str(&format!(
                            "{}{} {} = {}.data.v_{}.f{};\n",
                            self.pad(),
                            bct,
                            cv,
                            scrut_tmp,
                            vn,
                            bi
                        ));
                        arm_out.push_str(&format!("{}(void){};\n", self.pad(), cv));
                        if self.is_owned_type(bty) {
                            let lf = format!("__ail_live_{}", cv);
                            arm_out.push_str(&format!("{}bool {} = true;\n", self.pad(), lf));
                            if let Some(sc) = self.scopes.last_mut() {
                                sc.push(OwnedLocal {
                                    c_name: cv.clone(),
                                    live_flag: lf,
                                    ail_ty: bty.clone(),
                                });
                            }
                        }
                        self.var_types.insert(b.to_string(), bty.clone());
                        self.var_c_names.insert(b.to_string(), cv);
                    }
                }
            }

            let mut ended_with_jump = false;
            let n_st = body.len();
            for (si, st) in body.iter().enumerate() {
                let is_last = si + 1 == n_st;
                if is_last && !is_void_match {
                    if let Stmt::Expr(e) = st {
                        let (ec, ety) = self.emit_expr(e, inferred_res_ty.as_deref())?;
                        self.flush_hoisted(&mut arm_out);
                        if ety != "void" && !ec.is_empty() {
                            if inferred_res_ty.is_none() {
                                inferred_res_ty = Some(ety.clone());
                            }
                            arm_out.push_str(&format!("{}{} = {};\n", self.pad(), res_tmp, ec));
                            if self.is_owned_type(&ety) {
                                self.consume_owned(e, &ec, &ety);
                                self.flush_hoisted(&mut arm_out);
                            }
                        }
                        continue;
                    }
                }
                if matches!(st, Stmt::Return { .. } | Stmt::Break | Stmt::Continue) {
                    ended_with_jump = true;
                }
                self.emit_stmt(st, &mut arm_out)?;
            }
            if !ended_with_jump {
                self.emit_drops_from_depth(depth - 1, &mut arm_out);
            }
            self.scopes.pop();
            self.indent -= 1;
            self.stmts_buf = saved_buf;
            self.var_types = saved_types;
            self.var_c_names = saved_cnames;

            arms_code.push((cond, arm_out));
        }

        let final_ty = inferred_res_ty.unwrap_or_else(|| "void".to_string());
        if final_ty != "void" {
            let ct = self.c_type(&final_ty);
            self.stmts_buf.push(format!("{}{} {} = {{0}};\n", pad, ct, res_tmp));
        }
        for (idx, (cond, arm_out)) in arms_code.into_iter().enumerate() {
            match (idx, cond) {
                (0, Some(c)) => self.stmts_buf.push(format!("{}if ({}) {{\n", pad, strip_outer_parens(&c))),
                (0, None) => self.stmts_buf.push(format!("{}if (1) {{\n", pad)),
                (_, Some(c)) => self.stmts_buf.push(format!("{}}} else if ({}) {{\n", pad, strip_outer_parens(&c))),
                (_, None) => self.stmts_buf.push(format!("{}}} else {{\n", pad)),
            }
            self.stmts_buf.push(arm_out);
        }
        self.stmts_buf.push(format!("{}}}\n", pad));

        if final_ty == "void" {
            Ok((String::new(), "void".to_string()))
        } else {
            Ok((res_tmp, final_ty))
        }
    }

    // ── Function Calls & Builtins ───────────────────────────────────────

    fn emit_call_expr(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        expected_ty: Option<&str>,
    ) -> Result<(String, String), String> {
        // Path call: `Enum::Variant(args)` or `Type::method(args)`
        if let Expr::Path(segs) = callee {
            if segs.len() == 2 && segs[1] == "new" && (segs[0] == "Vec" || segs[0] == "HashMap") {
                let want = segs[0].clone();
                let ty = expected_ty
                    .map(|t| self.resolve_ty(t))
                    .filter(|t| {
                        coll_parts(t).map_or(false, |k| match (&want[..], &k) {
                            ("Vec", CollKind::Vec(_)) => true,
                            ("HashMap", CollKind::Map(_, _)) => true,
                            _ => false,
                        })
                    })
                    .ok_or_else(|| {
                        format!(
                            "E0201: {}::new() needs a type annotation, e.g. let mut v: {} = {}::new();",
                            want,
                            if want == "Vec" { "Vec<T>" } else { "HashMap<K, V>" },
                            want
                        )
                    })?;
                self.ensure_type_registered(&ty);
                let call = format!("__ail_coll_{}_new()", mangle_type_name(&ty));
                let tmp = self.register_owned_tmp(&ty, call);
                return Ok((tmp, ty));
            }
            if segs.len() == 2 {
                let en = &segs[0];
                let vn = &segs[1];
                if self.enum_defs.contains_key(en) {
                    return self.emit_enum_ctor(en, vn, args, expected_ty);
                }
                if let Some(m) = self.method_defs.get(&(en.clone(), vn.clone())).copied() {
                    return self.emit_user_fn_call(
                        &format!("__ail_fn_{}__{}", sanitize_ident(en), vn),
                        m,
                        args,
                        Some(en),
                    );
                }
            }
        }

        let name = match callee {
            Expr::Ident(n) => n.clone(),
            _ => {
                let (cc, cty) = self.emit_expr(callee, None)?;
                let (c_is_ref, _, c_inner) = strip_ref(&cty);
                if let Some((params, ret)) = parse_fn_ty(c_inner) {
                    // Handle-valued callee: fns.get(0)(x), (h.run)(x),
                    // (|x| ...)(x). Borrowed handles call through the
                    // pointer; owned temporaries drop after the call.
                    let handle = if c_is_ref {
                        format!("(*({}))", cc)
                    } else {
                        cc.clone()
                    };
                    let mut acs = vec![format!("{}.env", handle)];
                    for (i, a) in args.iter().enumerate() {
                        let pt = params.get(i).cloned();
                        let (ac, _) = self.emit_expr(a, pt.as_deref())?;
                        if let Some(pty) = &pt {
                            if !strip_ref(pty).0 {
                                self.consume_owned(a, &ac, pty);
                            }
                        }
                        acs.push(ac);
                    }
                    let call = format!("{}.fn({})", handle, acs.join(", "));
                    let owned_tmp = !c_is_ref
                        && self.scopes.iter().rev().any(|sc| {
                            sc.iter().rev().any(|l| l.c_name == cc)
                        });
                    if owned_tmp {
                        let pad = self.pad();
                        if ret == "void" {
                            self.stmts_buf.push(format!("{}{};\n", pad, call));
                            self.consume_owned(callee, &cc, c_inner);
                            if let Some(dc) =
                                self.drop_call_for_type(c_inner, &format!("&{}", cc))
                            {
                                self.stmts_buf.push(format!("{}{}\n", pad, dc));
                            }
                            return Ok(("0".to_string(), ret));
                        }
                        let tmp = if self.is_owned_type(&ret) {
                            self.register_owned_tmp(&ret, call)
                        } else {
                            let t = self.fresh_tmp("call");
                            let ct = self.c_type(&ret);
                            self.stmts_buf
                                .push(format!("{}{} {} = {};\n", pad, ct, t, call));
                            t
                        };
                        self.consume_owned(callee, &cc, c_inner);
                        if let Some(dc) = self.drop_call_for_type(c_inner, &format!("&{}", cc))
                        {
                            self.stmts_buf.push(format!("{}{}\n", pad, dc));
                        }
                        return Ok((tmp, ret));
                    }
                    if self.is_owned_type(&ret) {
                        let tmp = self.register_owned_tmp(&ret, call);
                        return Ok((tmp, ret));
                    }
                    return Ok((call, ret));
                }
                let mut acs = Vec::new();
                for a in args {
                    acs.push(self.emit_expr(a, None)?.0);
                }
                return Ok((format!("{}({})", cc, acs.join(", ")), "i64".to_string()));
            }
        };

        // Fat-handle variable call: `f(args)` where f: fn(..) -> ..
        if let Some(vty) = self.var_types.get(&name).cloned() {
            if let Some((params, ret)) = parse_fn_ty(strip_ref(&vty).2) {
                let cv = self.var_c_names.get(&name).cloned().unwrap_or_else(|| c_var_name(&name));
                let acc = if strip_ref(&vty).0 { "->" } else { "." };
                let mut acs = vec![format!("{}{}env", cv, acc)];
                for (i, a) in args.iter().enumerate() {
                    let pt = params.get(i).cloned();
                    let (ac, _) = self.emit_expr(a, pt.as_deref())?;
                    if let Some(pty) = &pt {
                        if !strip_ref(pty).0 {
                            self.consume_owned(a, &ac, pty);
                        }
                    }
                    acs.push(ac);
                }
                let call = format!("{}{}fn({})", cv, acc, acs.join(", "));
                if self.is_owned_type(&ret) {
                    let tmp = self.register_owned_tmp(&ret, call);
                    return Ok((tmp, ret));
                }
                return Ok((call, ret));
            }
        }

        // Closure variable call: `f(args)`
        if let Some(&cid) = self.closure_vars.get(&name) {
            let cl = self.closures[cid - 1].clone();
            let env_var = self.var_c_names.get(&name).cloned().unwrap_or_else(|| name.clone());
            let mut acs = vec![format!("&{}", env_var)];
            for (i, a) in args.iter().enumerate() {
                let pt = cl.params.get(i).map(|(_, t)| t.as_str());
                acs.push(self.emit_expr(a, pt)?.0);
            }
            return Ok((format!("{}({})", cl.fn_name, acs.join(", ")), cl.ret_ty));
        }

        // Free HOF combinators vec_map/vec_filter/vec_fold(vec, ...)
        // delegate to the method lowering with correct elem hints.
        if matches!(name.as_str(), "vec_map" | "vec_filter" | "vec_fold") && args.len() >= 2 {
            let method = &name[4..];
            let hof_args: Vec<Expr> = args[1..].to_vec();
            return self.emit_method_call(&args[0], method, &hof_args, expected_ty);
        }

        // Prelude enum constructors
        match name.as_str() {
            "Some" => return self.emit_enum_ctor("Option", "Some", args, expected_ty),
            "Ok" => return self.emit_enum_ctor("Result", "Ok", args, expected_ty),
            "Err" => return self.emit_enum_ctor("Result", "Err", args, expected_ty),
            _ => {}
        }

        // Compiler builtins (print/println/assert/grad_scalar)
        match name.as_str() {
            "print" | "println" => {
                let is_ln = name == "println";
                if args.is_empty() {
                    return Ok((
                        if is_ln { "ail_println_str(\"\")" } else { "ail_print_str(\"\")" }.to_string(),
                        "void".to_string(),
                    ));
                }
                let (ac, aty) = self.emit_expr(&args[0], None)?;
                let call = match aty.as_str() {
                    "str" => format!("ail_{}_str({})", name, ac),
                    "String" => format!("ail_{}_str(ail_string_as_str(&{}))", name, ac),
                    "&String" | "&mut String" => format!("ail_{}_str(ail_string_as_str({}))", name, ac),
                    "f64" | "f32" => format!("ail_{}_f64((double)({}))", name, ac),
                    "bool" => format!("ail_{}_bool({})", name, ac),
                    _ => format!("ail_{}_i64((int64_t)({}))", name, ac),
                };
                return Ok((call, "void".to_string()));
            }
            "assert" => {
                let (cc, _) = self.emit_expr(&args[0], Some("bool"))?;
                let msg = if args.len() > 1 {
                    self.emit_expr(&args[1], Some("str"))?.0
                } else {
                    c_escape_str("assertion failed")
                };
                return Ok((format!("ail_assert({}, {})", cc, msg), "void".to_string()));
            }
            "assert_eq" => {
                let (a, aty) = self.emit_expr(&args[0], None)?;
                let (b, _) = self.emit_expr(&args[1], Some(&aty))?;
                let msg = if args.len() > 2 {
                    self.emit_expr(&args[2], Some("str"))?.0
                } else {
                    c_escape_str("assert_eq failed")
                };
                let call = if aty == "str" {
                    format!("ail_assert(ail_str_eq({}, {}), {})", a, b, msg)
                } else if aty == "bool" {
                    format!("ail_assert(({}) == ({}), {})", a, b, msg)
                } else {
                    format!("ail_assert_eq_i64((int64_t)({}), (int64_t)({}), {})", a, b, msg)
                };
                return Ok((call, "void".to_string()));
            }
            "assert_near" => {
                let (a, _) = self.emit_expr(&args[0], Some("f64"))?;
                let (b, _) = self.emit_expr(&args[1], Some("f64"))?;
                let (eps, _) = self.emit_expr(&args[2], Some("f64"))?;
                let msg = if args.len() > 3 {
                    self.emit_expr(&args[3], Some("str"))?.0
                } else {
                    c_escape_str("assert_near failed")
                };
                return Ok((format!("ail_assert_near_f64({}, {}, {}, {})", a, b, eps, msg), "void".to_string()));
            }
            "panic" => {
                let (m, _) = self.emit_expr(&args[0], Some("str"))?;
                return Ok((format!("ail_panic({})", m), "void".to_string()));
            }
            "grad_scalar" => {
                if args.len() >= 2 {
                    if let Expr::Ident(fn_nm) = &args[0] {
                        let (x, _) = self.emit_expr(&args[1], Some("f64"))?;
                        return Ok((format!("ail_grad_scalar(__ail_fn_{}, {})", fn_nm, x), "f64".to_string()));
                    }
                }
            }
            "jvp_scalar" => {
                if args.len() >= 3 {
                    if let Expr::Ident(fn_nm) = &args[0] {
                        let (x, _) = self.emit_expr(&args[1], Some("f64"))?;
                        let (v, _) = self.emit_expr(&args[2], Some("f64"))?;
                        return Ok((format!("ail_jvp_scalar(__ail_fn_{}, {}, {})", fn_nm, x, v), "f64".to_string()));
                    }
                }
            }
            "hessian_scalar" => {
                if args.len() >= 2 {
                    if let Expr::Ident(fn_nm) = &args[0] {
                        let (x, _) = self.emit_expr(&args[1], Some("f64"))?;
                        return Ok((format!("ail_hessian_scalar(__ail_fn_{}, {})", fn_nm, x), "f64".to_string()));
                    }
                }
            }
            _ => {}
        }

        // User-defined functions (including generic monomorphization & @diff derivatives)
        if let Some(fd) = self.fn_defs.get(&name).copied() {
            if !fd.type_params.is_empty() {
                return self.emit_generic_fn_call(fd, args, expected_ty);
            }
            return self.emit_user_fn_call(&format!("__ail_fn_{}", name), fd, args, None);
        }

        // Wrapping arithmetic builtins: the explicit two's-complement
        // escape hatch from checked arithmetic. Width comes from the
        // operands (wider wins for + - *; left operand for shifts) or
        // from a typed integer expectation for literal operands, e.g.
        // `let b: i32 = wrapping_add(2147483647, 1);` wraps at i32.
        // Shift counts are masked modulo the width, never trap.
        if matches!(
            name.as_str(),
            "wrapping_add" | "wrapping_sub" | "wrapping_mul" | "wrapping_shl"
                | "wrapping_shr"
        ) && args.len() == 2
        {
            let is_shift = matches!(name.as_str(), "wrapping_shl" | "wrapping_shr");
            let arg0_expected = expected_ty
                .filter(|t| checked_int_ty(strip_ref(t).2).is_some());
            let (ac, aty) = self.emit_expr(&args[0], arg0_expected)?;
            let (bc, bty) = if is_shift {
                self.emit_expr(&args[1], Some("i64"))?
            } else {
                self.emit_expr(&args[1], Some(&aty))?
            };
            let ai = strip_ref(&aty).2;
            let bi = strip_ref(&bty).2;
            let (res_ty, helper_ty) = if is_shift {
                match checked_int_ty(ai) {
                    Some(h) => (ai.to_string(), h),
                    None => {
                        return Err(format!(
                            "E0201: {} requires an integer left operand, got {}",
                            name, aty
                        ))
                    }
                }
            } else {
                match (checked_int_rank(ai), checked_int_rank(bi)) {
                    (Some(ar), Some(br)) => {
                        let res = if ar >= br { ai } else { bi };
                        (res.to_string(), checked_int_ty(res).unwrap())
                    }
                    _ => {
                        return Err(format!(
                            "E0201: {} requires integer operands, got {} and {}",
                            name, aty, bty
                        ))
                    }
                }
            };
            let ct = checked_int_c_ty(helper_ty);
            let ac = deref_int_operand(ac, &aty);
            let bc = deref_int_operand(bc, &bty);
            let ac = if checked_int_ty(ai) == Some(helper_ty) {
                ac
            } else {
                format!("({})({})", ct, ac)
            };
            let bc = if is_shift {
                format!("(int64_t)({})", bc)
            } else if checked_int_ty(bi) == Some(helper_ty) {
                bc
            } else {
                format!("({})({})", ct, bc)
            };
            return Ok((
                format!("ail_{}_{}({}, {})", helper_ty, name, ac, bc),
                res_ty,
            ));
        }

        // Check `@diff` synthesized derivative functions `<fn>_grad` or `<fn>_d<k>`
        if let Some(base) = name.strip_suffix("_grad") {
            if self.fn_defs.get(base).map_or(false, |f| f.is_diff) {
                let mut acs = Vec::new();
                for a in args {
                    acs.push(self.emit_expr(a, Some("f64"))?.0);
                }
                return Ok((format!("__ail_fn_{}_grad({})", base, acs.join(", ")), "f64".to_string()));
            }
        }
        if let Some(pos) = name.rfind("_d") {
            let base = &name[..pos];
            let idx_s = &name[pos + 2..];
            if idx_s.chars().all(|c| c.is_ascii_digit()) && !idx_s.is_empty() {
                if self.fn_defs.get(base).map_or(false, |f| f.is_diff) {
                    let mut acs = Vec::new();
                    for a in args {
                        acs.push(self.emit_expr(a, Some("f64"))?.0);
                    }
                    return Ok((format!("__ail_fn_{}_d{}({})", base, idx_s, acs.join(", ")), "f64".to_string()));
                }
            }
        }

        // Extern "C" functions
        if let Some(ex) = self.extern_defs.get(&name).copied() {
            let mut acs = Vec::new();
            for (i, a) in args.iter().enumerate() {
                let pt = ex.param_types.get(i).map(|(_, t)| t.as_str());
                acs.push(self.emit_expr(a, pt)?.0);
            }
            return Ok((format!("{}({})", name, acs.join(", ")), ex.return_type.clone()));
        }

        // Runtime & stdlib builtins
        self.emit_runtime_builtin(&name, args)
    }

    fn emit_user_fn_call(
        &mut self,
        c_fn_name: &str,
        fd: &FnDecl,
        args: &[Expr],
        self_type: Option<&str>,
    ) -> Result<(String, String), String> {
        let mut acs = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let pt = fd
                .param_types
                .get(i)
                .map(|(_, t)| self.resolve_self_ty(t, self_type));
            let (ac, aty) = self.emit_expr(a, pt.as_deref())?;
            let final_ac = if let Some(ref pty) = pt {
                let (p_ref, _, _) = strip_ref(pty);
                let (a_ref, _, _) = strip_ref(&aty);
                if p_ref && !a_ref {
                    format!("(&({}))", ac)
                } else {
                    if !p_ref && self.is_owned_type(pty) && pty != "Tape" {
                        self.consume_owned(a, &ac, pty);
                    }
                    ac
                }
            } else {
                ac
            };
            acs.push(final_ac);
        }
        let ret_ty = self.resolve_self_ty(&fd.return_type, self_type);
        let call = format!("{}({})", c_fn_name, acs.join(", "));
        if self.is_owned_type(&ret_ty) {
            let tmp = self.register_owned_tmp(&ret_ty, call);
            Ok((tmp, ret_ty))
        } else {
            Ok((call, ret_ty))
        }
    }

    fn emit_generic_fn_call(
        &mut self,
        fd: &FnDecl,
        args: &[Expr],
        expected_ty: Option<&str>,
    ) -> Result<(String, String), String> {
        // Infer type params from argument types
        let mut subst: HashMap<String, String> = HashMap::new();
        let mut lowered_args = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let (ac, aty) = self.emit_expr(a, None)?;
            if let Some((_, pty)) = fd.param_types.get(i) {
                let (_, _, p_inner) = strip_ref(pty);
                let (_, _, a_inner) = strip_ref(&aty);
                if fd.type_params.iter().any(|tp| tp.name == p_inner) {
                    subst.entry(p_inner.to_string()).or_insert_with(|| a_inner.to_string());
                }
            }
            lowered_args.push((ac, aty));
        }
        if let Some(et) = expected_ty {
            if fd.type_params.iter().any(|tp| tp.name == fd.return_type.trim()) {
                subst
                    .entry(fd.return_type.trim().to_string())
                    .or_insert_with(|| et.to_string());
            }
        }
        for tp in &fd.type_params {
            subst.entry(tp.name.clone()).or_insert_with(|| "i64".to_string());
        }
        let suffix: Vec<String> = fd
            .type_params
            .iter()
            .map(|tp| mangle_type_name(&subst[&tp.name]))
            .collect();
        let c_name = format!("__ail_fn_{}__{}", fd.name, suffix.join("__"));
        if self.mono_fn_seen.insert(c_name.clone()) {
            self.mono_fns.push((c_name.clone(), fd.clone(), subst.clone()));
        }
        for (i, a) in args.iter().enumerate() {
            if let Some((_, pty)) = fd.param_types.get(i) {
                let pty = subst_type(pty, &subst);
                if !strip_ref(&pty).0 && self.is_owned_type(&pty) {
                    self.consume_owned(a, &lowered_args[i].0, &pty);
                }
            }
        }
        let ret_ty = subst_type(&fd.return_type, &subst);
        let acs: Vec<String> = lowered_args.into_iter().map(|(c, _)| c).collect();
        let call = format!("{}({})", c_name, acs.join(", "));
        if self.is_owned_type(&ret_ty) {
            let tmp = self.register_owned_tmp(&ret_ty, call);
            Ok((tmp, ret_ty))
        } else {
            Ok((call, ret_ty))
        }
    }

    fn emit_runtime_builtin(&mut self, name: &str, args: &[Expr]) -> Result<(String, String), String> {
        let mut lowered = Vec::new();
        for a in args {
            lowered.push(self.emit_expr(a, None)?);
        }
        let acs: Vec<String> = lowered.iter().map(|(c, _)| c.clone()).collect();
        let ty0 = lowered.first().map(|(_, t)| t.as_str()).unwrap_or("i64");
        let ptrs: Vec<String> = lowered.iter().map(|(c, t)| addr_of(c, t)).collect();

        let (call, ret_ty) = match name {
            "argc" => ("ail_argc()".to_string(), "i64"),
            "argv" => (format!("ail_argv({})", acs[0]), "str"),
            "min" => {
                if ty0 == "f64" {
                    (format!("ail_min_f64({}, {})", acs[0], acs[1]), "f64")
                } else {
                    (format!("ail_min_i64({}, {})", acs[0], acs[1]), "i64")
                }
            }
            "max" => {
                if ty0 == "f64" {
                    (format!("ail_max_f64({}, {})", acs[0], acs[1]), "f64")
                } else {
                    (format!("ail_max_i64({}, {})", acs[0], acs[1]), "i64")
                }
            }
            "clamp" => {
                if ty0 == "f64" {
                    (format!("ail_clamp_f64({}, {}, {})", acs[0], acs[1], acs[2]), "f64")
                } else {
                    (format!("ail_clamp_i64({}, {}, {})", acs[0], acs[1], acs[2]), "i64")
                }
            }
            "abs" => {
                if ty0 == "f64" {
                    (format!("fabs({})", acs[0]), "f64")
                } else {
                    (format!("llabs({})", acs[0]), "i64")
                }
            }
            "sin" | "cos" | "tan" | "exp" | "log" | "sqrt" | "fabs" | "floor" | "ceil" | "tanh" => {
                (format!("{}((double)({}))", name, acs[0]), "f64")
            }
            "pow" | "atan2" | "fmod" => {
                (format!("{}((double)({}), (double)({}))", name, acs[0], acs[1]), "f64")
            }
            "to_f64" | "f64" => (format!("((double)({}))", acs[0]), "f64"),
            "to_f32" | "f32" => (format!("((float)({}))", acs[0]), "f32"),
            "to_i64" | "i64" => (format!("((int64_t)({}))", acs[0]), "i64"),
            "to_i32" | "i32" => (format!("((int32_t)({}))", acs[0]), "i32"),
            "to_i16" | "i16" => (format!("((int16_t)({}))", acs[0]), "i16"),
            "to_i8" | "i8" => (format!("((int8_t)({}))", acs[0]), "i8"),
            "to_u64" | "u64" => (format!("((uint64_t)({}))", acs[0]), "u64"),
            "to_u32" | "u32" => (format!("((uint32_t)({}))", acs[0]), "u32"),
            "to_u16" | "u16" => (format!("((uint16_t)({}))", acs[0]), "u16"),
            "to_u8" | "u8" => (format!("((uint8_t)({}))", acs[0]), "u8"),
            "to_usize" | "usize" => (format!("((int64_t)({}))", acs[0]), "usize"),

            // Strings (borrowed `str`)
            "str_len" => (format!("ail_str_len({})", acs[0]), "i64"),
            "str_eq" => (format!("ail_str_eq({}, {})", acs[0], acs[1]), "bool"),
            "str_concat" => (format!("ail_str_concat({}, {})", acs[0], acs[1]), "str"),
            "str_starts_with" => (format!("ail_str_starts_with({}, {})", acs[0], acs[1]), "bool"),
            "str_find" => (format!("ail_str_find({}, {})", acs[0], acs[1]), "i64"),
            "str_slice" => (format!("ail_str_slice({}, {}, {})", acs[0], acs[1], acs[2]), "str"),
            "str_split_lines" => (format!("ail_str_split_lines({})", acs[0]), "VecStr"),
            "str_byte_at" => (format!("ail_str_byte_at({}, {})", acs[0], acs[1]), "i64"),
            "str_char_len" => (format!("ail_str_char_len({}, {})", acs[0], acs[1]), "i64"),
            "str_is_i64" => (format!("ail_str_is_i64({})", acs[0]), "bool"),
            "str_parse_i64" => (format!("ail_str_parse_i64({})", acs[0]), "i64"),
            "str_hash" => (format!("ail_str_hash({})", acs[0]), "i64"),

            // Owned RAII String
            "string_new" => {
                if acs.is_empty() {
                    ("ail_string_new()".to_string(), "String")
                } else {
                    (format!("ail_string_from({})", acs[0]), "String")
                }
            }
            "string_from" => (format!("ail_string_from({})", acs[0]), "String"),

            // Owned Collections
            "vec_i64_new" => ("ail_vec_i64_new()".to_string(), "VecI64"),
            "vec_f64_new" => ("ail_vec_f64_new()".to_string(), "VecF64"),
            "vec_str_new" => ("ail_vec_str_new()".to_string(), "VecStr"),
            "map_i64_new" => ("ail_map_i64_new()".to_string(), "MapI64"),
            "arena_new" => (format!("ail_arena_new({})", acs[0]), "Arena"),

            // Tensor & Reverse-Mode AD (AilTensor, AilTape)
            "tape_new" | "ad_tape_new" => ("ail_tape_new()".to_string(), "Tape"),
            "tape_reset" | "ad_tape_reset" => (format!("ail_tape_reset({})", acs[0]), "void"),
            "tape_free" | "ad_tape_free" => {
                self.mark_moved_if_ident(&args[0], true);
                (format!("ail_tape_free({})", acs[0]), "void")
            }
            "ad_var" => {
                // ail_ad_var clones val internally; keep caller's tensor/temp live for RAII free
                let val_arg = if lowered[1].1.starts_with('&') {
                    format!("(*({}))", acs[1])
                } else {
                    acs[1].clone()
                };
                (format!("ail_ad_var({}, {}, {})", acs[0], val_arg, acs[2]), "i64")
            }
            "ad_matmul" => (format!("ail_ad_matmul({}, {}, {})", acs[0], acs[1], acs[2]), "i64"),
            "ad_add" => (format!("ail_ad_add({}, {}, {})", acs[0], acs[1], acs[2]), "i64"),
            "ad_sub" => (format!("ail_ad_sub({}, {}, {})", acs[0], acs[1], acs[2]), "i64"),
            "ad_mul" => (format!("ail_ad_mul({}, {}, {})", acs[0], acs[1], acs[2]), "i64"),
            "ad_add_bias" => (format!("ail_ad_add_bias({}, {}, {})", acs[0], acs[1], acs[2]), "i64"),
            "ad_mse" => (format!("ail_ad_mse({}, {}, {})", acs[0], acs[1], acs[2]), "i64"),
            "ad_sum" => (format!("ail_ad_sum({}, {})", acs[0], acs[1]), "i64"),
            "ad_tanh" => (format!("ail_ad_tanh({}, {})", acs[0], acs[1]), "i64"),
            "ad_relu" => (format!("ail_ad_relu({}, {})", acs[0], acs[1]), "i64"),
            "ad_sigmoid" => (format!("ail_ad_sigmoid({}, {})", acs[0], acs[1]), "i64"),
            "ad_backward" => (format!("ail_ad_backward({}, {})", acs[0], acs[1]), "void"),
            "ad_scalar" => (format!("ail_ad_scalar({}, {})", acs[0], acs[1]), "f64"),
            "ad_value" => (format!("ail_ad_value({}, {})", acs[0], acs[1]), "Tensor"),
            "ad_grad" => (format!("ail_ad_grad({}, {})", acs[0], acs[1]), "Tensor"),
            "ad_sgd_step" => (format!("ail_ad_sgd_step({}, {}, {})", acs[0], acs[1], acs[2]), "void"),
            "ad_zero_grad" => (format!("ail_ad_zero_grad({})", acs[0]), "void"),

            "tensor_zeros" => (format!("ail_tensor_zeros({}, {})", acs[0], acs[1]), "Tensor"),
            "tensor_ones" => (format!("ail_tensor_ones({}, {})", acs[0], acs[1]), "Tensor"),
            "tensor_fill" => (format!("ail_tensor_fill({}, {}, (double)({}))", acs[0], acs[1], acs[2]), "Tensor"),
            "tensor_randn" => (format!("ail_tensor_randn({}, {}, (uint64_t)({}))", acs[0], acs[1], acs[2]), "Tensor"),
            "tensor_clone" => {
                let ptr = if lowered[0].1.starts_with('&') { acs[0].clone() } else { format!("&{}", acs[0]) };
                (format!("ail_tensor_clone({})", ptr), "Tensor")
            }
            "tensor_free" => {
                self.mark_moved_if_ident(&args[0], true);
                let ptr = if lowered[0].1.starts_with('&') { acs[0].clone() } else { format!("&{}", acs[0]) };
                (format!("ail_tensor_free({})", ptr), "void")
            }
            "tensor_get" => {
                let ptr = if lowered[0].1.starts_with('&') { acs[0].clone() } else { format!("&{}", acs[0]) };
                (format!("ail_tensor_get({}, {}, {})", ptr, acs[1], acs[2]), "f64")
            }
            "tensor_set" => {
                let ptr = if lowered[0].1.starts_with('&') { acs[0].clone() } else { format!("&{}", acs[0]) };
                (format!("ail_tensor_set({}, {}, {}, (double)({}))", ptr, acs[1], acs[2], acs[3]), "void")
            }
            "tensor_add" => (format!("ail_tensor_add({}, {})", ptrs[0], ptrs[1]), "Tensor"),
            "tensor_sub" => (format!("ail_tensor_sub({}, {})", ptrs[0], ptrs[1]), "Tensor"),
            "tensor_mul" => (format!("ail_tensor_mul({}, {})", ptrs[0], ptrs[1]), "Tensor"),
            "tensor_matmul" => (format!("ail_tensor_matmul({}, {})", ptrs[0], ptrs[1]), "Tensor"),
            "tensor_transpose" => (format!("ail_tensor_transpose({})", ptrs[0]), "Tensor"),
            "tensor_relu" => (format!("ail_tensor_relu({})", ptrs[0]), "Tensor"),
            "tensor_tanh" => (format!("ail_tensor_tanh({})", ptrs[0]), "Tensor"),
            "tensor_sigmoid" => (format!("ail_tensor_sigmoid({})", ptrs[0]), "Tensor"),
            "tensor_sum" => (format!("ail_tensor_sum({})", ptrs[0]), "f64"),
            "tensor_mean" => (format!("ail_tensor_mean({})", ptrs[0]), "f64"),
            "tensor_print" => (format!("ail_tensor_print({})", ptrs[0]), "void"),

            // Procedural VecI64 / VecF64 / VecStr aliases
            "vec_i64_len" => (format!("ail_vec_i64_len({})", ptrs[0]), "i64"),
            "vec_i64_get" => (format!("ail_vec_i64_get({}, {})", ptrs[0], acs[1]), "i64"),
            "vec_i64_set" => (format!("ail_vec_i64_set({}, {}, {})", ptrs[0], acs[1], acs[2]), "void"),
            "vec_i64_push" => (format!("ail_vec_i64_push({}, {})", ptrs[0], acs[1]), "void"),
            "vec_i64_pop" => (format!("ail_vec_i64_pop({})", ptrs[0]), "i64"),
            "vec_i64_clear" => (format!("ail_vec_i64_clear({})", ptrs[0]), "void"),
            "vec_i64_clone" => (format!("ail_vec_i64_clone({})", ptrs[0]), "VecI64"),
            "map_i64_set" => (format!("ail_map_i64_set({}, {}, {})", ptrs[0], acs[1], acs[2]), "bool"),
            "map_i64_has" => (format!("ail_map_i64_has({}, {})", ptrs[0], acs[1]), "bool"),
            "map_i64_get" => (format!("ail_map_i64_get({}, {})", ptrs[0], acs[1]), "i64"),
            "map_i64_del" => (format!("ail_map_i64_del({}, {})", ptrs[0], acs[1]), "bool"),
            "map_i64_len" => (format!("ail_map_i64_len({})", ptrs[0]), "i64"),
            "map_i64_clear" => (format!("ail_map_i64_clear({})", ptrs[0]), "void"),
            "map_i64_clone" => (format!("ail_map_i64_clone({})", ptrs[0]), "MapI64"),
            "map_i64_keys" => (format!("ail_map_i64_keys({})", ptrs[0]), "VecStr"),
            "map_i64_free" => {
                self.mark_moved_if_ident(&args[0], true);
                (format!("ail_map_i64_free({})", ptrs[0]), "void")
            }
            "vec_i64_free" => {
                self.mark_moved_if_ident(&args[0], true);
                (format!("ail_vec_i64_free({})", ptrs[0]), "void")
            }
            // Procedural VecF64 aliases (same missing-arm class as
            // arena_alloc: check passed, C compile failed implicit decl)
            "vec_f64_len" => (format!("ail_vec_f64_len({})", ptrs[0]), "i64"),
            "vec_f64_get" => (format!("ail_vec_f64_get({}, {})", ptrs[0], acs[1]), "f64"),
            "vec_f64_set" => (format!("ail_vec_f64_set({}, {}, (double)({}))", ptrs[0], acs[1], acs[2]), "void"),
            "vec_f64_push" => (format!("ail_vec_f64_push({}, (double)({}))", ptrs[0], acs[1]), "void"),
            "vec_f64_pop" => (format!("ail_vec_f64_pop({})", ptrs[0]), "f64"),
            "vec_f64_clear" => (format!("ail_vec_f64_clear({})", ptrs[0]), "void"),
            "vec_f64_clone" => (format!("ail_vec_f64_clone({})", ptrs[0]), "VecF64"),
            "vec_f64_free" => {
                self.mark_moved_if_ident(&args[0], true);
                (format!("ail_vec_f64_free({})", ptrs[0]), "void")
            }
            // Procedural VecStr aliases (same missing-arm class:
            // declared in the arity table, fell through to undeclared
            // C calls; needed to build proc_exec argv vectors)
            "vec_str_len" => (format!("ail_vec_str_len({})", ptrs[0]), "i64"),
            "vec_str_get" => (format!("ail_vec_str_get({}, {})", ptrs[0], acs[1]), "str"),
            "vec_str_set" => (format!("ail_vec_str_set({}, {}, {})", ptrs[0], acs[1], acs[2]), "void"),
            "vec_str_push" => (format!("ail_vec_str_push({}, {})", ptrs[0], acs[1]), "void"),
            "vec_str_pop" => (format!("ail_vec_str_pop({})", ptrs[0]), "str"),
            "vec_str_clear" => (format!("ail_vec_str_clear({})", ptrs[0]), "void"),
            "vec_str_clone" => (format!("ail_vec_str_clone({})", ptrs[0]), "VecStr"),
            "vec_str_free" => {
                self.mark_moved_if_ident(&args[0], true);
                (format!("ail_vec_str_free({})", ptrs[0]), "void")
            }
            "gguf_save_header" => (format!("ail_gguf_save_header({}, {}, {})", acs[0], acs[1], acs[2]), "bool"),
            "gguf_verify_magic" => (format!("ail_gguf_verify_magic({})", acs[0]), "bool"),
            "http_serve" => {
                // Runtime wants a raw C fn pointer; a named AIL fn lowers
                // to a fat closure handle, so pass __ail_fn_<name> directly.
                let handler = match &args[2] {
                    Expr::Ident(nm) if self.fn_defs.contains_key(nm) && !self.var_c_names.contains_key(nm) => {
                        // Arg lowering registered a trampoline for the fat
                        // handle we are discarding; drop it or -Werror
                        // unused-function fires.
                        self.trampolines.retain(|t| t != nm);
                        format!("__ail_fn_{}", nm)
                    }
                    _ => acs[2].clone(),
                };
                (format!("ail_http_serve({}, {}, {})", acs[0], acs[1], handler), "i64")
            }

            // Legacy fs_read & text counting helpers (02_cli_tool)
            "fs_read" => (format!("ail_fs_read_to_string({})", acs[0]), "str"),
            "count_lines" => (format!("ail_count_lines({})", acs[0]), "i64"),
            "count_words" => (format!("ail_count_words({})", acs[0]), "i64"),
            "count_bytes" => (format!("ail_count_bytes({})", acs[0]), "i64"),

            // Concurrency primitives
            "mutex_i64_new" => (format!("ail_mutex_i64_new({})", acs[0]), "MutexI64"),
            "mutex_i64_add" => (format!("ail_mutex_i64_add({}, {})", acs[0], acs[1]), "void"),
            "mutex_i64_get" => (format!("ail_mutex_i64_get({})", acs[0]), "i64"),
            "mutex_i64_free" => {
                self.mark_moved_if_ident(&args[0], true);
                (format!("ail_mutex_i64_free({})", acs[0]), "void")
            }

            // Python interop & AI-native runtime
            "py_eval_f64" => (format!("ail_py_eval_f64({})", acs[0]), "f64"),
            "py_eval_str" => (format!("ail_py_eval_str({})", acs[0]), "str"),
            "scaled_dot_product_attention" => (format!("ail_scaled_dot_product_attention({}, {}, {})", ptrs[0], ptrs[1], ptrs[2]), "Tensor"),
            "lora_forward" => (format!("ail_lora_forward({}, {}, {}, {}, (double)({}))", ptrs[0], ptrs[1], ptrs[2], ptrs[3], acs[4]), "Tensor"),
            "moe_top1_forward" => (format!("ail_moe_top1_forward({}, {}, {}, {})", ptrs[0], ptrs[1], ptrs[2], ptrs[3]), "Tensor"),

            // Core Stdlib: fs, env, proc, time, json, net
            "fs_read_to_string" | "fs_read_string" => (format!("ail_fs_read_string({})", acs[0]), "String"),
            "fs_write_string" => (format!("ail_fs_write_string({}, {})", acs[0], acs[1]), "bool"),
            "fs_exists" => (format!("ail_fs_exists({})", acs[0]), "bool"),
            "fs_remove" => (format!("ail_fs_remove({})", acs[0]), "bool"),
            "fs_list_dir" => (format!("ail_fs_list_dir({})", acs[0]), "VecStr"),
            // fs_try_*: same operations; outcome (0 or OS error code)
            // is read back with fs_last_error() immediately after.
            "fs_try_read_to_string" => (format!("ail_fs_try_read_string({})", acs[0]), "String"),
            "fs_try_write_string" => (format!("ail_fs_try_write_string({}, {})", acs[0], acs[1]), "bool"),
            "fs_try_remove" => (format!("ail_fs_try_remove({})", acs[0]), "bool"),
            "fs_try_list_dir" => (format!("ail_fs_try_list_dir({})", acs[0]), "VecStr"),
            "fs_last_error" => ("ail_fs_last_error()".to_string(), "i64"),

            "env_args" => ("ail_env_args()".to_string(), "VecStr"),
            "env_get" => (format!("ail_env_get({})", acs[0]), "String"),
            "env_has" => (format!("ail_env_has({})", acs[0]), "bool"),
            "env_cwd" => ("ail_env_cwd()".to_string(), "String"),

            "proc_exit" => (format!("ail_proc_exit({})", acs[0]), "void"),
            "proc_run" => (format!("ail_proc_run({})", acs[0]), "i64"),
            // proc_exec(program, &args): direct exec, argv literal, no shell.
            "proc_exec" => (format!("ail_proc_exec({}, {})", acs[0], ptrs[1]), "i64"),

            // Deterministic rand (SplitMix64): state is &mut i64.
            "rand_next" => (format!("ail_rand_next({})", ptrs[0]), "i64"),
            "rand_below" => (format!("ail_rand_below({}, {})", ptrs[0], acs[1]), "i64"),
            "rand_range" => (format!("ail_rand_range({}, {}, {})", ptrs[0], acs[1], acs[2]), "i64"),
            "rand_f64" => (format!("ail_rand_f64({})", ptrs[0]), "f64"),
            "rand_bool" => (format!("ail_rand_bool({})", ptrs[0]), "bool"),

            // Hex / base64 (std::encoding)
            "hex_encode" => (format!("ail_hex_encode({})", acs[0]), "String"),
            "hex_decode" => (format!("ail_hex_decode({})", acs[0]), "String"),
            "hex_is_valid" => (format!("ail_hex_is_valid({})", acs[0]), "bool"),
            "base64_encode" => (format!("ail_base64_encode({})", acs[0]), "String"),
            "base64_decode" => (format!("ail_base64_decode({})", acs[0]), "String"),
            "base64_is_valid" => (format!("ail_base64_is_valid({})", acs[0]), "bool"),

            "now_ms" => ("ail_now_ms()".to_string(), "f64"),
            "now_ns" => ("ail_now_ns()".to_string(), "i64"),
            "time_monotonic_ms" => ("ail_time_monotonic_ms()".to_string(), "i64"),
            "time_unix_ms" => ("ail_time_unix_ms()".to_string(), "i64"),
            "time_sleep_ms" => (format!("ail_time_sleep_ms({})", acs[0]), "void"),

            "json_is_valid" => (format!("ail_json_is_valid({})", acs[0]), "bool"),
            "json_escape" => (format!("ail_json_escape({})", acs[0]), "String"),
            "json_has_key" => (format!("ail_json_has_key({}, {})", acs[0], acs[1]), "bool"),
            "json_get_str" => (format!("ail_json_get_str({}, {})", acs[0], acs[1]), "String"),
            "json_get_i64" => (format!("ail_json_get_i64({}, {})", acs[0], acs[1]), "i64"),
            "json_get_f64" => (format!("ail_json_get_f64({}, {})", acs[0], acs[1]), "f64"),
            "json_get_bool" => (format!("ail_json_get_bool({}, {})", acs[0], acs[1]), "bool"),
            "json_count_objects" => (format!("ail_json_count_objects({}, {})", acs[0], acs[1]), "i64"),

            "net_tcp_listen" => (format!("ail_net_tcp_listen({}, {})", acs[0], acs[1]), "i64"),
            "net_tcp_local_port" => (format!("ail_net_tcp_local_port({})", acs[0]), "i64"),
            "net_tcp_accept" => (format!("ail_net_tcp_accept({}, {})", acs[0], acs[1]), "i64"),
            "net_tcp_connect" => (format!("ail_net_tcp_connect({}, {}, {})", acs[0], acs[1], acs[2]), "i64"),
            "net_tcp_send" => (format!("ail_net_tcp_send({}, {})", acs[0], acs[1]), "i64"),
            "net_tcp_recv" => (format!("ail_net_tcp_recv({}, {}, {})", acs[0], acs[1], acs[2]), "String"),
            "net_tcp_close" => (format!("ail_net_tcp_close({})", acs[0]), "void"),

            // Alloc accounting, arena, channel, safetensors (v2 slice 5:
            // previously fell through to undeclared `name(args)` typed i64)
            "alloc_live_count" => ("ail_alloc_live_count()".to_string(), "i64"),
            "alloc_live_reset" => ("ail_alloc_live_reset()".to_string(), "void"),
            "arena_free" => {
                self.mark_moved_if_ident(&args[0], true);
                (format!("ail_arena_free({})", ptrs[0]), "void")
            }
            "arena_reset" => (format!("ail_arena_reset({})", ptrs[0]), "void"),
            // arena_alloc(&mut Arena, bytes) -> *mut i64 (Python hir.py
            // parity). Runtime returns void*; cast so ptr[i] is i64
            // indexing, not scalar arithmetic.
            "arena_alloc" => (
                format!("((int64_t*)ail_arena_alloc({}, (size_t)({})))", ptrs[0], acs[1]),
                "*mut i64",
            ),
            "channel_i64_new" => (format!("ail_channel_i64_new({})", acs[0]), "ChannelI64"),
            "channel_i64_send" => (format!("ail_channel_i64_send({}, {})", acs[0], acs[1]), "bool"),
            "channel_i64_recv" => (format!("ail_channel_i64_recv({})", acs[0]), "i64"),
            "channel_i64_close" => (format!("ail_channel_i64_close({})", acs[0]), "void"),
            "channel_i64_free" => {
                self.mark_moved_if_ident(&args[0], true);
                (format!("ail_channel_i64_free({})", acs[0]), "void")
            }
            "safetensors_load" => (format!("ail_safetensors_load({})", acs[0]), "Tensor"),
            "safetensors_load_named" => (format!("ail_safetensors_load_named({}, {})", acs[0], acs[1]), "Tensor"),
            "safetensors_save" => (format!("ail_safetensors_save({}, {}, {})", acs[0], acs[1], ptrs[2]), "bool"),

            _ => (format!("{}({})", name, acs.join(", ")), "i64"),
        };

        if self.is_owned_type(ret_ty) {
            let tmp = self.register_owned_tmp(ret_ty, call);
            Ok((tmp, ret_ty.to_string()))
        } else {
            Ok((call, ret_ty.to_string()))
        }
    }

    // ── Method Calls & HOF Combinators ──────────────────────────────────

    fn coerce_str_arg(&self, c: String, ty: &str, expected: &str) -> String {
        if expected == "str" && strip_ref(ty).2 == "String" {
            format!("ail_string_as_str({})", addr_of(&c, ty))
        } else {
            c
        }
    }

    fn emit_method_call(
        &mut self,
        receiver: &Expr,
        method: &str,
        args: &[Expr],
        expected_ty: Option<&str>,
    ) -> Result<(String, String), String> {
        let (rc, rty) = self.emit_expr(receiver, None)?;
        let (is_ref, _, inner) = strip_ref(&rty);
        let rptr = if is_ref { rc.clone() } else { format!("&{}", rc) };

        // dyn Trait dispatch through the vtable (Phase 3 slice 4).
        if let Some(tname) = dyn_trait_of(inner) {
            let td = self
                .prog
                .traits
                .iter()
                .find(|t| t.name == tname)
                .cloned()
                .ok_or_else(|| format!("E0202: unknown trait {} in dyn {}", tname, tname))?;
            let m = td
                .methods
                .iter()
                .find(|m| m.name == method)
                .cloned()
                .ok_or_else(|| format!("E0202: unknown method {} on dyn {}", method, tname))?;
            // Hoist the handle so receiver exprs evaluate once.
            let pad = self.pad();
            let handle = self.fresh_tmp("dyn");
            let hct = self.c_type(&format!("dyn {}", tname));
            if is_ref {
                self.stmts_buf
                    .push(format!("{}{} {} = *({});\n", pad, hct, handle, rc));
            } else {
                self.stmts_buf
                    .push(format!("{}{} {} = {};\n", pad, hct, handle, rc));
            }
            {
                let has_self = m.param_types.first().map_or(false, |(pn, _)| pn == "self");
                let exp = m.param_types.len() - usize::from(has_self);
                if args.len() != exp {
                    return Err(format!(
                        "E0203: dyn {}.{} expects {} args, got {}",
                        tname, method, exp, args.len()
                    ));
                }
            }
            let self_kind = match m.param_types.first() {
                Some((pn, pt)) if pn == "self" && pt.starts_with("&mut") => "mut",
                Some((pn, pt)) if pn == "self" && pt.starts_with('&') => "ref",
                Some((pn, _)) if pn == "self" => "value",
                _ => "none",
            };
            if self_kind == "value" {
                // Consuming dispatch: null the source handle so its
                // scope-exit drop is a no-op (box freed by wrapper).
                if let Expr::Ident(rname) = receiver {
                    if !is_ref {
                        let cv = self
                            .var_c_names
                            .get(rname)
                            .cloned()
                            .unwrap_or_else(|| rc.clone());
                        self.stmts_buf.push(format!("{}{}.data = NULL;\n", pad, cv));
                        self.mark_moved_if_ident(receiver, true);
                    }
                }
            }
            let mut acs = vec![format!("{}.data", handle)];
            for (i, a) in args.iter().enumerate() {
                let pt = m.param_types.get(i + 1).map(|(_, t)| t.clone());
                let (ac, aty) = self.emit_expr(a, pt.as_deref())?;
                let final_ac = if let Some(ref pty) = pt {
                    let (p_ref, _, _) = strip_ref(pty);
                    let (a_ref, _, _) = strip_ref(&aty);
                    if p_ref && !a_ref {
                        format!("(&({}))", ac)
                    } else {
                        if !p_ref && self.is_owned_type(pty) {
                            self.consume_owned(a, &ac, pty);
                        }
                        ac
                    }
                } else {
                    ac
                };
                acs.push(final_ac);
            }
            let ret_ty = if m.return_type.trim().is_empty() {
                "void".to_string()
            } else {
                m.return_type.clone()
            };
            let call = format!("{}.vt->{}({})", handle, c_var_name(method), acs.join(", "));
            if self.is_owned_type(&ret_ty) {
                let tmp = self.register_owned_tmp(&ret_ty, call);
                return Ok((tmp, ret_ty));
            }
            return Ok((call, ret_ty));
        }

        // Fn-typed struct field call: h.on_event(x), p.run(x).
        if let Some(fty) = self.lookup_field_type(inner, method) {
            if let Some((params, ret)) = parse_fn_ty(strip_ref(&fty).2) {
                let acc = if is_ref { "->" } else { "." };
                let field = format!("{}{}{}", rc, acc, c_var_name(method));
                let mut acs = vec![format!("{}.env", field)];
                for (i, a) in args.iter().enumerate() {
                    let pt = params.get(i).cloned();
                    let (ac, _) = self.emit_expr(a, pt.as_deref())?;
                    if let Some(pty) = &pt {
                        if !strip_ref(pty).0 {
                            self.consume_owned(a, &ac, pty);
                        }
                    }
                    acs.push(ac);
                }
                let call = format!("{}.fn({})", field, acs.join(", "));
                if self.is_owned_type(&ret) {
                    let tmp = self.register_owned_tmp(&ret, call);
                    return Ok((tmp, ret));
                }
                return Ok((call, ret));
            }
        }

        // Unknown method / wrong arity on a builtin receiver is a
        // compile error, never silent `0`. A user `impl` method on
        // a receiver without a builtin dispatch arm (i64, bool,
        // Arena, ...) is real and falls through to the user-impl
        // lookup; on str/String/Vec/Map/Tensor the builtin arm
        // shadows it, so it does not make the method known.
        if is_builtin_receiver_ty(inner) {
            match builtin_method_arity(inner, method) {
                Some(exp) if args.len() != exp => {
                    return Err(format!(
                        "E0203: {}.{} expects {} args, got {}",
                        inner, method, exp, args.len()
                    ));
                }
                Some(_) => {}
                None => {
                    let has_builtin_arm = is_tensor_ty(inner)
                        || matches!(inner, "str" | "String" | "VecI64" | "VecF64" | "VecStr" | "MapI64");
                    let user_method = self
                        .method_defs
                        .contains_key(&(inner.to_string(), method.to_string()));
                    if has_builtin_arm || !user_method {
                        if matches!(method, "enumerate" | "skip" | "take" | "zip")
                            && matches!(inner, "VecI64" | "VecF64" | "VecStr")
                        {
                            return Err(format!(
                                "E0202: iterator adapter {} on {} is only usable directly in a for loop",
                                method, inner
                            ));
                        }
                        return Err(format!(
                            "E0202: unknown method {} on {}",
                            method, inner
                        ));
                    }
                }
            }
        }

        // HOF combinators on VecI64 / VecF64: .map(), .filter(), .fold()
        if (inner == "VecI64" || inner == "VecF64") && matches!(method, "map" | "filter" | "fold") {
            return self.emit_vec_hof(&rc, is_ref, inner, method, args);
        }

        // Generic Vec<T> / HashMap<K, V> methods (Phase 3 slice 2)
        if let Some(kind) = coll_parts(inner) {
            // Known method, wrong arity: E0203 here instead of an
            // index-past-args panic or silently dropped arguments.
            let known_arity = match &kind {
                CollKind::Vec(_) => match method {
                    "len" | "is_empty" | "pop" | "clear" | "sort" | "clone" => Some(0),
                    "push" | "get" | "contains" | "map" | "filter" => Some(1),
                    "set" | "fold" => Some(2),
                    _ => None,
                },
                CollKind::Map(_, _) => match method {
                    "len" | "is_empty" | "keys" | "clear" | "clone" => Some(0),
                    "get" | "has" | "del" => Some(1),
                    "insert" | "set" => Some(2),
                    _ => None,
                },
            };
            if let Some(exp) = known_arity {
                if args.len() != exp {
                    return Err(format!(
                        "E0203: {}.{} expects {} args, got {}",
                        inner, method, exp, args.len()
                    ));
                }
            }
            self.ensure_type_registered(inner);
            let p = format!("__ail_coll_{}", mangle_type_name(inner));
            let acc = if is_ref { "->" } else { "." };
            match &kind {
                CollKind::Vec(elem) => {
                    if matches!(method, "map" | "filter" | "fold") {
                        return self.emit_generic_vec_hof(&rc, is_ref, inner, elem, method, args, expected_ty);
                    }
                    let (call, ret): (String, String) = match method {
                        "len" => (format!("{}{}len", rc, acc), "i64".to_string()),
                        "is_empty" => (format!("({}{}len == 0)", rc, acc), "bool".to_string()),
                        "push" => {
                            let (a0, at0) = self.emit_expr(&args[0], Some(elem))?;
                            let a0 = self.coerce_str_arg(a0, &at0, elem);
                            self.consume_owned(&args[0], &a0, &at0);
                            (format!("{}_push({}, {})", p, rptr, a0), "void".to_string())
                        }
                        "get" => {
                            let (a0, _) = self.emit_expr(&args[0], Some("i64"))?;
                            (
                                format!("{}_get({}, {})", p, rptr, a0),
                                format!("&{}", elem),
                            )
                        }
                        "pop" => {
                            self.ensure_type_registered(&format!("Option<{}>", elem));
                            (
                                format!("{}_pop({})", p, rptr),
                                format!("Option<{}>", elem),
                            )
                        }
                        "set" => {
                            let (a0, _) = self.emit_expr(&args[0], Some("i64"))?;
                            let (a1, at1) = self.emit_expr(&args[1], Some(elem))?;
                            let a1 = self.coerce_str_arg(a1, &at1, elem);
                            self.consume_owned(&args[1], &a1, &at1);
                            (format!("{}_set({}, {}, {})", p, rptr, a0, a1), "void".to_string())
                        }
                        "clear" => (format!("{}_clear({})", p, rptr), "void".to_string()),
                        "sort" => (format!("{}_sort({})", p, rptr), "void".to_string()),
                        "contains" => {
                            // Accept &T or T (auto-ref, materializing
                            // temporaries so &literal works).
                            let arg = &args[0];
                            let inner_arg = match arg {
                                Expr::Unary { op, operand } if op == "&" || op == "&mut" => {
                                    operand.as_ref()
                                }
                                other => other,
                            };
                            let (a0, at0) = self.emit_expr(inner_arg, Some(elem))?;
                            let aptr = if strip_ref(&at0).0 {
                                a0
                            } else if matches!(inner_arg, Expr::Ident(_)) {
                                format!("&{}", a0)
                            } else {
                                let tmp = self.fresh_tmp("needle");
                                let ct = self.c_type(elem);
                                let pad = self.pad();
                                self.stmts_buf
                                    .push(format!("{}{} {} = {};\n", pad, ct, tmp, a0));
                                self.consume_owned(inner_arg, &a0, &at0);
                                if self.is_owned_type(elem) {
                                    // Temporary needle: drop at scope exit.
                                    let lf = format!("__ail_live_{}", tmp);
                                    self.stmts_buf
                                        .push(format!("{}bool {} = true;\n", pad, lf));
                                    if let Some(sc) = self.scopes.last_mut() {
                                        sc.push(OwnedLocal {
                                            c_name: tmp.clone(),
                                            live_flag: lf,
                                            ail_ty: elem.clone(),
                                        });
                                    }
                                }
                                format!("&{}", tmp)
                            };
                            (format!("{}_contains({}, {})", p, rptr, aptr), "bool".to_string())
                        }
                        "clone" => {
                            // Validate cloneability now (E0205 backstop).
                            let _ = self.clone_expr(elem, "p")?;
                            (format!("{}_clone({})", p, rptr), inner.to_string())
                        }
                        _ => {
                            return Err(format!(
                                "E0202: unknown method {} on {}",
                                method, inner
                            ))
                        }
                    };
                    if self.is_owned_type(&ret) {
                        let tmp = self.register_owned_tmp(&ret, call);
                        return Ok((tmp, ret));
                    }
                    return Ok((call, ret));
                }
                CollKind::Map(k, v) => {
                    let (call, ret): (String, String) = match method {
                        "len" => (format!("{}{}len", rc, acc), "i64".to_string()),
                        "is_empty" => (format!("({}{}len == 0)", rc, acc), "bool".to_string()),
                        "insert" | "set" => {
                            let (kc, kt) = self.emit_expr(&args[0], Some(k))?;
                            let kc = self.coerce_str_arg(kc, &kt, k);
                            let (vc, vt) = self.emit_expr(&args[1], Some(v))?;
                            self.consume_owned(&args[1], &vc, &vt);
                            (
                                format!("{}_insert({}, {}, {})", p, rptr, kc, vc),
                                "bool".to_string(),
                            )
                        }
                        "get" => {
                            let (kc, kt) = self.emit_expr(&args[0], Some(k))?;
                            let kc = self.coerce_str_arg(kc, &kt, k);
                            self.ensure_type_registered(&format!("Option<&{}>", v));
                            (
                                format!("{}_get({}, {})", p, rptr, kc),
                                format!("Option<&{}>", v),
                            )
                        }
                        "has" => {
                            let (kc, kt) = self.emit_expr(&args[0], Some(k))?;
                            let kc = self.coerce_str_arg(kc, &kt, k);
                            (format!("{}_has({}, {})", p, rptr, kc), "bool".to_string())
                        }
                        "del" => {
                            let (kc, kt) = self.emit_expr(&args[0], Some(k))?;
                            let kc = self.coerce_str_arg(kc, &kt, k);
                            (format!("{}_del({}, {})", p, rptr, kc), "bool".to_string())
                        }
                        "clear" => (format!("{}_clear({})", p, rptr), "void".to_string()),
                        "keys" => {
                            let keys_ty = if k == "str" {
                                "Vec<String>".to_string()
                            } else {
                                format!("Vec<{}>", k)
                            };
                            self.ensure_type_registered(&keys_ty);
                            (format!("{}_keys({})", p, rptr), keys_ty)
                        }
                        "clone" => {
                            let _ = self.clone_expr(v, "p")?;
                            (format!("{}_clone({})", p, rptr), inner.to_string())
                        }
                        _ => {
                            return Err(format!(
                                "E0202: unknown method {} on {}",
                                method, inner
                            ))
                        }
                    };
                    if self.is_owned_type(&ret) {
                        let tmp = self.register_owned_tmp(&ret, call);
                        return Ok((tmp, ret));
                    }
                    return Ok((call, ret));
                }
            }
        }

        // Builtin methods on Tensor (v2 slice 5: previously fell through
        // to the silent `0` fallback, computing wrong results)
        if is_tensor_ty(inner) {
            let (call, ret) = match method {
                "sum" => (format!("ail_tensor_sum({})", rptr), "f64"),
                "mean" => (format!("ail_tensor_mean({})", rptr), "f64"),
                "clone" => (format!("ail_tensor_clone({})", rptr), "Tensor"),
                "relu" => (format!("ail_tensor_relu({})", rptr), "Tensor"),
                "tanh" => (format!("ail_tensor_tanh({})", rptr), "Tensor"),
                "sigmoid" => (format!("ail_tensor_sigmoid({})", rptr), "Tensor"),
                "transpose" => (format!("ail_tensor_transpose({})", rptr), "Tensor"),
                "print" => (format!("ail_tensor_print({})", rptr), "void"),
                "get" => {
                    let (a0, _) = self.emit_expr(&args[0], Some("i64"))?;
                    let (a1, _) = self.emit_expr(&args[1], Some("i64"))?;
                    (format!("ail_tensor_get({}, {}, {})", rptr, a0, a1), "f64")
                }
                "set" => {
                    let (a0, _) = self.emit_expr(&args[0], Some("i64"))?;
                    let (a1, _) = self.emit_expr(&args[1], Some("i64"))?;
                    let (a2, _) = self.emit_expr(&args[2], Some("f64"))?;
                    (format!("ail_tensor_set({}, {}, {}, (double)({}))", rptr, a0, a1, a2), "void")
                }
                "free" => {
                    self.mark_moved_if_ident(receiver, true);
                    (format!("ail_tensor_free({})", rptr), "void")
                }
                _ => return Err(format!("E0202: unknown method {} on Tensor", method)),
            };
            if self.is_owned_type(ret) {
                let tmp = self.register_owned_tmp(ret, call);
                return Ok((tmp, ret.to_string()));
            }
            return Ok((call, ret.to_string()));
        }

        // Builtin methods on String
        if inner == "String" {
            let (call, ret) = match method {
                "len" => (format!("ail_string_len({})", rptr), "i64"),
                "is_empty" => (format!("ail_string_is_empty({})", rptr), "bool"),
                "as_str" => (format!("ail_string_as_str({})", rptr), "str"),
                "clear" => (format!("ail_string_clear({})", rptr), "void"),
                "clone" => (format!("ail_string_clone({})", rptr), "String"),
                "free" => {
                    self.mark_moved_if_ident(receiver, true);
                    (format!("ail_string_free({})", rptr), "void")
                }
                "push_str" => {
                    let (a0, at0) = self.emit_expr(&args[0], Some("str"))?;
                    let s = if at0 == "String" { format!("ail_string_as_str(&{})", a0) } else { a0 };
                    (format!("ail_string_push_str({}, {})", rptr, s), "void")
                }
                "eq" => {
                    let (a0, at0) = self.emit_expr(&args[0], None)?;
                    if at0 == "str" {
                        (format!("ail_str_eq(ail_string_as_str({}), {})", rptr, a0), "bool")
                    } else {
                        let (a_ref, _, _) = strip_ref(&at0);
                        let aptr = if a_ref { a0 } else { format!("&{}", a0) };
                        (format!("ail_string_eq({}, {})", rptr, aptr), "bool")
                    }
                }
                _ => return Err(format!("E0202: unknown method {} on String", method)),
            };
            if self.is_owned_type(ret) {
                let tmp = self.register_owned_tmp(ret, call);
                return Ok((tmp, ret.to_string()));
            }
            return Ok((call, ret.to_string()));
        }

        // Builtin methods on VecI64 / VecF64 / VecStr
        if matches!(inner, "VecI64" | "VecF64" | "VecStr") {
            let (prefix, elem_ty) = match inner {
                "VecI64" => ("ail_vec_i64", "i64"),
                "VecF64" => ("ail_vec_f64", "f64"),
                _ => ("ail_vec_str", "str"),
            };
            let acc = if is_ref { "->" } else { "." };
            let (call, ret) = match method {
                "len" => (format!("{}{}len", rc, acc), "i64"),
                "is_empty" => (format!("({}{}len == 0)", rc, acc), "bool"),
                "push" => {
                    let (a0, _) = self.emit_expr(&args[0], Some(elem_ty))?;
                    (format!("{}_push({}, {})", prefix, rptr, a0), "void")
                }
                "pop" => (format!("{}_pop({})", prefix, rptr), elem_ty),
                "get" => {
                    let (a0, _) = self.emit_expr(&args[0], Some("i64"))?;
                    (format!("{}_get({}, {})", prefix, rptr, a0), elem_ty)
                }
                "set" => {
                    let (a0, _) = self.emit_expr(&args[0], Some("i64"))?;
                    let (a1, _) = self.emit_expr(&args[1], Some(elem_ty))?;
                    (format!("{}_set({}, {}, {})", prefix, rptr, a0, a1), "void")
                }
                "clear" => (format!("{}_clear({})", prefix, rptr), "void"),
                "sum" => (format!("{}_sum({})", prefix, rptr), elem_ty),
                "min" => (format!("{}_min({})", prefix, rptr), elem_ty),
                "max" => (format!("{}_max({})", prefix, rptr), elem_ty),
                "contains" => {
                    let (a0, _) = self.emit_expr(&args[0], Some(elem_ty))?;
                    (format!("{}_contains({}, {})", prefix, rptr, a0), "bool")
                }
                "clone" => (format!("{}_clone({})", prefix, rptr), inner),
                "free" => {
                    self.mark_moved_if_ident(receiver, true);
                    (format!("{}_free({})", prefix, rptr), "void")
                }
                _ => return Err(format!("E0202: unknown method {} on {}", method, inner)),
            };
            if self.is_owned_type(ret) {
                let tmp = self.register_owned_tmp(ret, call);
                return Ok((tmp, ret.to_string()));
            }
            return Ok((call, ret.to_string()));
        }

        // Builtin methods on MapI64
        if inner == "MapI64" {
            let (call, ret) = match method {
                "len" => (format!("ail_map_i64_len({})", rptr), "i64"),
                "is_empty" => (format!("(ail_map_i64_len({}) == 0)", rptr), "bool"),
                "set" => {
                    let (k, _) = self.emit_expr(&args[0], Some("str"))?;
                    let (v, _) = self.emit_expr(&args[1], Some("i64"))?;
                    (format!("ail_map_i64_set({}, {}, {})", rptr, k, v), "bool")
                }
                "get" => {
                    let (k, _) = self.emit_expr(&args[0], Some("str"))?;
                    (format!("ail_map_i64_get({}, {})", rptr, k), "i64")
                }
                "has" => {
                    let (k, _) = self.emit_expr(&args[0], Some("str"))?;
                    (format!("ail_map_i64_has({}, {})", rptr, k), "bool")
                }
                "del" => {
                    let (k, _) = self.emit_expr(&args[0], Some("str"))?;
                    (format!("ail_map_i64_del({}, {})", rptr, k), "bool")
                }
                "clear" => (format!("ail_map_i64_clear({})", rptr), "void"),
                "keys" => (format!("ail_map_i64_keys({})", rptr), "VecStr"),
                "clone" => (format!("ail_map_i64_clone({})", rptr), "MapI64"),
                "free" => {
                    self.mark_moved_if_ident(receiver, true);
                    (format!("ail_map_i64_free({})", rptr), "void")
                }
                _ => return Err(format!("E0202: unknown method {} on MapI64", method)),
            };
            if self.is_owned_type(ret) {
                let tmp = self.register_owned_tmp(ret, call);
                return Ok((tmp, ret.to_string()));
            }
            return Ok((call, ret.to_string()));
        }

        // Builtin methods on `str`
        if inner == "str" {
            let (call, ret) = match method {
                // Identity: f-string results and string literals are
                // `str`, so `.as_str()` on them must not fall through
                // to the silent-0 unknown-method arm.
                "as_str" => (rc.clone(), "str"),
                "clone" | "to_string" => (format!("ail_string_from({})", rc), "String"),
                "len" => (format!("ail_str_len({})", rc), "i64"),
                "is_empty" => (format!("(ail_str_len({}) == 0)", rc), "bool"),
                "eq" => {
                    let (a0, _) = self.emit_expr(&args[0], Some("str"))?;
                    (format!("ail_str_eq({}, {})", rc, a0), "bool")
                }
                "starts_with" => {
                    let (a0, _) = self.emit_expr(&args[0], Some("str"))?;
                    (format!("ail_str_starts_with({}, {})", rc, a0), "bool")
                }
                "find" => {
                    let (a0, _) = self.emit_expr(&args[0], Some("str"))?;
                    (format!("ail_str_find({}, {})", rc, a0), "i64")
                }
                "slice" => {
                    let (a0, _) = self.emit_expr(&args[0], Some("i64"))?;
                    let (a1, _) = self.emit_expr(&args[1], Some("i64"))?;
                    (format!("ail_str_slice({}, {}, {})", rc, a0, a1), "str")
                }
                _ => return Err(format!("E0202: unknown method {} on str", method)),
            };
            if self.is_owned_type(ret) {
                let tmp = self.register_owned_tmp(ret, call);
                return Ok((tmp, ret.to_string()));
            }
            return Ok((call, ret.to_string()));
        }

        // Option<T> / Result<T, E> methods
        if let Some((base, targs)) = split_generic(inner) {
            let builtin_arity = match (base.as_str(), method) {
                ("Option", "is_some" | "is_none" | "unwrap") => Some(0),
                ("Option", "unwrap_or") => Some(1),
                ("Result", "is_ok" | "is_err" | "unwrap") => Some(0),
                ("Result", "unwrap_or") => Some(1),
                _ => None,
            };
            if let Some(exp) = builtin_arity {
                if args.len() != exp {
                    return Err(format!(
                        "E0203: {}.{} expects {} args, got {}",
                        inner, method, exp, args.len()
                    ));
                }
            }
            let c_enum = mangle_type_name(inner);
            let acc = if is_ref { "->" } else { "." };
            if base == "Option" && !targs.is_empty() {
                match method {
                    "is_some" => return Ok((format!("({}{}tag == {}_TAG_Some)", rc, acc, c_enum), "bool".to_string())),
                    "is_none" => return Ok((format!("({}{}tag == {}_TAG_None)", rc, acc, c_enum), "bool".to_string())),
                    "unwrap" => {
                        return Ok((
                            format!(
                                "({}{}tag == {}_TAG_Some ? {}{}data.v_Some.f0 : (ail_panic(\"unwrap on None\"), {}{}data.v_Some.f0))",
                                rc, acc, c_enum, rc, acc, rc, acc
                            ),
                            targs[0].clone(),
                        ));
                    }
                    "unwrap_or" => {
                        let (d, _) = self.emit_expr(&args[0], Some(&targs[0]))?;
                        return Ok((
                            format!("({}{}tag == {}_TAG_Some ? {}{}data.v_Some.f0 : ({}))", rc, acc, c_enum, rc, acc, d),
                            targs[0].clone(),
                        ));
                    }
                    _ => {}
                }
            }
            if base == "Result" && targs.len() >= 2 {
                match method {
                    "is_ok" => return Ok((format!("({}{}tag == {}_TAG_Ok)", rc, acc, c_enum), "bool".to_string())),
                    "is_err" => return Ok((format!("({}{}tag == {}_TAG_Err)", rc, acc, c_enum), "bool".to_string())),
                    "unwrap" => {
                        return Ok((
                            format!(
                                "({}{}tag == {}_TAG_Ok ? {}{}data.v_Ok.f0 : (ail_panic(\"unwrap on Err\"), {}{}data.v_Ok.f0))",
                                rc, acc, c_enum, rc, acc, rc, acc
                            ),
                            targs[0].clone(),
                        ));
                    }
                    "unwrap_or" => {
                        let (d, _) = self.emit_expr(&args[0], Some(&targs[0]))?;
                        return Ok((
                            format!("({}{}tag == {}_TAG_Ok ? {}{}data.v_Ok.f0 : ({}))", rc, acc, c_enum, rc, acc, d),
                            targs[0].clone(),
                        ));
                    }
                    _ => {}
                }
            }
        }

        // User-defined impl method (generic receivers monomorphize)
        let method_base = split_generic(inner).map(|(b, _)| b).unwrap_or_else(|| inner.to_string());
        if let Some(m) = self
            .method_defs
            .get(&(inner.to_string(), method.to_string()))
            .or_else(|| self.method_defs.get(&(method_base.clone(), method.to_string())))
            .copied()
        {
            // Concrete generic receiver: instantiate the method.
            let mut mono_c_name: Option<String> = None;
            let mut subst: HashMap<String, String> = HashMap::new();
            if let Some((base, targs)) = split_generic(inner) {
                if let Some(sd) = self.struct_defs.get(&base).copied() {
                    for (tp, ta) in sd.type_params.iter().zip(targs.iter()) {
                        subst.insert(tp.name.clone(), ta.clone());
                    }
                }
                let suffix: Vec<String> = targs.iter().map(|t| mangle_type_name(t)).collect();
                let c_name = format!("__ail_fn_{}__{}__{}", sanitize_ident(&base), suffix.join("__"), method);
                if self.mono_fn_seen.insert(c_name.clone()) {
                    let mut decl = m.clone();
                    decl.param_types = decl
                        .param_types
                        .iter()
                        .map(|(pn, pt)| (pn.clone(), pt.replace("Self", inner)))
                        .collect();
                    decl.return_type = decl.return_type.replace("Self", inner);
                    self.mono_fns.push((c_name.clone(), decl, subst.clone()));
                }
                mono_c_name = Some(c_name);
            }
            let mut acs = Vec::new();
            let self_wants_ref = m
                .param_types
                .first()
                .map_or(false, |(_, pt)| pt.starts_with('&'));
            if self_wants_ref && !is_ref {
                acs.push(format!("(&({}))", rc));
            } else if !self_wants_ref && is_ref {
                acs.push(format!("(*({}))", rc));
            } else {
                acs.push(rc);
            }
            for (i, a) in args.iter().enumerate() {
                let pt = m
                    .param_types
                    .get(i + 1)
                    .map(|(_, t)| subst_type(&self.resolve_self_ty(t, Some(inner)), &subst));
                let (ac, aty) = self.emit_expr(a, pt.as_deref())?;
                let final_ac = if let Some(ref pty) = pt {
                    let (p_ref, _, _) = strip_ref(pty);
                    let (a_ref, _, _) = strip_ref(&aty);
                    if p_ref && !a_ref {
                        format!("(&({}))", ac)
                    } else {
                        ac
                    }
                } else {
                    ac
                };
                acs.push(final_ac);
            }
            let ret_ty = subst_type(&self.resolve_self_ty(&m.return_type, Some(inner)), &subst);
            let call = match &mono_c_name {
                Some(cn) => format!("{}({})", cn, acs.join(", ")),
                None => format!(
                    "__ail_fn_{}__{}({})",
                    sanitize_ident(inner),
                    method,
                    acs.join(", ")
                ),
            };
            if self.is_owned_type(&ret_ty) {
                let tmp = self.register_owned_tmp(&ret_ty, call);
                return Ok((tmp, ret_ty));
            }
            return Ok((call, ret_ty));
        }

        let _ = expected_ty;
        // No dispatch matched: unknown method (on a struct/enum/
        // Option/Result/any receiver, or an iterator adapter used
        // outside a for loop). This used to be a silent `0` with
        // unevaluated arguments.
        if matches!(method, "enumerate" | "skip" | "take" | "zip") {
            return Err(format!(
                "E0202: iterator adapter {} on {} is only usable directly in a for loop",
                method, inner
            ));
        }
        Err(format!("E0202: unknown method {} on {}", method, inner))
    }

    /// map/filter/fold on Vec<T>: closure receives T for Copy elements,
    /// &T for owned elements. map returns Vec<U>; filter clones kept
    /// elements; fold threads the accumulator by value.

    /// Resolve a map/filter/fold callable: closure literal (stack env,
    /// owned captures moved in, env cleared after the loop), borrowed
    /// escaping handle ident (state persists, handle not consumed), or
    /// named fn (trampoline). Returns (callee_c, env_c, ret_ty, cleanup).
    fn hof_callable(
        &mut self,
        expr: &Expr,
        hint_params: Vec<String>,
        hint_ret: Option<String>,
    ) -> Result<(String, String, String, Option<String>), String> {
        let pad = self.pad();
        match expr {
            Expr::Closure { .. } => {
                let cid = self.lower_closure(expr, Some(hint_params), hint_ret)?;
                let cl = self.closures[cid - 1].clone();
                let env_v = self.fresh_tmp("envvar");
                self.stmts_buf
                    .push(format!("{}{} {} = {{0}};\n", pad, cl.env_struct, env_v));
                for (cn, cty) in &cl.captures {
                    let cv = self
                        .var_c_names
                        .get(cn)
                        .cloned()
                        .unwrap_or_else(|| c_var_name(cn));
                    self.stmts_buf.push(format!(
                        "{}{}.{} = {};\n",
                        pad,
                        env_v,
                        c_var_name(cn),
                        cv
                    ));
                    self.consume_owned(&Expr::Ident(cn.clone()), &cv, cty);
                }
                Ok((
                    cl.fn_name.clone(),
                    format!("&{}", env_v),
                    cl.ret_ty.clone(),
                    Some(format!("{}__ail_env_clear_{}(&{});\n", pad, cid, env_v)),
                ))
            }
            Expr::Ident(name) => {
                if let Some(vty) = self.var_types.get(name).cloned() {
                    if let Some((_, ret)) = parse_fn_ty(strip_ref(&vty).2) {
                        let cv = self
                            .var_c_names
                            .get(name)
                            .cloned()
                            .unwrap_or_else(|| c_var_name(name));
                        let acc = if strip_ref(&vty).0 { "->" } else { "." };
                        return Ok((
                            format!("{}{}fn", cv, acc),
                            format!("{}{}env", cv, acc),
                            ret,
                            None,
                        ));
                    }
                }
                if let Some(fd) = self.fn_defs.get(name).copied() {
                    if !self.trampolines.contains(name) {
                        self.trampolines.push(name.clone());
                    }
                    let ret = if fd.return_type.trim().is_empty() {
                        "void".to_string()
                    } else {
                        fd.return_type.clone()
                    };
                    return Ok((
                        format!("__ail_tramp_{}", name),
                        "NULL".to_string(),
                        ret,
                        None,
                    ));
                }
                Err(format!("E0202: '{}' is not a closure or fn handle", name))
            }
            _ => {
                let (cc, cty) = self.emit_expr(expr, None)?;
                let (c_is_ref, _, c_inner) = strip_ref(&cty);
                if let Some((_, ret)) = parse_fn_ty(c_inner) {
                    let handle = if c_is_ref {
                        format!("(*({}))", cc)
                    } else {
                        cc.clone()
                    };
                    let cleanup = if c_is_ref {
                        None
                    } else {
                        self.consume_owned(expr, &cc, c_inner);
                        self.drop_call_for_type(c_inner, &format!("&{}", cc))
                            .map(|dc| format!("{}{}\n", pad, dc))
                    };
                    return Ok((
                        format!("{}.fn", handle),
                        format!("{}.env", handle),
                        ret,
                        cleanup,
                    ));
                }
                Err("E0202: map/filter/fold argument is not callable".to_string())
            }
        }
    }

    fn emit_generic_vec_hof(
        &mut self,
        rc: &str,
        is_ref: bool,
        vec_ty: &str,
        elem: &str,
        method: &str,
        args: &[Expr],
        expected_ty: Option<&str>,
    ) -> Result<(String, String), String> {
        let acc = if is_ref { "->" } else { "." };
        let pad = self.pad();
        let idx_v = self.fresh_tmp("i");
        let item_hint = item_ty_of(elem);
        let item_arg = if is_copy_elem(elem) {
            format!("{}{}data[{}]", rc, acc, idx_v)
        } else {
            format!("&{}{}data[{}]", rc, acc, idx_v)
        };
        match method {
            "map" => {
                // Closure return type is inferred from its body when no
                // annotation: lower with elem hint, read cl.ret_ty.
                let ret_hint = expected_ty
                    .and_then(|t| coll_parts(t))
                    .and_then(|k| match k {
                        CollKind::Vec(e) => Some(e),
                        _ => None,
                    })
                    .or_else(|| match &args[0] {
                        Expr::Closure { body, .. } => match body.last() {
                            Some(Stmt::Expr(e)) => {
                                let (known, t) = self.peek_expr_type(e);
                                if known { Some(t) } else { None }
                            }
                            _ => None,
                        },
                        _ => None,
                    });
                let (callee, env_c, out_elem, cleanup) =
                    self.hof_callable(&args[0], vec![item_hint.clone()], ret_hint)?;
                let out_ty = format!("Vec<{}>", out_elem);
                self.ensure_type_registered(&out_ty);
                let out_p = format!("__ail_coll_{}", mangle_type_name(&out_ty));
                let out_v = self.register_owned_tmp(&out_ty, format!("{}_new()", out_p));
                self.stmts_buf.push(format!(
                    "{}for (int64_t {} = 0; {} < {}{}len; {}++) {{\n",
                    pad, idx_v, idx_v, rc, acc, idx_v
                ));
                self.stmts_buf.push(format!(
                    "{}    {}_push(&{}, {}({}, {}));\n",
                    pad, out_p, out_v, callee, env_c, item_arg
                ));
                self.stmts_buf.push(format!("{}}}\n", pad));
                if let Some(c) = cleanup {
                    self.stmts_buf.push(c);
                }
                Ok((out_v, out_ty))
            }
            "filter" => {
                let (callee, env_c, _, cleanup) = self.hof_callable(
                    &args[0],
                    vec![item_hint.clone()],
                    Some("bool".to_string()),
                )?;
                let p = format!("__ail_coll_{}", mangle_type_name(vec_ty));
                let clone_elem = self.clone_expr(elem, &format!("&{}{}data[{}]", rc, acc, idx_v))?;
                let out_v = self.register_owned_tmp(vec_ty, format!("{}_new()", p));
                self.stmts_buf.push(format!(
                    "{}for (int64_t {} = 0; {} < {}{}len; {}++) {{\n",
                    pad, idx_v, idx_v, rc, acc, idx_v
                ));
                self.stmts_buf.push(format!(
                    "{}    if ({}({}, {})) {{ {}_push(&{}, {}); }}\n",
                    pad, callee, env_c, item_arg, p, out_v, clone_elem
                ));
                self.stmts_buf.push(format!("{}}}\n", pad));
                if let Some(c) = cleanup {
                    self.stmts_buf.push(c);
                }
                Ok((out_v, vec_ty.to_string()))
            }
            "fold" => {
                let (init_c, acc_ty) = self.emit_expr(&args[0], None)?;
                let (callee, env_c, _, cleanup) = self.hof_callable(
                    &args[1],
                    vec![acc_ty.clone(), item_hint.clone()],
                    Some(acc_ty.clone()),
                )?;
                let acc_v = self.fresh_tmp("acc");
                let acc_ct = self.c_type(&acc_ty);
                self.stmts_buf
                    .push(format!("{}{} {} = {};\n", pad, acc_ct, acc_v, init_c));
                if self.is_owned_type(&acc_ty) {
                    self.consume_owned(&args[0], &init_c, &acc_ty);
                    let lf = format!("__ail_live_{}", acc_v);
                    self.stmts_buf
                        .push(format!("{}bool {} = true;\n", pad, lf));
                    if let Some(sc) = self.scopes.last_mut() {
                        sc.push(OwnedLocal {
                            c_name: acc_v.clone(),
                            live_flag: lf,
                            ail_ty: acc_ty.clone(),
                        });
                    }
                }
                self.stmts_buf.push(format!(
                    "{}for (int64_t {} = 0; {} < {}{}len; {}++) {{\n",
                    pad, idx_v, idx_v, rc, acc, idx_v
                ));
                self.stmts_buf.push(format!(
                    "{}    {} = {}({}, {}, {});\n",
                    pad, acc_v, callee, env_c, acc_v, item_arg
                ));
                self.stmts_buf.push(format!("{}}}\n", pad));
                if let Some(c) = cleanup {
                    self.stmts_buf.push(c);
                }
                Ok((acc_v, acc_ty))
            }
            _ => Err(format!("E0202: unknown method {} on {}", method, vec_ty)),
        }
    }

    fn emit_vec_hof(
        &mut self,
        rc: &str,
        is_ref: bool,
        vec_ty: &str,
        method: &str,
        args: &[Expr],
    ) -> Result<(String, String), String> {
        let elem_ty = if vec_ty == "VecF64" { "f64" } else { "i64" };
        let acc = if is_ref { "->" } else { "." };
        let pad = self.pad();
        let idx_v = self.fresh_tmp("i");

        match method {
            "map" => {
                let (callee, env_c, _, cleanup) = self.hof_callable(
                    &args[0],
                    vec![elem_ty.to_string()],
                    Some(elem_ty.to_string()),
                )?;
                let (init_fn, push_fn) = if vec_ty == "VecF64" {
                    ("ail_vec_f64_new()", "ail_vec_f64_push")
                } else {
                    ("ail_vec_i64_new()", "ail_vec_i64_push")
                };
                let out_v = self.register_owned_tmp(vec_ty, init_fn.to_string());
                self.stmts_buf.push(format!(
                    "{}for (int64_t {} = 0; {} < {}{}len; {}++) {{\n",
                    pad, idx_v, idx_v, rc, acc, idx_v
                ));
                self.stmts_buf.push(format!(
                    "{}    {}(&{}, {}({}, {}{}data[{}]));\n",
                    pad, push_fn, out_v, callee, env_c, rc, acc, idx_v
                ));
                self.stmts_buf.push(format!("{}}}\n", pad));
                if let Some(c) = cleanup {
                    self.stmts_buf.push(c);
                }
                Ok((out_v, vec_ty.to_string()))
            }
            "filter" => {
                let (callee, env_c, _, cleanup) = self.hof_callable(
                    &args[0],
                    vec![elem_ty.to_string()],
                    Some("bool".to_string()),
                )?;
                let (init_fn, push_fn) = if vec_ty == "VecF64" {
                    ("ail_vec_f64_new()", "ail_vec_f64_push")
                } else {
                    ("ail_vec_i64_new()", "ail_vec_i64_push")
                };
                let out_v = self.register_owned_tmp(vec_ty, init_fn.to_string());
                self.stmts_buf.push(format!(
                    "{}for (int64_t {} = 0; {} < {}{}len; {}++) {{\n",
                    pad, idx_v, idx_v, rc, acc, idx_v
                ));
                self.stmts_buf.push(format!(
                    "{}    if ({}({}, {}{}data[{}])) {{ {}(&{}, {}{}data[{}]); }}\n",
                    pad, callee, env_c, rc, acc, idx_v, push_fn, out_v, rc, acc, idx_v
                ));
                self.stmts_buf.push(format!("{}}}\n", pad));
                if let Some(c) = cleanup {
                    self.stmts_buf.push(c);
                }
                Ok((out_v, vec_ty.to_string()))
            }
            "fold" => {
                let (init_c, acc_ty) = self.emit_expr(&args[0], Some(elem_ty))?;
                let (callee, env_c, _, cleanup) = self.hof_callable(
                    &args[1],
                    vec![acc_ty.clone(), elem_ty.to_string()],
                    Some(acc_ty.clone()),
                )?;
                let acc_v = self.fresh_tmp("acc");
                let acc_ct = self.c_type(&acc_ty);
                self.stmts_buf.push(format!("{}{} {} = {};\n", pad, acc_ct, acc_v, init_c));
                self.stmts_buf.push(format!(
                    "{}for (int64_t {} = 0; {} < {}{}len; {}++) {{\n",
                    pad, idx_v, idx_v, rc, acc, idx_v
                ));
                self.stmts_buf.push(format!(
                    "{}    {} = {}({}, {}, {}{}data[{}]);\n",
                    pad, acc_v, callee, env_c, acc_v, rc, acc, idx_v
                ));
                self.stmts_buf.push(format!("{}}}\n", pad));
                if let Some(c) = cleanup {
                    self.stmts_buf.push(c);
                }
                Ok((acc_v, acc_ty))
            }
            _ => Ok(("0".to_string(), "i64".to_string())),
        }
    }

    // ── Closure Hoisting (Zero Dead Duplicates) ─────────────────────────

    fn lower_closure(
        &mut self,
        expr: &Expr,
        hint_param_tys: Option<Vec<String>>,
        hint_ret_ty: Option<String>,
    ) -> Result<usize, String> {
        let (params, param_types, return_type, body) = match expr {
            Expr::Closure { params, param_types, return_type, body, .. } => {
                (params.clone(), param_types.clone(), return_type.clone(), body.clone())
            }
            Expr::Ident(v) => {
                if let Some(&cid) = self.closure_vars.get(v) {
                    return Ok(cid);
                }
                return Err(format!("Expected closure expression, got '{}'", v));
            }
            _ => return Err("Expected closure expression".to_string()),
        };

        let cid = self.next_closure_id;
        self.next_closure_id += 1;

        // Collect free variables captured from enclosing scope
        let mut bound: HashSet<String> = params.iter().cloned().collect();
        let mut free: Vec<String> = Vec::new();
        collect_free_vars_stmts(&body, &mut bound, &mut free);
        let mut captures: Vec<(String, String)> = Vec::new();
        for fv in free {
            if let Some(ty) = self.var_types.get(&fv) {
                if !ty.starts_with("__closure_") {
                    captures.push((fv, ty.clone()));
                }
            }
        }

        let mut resolved_params = Vec::new();
        for (i, (pn, pt)) in param_types.iter().enumerate() {
            let pty = if !pt.is_empty() {
                pt.clone()
            } else if let Some(ref hints) = hint_param_tys {
                hints.get(i).cloned().unwrap_or_else(|| "i64".to_string())
            } else {
                "i64".to_string()
            };
            resolved_params.push((pn.clone(), pty));
        }

        let ret_ty = return_type
            .clone()
            .or(hint_ret_ty)
            .or_else(|| match body.last() {
                Some(Stmt::Return { value: Some(e), .. }) | Some(Stmt::Expr(e)) => {
                    let (known, t) = self.peek_expr_type(e);
                    if known {
                        Some(t)
                    } else {
                        None
                    }
                }
                _ => None,
            })
            .unwrap_or_else(|| "i64".to_string());

        // Save outer function state and lower closure body cleanly
        let saved_fn_name = std::mem::replace(&mut self.cur_fn_name, format!("__ail_closure_{}", cid));
        let saved_ret_ty = std::mem::replace(&mut self.cur_fn_ret_ty, ret_ty.clone());
        let saved_posts = std::mem::take(&mut self.cur_fn_post_conds);
        let saved_types = std::mem::take(&mut self.var_types);
        let saved_cnames = std::mem::take(&mut self.var_c_names);
        let saved_closures = std::mem::take(&mut self.closure_vars);
        let saved_captures = std::mem::replace(
            &mut self.cur_closure_captures,
            captures.iter().map(|(n, _)| n.clone()).collect(),
        );
        let saved_scopes = std::mem::take(&mut self.scopes);
        let saved_loops = std::mem::take(&mut self.loop_scope_depths);
        let saved_buf = std::mem::take(&mut self.stmts_buf);
        let saved_indent = self.indent;

        self.indent = 1;
        self.scopes.push(Vec::new());
        for (cn, cty) in &captures {
            self.var_types.insert(cn.clone(), cty.clone());
            // Capture alias: reads/writes go through the env so FnMut
            // mutation persists across calls.
            self.var_c_names
                .insert(cn.clone(), format!("__env->{}", c_var_name(cn)));
        }
        let mut body_code = String::new();
        for (pn, pty) in &resolved_params {
            self.var_types.insert(pn.clone(), pty.clone());
            self.var_c_names.insert(pn.clone(), c_var_name(pn));
            if self.is_owned_type(pty) {
                let cv = c_var_name(pn);
                let lf = format!("__ail_live_{}", cv);
                body_code.push_str(&format!("    bool {} = true;\n", lf));
                body_code.push_str(&format!("    (void){};\n", lf));
                if let Some(sc) = self.scopes.last_mut() {
                    sc.push(OwnedLocal {
                        c_name: cv,
                        live_flag: lf,
                        ail_ty: pty.clone(),
                    });
                }
            }
        }
        let n_st = body.len();
        let is_void = ret_ty == "void";
        for (si, st) in body.iter().enumerate() {
            if si + 1 == n_st && !is_void {
                if let Stmt::Expr(e) = st {
                    self.emit_return_stmt(Some(e), &mut body_code)?;
                    continue;
                }
            }
            self.emit_stmt(st, &mut body_code)?;
        }
        // Fallthrough: drop owned params/locals, default-return.
        let ends_with_return = matches!(body.last(), Some(Stmt::Return { .. }))
            || (!is_void && matches!(body.last(), Some(Stmt::Expr(_))));
        if !ends_with_return {
            self.emit_drops_from_depth(0, &mut body_code);
            if !is_void {
                let ret_c = self.c_type(&ret_ty);
                body_code.push_str(&format!("    return ({}){{0}};\n", ret_c));
            }
        }

        // Restore outer function state
        self.cur_fn_name = saved_fn_name;
        self.cur_fn_ret_ty = saved_ret_ty;
        self.cur_fn_post_conds = saved_posts;
        self.var_types = saved_types;
        self.var_c_names = saved_cnames;
        self.closure_vars = saved_closures;
        self.cur_closure_captures = saved_captures;
        self.scopes = saved_scopes;
        self.loop_scope_depths = saved_loops;
        self.stmts_buf = saved_buf;
        self.indent = saved_indent;

        // Reserve slot so `cid - 1` always indexes this closure even if nested closures ran inside
        while self.closures.len() < cid {
            self.closures.push(ClosureInfo {
                env_struct: String::new(),
                fn_name: String::new(),
                captures: Vec::new(),
                params: Vec::new(),
                ret_ty: String::new(),
                body_code: String::new(),
            });
        }
        self.closures[cid - 1] = ClosureInfo {
            env_struct: format!("__ail_env_{}", cid),
            fn_name: format!("__ail_closure_{}", cid),
            captures,
            params: resolved_params,
            ret_ty,
            body_code,
        };
        Ok(cid)
    }

    // ── @diff Forward-Mode Dual-Number AD ───────────────────────────────

    fn emit_diff_derivatives(&mut self, f: &FnDecl) -> Result<(Vec<String>, Vec<String>), String> {
        let mut protos = Vec::new();
        let mut bodies = Vec::new();
        let n = f.param_types.len();
        let params_sig: Vec<String> = f
            .param_types
            .iter()
            .map(|(pn, _)| format!("double {}", c_var_name(pn)))
            .collect();

        for target_idx in 0..n {
            let mut fn_names = vec![format!("__ail_fn_{}_d{}", f.name, target_idx)];
            if n == 1 && target_idx == 0 {
                fn_names.push(format!("__ail_fn_{}_grad", f.name));
            }
            for c_nm in fn_names {
                let proto = format!("double {}({})", c_nm, params_sig.join(", "));
                let mut b = String::new();
                b.push_str(&proto);
                b.push_str(" {\n");
                for (i, (pn, _)) in f.param_types.iter().enumerate() {
                    let seed = if i == target_idx { "1.0" } else { "0.0" };
                    b.push_str(&format!(
                        "    __ail_dual __d_{} = {{ {}, {} }};\n",
                        c_var_name(pn),
                        c_var_name(pn),
                        seed
                    ));
                    b.push_str(&format!("    (void)__d_{};\n", c_var_name(pn)));
                }
                for st in &f.body {
                    emit_dual_stmt(st, &mut b, 1);
                }
                b.push_str("    return 0.0;\n");
                b.push_str("}\n");
                protos.push(proto);
                bodies.push(b);
            }
        }
        Ok((protos, bodies))
    }
}

// ── Free-Variable Analysis & Dual-Number Lowering Helpers ───────────────

fn collect_free_vars_stmts(stmts: &[Stmt], bound: &mut HashSet<String>, free: &mut Vec<String>) {
    for s in stmts {
        match s {
            Stmt::Let { name, value, .. } => {
                collect_free_vars_expr(value, bound, free);
                bound.insert(name.clone());
            }
            Stmt::Assign { target, value, .. } => {
                if !bound.contains(target) && !free.contains(target) {
                    free.push(target.clone());
                }
                collect_free_vars_expr(value, bound, free);
            }
            Stmt::Return { value: Some(v), .. } | Stmt::Expr(v) => {
                collect_free_vars_expr(v, bound, free);
            }
            Stmt::If { cond, then_body, else_body } => {
                collect_free_vars_expr(cond, bound, free);
                let mut b1 = bound.clone();
                collect_free_vars_stmts(then_body, &mut b1, free);
                let mut b2 = bound.clone();
                collect_free_vars_stmts(else_body, &mut b2, free);
            }
            Stmt::While { cond, body } => {
                collect_free_vars_expr(cond, bound, free);
                let mut b1 = bound.clone();
                collect_free_vars_stmts(body, &mut b1, free);
            }
            Stmt::For { var, start, end, body, .. } => {
                collect_free_vars_expr(start, bound, free);
                collect_free_vars_expr(end, bound, free);
                let mut b1 = bound.clone();
                b1.insert(var.clone());
                collect_free_vars_stmts(body, &mut b1, free);
            }
            Stmt::ForEach { vars, iter, body, .. } => {
                collect_free_vars_expr(iter, bound, free);
                let mut b1 = bound.clone();
                for v in vars { b1.insert(v.clone()); }
                collect_free_vars_stmts(body, &mut b1, free);
            }
            Stmt::Loop { body } | Stmt::Spawn { body } => {
                let mut b1 = bound.clone();
                collect_free_vars_stmts(body, &mut b1, free);
            }
            _ => {}
        }
    }
}

fn collect_free_vars_expr(e: &Expr, bound: &HashSet<String>, free: &mut Vec<String>) {
    match e {
        Expr::Ident(n) => {
            if !bound.contains(n) && !free.contains(n) {
                free.push(n.clone());
            }
        }
        Expr::Unary { operand, .. } | Expr::Try(operand) => collect_free_vars_expr(operand, bound, free),
        Expr::Cast { expr, .. } => collect_free_vars_expr(expr, bound, free),
        Expr::Binary { left, right, .. } => {
            collect_free_vars_expr(left, bound, free);
            collect_free_vars_expr(right, bound, free);
        }
        Expr::Call { callee, args, .. } => {
            collect_free_vars_expr(callee, bound, free);
            for a in args {
                collect_free_vars_expr(a, bound, free);
            }
        }
        Expr::MethodCall { receiver, args, .. } => {
            collect_free_vars_expr(receiver, bound, free);
            for a in args {
                collect_free_vars_expr(a, bound, free);
            }
        }
        Expr::Field { object, .. } => collect_free_vars_expr(object, bound, free),
        Expr::Index { object, index } => {
            collect_free_vars_expr(object, bound, free);
            collect_free_vars_expr(index, bound, free);
        }
        Expr::IfExpr { cond, then_e, else_e } => {
            collect_free_vars_expr(cond, bound, free);
            collect_free_vars_expr(then_e, bound, free);
            collect_free_vars_expr(else_e, bound, free);
        }
        Expr::StructLit { fields, .. } => {
            for (_, v) in fields {
                collect_free_vars_expr(v, bound, free);
            }
        }
        Expr::ArrayLit(es) | Expr::TupleLit(es) => {
            for x in es {
                collect_free_vars_expr(x, bound, free);
            }
        }
        Expr::Closure { params, body, .. } => {
            let mut b1 = bound.clone();
            for p in params {
                b1.insert(p.clone());
            }
            collect_free_vars_stmts(body, &mut b1, free);
        }
        _ => {}
    }
}

fn expr_summary(e: &Expr) -> String {
    match e {
        Expr::Int(s) | Expr::Float(s) | Expr::Ident(s) => s.clone(),
        Expr::Bool(b) => b.to_string(),
        Expr::Binary { op, left, right } => {
            format!("{} {} {}", expr_summary(left), op, expr_summary(right))
        }
        Expr::Unary { op, operand } => format!("{}{}", op, expr_summary(operand)),
        _ => "contract".to_string(),
    }
}

const DUAL_RUNTIME_C: &str = r#"typedef struct { double val; double der; } __ail_dual;
static inline AIL_UNUSED_FN double __ail_grad_scalar_fd(double (*f)(double), double x) { double h = 1e-6; return (f(x + h) - f(x - h)) / (2.0 * h); }
static inline AIL_UNUSED_FN __ail_dual __d_const(double v) { __ail_dual r = { v, 0.0 }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_add(__ail_dual a, __ail_dual b) { __ail_dual r = { a.val + b.val, a.der + b.der }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_sub(__ail_dual a, __ail_dual b) { __ail_dual r = { a.val - b.val, a.der - b.der }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_neg(__ail_dual a) { __ail_dual r = { -a.val, -a.der }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_mul(__ail_dual a, __ail_dual b) { __ail_dual r = { a.val * b.val, a.der * b.val + a.val * b.der }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_div(__ail_dual a, __ail_dual b) { __ail_dual r = { a.val / b.val, (a.der * b.val - a.val * b.der) / (b.val * b.val) }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_sin(__ail_dual a) { __ail_dual r = { sin(a.val), cos(a.val) * a.der }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_cos(__ail_dual a) { __ail_dual r = { cos(a.val), -sin(a.val) * a.der }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_exp(__ail_dual a) { double e = exp(a.val); __ail_dual r = { e, e * a.der }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_log(__ail_dual a) { __ail_dual r = { log(a.val), a.der / a.val }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_sqrt(__ail_dual a) { double s = sqrt(a.val); __ail_dual r = { s, a.der / (2.0 * s) }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_tanh(__ail_dual a) { double t = tanh(a.val); __ail_dual r = { t, (1.0 - t * t) * a.der }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_abs(__ail_dual a) { __ail_dual r = { fabs(a.val), (a.val >= 0.0 ? a.der : -a.der) }; return r; }
static inline AIL_UNUSED_FN __ail_dual __d_pow(__ail_dual a, __ail_dual b) {
    double v = pow(a.val, b.val);
    double d = (b.der == 0.0)
        ? (b.val * pow(a.val, b.val - 1.0) * a.der)
        : (v * (b.der * log(a.val) + b.val * a.der / a.val));
    __ail_dual r = { v, d };
    return r;
}
"#;

fn emit_dual_expr(e: &Expr) -> String {
    match e {
        Expr::Float(s) => format!("__d_const({})", s),
        Expr::Int(s) => format!("__d_const((double){})", s),
        Expr::Ident(n) => format!("__d_{}", c_var_name(n)),
        Expr::Unary { op, operand } if op == "-" => format!("__d_neg({})", emit_dual_expr(operand)),
        Expr::Binary { op, left, right } => {
            let l = emit_dual_expr(left);
            let r = emit_dual_expr(right);
            match op.as_str() {
                "+" => format!("__d_add({}, {})", l, r),
                "-" => format!("__d_sub({}, {})", l, r),
                "*" => format!("__d_mul({}, {})", l, r),
                "/" => format!("__d_div({}, {})", l, r),
                _ => format!("__d_const((({}) {} ({})) ? 1.0 : 0.0)", format!("({}).val", l), op, format!("({}).val", r)),
            }
        }
        Expr::Call { callee, args, .. } => {
            if let Expr::Ident(fn_nm) = callee.as_ref() {
                match fn_nm.as_str() {
                    "sin" => return format!("__d_sin({})", emit_dual_expr(&args[0])),
                    "cos" => return format!("__d_cos({})", emit_dual_expr(&args[0])),
                    "exp" => return format!("__d_exp({})", emit_dual_expr(&args[0])),
                    "log" => return format!("__d_log({})", emit_dual_expr(&args[0])),
                    "sqrt" => return format!("__d_sqrt({})", emit_dual_expr(&args[0])),
                    "tanh" => return format!("__d_tanh({})", emit_dual_expr(&args[0])),
                    "abs" | "fabs" => return format!("__d_abs({})", emit_dual_expr(&args[0])),
                    "pow" => return format!("__d_pow({}, {})", emit_dual_expr(&args[0]), emit_dual_expr(&args[1])),
                    _ => {}
                }
            }
            "__d_const(0.0)".to_string()
        }
        Expr::IfExpr { cond, then_e, else_e } => {
            format!(
                "(({}) ? ({}) : ({}))",
                emit_dual_cond(cond),
                emit_dual_expr(then_e),
                emit_dual_expr(else_e)
            )
        }
        _ => "__d_const(0.0)".to_string(),
    }
}

fn emit_dual_cond(e: &Expr) -> String {
    match e {
        Expr::Binary { op, left, right } => {
            if matches!(op.as_str(), "&&" | "||" | "and" | "or") {
                let cop = if op == "and" { "&&" } else if op == "or" { "||" } else { op.as_str() };
                format!("(({}) {} ({}))", emit_dual_cond(left), cop, emit_dual_cond(right))
            } else {
                format!("(({}).val {} ({}).val)", emit_dual_expr(left), op, emit_dual_expr(right))
            }
        }
        _ => format!("(({}).val != 0.0)", emit_dual_expr(e)),
    }
}

fn emit_dual_stmt(st: &Stmt, out: &mut String, indent: usize) {
    let pad = "    ".repeat(indent);
    match st {
        Stmt::Let { name, value, .. } => {
            let cv = c_var_name(name);
            out.push_str(&format!("{}__ail_dual __d_{} = {};\n", pad, cv, emit_dual_expr(value)));
            out.push_str(&format!("{}(void)__d_{};\n", pad, cv));
        }
        Stmt::Assign { target, op, value, .. } => {
            let cv = c_var_name(target);
            let rhs = emit_dual_expr(value);
            let expr = match op.as_str() {
                "+=" => format!("__d_add(__d_{}, {})", cv, rhs),
                "-=" => format!("__d_sub(__d_{}, {})", cv, rhs),
                "*=" => format!("__d_mul(__d_{}, {})", cv, rhs),
                "/=" => format!("__d_div(__d_{}, {})", cv, rhs),
                _ => rhs,
            };
            out.push_str(&format!("{}__d_{} = {};\n", pad, cv, expr));
        }
        Stmt::Return { value: Some(v), .. } | Stmt::Expr(v) => {
            out.push_str(&format!("{}return ({}).der;\n", pad, emit_dual_expr(v)));
        }
        Stmt::If { cond, then_body, else_body } => {
            out.push_str(&format!("{}if ({}) {{\n", pad, emit_dual_cond(cond)));
            for s in then_body {
                emit_dual_stmt(s, out, indent + 1);
            }
            if !else_body.is_empty() {
                out.push_str(&format!("{}}} else {{\n", pad));
                for s in else_body {
                    emit_dual_stmt(s, out, indent + 1);
                }
            }
            out.push_str(&format!("{}}}\n", pad));
        }
        Stmt::For { var, start, end, inclusive, body } => {
            let cv = c_var_name(var);
            let cmp = if *inclusive { "<=" } else { "<" };
            out.push_str(&format!(
                "{}for (int64_t __fi_{} = (int64_t)({}).val; __fi_{} {} (int64_t)({}).val; __fi_{}++) {{\n",
                pad,
                cv,
                emit_dual_expr(start),
                cv,
                cmp,
                emit_dual_expr(end),
                cv
            ));
            out.push_str(&format!("{}    __ail_dual __d_{} = __d_const((double)__fi_{}); (void)__d_{};\n", pad, cv, cv, cv));
            for s in body {
                emit_dual_stmt(s, out, indent + 1);
            }
            out.push_str(&format!("{}}}\n", pad));
        }
        _ => {}
    }
}
