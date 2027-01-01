//! AIL v4.13.0 Zero-Dependency Built-in Stdio Language Server (`ailc-lsp`).
//! Compiles directly via `rustc` in `ailc-rs/build.sh` with zero external crates.
//!
//! Protocol: LSP 3.17 over `Content-Length: <n>\r\n\r\n` stdio framing.
//! Reuses the bounded JSON parser (`MAX_JSON_DEPTH = 64`) from `ailc-mcp`.
//! Stdout hygiene: ONLY valid Content-Length framed JSON-RPC 2.0 messages are written to stdout.

extern crate ailc_borrow;
extern crate ailc_hir;
extern crate ailc_lexer;
extern crate ailc_mcp;
extern crate ailc_parser;
extern crate ailc_tools;
extern crate ailc_typeck;

use ailc_mcp::{esc_json, jsonrpc_err, jsonrpc_ok, parse_json, JsonVal};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};

const SERVER_NAME: &str = "ailc-rs";
const SERVER_VERSION: &str = "2.0.1";

// ── URI <-> Path Conversion ─────────────────────────────────────────────

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // Simple percent-decoding for spaces and common escapes
    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    decoded.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    let s = String::from_utf8(decoded).ok()?;
    // Handle Windows drive-letter URIs like file:///C:/foo/bar.ail -> C:/foo/bar.ail
    #[cfg(windows)]
    let s = {
        let bytes = s.as_bytes();
        if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
            s[1..].to_string()
        } else {
            s
        }
    };
    Some(PathBuf::from(s))
}

fn path_to_uri(path: &Path) -> String {
    let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy();
    let mut out = String::from("file://");
    for ch in s.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '\\' => out.push('/'),
            _ => out.push(ch),
        }
    }
    out
}

fn unique_tmp_ail() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    env::temp_dir().join(format!("ailc_lsp_{}_{}.ail", process::id(), nanos))
}

// ── LSP Framing (Content-Length) ────────────────────────────────────────

fn read_lsp_message<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None); // EOF
        }
        let trimmed = line.trim_end_matches(|c| c == '\r' || c == '\n');
        if trimmed.is_empty() {
            if content_length.is_some() {
                break;
            }
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("Content-Length") {
                if let Ok(len) = v.trim().parse::<usize>() {
                    content_length = Some(len);
                }
            }
        }
    }
    let len = match content_length {
        Some(l) if l <= 16 * 1024 * 1024 => l,
        Some(_) => return Err(io::Error::new(io::ErrorKind::InvalidData, "LSP Content-Length exceeds 16 MiB cap")),
        None => return Ok(None),
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let body = String::from_utf8_lossy(&buf).into_owned();
    Ok(Some(body))
}

fn write_lsp_message<W: Write>(writer: &mut W, body: &str) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()
}

fn jsonrpc_notification(method: &str, params_json: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"{}\",\"params\":{}}}",
        esc_json(method),
        params_json
    )
}

// ── UTF-16 position conversion ──────────────────────────────────────────
//
// LSP positions are UTF-16 code units (LSP 3.17 default; this server does
// not negotiate utf-8). AIL lexer/parser spans are 1-based UTF-8 *byte*
// columns. Every position crossing the protocol boundary converts here:
// Persian/Arabic chars are 2 bytes / 1 UTF-16 unit, astral chars (emoji)
// are 4 bytes / 2 units (surrogate pair) — byte or char columns would
// both be wrong for one of those.

fn utf16_len(s: &str) -> usize {
    s.chars().map(|c| c.len_utf16()).sum()
}

/// Byte offset (0-based) within `line` -> UTF-16 column (0-based).
/// Offsets inside a multi-byte char snap to that char's start.
fn byte_to_utf16_col(line: &str, byte_col0: usize) -> usize {
    let mut units = 0usize;
    for (i, c) in line.char_indices() {
        if i >= byte_col0 {
            break;
        }
        if i + c.len_utf8() > byte_col0 {
            break; // inside this char: snap to its start
        }
        units += c.len_utf16();
    }
    units
}

/// UTF-16 column (0-based) within `line` -> byte offset (0-based).
/// Columns inside a surrogate pair snap to that char's start; columns
/// past the line end clamp to the line length.
fn utf16_to_byte_col(line: &str, utf16_col0: usize) -> usize {
    let mut units = 0usize;
    for (i, c) in line.char_indices() {
        if units >= utf16_col0 {
            return i;
        }
        if units + c.len_utf16() > utf16_col0 {
            return i; // inside surrogate pair
        }
        units += c.len_utf16();
    }
    line.len()
}

/// UTF-16 column -> char index within `line` (for char-vector logic).
fn utf16_to_char_idx(line: &str, utf16_col0: usize) -> usize {
    let byte = utf16_to_byte_col(line, utf16_col0);
    line[..byte].chars().count()
}

/// LSP range JSON from 1-based byte columns on `line0` of `text`.
fn lsp_range_utf16(text: &str, line0: usize, byte_start0: usize, byte_end0: usize) -> String {
    let line = text.lines().nth(line0).unwrap_or("");
    format!(
        "{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}",
        line0,
        byte_to_utf16_col(line, byte_start0),
        line0,
        byte_to_utf16_col(line, byte_end0)
    )
}

// ── Document Analysis & Diagnostics ─────────────────────────────────────

struct AnalysisResult {
    diags: Vec<ailc_parser::Diag>,
    hir: Option<ailc_hir::HirProgram>,
}

fn analyze_buffer(uri: &str, text: &str) -> AnalysisResult {
    let tmp = unique_tmp_ail();
    if fs::write(&tmp, text).is_err() {
        return AnalysisResult {
            diags: Vec::new(),
            hir: None,
        };
    }

    let mut search_paths = Vec::new();
    if let Some(doc_path) = uri_to_path(uri) {
        if let Some(parent) = doc_path.parent() {
            search_paths.push(parent.to_path_buf());
        }
    }
    let opts = ailc_hir::HirLoadOptions {
        search_paths,
        stdlib_dir: None,
        repo_root: None,
    };

    let mut diags: Vec<ailc_parser::Diag> = Vec::new();
    let hir = match ailc_hir::load_and_lower(&tmp, &opts) {
        Ok(h) => {
            for d in ailc_parser::check_symbols_and_arity(&h.merged) {
                push_unique_diag(&mut diags, d);
            }
            for d in ailc_typeck::check_program(&h.merged).diags {
                push_unique_diag(&mut diags, d);
            }
            for d in ailc_borrow::check_borrows(&h.merged) {
                push_unique_diag(&mut diags, d);
            }
            // Surface warnings, not just errors: honesty warnings
            // (W0602 async-not-lowered) and lint warnings (W0001-W0004).
            for d in ailc_parser::concurrency_warnings(&h.merged) {
                push_unique_diag(&mut diags, d);
            }
            if let Ok(lints) = ailc_tools::lint_source(text) {
                for d in lints {
                    push_unique_diag(&mut diags, d);
                }
            }
            Some(h)
        }
        Err(ds) => {
            for d in ds {
                push_unique_diag(&mut diags, d);
            }
            None
        }
    };

    let _ = fs::remove_file(&tmp);
    AnalysisResult { diags, hir }
}

fn push_unique_diag(diags: &mut Vec<ailc_parser::Diag>, d: ailc_parser::Diag) {
    if !diags
        .iter()
        .any(|x| x.code == d.code && x.line == d.line && x.col == d.col)
    {
        diags.push(d);
    }
}

fn build_publish_diagnostics_json(uri: &str, text: &str, diags: &[ailc_parser::Diag]) -> String {
    let items: Vec<String> = diags
        .iter()
        .map(|d| {
            let line0 = d.line.saturating_sub(1);
            // Byte columns -> UTF-16; E0202 refined to the named ident.
            let (start_col, end_col) = ailc_tools::diag_span_refined(d, Some(text));
            let range = lsp_range_utf16(text, line0, start_col - 1, end_col - 1);
            let severity = if d.code.starts_with('W') { 2 } else { 1 };
            let full_msg = if d.fix.is_empty() {
                d.msg.clone()
            } else {
                format!("{} (fix: {})", d.msg, d.fix)
            };
            format!(
                "{{\"range\":{},\"severity\":{},\"code\":\"{}\",\"source\":\"ailc-rs\",\"message\":\"{}\"}}",
                range,
                severity,
                esc_json(&d.code),
                esc_json(&full_msg)
            )
        })
        .collect();
    format!(
        "{{\"uri\":\"{}\",\"diagnostics\":[{}]}}",
        esc_json(uri),
        items.join(",")
    )
}

