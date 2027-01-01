//! AIL playground check engine: the real ailc frontend (lexer, parser,
//! symbol/arity, typeck, borrow) compiled to WebAssembly.
//!
//! ABI (no wasm-bindgen, zero external crates):
//!   ail_alloc(len) -> ptr          allocate input buffer
//!   ail_free(ptr, len)             free a buffer from ail_alloc/ail_check
//!   ail_check(ptr, len) -> u64     packed (out_ptr << 32) | out_len,
//!                                  UTF-8 JSON diagnostics
//!   ail_check_wasi(ptr, len) -> u64  same packing; JSON with the real
//!                                  wasm32-wasi E0603 capability
//!                                  validation (ailc-codegen) plus the
//!                                  effects->capability mapping. This
//!                                  checks edited code for the WASI
//!                                  target; it does not execute it.

use ailc_parser::Diag;

fn esc(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
}

fn diag_json(d: &Diag, out: &mut String) {
    out.push_str("{\"code\":\"");
    out.push_str(d.code);
    out.push_str(&format!("\",\"line\":{},\"col\":{},\"msg\":\"", d.line, d.col));
    esc(&d.msg, out);
    out.push_str("\",\"fix\":\"");
    esc(&d.fix, out);
    out.push_str("\"}");
}

/// Run the same frontend checks as `ailc-rs check` on a single source
/// string (no imports/filesystem in the browser) and return compact JSON.
pub fn check_source(source: &str) -> String {
    let mut diags: Vec<Diag> = Vec::new();
    let mut warnings: Vec<Diag> = Vec::new();
    let mut token_count = 0usize;
    match ailc_lexer::tokenize(source) {
        Err(e) => diags.push(Diag {
            code: "E0001",
            line: 1,
            col: 1,
            msg: e,
            fix: "Fix invalid token or escape sequence".to_string(),
        }),
        Ok(tokens) => match ailc_parser::parse(&tokens) {
            Err(e) => diags.push(Diag {
                code: "E0002",
                line: 1,
                col: 1,
                msg: e,
                fix: "Fix syntax error".to_string(),
            }),
            Ok(prog) => {
                token_count = prog.token_count;
                warnings = ailc_parser::concurrency_warnings(&prog);
                diags = ailc_parser::check_symbols_and_arity(&prog);
                for d in ailc_typeck::check_program(&prog).diags {
                    if !diags.iter().any(|x| x.code == d.code && x.line == d.line && x.col == d.col) {
                        diags.push(d);
                    }
                }
                for d in ailc_borrow::check_borrows(&prog) {
                    if !diags.iter().any(|x| x.code == d.code && x.line == d.line && x.col == d.col) {
                        diags.push(d);
                    }
                }
            }
        },
    }
    let mut out = String::from("{\"ok\":");
    out.push_str(if diags.is_empty() { "true" } else { "false" });
    out.push_str(&format!(",\"tokens\":{},\"diagnostics\":[", token_count));
    for (i, d) in diags.iter().enumerate() {
        if i > 0 { out.push(','); }
        diag_json(d, &mut out);
    }
    out.push_str("],\"warnings\":[");
    for (i, d) in warnings.iter().enumerate() {
        if i > 0 { out.push(','); }
        diag_json(d, &mut out);
    }
    out.push_str("]}");
    out
}

#[no_mangle]
pub extern "C" fn ail_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len.max(1));
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[no_mangle]
pub extern "C" fn ail_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len > 0 {
        unsafe { drop(Vec::from_raw_parts(ptr, 0, len)); }
    }
}

/// std modules denied on wasm32-wasi (docs/wasi.md / stdlib/README.md).
/// The playground is single-file and does not resolve imports, so an
/// import of one of these is reported here directly; the CLI denies
/// them via the merged program's fns with the same E0603 code.
const WASI_DENIED_STD: &[(&str, &str)] = &[
    ("net", "@net: preview1 has no sockets"),
    ("process", "proc_run/proc_exec cannot spawn processes (proc_exit builtin is supported)"),
    ("env", "module wraps env_cwd (env_args/env_get/env_has builtins are supported)"),
    ("math", "sigmoid uses exp; there is no libm"),
    ("alloc", "arena/slab allocation is not supported"),
    ("sync", "mutex/channel types are not supported"),
    ("tensor", "Tensor type is not supported"),
    ("autodiff", "Tape/@diff autodiff is not supported"),
    ("nn", "depends on tensor/autodiff"),
    ("interop", "extern \"C\" is not supported"),
];
const WASI_SUPPORTED_STD: &[&str] = &[
    "core", "io", "collections", "encoding", "json", "rand", "serde",
    "test", "bench", "time", "async", "fs",
];

