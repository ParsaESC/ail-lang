//! AIL playground check engine: the real ailc frontend (lexer, parser,
//! symbol/arity, typeck, borrow) compiled to WebAssembly.
//!
//! ABI (no wasm-bindgen, zero external crates):
//!   ail_alloc(len) -> ptr          allocate input buffer
//!   ail_free(ptr, len)             free a buffer from ail_alloc/ail_check
//!   ail_check(ptr, len) -> u64     packed (out_ptr << 32) | out_len,
//!                                  UTF-8 JSON diagnostics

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

#[no_mangle]
pub extern "C" fn ail_check(ptr: *const u8, len: usize) -> u64 {
    let source = if ptr.is_null() || len == 0 {
        String::new()
    } else {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr, len) }).into_owned()
    };
    let json = check_source(&source).into_bytes();
    let out_len = json.len();
    let out_ptr = ail_alloc(out_len);
    unsafe { std::ptr::copy_nonoverlapping(json.as_ptr(), out_ptr, out_len) };
    ((out_ptr as u64) << 32) | (out_len as u64)
}