// ── Identifier & Declaration Span Helpers ───────────────────────────────

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn word_at_position(text: &str, line0: usize, utf16_col0: usize) -> Option<String> {
    let line = text.lines().nth(line0)?;
    let char0 = utf16_to_char_idx(line, utf16_col0);
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let mut idx = char0.min(chars.len().saturating_sub(1));
    if !is_ident_char(chars[idx]) {
        if idx > 0 && is_ident_char(chars[idx - 1]) {
            idx -= 1;
        } else {
            return None;
        }
    }
    let mut start = idx;
    while start > 0 && is_ident_char(chars[start - 1]) {
        start -= 1;
    }
    let mut end = idx + 1;
    while end < chars.len() && is_ident_char(chars[end]) {
        end += 1;
    }
    Some(chars[start..end].iter().collect())
}

fn find_decl_span_in_text(text: &str, keyword: &str, name: &str) -> (usize, usize, usize) {
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            continue;
        }
        // Match `<kw> <name>` (optionally preceded by `pub `, `async `, `@...`)
        if let Some(kw_pos) = line.find(keyword) {
            let after_kw = &line[kw_pos + keyword.len()..];
            let ws_len = after_kw.len() - after_kw.trim_start().len();
            if ws_len == 0 {
                continue;
            }
            let rest = &after_kw[ws_len..];
            if rest.starts_with(name) {
                let next_ch = rest[name.len()..].chars().next();
                if next_ch.map(|c| !is_ident_char(c)).unwrap_or(true) {
                    let col = kw_pos + keyword.len() + ws_len;
                    return (idx, col, col + name.len());
                }
            }
        }
    }
    (0, 0, name.len())
}

fn format_fn_sig(f: &ailc_parser::FnDecl) -> String {
    let ps: Vec<String> = f
        .param_types
        .iter()
        .map(|(n, ty)| {
            if ty.is_empty() {
                n.clone()
            } else {
                format!("{}: {}", n, ty)
            }
        })
        .collect();
    let eff = if f.effects.is_empty() {
        String::new()
    } else {
        format!(
            "{} ",
            f.effects
                .iter()
                .map(|e| format!("@{}", e))
                .collect::<Vec<_>>()
                .join(" ")
        )
    };
    let prefix = if f.is_pub {
        format!("{}pub fn", eff)
    } else {
        format!("{}fn", eff)
    };
    if f.return_type.is_empty() || f.return_type == "void" {
        format!("{} {}({})", prefix, f.name, ps.join(", "))
    } else {
        format!("{} {}({}) -> {}", prefix, f.name, ps.join(", "), f.return_type)
    }
}

fn format_struct_sig(s: &ailc_parser::StructDecl) -> String {
    let fs: Vec<String> = s
        .fields
        .iter()
        .map(|(n, ty)| format!("{}: {}", n, ty))
        .collect();
    format!("struct {} {{ {} }}", s.name, fs.join(", "))
}

fn format_enum_sig(e: &ailc_parser::EnumDecl) -> String {
    let vs: Vec<String> = e
        .variants
        .iter()
        .map(|v| {
            if v.payload_types.is_empty() {
                v.name.clone()
            } else {
                format!("{}({})", v.name, v.payload_types.join(", "))
            }
        })
        .collect();
    format!("enum {} {{ {} }}", e.name, vs.join(", "))
}

/// Range from 0-based *byte* columns in `text`, emitted as UTF-16.
fn lsp_range_json(text: &str, line0: usize, byte_start0: usize, byte_end0: usize) -> String {
    lsp_range_utf16(text, line0, byte_start0, byte_end0)
}

// ── Feature Handlers ────────────────────────────────────────────────────

fn handle_document_symbol(text: &str) -> String {
    let toks = match ailc_lexer::tokenize(text) {
        Ok(t) => t,
        Err(_) => return "[]".to_string(),
    };
    let prog = match ailc_parser::parse(&toks) {
        Ok(p) => p,
        Err(_) => return "[]".to_string(),
    };
    let mut syms = Vec::new();
    // LSP SymbolKind: Struct=23, Enum=10, Interface(Trait)=11, Constant=14, Function=12, Method=6
    for s in &prog.structs {
        let (l, c0, c1) = find_decl_span_in_text(text, "struct", &s.name);
        let r = lsp_range_json(text, l, c0, c1);
        syms.push(format!(
            "{{\"name\":\"{}\",\"detail\":\"{}\",\"kind\":23,\"range\":{},\"selectionRange\":{}}}",
            esc_json(&s.name),
            esc_json(&format_struct_sig(s)),
            r,
            r
        ));
    }
    for e in &prog.enums {
        let (l, c0, c1) = find_decl_span_in_text(text, "enum", &e.name);
        let r = lsp_range_json(text, l, c0, c1);
        syms.push(format!(
            "{{\"name\":\"{}\",\"detail\":\"{}\",\"kind\":10,\"range\":{},\"selectionRange\":{}}}",
            esc_json(&e.name),
            esc_json(&format_enum_sig(e)),
            r,
            r
        ));
    }
    for t in &prog.traits {
        let (l, c0, c1) = find_decl_span_in_text(text, "trait", &t.name);
        let r = lsp_range_json(text, l, c0, c1);
        syms.push(format!(
            "{{\"name\":\"{}\",\"detail\":\"trait {}\",\"kind\":11,\"range\":{},\"selectionRange\":{}}}",
            esc_json(&t.name),
            esc_json(&t.name),
            r,
            r
        ));
    }
    for c in &prog.consts {
        let (l, c0, c1) = find_decl_span_in_text(text, "const", &c.name);
        let r = lsp_range_json(text, l, c0, c1);
        syms.push(format!(
            "{{\"name\":\"{}\",\"detail\":\"const {}: {}\",\"kind\":14,\"range\":{},\"selectionRange\":{}}}",
            esc_json(&c.name),
            esc_json(&c.name),
            esc_json(&c.ty),
            r,
            r
        ));
    }
    for f in &prog.functions {
        let (l, c0, c1) = if f.line > 0 {
            let line0 = f.line - 1;
            let col0 = text
                .lines()
                .nth(line0)
                .and_then(|ln| ln.find(&f.name))
                .unwrap_or(f.col.saturating_sub(1));
            (line0, col0, col0 + f.name.len())
        } else {
            find_decl_span_in_text(text, "fn", &f.name)
        };
        let r = lsp_range_json(text, l, c0, c1);
        syms.push(format!(
            "{{\"name\":\"{}\",\"detail\":\"{}\",\"kind\":12,\"range\":{},\"selectionRange\":{}}}",
            esc_json(&f.name),
            esc_json(&format_fn_sig(f)),
            r,
            r
        ));
    }
    for imp in &prog.impls {
        for m in &imp.methods {
            let (l, c0, c1) = if m.line > 0 {
                let line0 = m.line - 1;
                let col0 = text
                    .lines()
                    .nth(line0)
                    .and_then(|ln| ln.find(&m.name))
                    .unwrap_or(m.col.saturating_sub(1));
                (line0, col0, col0 + m.name.len())
            } else {
                find_decl_span_in_text(text, "fn", &m.name)
            };
            let r = lsp_range_json(text, l, c0, c1);
            syms.push(format!(
                "{{\"name\":\"{}::{}\",\"detail\":\"{}\",\"kind\":6,\"range\":{},\"selectionRange\":{}}}",
                esc_json(&imp.target),
                esc_json(&m.name),
                esc_json(&format_fn_sig(m)),
                r,
                r
            ));
        }
    }
    format!("[{}]", syms.join(","))
}