/// Check `source` against the wasm32-wasi capability rules using the
/// exact validation the CLI runs at codegen time
/// (`ailc_codegen::check_wasi_supported_diags`). Returns JSON:
/// {ok, target, diagnostics, capabilities, notes}. Checking only --
/// edited code is never executed in the playground.
pub fn check_wasi_source(source: &str) -> String {
    let mut diags: Vec<Diag> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut declared: Vec<String> = Vec::new();
    match ailc_lexer::tokenize(source) {
        Err(e) => diags.push(Diag { code: "E0001", line: 1, col: 1, msg: e,
            fix: "Fix invalid token or escape sequence".to_string() }),
        Ok(tokens) => match ailc_parser::parse(&tokens) {
            Err(e) => diags.push(Diag { code: "E0002", line: 1, col: 1, msg: e,
                fix: "Fix syntax error".to_string() }),
            Ok(prog) => {
                for d in ailc_codegen::check_wasi_supported_diags(&prog) {
                    diags.push(Diag { code: d.code, line: d.line, col: d.col,
                                      msg: d.msg, fix: d.fix });
                }
                for f in prog.functions.iter()
                    .chain(prog.impls.iter().flat_map(|i| i.methods.iter()))
                    .chain(prog.traits.iter().flat_map(|t| t.methods.iter()))
                {
                    if f.effects.is_empty() {
                        if !declared.iter().any(|e| e == "(pure)") {
                            declared.push("(pure)".to_string());
                        }
                    }
                    for e in &f.effects {
                        let name = format!("@{}", e);
                        if !declared.contains(&name) { declared.push(name); }
                    }
                }
                for u in &prog.uses {
                    if u.path.len() == 2 && u.path[0] == "std" {
                        let m = u.path[1].as_str();
                        if let Some((_, why)) = WASI_DENIED_STD.iter().find(|(n, _)| *n == m) {
                            diags.push(Diag { code: "E0603", line: 1, col: 1,
                                msg: format!("import `std::{}` is not supported on target wasm32-wasi ({})", m, why),
                                fix: "remove the import, or build for native".to_string() });
                        } else if WASI_SUPPORTED_STD.contains(&m) {
                            notes.push(format!(
                                "use std::{}: module is supported on wasm32-wasi, but imports are not resolved in this single-file playground, so its fns are not checked here (the CLI checks the merged program)", m));
                        } else {
                            notes.push(format!(
                                "use std::{}: unknown std module; imports are not resolved in this single-file playground", m));
                        }
                    } else {
                        notes.push(format!(
                            "use {}: imports are not resolved in this single-file playground",
                            u.path.join("::")));
                    }
                }
            }
        },
    }
    let mut out = String::from("{\"ok\":");
    out.push_str(if diags.is_empty() { "true" } else { "false" });
    out.push_str(",\"target\":\"wasm32-wasi\",\"diagnostics\":[");
    for (i, d) in diags.iter().enumerate() {
        if i > 0 { out.push(','); }
        diag_json(d, &mut out);
    }
    out.push_str("],\"capabilities\":[");
    for (i, (effect, mapping, status)) in ailc_codegen::WASI_CAPABILITY_MAP.iter().enumerate() {
        if i > 0 { out.push(','); }
        out.push_str("{\"effect\":\"");
        esc(effect, &mut out);
        out.push_str("\",\"mapping\":\"");
        esc(mapping, &mut out);
        out.push_str("\",\"status\":\"");
        esc(status, &mut out);
        out.push_str(&format!("\",\"declared\":{}}}", declared.iter().any(|e| e == effect)));
    }
    out.push_str("],\"notes\":[");
    for (i, n) in notes.iter().enumerate() {
        if i > 0 { out.push(','); }
        out.push('"');
        esc(n, &mut out);
        out.push('"');
    }
    out.push_str("]}");
    out
}

fn pack_json(json: String) -> u64 {
    let bytes = json.into_bytes();
    let out_len = bytes.len();
    let out_ptr = ail_alloc(out_len);
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_ptr, out_len) };
    ((out_ptr as u64) << 32) | (out_len as u64)
}

fn read_source(ptr: *const u8, len: usize) -> String {
    if ptr.is_null() || len == 0 {
        String::new()
    } else {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr, len) }).into_owned()
    }
}

#[no_mangle]
pub extern "C" fn ail_check(ptr: *const u8, len: usize) -> u64 {
    pack_json(check_source(&read_source(ptr, len)))
}

#[no_mangle]
pub extern "C" fn ail_check_wasi(ptr: *const u8, len: usize) -> u64 {
    pack_json(check_wasi_source(&read_source(ptr, len)))
}