fn handle_definition(uri: &str, text: &str, line0: usize, char0: usize) -> String {
    let word = match word_at_position(text, line0, char0) {
        Some(w) => w,
        None => return "null".to_string(),
    };

    // 1. Check current document AST first
    if let Ok(toks) = ailc_lexer::tokenize(text) {
        if let Ok(prog) = ailc_parser::parse(&toks) {
            if let Some(f) = prog.functions.iter().find(|f| f.name == word) {
                let (l, c0, c1) = if f.line > 0 {
                    let l0 = f.line - 1;
                    let col0 = text
                        .lines()
                        .nth(l0)
                        .and_then(|ln| ln.find(&f.name))
                        .unwrap_or(0);
                    (l0, col0, col0 + f.name.len())
                } else {
                    find_decl_span_in_text(text, "fn", &f.name)
                };
                return format!(
                    "{{\"uri\":\"{}\",\"range\":{}}}",
                    esc_json(uri),
                    lsp_range_json(text, l, c0, c1)
                );
            }
            if prog.structs.iter().any(|s| s.name == word) {
                let (l, c0, c1) = find_decl_span_in_text(text, "struct", &word);
                return format!(
                    "{{\"uri\":\"{}\",\"range\":{}}}",
                    esc_json(uri),
                    lsp_range_json(text, l, c0, c1)
                );
            }
            if prog.enums.iter().any(|e| e.name == word) {
                let (l, c0, c1) = find_decl_span_in_text(text, "enum", &word);
                return format!(
                    "{{\"uri\":\"{}\",\"range\":{}}}",
                    esc_json(uri),
                    lsp_range_json(text, l, c0, c1)
                );
            }
            if prog.traits.iter().any(|t| t.name == word) {
                let (l, c0, c1) = find_decl_span_in_text(text, "trait", &word);
                return format!(
                    "{{\"uri\":\"{}\",\"range\":{}}}",
                    esc_json(uri),
                    lsp_range_json(text, l, c0, c1)
                );
            }
            if prog.consts.iter().any(|c| c.name == word) {
                let (l, c0, c1) = find_decl_span_in_text(text, "const", &word);
                return format!(
                    "{{\"uri\":\"{}\",\"range\":{}}}",
                    esc_json(uri),
                    lsp_range_json(text, l, c0, c1)
                );
            }
        }
    }

    // 2. Check imported modules via HIR loader
    let analysis = analyze_buffer(uri, text);
    if let Some(hir) = analysis.hir {
        // Check imported functions/structs/enums/traits/consts across non-root modules
        let target_mod: Option<(&str, &str)> = hir
            .functions
            .iter()
            .find(|f| f.name == word)
            .map(|f| (f.module.as_str(), "fn"))
            .or_else(|| {
                hir.structs
                    .iter()
                    .find(|s| s.name == word)
                    .map(|s| (s.module.as_str(), "struct"))
            })
            .or_else(|| {
                hir.enums
                    .iter()
                    .find(|e| !e.is_prelude && e.name == word)
                    .map(|e| (e.module.as_str(), "enum"))
            })
            .or_else(|| {
                hir.traits
                    .iter()
                    .find(|t| t.name == word)
                    .map(|t| (t.module.as_str(), "trait"))
            })
            .or_else(|| {
                hir.consts
                    .iter()
                    .find(|c| c.name == word)
                    .map(|c| (c.module.as_str(), "const"))
            });

        if let Some((mod_path, kw)) = target_mod {
            let p = Path::new(mod_path);
            if let Ok(mod_src) = fs::read_to_string(p) {
                let (l, c0, c1) = find_decl_span_in_text(&mod_src, kw, &word);
                let target_uri = path_to_uri(p);
                return format!(
                    "{{\"uri\":\"{}\",\"range\":{}}}",
                    esc_json(&target_uri),
                    lsp_range_json(&mod_src, l, c0, c1)
                );
            }
        }
    }

    "null".to_string()
}

fn find_local_var_hover(stmts: &[ailc_parser::Stmt], word: &str) -> Option<String> {
    for st in stmts {
        match st {
            ailc_parser::Stmt::Let {
                name, is_mut, ty, ..
            } if name == word => {
                let m = if *is_mut { "mut " } else { "" };
                let t = ty.as_deref().unwrap_or("<inferred>");
                return Some(format!("let {}{}: {}", m, name, t));
            }
            ailc_parser::Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if let Some(h) = find_local_var_hover(then_body, word) {
                    return Some(h);
                }
                if let Some(h) = find_local_var_hover(else_body, word) {
                    return Some(h);
                }
            }
            ailc_parser::Stmt::While { body, .. }
            | ailc_parser::Stmt::For { body, .. }
            | ailc_parser::Stmt::ForEach { body, .. }
            | ailc_parser::Stmt::Loop { body }
            | ailc_parser::Stmt::Spawn { body } => {
                if let Some(h) = find_local_var_hover(body, word) {
                    return Some(h);
                }
            }
            _ => {}
        }
    }
    None
}

fn handle_hover(uri: &str, text: &str, line0: usize, char0: usize) -> String {
    let word = match word_at_position(text, line0, char0) {
        Some(w) => w,
        None => return "null".to_string(),
    };

    let mut sig: Option<String> = None;

    if let Ok(toks) = ailc_lexer::tokenize(text) {
        if let Ok(prog) = ailc_parser::parse(&toks) {
            if let Some(f) = prog.functions.iter().find(|f| f.name == word) {
                sig = Some(format_fn_sig(f));
            } else if let Some(s) = prog.structs.iter().find(|s| s.name == word) {
                sig = Some(format_struct_sig(s));
            } else if let Some(e) = prog.enums.iter().find(|e| e.name == word) {
                sig = Some(format_enum_sig(e));
            } else if let Some(t) = prog.traits.iter().find(|t| t.name == word) {
                sig = Some(format!(
                    "trait {} {{ {} }}",
                    t.name,
                    t.method_names.join(", ")
                ));
            } else if let Some(c) = prog.consts.iter().find(|c| c.name == word) {
                sig = Some(format!("const {}: {}", c.name, c.ty));
            } else {
                // Check function parameters and local let bindings
                for f in &prog.functions {
                    if let Some((pn, pty)) = f.param_types.iter().find(|(n, _)| n == &word) {
                        sig = Some(format!("(parameter) {}: {}", pn, pty));
                        break;
                    }
                    if let Some(local) = find_local_var_hover(&f.body, &word) {
                        sig = Some(local);
                        break;
                    }
                }
            }
        }
    }

    // Fallback to imported HIR symbols
    if sig.is_none() {
        let analysis = analyze_buffer(uri, text);
        if let Some(hir) = analysis.hir {
            if let Some(f) = hir.functions.iter().find(|f| f.name == word) {
                let ps: Vec<String> = f
                    .params
                    .iter()
                    .map(|(n, ty)| format!("{}: {}", n, ty))
                    .collect();
                sig = Some(format!(
                    "fn {}({}) -> {}",
                    f.name,
                    ps.join(", "),
                    f.return_type
                ));
            } else if let Some(s) = hir.structs.iter().find(|s| s.name == word) {
                let fs: Vec<String> = s
                    .fields
                    .iter()
                    .map(|(n, ty)| format!("{}: {}", n, ty))
                    .collect();
                sig = Some(format!("struct {} {{ {} }}", s.name, fs.join(", ")));
            } else if let Some(c) = hir.consts.iter().find(|c| c.name == word) {
                sig = Some(format!("const {}: {}", c.name, c.ty));
            }
        }
    }

    match sig {
        Some(s) => {
            let md = format!("```ail\n{}\n```", s);
            format!(
                "{{\"contents\":{{\"kind\":\"markdown\",\"value\":\"{}\"}}}}",
                esc_json(&md)
            )
        }
        None => "null".to_string(),
    }
}

fn handle_code_action(uri: &str, text: &str) -> String {
    let outcome = ailc_borrow::fix_source(text);
    if !outcome.changed {
        return "[]".to_string();
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let end_line = lines.len().saturating_sub(1);
    let end_char = lines.last().map(|l| utf16_len(l)).unwrap_or(0);
    let title = if let Some(first) = outcome.fixes_applied.first() {
        if outcome.fixes_applied.len() == 1 {
            format!("AIL Quick-Fix ({}): {}", first.code, first.action)
        } else {
            format!(
                "AIL Quick-Fix ({} fixes: {}, ...)",
                outcome.fixes_applied.len(),
                first.action
            )
        }
    } else {
        "AIL Quick-Fix: apply deterministic repairs".to_string()
    };

    format!(
        "[{{\"title\":\"{}\",\"kind\":\"quickfix\",\"isPreferred\":true,\"edit\":{{\"changes\":{{\"{}\":[{{\"range\":{{\"start\":{{\"line\":0,\"character\":0}},\"end\":{{\"line\":{},\"character\":{}}}}},\"newText\":\"{}\"}}]}}}}}}]",
        esc_json(&title),
        esc_json(uri),
        end_line,
        end_char,
        esc_json(&outcome.fixed_source)
    )
}


// ── Completion / references / rename / semantic tokens (Phase 3 slice 5) ──

const KEYWORDS: &[&str] = &[
    "fn", "let", "mut", "struct", "impl", "enum", "use", "pub", "extern", "return", "if",
    "else", "while", "for", "in", "break", "continue", "true", "false", "async", "await",
    "spawn", "as", "const", "trait", "match", "loop", "dyn",
];
const TYPE_NAMES: &[&str] = &[
    "i64", "i32", "i16", "i8", "u64", "u32", "u16", "u8", "usize", "isize", "f64", "f32", "bool", "str", "void", "String", "VecI64",
    "VecF64", "VecStr", "MapI64", "Vec", "HashMap", "Option", "Result", "Tensor", "Arena",
];
const ATTR_NAMES: &[&str] = &[
    "fs", "net", "proc", "env", "unsafe", "pre", "post", "diff", "test", "prop", "bench",
    "derive",
];
const COLLECTION_METHODS: &[&str] = &[
    "len", "is_empty", "push", "pop", "get", "set", "clear", "clone", "contains", "sort",
    "map", "filter", "fold", "enumerate", "zip", "take", "skip", "sum", "min", "max",
    "insert", "has", "del", "keys", "as_str", "push_str",
];

fn completion_item(label: &str, kind: u32, detail: &str) -> String {
    format!(
        "{{\"label\":\"{}\",\"kind\":{},\"detail\":\"{}\"}}",
        esc_json(label),
        kind,
        esc_json(detail)
    )
}

/// Completion: after `@` attributes, after `.` methods, otherwise keywords,
/// types, in-scope symbols (decls + params/locals), and builtins/stdlib.
/// Filtered by the identifier prefix before the cursor.
fn handle_completion(text: &str, line0: usize, utf16_col0: usize) -> String {
    let line = text.lines().nth(line0).unwrap_or("");
    let chars: Vec<char> = line.chars().collect();
    let cur = utf16_to_char_idx(line, utf16_col0).min(chars.len());
    let mut start = cur;
    while start > 0 && is_ident_char(chars[start - 1]) {
        start -= 1;
    }
    let prefix: String = chars[start..cur].iter().collect();
    let before = if start > 0 { Some(chars[start - 1]) } else { None };
    let mut items: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push = |label: &str, kind: u32, detail: &str, items: &mut Vec<String>| {
        if label.starts_with(&prefix) && seen.insert(label.to_string()) {
            items.push(completion_item(label, kind, detail));
        }
    };

    let prog = ailc_lexer::tokenize(text)
        .ok()
        .and_then(|t| ailc_parser::parse(&t).ok());

    if before == Some('@') {
        for a in ATTR_NAMES {
            push(a, 14, "attribute", &mut items);
        }
        return format!("[{}]", items.join(","));
    }
    if before == Some('.') {
        if let Some(prog) = &prog {
            for imp in &prog.impls {
                for m in &imp.methods {
                    push(&m.name, 2, &format_fn_sig(m), &mut items);
                }
            }
            for t in &prog.traits {
                for m in &t.methods {
                    push(&m.name, 2, &format_fn_sig(m), &mut items);
                }
            }
            for st in &prog.structs {
                for (fname, fty) in &st.fields {
                    push(fname, 5, fty, &mut items);
                }
            }
        }
        for m in COLLECTION_METHODS {
            push(m, 2, "method", &mut items);
        }
        return format!("[{}]", items.join(","));
    }

    for kw in KEYWORDS {
        push(kw, 14, "keyword", &mut items);
    }
    for ty in TYPE_NAMES {
        push(ty, 7, "type", &mut items);
    }
    if let Some(prog) = &prog {
        for f in prog.functions.iter().chain(prog.extern_fns.iter()) {
            push(&f.name, 3, &format_fn_sig(f), &mut items);
            for (pn, pty) in &f.param_types {
                if pn != "self" {
                    push(pn, 6, pty, &mut items);
                }
            }
        }
        for st in &prog.structs {
            push(&st.name, 22, &format_struct_sig(st), &mut items);
        }
        for e in &prog.enums {
            push(&e.name, 13, &format_enum_sig(e), &mut items);
            for v in &e.variants {
                push(&v.name, 20, &e.name, &mut items);
            }
        }
        for t in &prog.traits {
            push(&t.name, 8, "trait", &mut items);
        }
        for c in &prog.consts {
            push(&c.name, 21, &c.ty, &mut items);
        }
        // Locals: let bindings anywhere in the file (approximation).
        fn collect_lets(stmts: &[ailc_parser::Stmt], out: &mut Vec<String>) {
            for st in stmts {
                match st {
                    ailc_parser::Stmt::Let { name, .. } => out.push(name.clone()),
                    ailc_parser::Stmt::If { then_body, else_body, .. } => {
                        collect_lets(then_body, out);
                        collect_lets(else_body, out);
                    }
                    ailc_parser::Stmt::While { body, .. }
                    | ailc_parser::Stmt::For { body, .. }
                    | ailc_parser::Stmt::ForEach { body, .. }
                    | ailc_parser::Stmt::Loop { body }
                    | ailc_parser::Stmt::Spawn { body } => collect_lets(body, out),
                    _ => {}
                }
            }
        }
        let mut lets = Vec::new();
        for f in &prog.functions {
            collect_lets(&f.body, &mut lets);
        }
        for imp in &prog.impls {
            for m in &imp.methods {
                collect_lets(&m.body, &mut lets);
            }
        }
        for name in &lets {
            push(name, 6, "local", &mut items);
        }
    }
    for name in ailc_parser::builtin_names() {
        if name.contains("::") {
            continue;
        }
        let detail = match ailc_parser::builtin_effect(&name) {
            Some(eff) => format!("builtin @{}", eff),
            None => "builtin".to_string(),
        };
        push(&name, 3, &detail, &mut items);
    }
    format!("[{}]", items.join(","))
}

/// All identifier occurrences of the word at position (token-based, so
/// strings/comments are excluded by the lexer).
fn handle_references(uri: &str, text: &str, line0: usize, char0: usize) -> String {
    let word = match word_at_position(text, line0, char0) {
        Some(w) => w,
        None => return "[]".to_string(),
    };
    let toks = match ailc_lexer::tokenize(text) {
        Ok(t) => t,
        Err(_) => return "[]".to_string(),
    };
    let locs: Vec<String> = toks
        .iter()
        .filter(|t| t.kind == "IDENT" && t.value == word)
        .map(|t| {
            format!(
                "{{\"uri\":\"{}\",\"range\":{}}}",
                esc_json(uri),
                lsp_range_json(
                    text,
                    t.span.line.saturating_sub(1),
                    t.span.col.saturating_sub(1),
                    t.span.col.saturating_sub(1) + word.len()
                )
            )
        })
        .collect();
    format!("[{}]", locs.join(","))
}

/// Rename via the scope-aware `ailc_tools::rename_symbol` (same engine as
/// `ailc-rs refactor rename`); returns a WorkspaceEdit or null on refusal.
fn handle_rename(uri: &str, text: &str, line0: usize, char0: usize, new_name: &str) -> String {
    let word = match word_at_position(text, line0, char0) {
        Some(w) => w,
        None => return "null".to_string(),
    };
    match ailc_tools::rename_symbol(text, &word, new_name) {
        Ok(outcome) => {
            let edits: Vec<String> = outcome
                .edits
                .iter()
                .map(|(line, col)| {
                    format!(
                        "{{\"range\":{},\"newText\":\"{}\"}}",
                        lsp_range_json(
                            text,
                            line.saturating_sub(1),
                            col.saturating_sub(1),
                            col.saturating_sub(1) + word.len()
                        ),
                        esc_json(new_name)
                    )
                })
                .collect();
            format!(
                "{{\"changes\":{{\"{}\":[{}]}}}}",
                esc_json(uri),
                edits.join(",")
            )
        }
        Err(_) => "null".to_string(),
    }
}

// ── Document highlight / folding / prepareRename / selection range ────

/// textDocument/documentHighlight: every occurrence of the identifier
/// under the cursor in this document. Kind is Write (3) for a
/// declaration site (after fn/let/mut/struct/enum/trait/const) or an
/// assignment target (before =/+=/-=/*=/\/=/%=), Read (2) otherwise.
/// Like references, this is lexical: same-named locals in other scopes
/// are included (documented limitation, matches handle_references).
fn handle_document_highlight(text: &str, line0: usize, char0: usize) -> String {
    let word = match word_at_position(text, line0, char0) {
        Some(w) if !KEYWORDS.contains(&w.as_str()) => w,
        _ => return "[]".to_string(),
    };
    let toks = match ailc_lexer::tokenize(text) {
        Ok(t) => t,
        Err(_) => return "[]".to_string(),
    };
    let mut out: Vec<String> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        if t.kind != "IDENT" || t.value != word {
            continue;
        }
        let prev = if i > 0 { toks[i - 1].kind.as_str() } else { "" };
        let next = toks.get(i + 1).map(|n| n.kind.as_str()).unwrap_or("");
        let is_write = matches!(prev, "FN" | "LET" | "MUT" | "STRUCT" | "ENUM" | "TRAIT" | "CONST")
            || matches!(next, "EQ" | "PLUSEQ" | "MINUSEQ" | "STAREQ" | "SLASHEQ" | "PERCENTEQ");
        out.push(format!(
            "{{\"range\":{},\"kind\":{}}}",
            lsp_range_json(
                text,
                t.span.line.saturating_sub(1),
                t.span.col.saturating_sub(1),
                t.span.col.saturating_sub(1) + word.len()
            ),
            if is_write { 3 } else { 2 }
        ));
    }
    format!("[{}]", out.join(","))
}

/// textDocument/foldingRange: brace blocks (from the lexer, so braces
/// in strings/comments never fold) plus runs of >= 2 doc-comment
/// lines. endLine is the line before the closing brace so the brace
/// stays visible when folded; single-line blocks do not fold.
fn handle_folding_range(text: &str) -> String {
    let toks = match ailc_lexer::tokenize(text) {
        Ok(t) => t,
        Err(_) => return "[]".to_string(),
    };
    let line_utf16_len = |line0: usize| -> usize {
        text.lines().nth(line0).map(utf16_len).unwrap_or(0)
    };
    let mut out: Vec<String> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new(); // (line0, byte col0) of '{'
    let mut doc_run: Option<(usize, usize)> = None; // (first, last) line0
    let flush_doc = |run: Option<(usize, usize)>, out: &mut Vec<String>| {
        if let Some((first, last)) = run {
            if last > first {
                out.push(format!(
                    "{{\"startLine\":{},\"startCharacter\":0,\"endLine\":{},\"endCharacter\":{},\"kind\":\"comment\"}}",
                    first,
                    last,
                    line_utf16_len(last)
                ));
            }
        }
    };
    for t in &toks {
        let line0 = t.span.line.saturating_sub(1);
        match t.kind.as_str() {
            "LBRACE" => stack.push((line0, t.span.col.saturating_sub(1))),
            "RBRACE" => {
                if let Some((open_line, open_col)) = stack.pop() {
                    if line0 > open_line {
                        let end_line = line0 - 1;
                        let open_text = text.lines().nth(open_line).unwrap_or("");
                        out.push(format!(
                            "{{\"startLine\":{},\"startCharacter\":{},\"endLine\":{},\"endCharacter\":{}}}",
                            open_line,
                            byte_to_utf16_col(open_text, open_col),
                            end_line,
                            line_utf16_len(end_line)
                        ));
                    }
                }
            }
            "DOC_COMMENT" => {
                match doc_run {
                    Some((first, last)) if line0 == last + 1 => doc_run = Some((first, line0)),
                    other => {
                        flush_doc(other, &mut out);
                        doc_run = Some((line0, line0));
                    }
                }
                continue;
            }
            _ => {}
        }
        flush_doc(doc_run.take(), &mut out);
    }
    flush_doc(doc_run.take(), &mut out);
    format!("[{}]", out.join(","))
}

/// textDocument/prepareRename: rename only supports top-level
/// declarations (see ailc_tools::rename_symbol), so only offer it
/// there; anything else returns null instead of a rename that would
/// fail after the user typed the new name.
fn handle_prepare_rename(text: &str, line0: usize, char0: usize) -> String {
    let word = match word_at_position(text, line0, char0) {
        Some(w) if !KEYWORDS.contains(&w.as_str()) => w,
        _ => return "null".to_string(),
    };
    let toks = match ailc_lexer::tokenize(text) {
        Ok(t) => t,
        Err(_) => return "null".to_string(),
    };
    let prog = match ailc_parser::parse(&toks) {
        Ok(p) => p,
        Err(_) => return "null".to_string(),
    };
    let is_top_level = prog.functions.iter().chain(prog.extern_fns.iter()).any(|f| f.name == word)
        || prog.structs.iter().any(|s| s.name == word)
        || prog.enums.iter().any(|e| e.name == word)
        || prog.traits.iter().any(|t| t.name == word)
        || prog.consts.iter().any(|c| c.name == word);
    if !is_top_level {
        return "null".to_string();
    }
    // Range of the exact occurrence under the cursor.
    let line_text = text.lines().nth(line0).unwrap_or("");
    let byte_col = utf16_to_byte_col(line_text, char0);
    for t in &toks {
        if t.kind == "IDENT"
            && t.value == word
            && t.span.line.saturating_sub(1) == line0
            && byte_col >= t.span.col.saturating_sub(1)
            && byte_col <= t.span.col.saturating_sub(1) + word.len()
        {
            return format!(
                "{{\"range\":{},\"placeholder\":\"{}\"}}",
                lsp_range_json(
                    text,
                    line0,
                    t.span.col.saturating_sub(1),
                    t.span.col.saturating_sub(1) + word.len()
                ),
                esc_json(&word)
            );
        }
    }
    "null".to_string()
}

/// textDocument/selectionRange: for each position, the nested chain
/// word -> trimmed line -> enclosing brace block -> whole document,
/// deduplicated. Ranges are (start_line, start_utf16, end_line,
/// end_utf16) tuples rendered innermost-first via `parent`.
fn handle_selection_range(text: &str, positions: &[(usize, usize)]) -> String {
    type R = (usize, usize, usize, usize);
    let lines: Vec<&str> = text.split('\n').collect();
    let doc_range: R = (
        0,
        0,
        lines.len().saturating_sub(1),
        lines.last().map(|l| utf16_len(l)).unwrap_or(0),
    );
    // Brace pairs as (open_line, open_utf16_col, close_line, close_utf16_col_exclusive).
    let mut blocks: Vec<R> = Vec::new();
    if let Ok(toks) = ailc_lexer::tokenize(text) {
        let mut stack: Vec<(usize, usize)> = Vec::new();
        for t in &toks {
            let line0 = t.span.line.saturating_sub(1);
            let line_text = text.lines().nth(line0).unwrap_or("");
            let col = byte_to_utf16_col(line_text, t.span.col.saturating_sub(1));
            match t.kind.as_str() {
                "LBRACE" => stack.push((line0, col)),
                "RBRACE" => {
                    if let Some((ol, oc)) = stack.pop() {
                        blocks.push((ol, oc, line0, col + 1));
                    }
                }
                _ => {}
            }
        }
    }
    let render = |r: &R| -> String {
        format!(
            "{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}",
            r.0, r.1, r.2, r.3
        )
    };
    let mut results: Vec<String> = Vec::new();
    for &(line0, char0) in positions {
        let line_text = text.lines().nth(line0).unwrap_or("");
        let mut chain: Vec<R> = Vec::new();
        if let Some(word) = word_at_position(text, line0, char0) {
            let byte_col = utf16_to_byte_col(line_text, char0);
            let bytes = line_text.as_bytes();
            let mut start = byte_col.min(bytes.len());
            while start > 0 && is_ident_char(bytes[start - 1] as char) {
                start -= 1;
            }
            if start + word.len() <= bytes.len() {
                chain.push((
                    line0,
                    byte_to_utf16_col(line_text, start),
                    line0,
                    byte_to_utf16_col(line_text, start + word.len()),
                ));
            }
        }
        let trimmed_start = line_text.len() - line_text.trim_start().len();
        let trimmed_end = line_text.trim_end().len();
        if trimmed_end > trimmed_start {
            chain.push((
                line0,
                byte_to_utf16_col(line_text, trimmed_start),
                line0,
                byte_to_utf16_col(line_text, trimmed_end),
            ));
        }
        // Innermost enclosing block first.
        let mut enclosing: Vec<&R> = blocks
            .iter()
            .filter(|b| (b.0, b.1) <= (line0, char0) && (line0, char0) <= (b.2, b.3))
            .collect();
        enclosing.sort_by_key(|b| (std::cmp::Reverse(b.0), std::cmp::Reverse(b.1)));
        for b in enclosing {
            chain.push(*b);
        }
        chain.push(doc_range);
        chain.dedup();
        // Render outermost-in so each node wraps the previous as parent.
        let mut json = String::new();
        for r in chain.iter().rev() {
            if json.is_empty() {
                json = format!("{{\"range\":{}}}", render(r));
            } else {
                json = format!("{{\"range\":{},\"parent\":{}}}", render(r), json);
            }
        }
        results.push(json);
    }
    format!("[{}]", results.join(","))
}

// Semantic token legend (index = token type id in the delta encoding).
const SEMANTIC_TOKEN_TYPES: &[&str] = &[
    "keyword", "function", "variable", "type", "string", "number", "comment", "parameter",
    "property", "enumMember",
];

fn handle_semantic_tokens(text: &str) -> String {
    debug_assert_eq!(SEMANTIC_TOKEN_TYPES.len(), 10);
    let toks = match ailc_lexer::tokenize(text) {
        Ok(t) => t,
        Err(_) => return "{\"data\":[]}".to_string(),
    };
    // Declared names for classification.
    let prog = ailc_parser::parse(&toks).ok();
    let mut fn_names = std::collections::HashSet::new();
    let mut type_names = std::collections::HashSet::new();
    if let Some(prog) = &prog {
        for f in prog.functions.iter().chain(prog.extern_fns.iter()) {
            fn_names.insert(f.name.clone());
        }
        for imp in &prog.impls {
            for m in &imp.methods {
                fn_names.insert(m.name.clone());
            }
        }
        for st in &prog.structs {
            type_names.insert(st.name.clone());
        }
        for e in &prog.enums {
            type_names.insert(e.name.clone());
        }
        for t in &prog.traits {
            type_names.insert(t.name.clone());
        }
    }
    let mut data: Vec<u32> = Vec::new();
    let (mut prev_line, mut prev_col) = (0usize, 0usize);
    for (i, t) in toks.iter().enumerate() {
        let ty: Option<u32> = match t.kind.as_str() {
            "STRING" | "FSTRING" => Some(4),
            "INT" | "FLOAT" => Some(5),
            "DOC_COMMENT" | "COMMENT" => Some(6),
            "IDENT" => {
                if fn_names.contains(&t.value)
                    || toks.get(i + 1).map(|n| n.kind.as_str()) == Some("LPAREN")
                {
                    Some(1)
                } else if type_names.contains(&t.value)
                    || t.value.chars().next().map(|c| c.is_ascii_uppercase()).unwrap_or(false)
                {
                    Some(3)
                } else {
                    Some(2)
                }
            }
            k if k.chars().all(|c| c.is_ascii_uppercase() || c == '_') && t.value.chars().all(|c| c.is_ascii_lowercase() || c == '_') && !t.value.is_empty() => {
                Some(0)
            }
            _ => None,
        };
        let ty = match ty {
            Some(v) => v,
            None => continue,
        };
        let line0 = t.span.line.saturating_sub(1);
        let line_text = text.lines().nth(line0).unwrap_or("");
        let col0 = byte_to_utf16_col(line_text, t.span.col.saturating_sub(1));
        let dline = line0.saturating_sub(prev_line);
        let dcol = if dline == 0 {
            col0.saturating_sub(prev_col)
        } else {
            col0
        };
        data.extend_from_slice(&[
            dline as u32,
            dcol as u32,
            utf16_len(&t.value) as u32,
            ty,
            0,
        ]);
        prev_line = line0;
        prev_col = col0;
    }
    let nums: Vec<String> = data.iter().map(|n| n.to_string()).collect();
    format!("{{\"data\":[{}]}}", nums.join(","))
}

/// Apply one incremental (range) or full content change to `text`.
/// Range positions are LSP UTF-16 code units, converted per line.
fn apply_content_change(text: &str, change: &HashMap<String, JsonVal>) -> Option<String> {
    let new_text = change.get("text")?.as_str()?;
    let range = match change.get("range").and_then(|v| v.as_obj()) {
        Some(r) => r,
        None => return Some(new_text.to_string()),
    };
    let pos = |key: &str| -> Option<(usize, usize)> {
        let p = range.get(key)?.as_obj()?;
        Some((
            p.get("line")?.as_u64()? as usize,
            p.get("character")?.as_u64()? as usize,
        ))
    };
    let (sl, sc) = pos("start")?;
    let (el, ec) = pos("end")?;
    // Byte offset of (line, utf16_col); col past line end clamps to the
    // newline (or EOF on the last line).
    let offset = |line: usize, utf16_col: usize| -> Option<usize> {
        let mut cur_line = 0usize;
        let mut line_start = 0usize;
        for (i, c) in text.char_indices() {
            if c == '\n' {
                if cur_line == line {
                    let line_text = &text[line_start..i];
                    return Some(line_start + utf16_to_byte_col(line_text, utf16_col));
                }
                cur_line += 1;
                line_start = i + 1;
            }
        }
        if cur_line == line {
            let line_text = &text[line_start..];
            Some(line_start + utf16_to_byte_col(line_text, utf16_col))
        } else {
            None
        }
    };
    let start = offset(sl, sc)?;
    let end = offset(el, ec)?;
    if start > end || end > text.len() {
        return None;
    }
    let mut out = String::with_capacity(text.len() + new_text.len());
    out.push_str(&text[..start]);
    out.push_str(new_text);
    out.push_str(&text[end..]);
    Some(out)
}


// ── Workspace symbol / signature help / formatting ──────────────────────

/// Collect workspace symbols (LSP SymbolInformation[]) from one document
/// whose name contains `query` (case-insensitive; empty query = all).
fn collect_workspace_symbols(uri: &str, text: &str, query: &str, out: &mut Vec<String>) {
    let prog = match ailc_lexer::tokenize(text).and_then(|t| ailc_parser::parse(&t)) {
        Ok(p) => p,
        Err(_) => return,
    };
    let q = query.to_lowercase();
    let push = |name: &str, kind: u32, kw: &str, out: &mut Vec<String>| {
        if q.is_empty() || name.to_lowercase().contains(&q) {
            let (l, c0, c1) = find_decl_span_in_text(text, kw, name);
            out.push(format!(
                "{{\"name\":\"{}\",\"kind\":{},\"location\":{{\"uri\":\"{}\",\"range\":{}}}}}",
                esc_json(name),
                kind,
                esc_json(uri),
                lsp_range_json(text, l, c0, c1)
            ));
        }
    };
    for s in &prog.structs {
        push(&s.name, 23, "struct", out);
    }
    for e in &prog.enums {
        push(&e.name, 10, "enum", out);
    }
    for t in &prog.traits {
        push(&t.name, 11, "trait", out);
    }
    for c in &prog.consts {
        push(&c.name, 14, "const", out);
    }
    for f in prog.functions.iter().chain(prog.extern_fns.iter()) {
        push(&f.name, 12, "fn", out);
    }
    for imp in &prog.impls {
        for m in &imp.methods {
            if q.is_empty() || m.name.to_lowercase().contains(&q) {
                let (l, c0, c1) = find_decl_span_in_text(text, "fn", &m.name);
                out.push(format!(
                    "{{\"name\":\"{}::{}\",\"kind\":6,\"location\":{{\"uri\":\"{}\",\"range\":{}}}}}",
                    esc_json(&imp.target),
                    esc_json(&m.name),
                    esc_json(uri),
                    lsp_range_json(text, l, c0, c1)
                ));
            }
        }
    }
}

fn collect_ail_files_lsp(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 8 || out.len() >= 512 {
        return;
    }
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !matches!(name.as_str(), "target" | ".git" | ".ail_cache" | "__pycache__") {
                collect_ail_files_lsp(&path, depth + 1, out);
            }
        } else if name.ends_with(".ail") {
            out.push(path);
        }
        if out.len() >= 512 {
            return;
        }
    }
}

/// workspace/symbol: open documents first (freshest), then `.ail` files
/// under the initialize rootUri that are not already open. Capped at
/// 512 files / depth 8 so a huge tree cannot stall the server.
fn handle_workspace_symbol(
    docs: &HashMap<String, String>,
    root: Option<&Path>,
    query: &str,
) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut open_paths: Vec<PathBuf> = Vec::new();
    let mut uris: Vec<&String> = docs.keys().collect();
    uris.sort();
    for uri in uris {
        if let Some(p) = uri_to_path(uri) {
            open_paths.push(p);
        }
        collect_workspace_symbols(uri, &docs[uri], query, &mut out);
    }
    if let Some(root) = root {
        let mut files = Vec::new();
        if root.is_dir() {
            collect_ail_files_lsp(root, 0, &mut files);
        } else if root.extension().map(|e| e == "ail").unwrap_or(false) {
            files.push(root.to_path_buf());
        }
        files.sort();
        for f in files {
            let canon = fs::canonicalize(&f).unwrap_or_else(|_| f.clone());
            if open_paths
                .iter()
                .any(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()) == canon)
            {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&f) {
                collect_workspace_symbols(&path_to_uri(&f), &text, query, &mut out);
            }
        }
    }
    format!("[{}]", out.join(","))
}

/// Signature help: find the innermost unclosed `(` before the cursor
/// (skipping strings/comments), its callee identifier, and the number of
/// top-level commas since it (= active parameter). Looks the callee up
/// in the document's functions and impl methods.
fn handle_signature_help(text: &str, line0: usize, utf16_col0: usize) -> String {
    // Cursor byte offset in the whole document.
    let mut cursor = text.len();
    let mut offset = 0usize;
    for (i, line) in text.split('\n').enumerate() {
        if i == line0 {
            cursor = offset + utf16_to_byte_col(line, utf16_col0);
            break;
        }
        offset += line.len() + 1;
    }
    let src = &text[..cursor.min(text.len())];
    // Stack of (callee_name, comma_count) per unclosed paren.
    let mut stack: Vec<(String, usize)> = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'(' => {
                // Callee: identifier immediately before (skipping spaces),
                // allowing `a.b(` / `a::b(` (last segment wins).
                let mut j = i;
                while j > 0 && (bytes[j - 1] == b' ' || bytes[j - 1] == b'\t') {
                    j -= 1;
                }
                let end = j;
                while j > 0 && (bytes[j - 1].is_ascii_alphanumeric() || bytes[j - 1] == b'_') {
                    j -= 1;
                }
                stack.push((src[j..end].to_string(), 0));
                i += 1;
            }
            b')' => {
                stack.pop();
                i += 1;
            }
            b',' => {
                if let Some(top) = stack.last_mut() {
                    top.1 += 1;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    let (callee, commas) = match stack.last() {
        Some((c, n)) if !c.is_empty() => (c.clone(), *n),
        _ => return "null".to_string(),
    };
    let prog = match ailc_lexer::tokenize(text).and_then(|t| ailc_parser::parse(&t)) {
        Ok(p) => p,
        Err(_) => return "null".to_string(),
    };
    let found = prog
        .functions
        .iter()
        .chain(prog.extern_fns.iter())
        .find(|f| f.name == callee)
        .or_else(|| {
            prog.impls
                .iter()
                .flat_map(|imp| imp.methods.iter())
                .find(|m| m.name == callee)
        });
    let f = match found {
        Some(f) => f,
        None => return "null".to_string(),
    };
    let params: Vec<String> = f
        .param_types
        .iter()
        .map(|(n, ty)| {
            let label = if ty.is_empty() {
                n.clone()
            } else {
                format!("{}: {}", n, ty)
            };
            format!("{{\"label\":\"{}\"}}", esc_json(&label))
        })
        .collect();
    let active = if params.is_empty() {
        0
    } else {
        commas.min(params.len() - 1)
    };
    format!(
        "{{\"signatures\":[{{\"label\":\"{}\",\"parameters\":[{}]}}],\"activeSignature\":0,\"activeParameter\":{}}}",
        esc_json(&format_fn_sig(f)),
        params.join(","),
        active
    )
}

/// Document formatting via the canonical formatter (`ailc-rs fmt` engine):
/// one full-document edit, or [] when already formatted.
fn handle_formatting(text: &str) -> String {
    let formatted = ailc_tools::format_source(text);
    if formatted == text {
        return "[]".to_string();
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let end_line = lines.len().saturating_sub(1);
    let end_char = lines.last().map(|l| utf16_len(l)).unwrap_or(0);
    format!(
        "[{{\"range\":{{\"start\":{{\"line\":0,\"character\":0}},\"end\":{{\"line\":{},\"character\":{}}}}},\"newText\":\"{}\"}}]",
        end_line,
        end_char,
        esc_json(&formatted)
    )
}

// ── Main LSP Server Loop ────────────────────────────────────────────────

const INITIALIZE_RESULT_JSON: &str = r#"{"capabilities":{"textDocumentSync":{"openClose":true,"change":2,"save":{"includeText":true}},"definitionProvider":true,"hoverProvider":true,"codeActionProvider":{"codeActionKinds":["quickfix"]},"documentSymbolProvider":true,"completionProvider":{"triggerCharacters":[".","@"]},"referencesProvider":true,"renameProvider":{"prepareProvider":true},"documentHighlightProvider":true,"foldingRangeProvider":true,"selectionRangeProvider":true,"workspaceSymbolProvider":true,"signatureHelpProvider":{"triggerCharacters":["(",","]},"documentFormattingProvider":true,"semanticTokensProvider":{"legend":{"tokenTypes":["keyword","function","variable","type","string","number","comment","parameter","property","enumMember"],"tokenModifiers":[]},"full":true}},"serverInfo":{"name":"ailc-rs","version":"2.0.1"}}"#;

pub fn run_lsp_stdio() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut out = stdout.lock();

    let mut docs: HashMap<String, String> = HashMap::new();
    let mut shutdown_requested = false;
    let mut root_path: Option<PathBuf> = None;

    loop {
        let raw = match read_lsp_message(&mut reader) {
            Ok(Some(msg)) => msg,
            Ok(None) => break, // Clean EOF
            Err(_) => break,
        };

        let val = match parse_json(&raw) {
            Ok(v) => v,
            Err(e) => {
                let err = jsonrpc_err("null", -32700, &format!("Parse error: {}", e));
                let _ = write_lsp_message(&mut out, &err);
                continue;
            }
        };

        let obj = match val.as_obj() {
            Some(m) => m,
            None => {
                let err = jsonrpc_err("null", -32600, "Invalid Request");
                let _ = write_lsp_message(&mut out, &err);
                continue;
            }
        };

        let id_opt = obj.get("id").map(|v| v.to_json_id());
        let method = match obj.get("method").and_then(|v| v.as_str()) {
            Some(m) => m,
            None => {
                if let Some(id_s) = id_opt {
                    let err = jsonrpc_err(&id_s, -32600, "Missing method");
                    let _ = write_lsp_message(&mut out, &err);
                }
                continue;
            }
        };
        let params = obj.get("params").and_then(|v| v.as_obj());

        match method {
            "initialize" => {
                let _ = (SERVER_NAME, SERVER_VERSION);
                // Workspace root for workspace/symbol: rootUri, else
                // first workspace folder, else legacy rootPath.
                if let Some(p) = params {
                    let root_uri = p
                        .get("rootUri")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                        .or_else(|| {
                            p.get("workspaceFolders")
                                .and_then(|v| v.as_arr())
                                .and_then(|a| a.first())
                                .and_then(|f| f.as_obj())
                                .and_then(|f| f.get("uri"))
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string())
                        });
                    root_path = root_uri
                        .as_deref()
                        .and_then(uri_to_path)
                        .or_else(|| {
                            p.get("rootPath")
                                .and_then(|v| v.as_str())
                                .map(PathBuf::from)
                        });
                }
                if let Some(id_s) = id_opt {
                    let resp = jsonrpc_ok(&id_s, INITIALIZE_RESULT_JSON);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "initialized" => {
                // Notification — no response
            }
            "shutdown" => {
                shutdown_requested = true;
                if let Some(id_s) = id_opt {
                    let resp = jsonrpc_ok(&id_s, "null");
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "exit" => {
                let code = if shutdown_requested { 0 } else { 1 };
                process::exit(code);
            }
            "textDocument/didOpen" => {
                if let Some(td) = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|v| v.as_obj())
                {
                    if let (Some(uri), Some(text)) = (
                        td.get("uri").and_then(|v| v.as_str()),
                        td.get("text").and_then(|v| v.as_str()),
                    ) {
                        docs.insert(uri.to_string(), text.to_string());
                        let res = analyze_buffer(uri, text);
                        let diag_params = build_publish_diagnostics_json(uri, text, &res.diags);
                        let notif =
                            jsonrpc_notification("textDocument/publishDiagnostics", &diag_params);
                        let _ = write_lsp_message(&mut out, &notif);
                    }
                }
            }
            "textDocument/didChange" => {
                if let Some(p) = params {
                    let uri = p
                        .get("textDocument")
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str());
                    let changes = p.get("contentChanges").and_then(|v| v.as_arr());
                    if let (Some(uri), Some(changes)) = (uri, changes) {
                        let mut text = docs.get(uri).cloned().unwrap_or_default();
                        let mut applied = false;
                        for c in changes {
                            if let Some(obj) = c.as_obj() {
                                if let Some(next) = apply_content_change(&text, obj) {
                                    text = next;
                                    applied = true;
                                }
                            }
                        }
                        if applied {
                            docs.insert(uri.to_string(), text.clone());
                            let res = analyze_buffer(uri, &text);
                            let diag_params =
                                build_publish_diagnostics_json(uri, &text, &res.diags);
                            let notif = jsonrpc_notification(
                                "textDocument/publishDiagnostics",
                                &diag_params,
                            );
                            let _ = write_lsp_message(&mut out, &notif);
                        }
                    }
                }
            }
            "textDocument/didSave" => {
                if let Some(p) = params {
                    let uri = p
                        .get("textDocument")
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str());
                    if let Some(uri) = uri {
                        if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                            docs.insert(uri.to_string(), t.to_string());
                        }
                        if let Some(text) = docs.get(uri) {
                            let res = analyze_buffer(uri, text);
                            let diag_params = build_publish_diagnostics_json(uri, text, &res.diags);
                            let notif = jsonrpc_notification(
                                "textDocument/publishDiagnostics",
                                &diag_params,
                            );
                            let _ = write_lsp_message(&mut out, &notif);
                        }
                    }
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|v| v.as_obj())
                    .and_then(|td| td.get("uri"))
                    .and_then(|v| v.as_str())
                {
                    docs.remove(uri);
                    let clear = format!("{{\"uri\":\"{}\",\"diagnostics\":[]}}", esc_json(uri));
                    let notif = jsonrpc_notification("textDocument/publishDiagnostics", &clear);
                    let _ = write_lsp_message(&mut out, &notif);
                }
            }
            "textDocument/definition" => {
                if let Some(id_s) = id_opt {
                    let result = extract_uri_pos(params)
                        .and_then(|(uri, line0, char0)| {
                            docs.get(&uri)
                                .map(|text| handle_definition(&uri, text, line0, char0))
                        })
                        .unwrap_or_else(|| "null".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/hover" => {
                if let Some(id_s) = id_opt {
                    let result = extract_uri_pos(params)
                        .and_then(|(uri, line0, char0)| {
                            docs.get(&uri)
                                .map(|text| handle_hover(&uri, text, line0, char0))
                        })
                        .unwrap_or_else(|| "null".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/codeAction" => {
                if let Some(id_s) = id_opt {
                    let result = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str())
                        .and_then(|uri| {
                            docs.get(uri).map(|text| handle_code_action(uri, text))
                        })
                        .unwrap_or_else(|| "[]".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/documentSymbol" => {
                if let Some(id_s) = id_opt {
                    let result = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str())
                        .and_then(|uri| docs.get(uri).map(|text| handle_document_symbol(text)))
                        .unwrap_or_else(|| "[]".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/completion" => {
                if let Some(id_s) = id_opt {
                    let result = extract_uri_pos(params)
                        .and_then(|(uri, line0, char0)| {
                            docs.get(&uri)
                                .map(|text| handle_completion(text, line0, char0))
                        })
                        .unwrap_or_else(|| "[]".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/references" => {
                if let Some(id_s) = id_opt {
                    let result = extract_uri_pos(params)
                        .and_then(|(uri, line0, char0)| {
                            docs.get(&uri)
                                .map(|text| handle_references(&uri, text, line0, char0))
                        })
                        .unwrap_or_else(|| "[]".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/rename" => {
                if let Some(id_s) = id_opt {
                    let new_name = params
                        .and_then(|p| p.get("newName"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let result = extract_uri_pos(params)
                        .and_then(|(uri, line0, char0)| {
                            docs.get(&uri)
                                .map(|text| handle_rename(&uri, text, line0, char0, &new_name))
                        })
                        .unwrap_or_else(|| "null".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "workspace/symbol" => {
                if let Some(id_s) = id_opt {
                    let query = params
                        .and_then(|p| p.get("query"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let result = handle_workspace_symbol(&docs, root_path.as_deref(), query);
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/signatureHelp" => {
                if let Some(id_s) = id_opt {
                    let result = extract_uri_pos(params)
                        .and_then(|(uri, line0, char0)| {
                            docs.get(&uri)
                                .map(|text| handle_signature_help(text, line0, char0))
                        })
                        .unwrap_or_else(|| "null".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/formatting" => {
                if let Some(id_s) = id_opt {
                    let result = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str())
                        .and_then(|uri| docs.get(uri).map(|text| handle_formatting(text)))
                        .unwrap_or_else(|| "[]".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/documentHighlight" => {
                if let Some(id_s) = id_opt {
                    let result = extract_uri_pos(params)
                        .and_then(|(uri, line0, char0)| {
                            docs.get(&uri)
                                .map(|text| handle_document_highlight(text, line0, char0))
                        })
                        .unwrap_or_else(|| "[]".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/prepareRename" => {
                if let Some(id_s) = id_opt {
                    let result = extract_uri_pos(params)
                        .and_then(|(uri, line0, char0)| {
                            docs.get(&uri)
                                .map(|text| handle_prepare_rename(text, line0, char0))
                        })
                        .unwrap_or_else(|| "null".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/foldingRange" => {
                if let Some(id_s) = id_opt {
                    let result = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str())
                        .and_then(|uri| docs.get(uri).map(|text| handle_folding_range(text)))
                        .unwrap_or_else(|| "[]".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/selectionRange" => {
                if let Some(id_s) = id_opt {
                    let uri = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str())
                        .map(|u| u.to_string());
                    let positions: Vec<(usize, usize)> = params
                        .and_then(|p| p.get("positions"))
                        .and_then(|v| v.as_arr())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|pos| {
                                    let o = pos.as_obj()?;
                                    Some((
                                        o.get("line")?.as_u64()? as usize,
                                        o.get("character")?.as_u64()? as usize,
                                    ))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let result = uri
                        .and_then(|u| {
                            docs.get(&u)
                                .map(|text| handle_selection_range(text, &positions))
                        })
                        .unwrap_or_else(|| "[]".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/semanticTokens/full" => {
                if let Some(id_s) = id_opt {
                    let result = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str())
                        .and_then(|uri| docs.get(uri).map(|text| handle_semantic_tokens(text)))
                        .unwrap_or_else(|| "{\"data\":[]}".to_string());
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            _ => {
                if let Some(id_s) = id_opt {
                    let err = jsonrpc_err(&id_s, -32601, &format!("Method not found: {}", method));
                    let _ = write_lsp_message(&mut out, &err);
                }
            }
        }
    }
}

fn extract_uri_pos(params: Option<&HashMap<String, JsonVal>>) -> Option<(String, usize, usize)> {
    let p = params?;
    let uri = p
        .get("textDocument")?
        .as_obj()?
        .get("uri")?
        .as_str()?
        .to_string();
    let pos = p.get("position")?.as_obj()?;
    let line0 = pos.get("line")?.as_u64()? as usize;
    let char0 = pos.get("character")?.as_u64()? as usize;
    Some((uri, line0, char0))
}
