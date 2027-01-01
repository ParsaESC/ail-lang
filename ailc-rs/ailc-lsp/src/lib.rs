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

/// Code lenses (`textDocument/codeLens`) for runnable top-level
/// declarations only — a lens must never promise what the toolchain
/// cannot do:
/// - `fn main` -> `ail.runFile` (`ailc-rs run <file>`),
/// - `@test` / `@prop` fns -> `ail.runTests` (`ailc-rs test <file>`;
///   the CLI has no per-test filter, so the title says "in file" and
///   every test in the file runs).
/// Plain top-level fns, impl/trait methods (even one named `main`),
/// `extern fn`s, and `@bench` fns get no lens: there is no CLI entry
/// point that runs them individually (`ailc-rs bench` measures check
/// latency, it does not run `@bench` fns). Both command ids are
/// registered by the VS Code extension (`extensions/vscode-ail`);
/// other LSP clients must map them to the CLI themselves. Lenses are
/// fully resolved (`resolveProvider: false`); the range is the fn
/// name in UTF-16. Unparseable/unknown documents return [].
fn handle_code_lens(uri: &str, text: &str) -> String {
    let toks = match ailc_lexer::tokenize(text) {
        Ok(t) => t,
        Err(_) => return "[]".to_string(),
    };
    let prog = match ailc_parser::parse(&toks) {
        Ok(p) => p,
        Err(_) => return "[]".to_string(),
    };
    // Name-token spans of top-level `fn` declarations, in document
    // order. Brace depth 0 excludes impl/trait methods and nested
    // fns; a preceding `extern` excludes FFI declarations (they land
    // in `prog.extern_fns`, not `prog.functions`).
    let mut decl_names: Vec<(String, usize, usize)> = Vec::new();
    let mut brace_depth = 0usize;
    for i in 0..toks.len() {
        match toks[i].kind.as_str() {
            "LBRACE" => brace_depth += 1,
            "RBRACE" => brace_depth = brace_depth.saturating_sub(1),
            "FN" if brace_depth == 0 => {
                let is_extern = (1..=2).any(|back| {
                    i >= back && toks[i - back].kind == "EXTERN"
                });
                if !is_extern {
                    if let Some(name_tok) = toks.get(i + 1) {
                        if name_tok.kind == "IDENT" {
                            decl_names.push((
                                name_tok.value.clone(),
                                name_tok.span.line.saturating_sub(1),
                                name_tok.span.col.saturating_sub(1),
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    // Pair declarations with parsed functions by order; fall back to
    // the parser's line + a name search if they ever disagree.
    let paired = decl_names.len() == prog.functions.len()
        && decl_names
            .iter()
            .zip(prog.functions.iter())
            .all(|((name, _, _), f)| name == &f.name);
    let mut lenses = Vec::new();
    for (idx, f) in prog.functions.iter().enumerate() {
        let (title, command) = if f.is_test || f.prop_iters.is_some() {
            ("Run tests in file", "ail.runTests")
        } else if f.name == "main" {
            ("Run file", "ail.runFile")
        } else {
            continue;
        };
        let (line0, col0) = if paired {
            (decl_names[idx].1, decl_names[idx].2)
        } else if f.line > 0 {
            let line0 = f.line - 1;
            let col0 = text
                .lines()
                .nth(line0)
                .and_then(|ln| ln.find(&f.name))
                .unwrap_or(f.col.saturating_sub(1));
            (line0, col0)
        } else {
            let (l, c0, _) = find_decl_span_in_text(text, "fn", &f.name);
            (l, c0)
        };
        let range = lsp_range_json(text, line0, col0, col0 + f.name.len());
        lenses.push(format!(
            "{{\"range\":{},\"command\":{{\"title\":\"{}\",\"command\":\"{}\",\"arguments\":[\"{}\"]}}}}",
            range,
            title,
            command,
            esc_json(uri)
        ));
    }
    format!("[{}]", lenses.join(","))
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

// ── Scope-aware occurrence resolution ───────────────────────────────────
//
// Token-based lexical scoping (the parser AST carries no spans for
// expressions, so bindings are recovered from the token stream, like
// `ailc_tools::rename_symbol`'s shadow intervals but generalized to
// every binding kind). Each binding has a declaration token and a
// visibility interval [start, end) in token-index space:
//   - top-level fn/struct/enum/trait/const: whole file
//   - parameters (fn + closure): after the parameter list, to the end
//     of the body (block or expression)
//   - `let`: after the terminating `;` (so the RHS still reads an
//     outer binding of the same name), to the end of the enclosing
//     brace block — a later `let` of the same name shadows from its
//     own `;` onward, an inner block's `let` only inside that block
//   - `for` variables: the loop body block
//   - match-pattern bindings: from the pattern (guards included) to
//     the end of the arm
// An occurrence resolves to the visible binding with the latest
// visibility start (innermost/latest shadow wins). Occurrences that
// are not variable references at all — fields/methods after `.`,
// path segments after `::`, struct-literal field names, attributes,
// `use` paths, type positions with no matching top-level declaration
// — form their own categories and never resolve to a local binding.
// Unresolved names (builtins, imports) group only with other
// unresolved occurrences, so a local shadowing `println` is not
// conflated with builtin calls elsewhere.
// Known limits: generic parameter names, method/field identity across
// different types (grouped lexically within their category), and
// exotic forms (struct-literal loop iterables, match-expression loop
// iterables) may resolve approximately.

#[derive(Clone)]
struct Binding {
    name: String,
    decl: usize,
    start: usize,
    end: usize,
    top: bool,
    ty: Option<String>,
}

struct ScopeInfo {
    bindings: Vec<Binding>,
    decl_of: HashMap<usize, usize>,
    non_ref: HashMap<usize, &'static str>,
}

fn tok_kind(toks: &[ailc_lexer::Token], i: usize) -> &str {
    toks.get(i).map(|t| t.kind.as_str()).unwrap_or("")
}

/// Matching-bracket maps for (), {}, [] (open index -> close index).
fn bracket_matches(toks: &[ailc_lexer::Token]) -> HashMap<usize, usize> {
    let mut map = HashMap::new();
    let mut stack: Vec<usize> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match t.kind.as_str() {
            "LPAREN" | "LBRACE" | "LBRACKET" => stack.push(i),
            "RPAREN" | "RBRACE" | "RBRACKET" => {
                if let Some(open) = stack.pop() {
                    map.insert(open, i);
                }
            }
            _ => {}
        }
    }
    map
}

/// Reconstruct a type annotation from its tokens (`Vec<i64>`, `&str`).
fn type_text(toks: &[ailc_lexer::Token], range: std::ops::Range<usize>) -> Option<String> {
    if range.is_empty() || range.end > toks.len() {
        return None;
    }
    let mut out = String::new();
    for i in range {
        let v = &toks[i].value;
        if !out.is_empty()
            && (out.ends_with(',')
                || (out.chars().last().map(|c| is_ident_char(c)).unwrap_or(false)
                    && v.chars().next().map(|c| is_ident_char(c)).unwrap_or(false)))
        {
            out.push(' ');
        }
        out.push_str(v);
    }
    if out.is_empty() || out.len() > 40 {
        None
    } else {
        Some(out)
    }
}

fn collect_scopes(toks: &[ailc_lexer::Token]) -> ScopeInfo {
    let n = toks.len();
    let matches = bracket_matches(toks);
    // Brace depth and innermost enclosing `{` before each token.
    let mut brace_depth = vec![0usize; n];
    let mut paren_depth = vec![0usize; n];
    let mut enclosing_open: Vec<Option<usize>> = vec![None; n];
    {
        let mut bstack: Vec<usize> = Vec::new();
        let mut pdepth = 0usize;
        for i in 0..n {
            brace_depth[i] = bstack.len();
            paren_depth[i] = pdepth;
            enclosing_open[i] = bstack.last().copied();
            match tok_kind(toks, i) {
                "LBRACE" => bstack.push(i),
                "RBRACE" => {
                    bstack.pop();
                }
                "LPAREN" | "LBRACKET" => pdepth += 1,
                "RPAREN" | "RBRACKET" => pdepth = pdepth.saturating_sub(1),
                _ => {}
            }
        }
    }
    let block_end = |i: usize| -> usize {
        enclosing_open[i]
            .and_then(|open| matches.get(&open).copied())
            .unwrap_or(n)
    };
    // Container blocks: struct/enum/trait/impl bodies (open -> kind).
    let mut container_open: HashMap<usize, &'static str> = HashMap::new();
    for i in 0..n {
        let kind = match tok_kind(toks, i) {
            "STRUCT" => "struct",
            "ENUM" => "enum",
            "TRAIT" => "trait",
            "IMPL" => "impl",
            _ => continue,
        };
        // First `{` before a `;` or another declaration keyword.
        for k in i + 1..n {
            match tok_kind(toks, k) {
                "LBRACE" => {
                    container_open.insert(k, kind);
                    break;
                }
                "SEMI" | "FN" | "STRUCT" | "ENUM" | "TRAIT" | "CONST" => break,
                _ => {}
            }
        }
    }
    let container_of = |i: usize| -> Option<&'static str> {
        enclosing_open[i].and_then(|open| container_open.get(&open).copied())
    };

    let mut info = ScopeInfo {
        bindings: Vec::new(),
        decl_of: HashMap::new(),
        non_ref: HashMap::new(),
    };
    let add_binding = |info: &mut ScopeInfo,
                           name: &str,
                           decl: usize,
                           start: usize,
                           end: usize,
                           top: bool,
                           ty: Option<String>| {
        let id = info.bindings.len();
        info.bindings.push(Binding {
            name: name.to_string(),
            decl,
            start,
            end,
            top,
            ty,
        });
        info.decl_of.insert(decl, id);
    };
    // Mark generic parameter lists `<...>` right after a declaration
    // name (or `impl`) as non-references.
    let mark_generics = |info: &mut ScopeInfo, after: usize| {
        if tok_kind(toks, after) != "LT" {
            return;
        }
        let mut depth = 0usize;
        for k in after..n {
            match tok_kind(toks, k) {
                "LT" | "SHL" => depth += 1,
                "GT" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                }
                "SHR" => {
                    depth = depth.saturating_sub(2);
                    if depth == 0 {
                        break;
                    }
                }
                "IDENT" => {
                    info.non_ref.insert(k, "generic");
                }
                "LBRACE" | "SEMI" | "LPAREN" => break,
                _ => {}
            }
        }
    };
    // End of an expression starting at `from`: first top-level
    // `,`/`;`/closing bracket (used for closure/match-arm bodies).
    let expr_end = |from: usize| -> usize {
        let mut depth = 0usize;
        let mut k = from;
        while k < n {
            match tok_kind(toks, k) {
                "LPAREN" | "LBRACE" | "LBRACKET" => depth += 1,
                "RPAREN" | "RBRACE" | "RBRACKET" => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                "COMMA" | "SEMI" if depth == 0 => break,
                _ => {}
            }
            k += 1;
        }
        k
    };

    for i in 0..n {
        match tok_kind(toks, i) {
            "USE" => {
                let mut k = i + 1;
                while k < n && tok_kind(toks, k) != "SEMI" {
                    if tok_kind(toks, k) == "IDENT" {
                        info.non_ref.insert(k, "use");
                    }
                    k += 1;
                }
            }
            "FN" => {
                // `fn(...)` type has no name; declarations do.
                if tok_kind(toks, i + 1) != "IDENT" {
                    continue;
                }
                let name_idx = i + 1;
                mark_generics(&mut info, name_idx + 1);
                let in_container = container_of(i).is_some()
                    && enclosing_open[i]
                        .map(|open| container_open.contains_key(&open))
                        .unwrap_or(false);
                if in_container {
                    info.non_ref.insert(name_idx, "method");
                } else {
                    let top = brace_depth[i] == 0;
                    let (start, end) = if top { (0, n) } else { (i, block_end(i)) };
                    add_binding(&mut info, &toks[name_idx].value.clone(), name_idx, start, end, top, None);
                }
                // Parameter list: first `(` before the body/`;`.
                let mut lp = None;
                for k in name_idx + 1..n {
                    match tok_kind(toks, k) {
                        "LPAREN" => {
                            lp = Some(k);
                            break;
                        }
                        "LBRACE" | "SEMI" => break,
                        _ => {}
                    }
                }
                if let Some(lp) = lp {
                    if let Some(&rp) = matches.get(&lp) {
                        // Body end: `{...}` close, else `;`.
                        let mut body_end = n;
                        for k in rp + 1..n {
                            match tok_kind(toks, k) {
                                "LBRACE" => {
                                    body_end = matches.get(&k).copied().unwrap_or(n);
                                    break;
                                }
                                "SEMI" => {
                                    body_end = k;
                                    break;
                                }
                                _ => {}
                            }
                        }
                        // Split params on top-level commas.
                        let mut seg_start = lp + 1;
                        let mut segments: Vec<(usize, usize)> = Vec::new();
                        let mut depth = 0usize;
                        for k in lp + 1..rp {
                            match tok_kind(toks, k) {
                                "LPAREN" | "LBRACKET" | "LBRACE" | "LT" => depth += 1,
                                "RPAREN" | "RBRACKET" | "RBRACE" | "GT" => {
                                    depth = depth.saturating_sub(1)
                                }
                                "COMMA" if depth == 0 => {
                                    segments.push((seg_start, k));
                                    seg_start = k + 1;
                                }
                                _ => {}
                            }
                        }
                        segments.push((seg_start, rp));
                        for (s, e) in segments {
                            let mut j = s;
                            while j < e && matches!(tok_kind(toks, j), "MUT" | "AMP") {
                                j += 1;
                            }
                            if j >= e || tok_kind(toks, j) != "IDENT" {
                                continue;
                            }
                            if toks[j].value == "self" {
                                info.non_ref.insert(j, "param");
                                continue;
                            }
                            let ty = if tok_kind(toks, j + 1) == "COLON" {
                                type_text(toks, j + 2..e)
                            } else if j + 1 == e {
                                None
                            } else {
                                continue;
                            };
                            let nm = toks[j].value.clone();
                            add_binding(&mut info, &nm, j, rp + 1, body_end, false, ty);
                        }
                    }
                }
            }
            "STRUCT" | "ENUM" | "TRAIT" | "CONST" => {
                if tok_kind(toks, i + 1) != "IDENT" {
                    continue;
                }
                let name_idx = i + 1;
                mark_generics(&mut info, name_idx + 1);
                if container_of(i).is_some() {
                    info.non_ref.insert(name_idx, "method");
                    continue;
                }
                let top = brace_depth[i] == 0;
                let (start, end) = if top { (0, n) } else { (i, block_end(i)) };
                let ty = if tok_kind(toks, i) == "CONST" && tok_kind(toks, name_idx + 1) == "COLON" {
                    let mut e = name_idx + 2;
                    while e < n && tok_kind(toks, e) != "EQ" && tok_kind(toks, e) != "SEMI" {
                        e += 1;
                    }
                    type_text(toks, name_idx + 2..e)
                } else {
                    None
                };
                let nm = toks[name_idx].value.clone();
                add_binding(&mut info, &nm, name_idx, start, end, top, ty);
            }
            "IMPL" => {
                mark_generics(&mut info, i + 1);
            }
            "LET" => {
                let mut j = i + 1;
                if tok_kind(toks, j) == "MUT" {
                    j += 1;
                }
                // Declaration names: single ident or `(a, b)` pattern.
                let mut decls: Vec<usize> = Vec::new();
                let mut after_name = j;
                if tok_kind(toks, j) == "IDENT" {
                    decls.push(j);
                    after_name = j + 1;
                } else if tok_kind(toks, j) == "LPAREN" {
                    if let Some(&rp) = matches.get(&j) {
                        for k in j + 1..rp {
                            if tok_kind(toks, k) == "IDENT"
                                && tok_kind(toks, k - 1) != "DOT"
                            {
                                decls.push(k);
                            }
                        }
                        after_name = rp + 1;
                    }
                }
                if decls.is_empty() {
                    continue;
                }
                let ty = if decls.len() == 1 && tok_kind(toks, after_name) == "COLON" {
                    let mut e = after_name + 1;
                    let mut depth = 0usize;
                    while e < n {
                        match tok_kind(toks, e) {
                            "LPAREN" | "LBRACKET" | "LT" => depth += 1,
                            "RPAREN" | "RBRACKET" | "GT" => depth = depth.saturating_sub(1),
                            "EQ" | "SEMI" if depth == 0 => break,
                            _ => {}
                        }
                        e += 1;
                    }
                    type_text(toks, after_name + 1..e)
                } else {
                    None
                };
                // Visible only after the terminating `;` so the RHS
                // reads any outer binding of the same name.
                let mut start = n;
                let mut depth = 0usize;
                let mut k = after_name;
                while k < n {
                    match tok_kind(toks, k) {
                        "LPAREN" | "LBRACE" | "LBRACKET" => depth += 1,
                        "RPAREN" | "RBRACKET" => depth = depth.saturating_sub(1),
                        "RBRACE" => {
                            if depth == 0 {
                                start = k;
                                break;
                            }
                            depth -= 1;
                        }
                        "SEMI" if depth == 0 => {
                            start = k + 1;
                            break;
                        }
                        _ => {}
                    }
                    k += 1;
                }
                let end = block_end(i);
                for d in decls {
                    let nm = toks[d].value.clone();
                    add_binding(&mut info, &nm, d, start, end, false, ty.clone());
                }
            }
            "FOR" => {
                // `for x in ... { }` / `for (k, v) in ... { }`
                let mut in_idx = None;
                let mut depth = 0usize;
                for k in i + 1..n {
                    match tok_kind(toks, k) {
                        "LPAREN" | "LBRACKET" => depth += 1,
                        "RPAREN" | "RBRACKET" => depth = depth.saturating_sub(1),
                        "IN" if depth == 0 => {
                            in_idx = Some(k);
                            break;
                        }
                        "LBRACE" | "SEMI" if depth == 0 => break,
                        _ => {}
                    }
                }
                if let Some(in_idx) = in_idx {
                    let mut body: Option<usize> = None;
                    let mut depth = 0usize;
                    for k in in_idx + 1..n {
                        match tok_kind(toks, k) {
                            "LPAREN" | "LBRACKET" => depth += 1,
                            "RPAREN" | "RBRACKET" => depth = depth.saturating_sub(1),
                            "LBRACE" if depth == 0 => {
                                body = Some(k);
                                break;
                            }
                            "SEMI" if depth == 0 => break,
                            _ => {}
                        }
                    }
                    let (start, end) = match body {
                        Some(open) => (open, matches.get(&open).copied().unwrap_or(n)),
                        None => (in_idx + 1, block_end(i)),
                    };
                    for k in i + 1..in_idx {
                        if tok_kind(toks, k) == "IDENT" {
                            let nm = toks[k].value.clone();
                            add_binding(&mut info, &nm, k, start, end, false, None);
                        }
                    }
                }
            }
            "PIPE" => {
                // Closure `|x: i64, y| body` in expression position.
                let prev_ok = i == 0
                    || matches!(
                        tok_kind(toks, i - 1),
                        "EQ" | "LPAREN" | "COMMA" | "RETURN" | "FATARROW" | "LBRACKET"
                            | "COLON" | "ARROW"
                    );
                if !prev_ok {
                    continue;
                }
                // Validate `| ident (: type)? (, ...)* |`.
                let mut params: Vec<(usize, Option<String>)> = Vec::new();
                let mut k = i + 1;
                let mut valid = true;
                let mut close = None;
                while k < n && k <= i + 64 {
                    if tok_kind(toks, k) == "PIPE" {
                        close = Some(k);
                        break;
                    }
                    if tok_kind(toks, k) != "IDENT" {
                        valid = false;
                        break;
                    }
                    let decl = k;
                    k += 1;
                    let mut ty = None;
                    if tok_kind(toks, k) == "COLON" {
                        let s = k + 1;
                        let mut depth = 0usize;
                        while k < n {
                            match tok_kind(toks, k + 1) {
                                "COMMA" | "PIPE" if depth == 0 => break,
                                "LT" | "LPAREN" | "LBRACKET" => depth += 1,
                                "GT" | "RPAREN" | "RBRACKET" => {
                                    depth = depth.saturating_sub(1)
                                }
                                _ => {}
                            }
                            k += 1;
                        }
                        ty = type_text(toks, s..k + 1);
                        k += 1;
                    }
                    params.push((decl, ty));
                    if tok_kind(toks, k) == "COMMA" {
                        k += 1;
                    } else if tok_kind(toks, k) != "PIPE" {
                        valid = false;
                        break;
                    }
                }
                if !valid {
                    continue;
                }
                if let Some(close) = close {
                    let mut body = close + 1;
                    if tok_kind(toks, body) == "ARROW" {
                        // Skip return type up to body brace/expression:
                        // type tokens are idents and type punctuation.
                        body += 1;
                        while body < n
                            && matches!(
                                tok_kind(toks, body),
                                "IDENT" | "LT" | "GT" | "COMMA" | "AMP" | "COLONCOLON"
                                    | "LBRACKET" | "RBRACKET" | "LPAREN" | "RPAREN" | "ARROW"
                            )
                            && tok_kind(toks, body) != "LBRACE"
                        {
                            // Stop before a following block brace handled
                            // below; a parenthesized type is consumed whole.
                            if tok_kind(toks, body) == "LPAREN" {
                                body = matches.get(&body).map(|c| c + 1).unwrap_or(body + 1);
                            } else {
                                body += 1;
                            }
                            if tok_kind(toks, body) == "LBRACE" {
                                break;
                            }
                        }
                    }
                    let end = if tok_kind(toks, body) == "LBRACE" {
                        matches.get(&body).copied().unwrap_or(n)
                    } else {
                        expr_end(body)
                    };
                    for (decl, ty) in params {
                        let nm = toks[decl].value.clone();
                        add_binding(&mut info, &nm, decl, close + 1, end, false, ty);
                    }
                }
            }
            "FATARROW" => {
                // Match arm: pattern is between the previous top-level
                // `{`/`,`/`=>` boundary and this `=>`.
                let mut pat_start = i;
                let mut depth = 0usize;
                let mut k = i;
                while k > 0 {
                    k -= 1;
                    match tok_kind(toks, k) {
                        "RPAREN" | "RBRACKET" => depth += 1,
                        "LPAREN" | "LBRACKET" => {
                            if depth == 0 {
                                break;
                            }
                            depth -= 1;
                        }
                        "LBRACE" | "COMMA" | "FATARROW" | "SEMI" if depth == 0 => {
                            pat_start = k + 1;
                            break;
                        }
                        "RBRACE" if depth == 0 => break,
                        _ => {}
                    }
                    if k == 0 {
                        pat_start = 0;
                    }
                }
                let body = i + 1;
                let end = if tok_kind(toks, body) == "LBRACE" {
                    matches.get(&body).copied().unwrap_or(n)
                } else {
                    expr_end(body)
                };
                for k in pat_start..i {
                    if tok_kind(toks, k) != "IDENT" {
                        continue;
                    }
                    let name = &toks[k].value;
                    let lower = name
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_lowercase() || c == '_')
                        .unwrap_or(false);
                    if !lower
                        || matches!(tok_kind(toks, k.wrapping_sub(1)), "COLONCOLON" | "DOT")
                        || matches!(tok_kind(toks, k + 1), "COLONCOLON" | "LPAREN" | "COLON")
                    {
                        continue;
                    }
                    // Guard expressions (`x if x > 0`) are references,
                    // not second bindings: only the first occurrence
                    // of a name in the pattern declares it.
                    if info.decl_of.contains_key(&k)
                        || (pat_start..k).any(|p| {
                            info.decl_of.contains_key(&p) && toks[p].value == *name
                        })
                    {
                        continue;
                    }
                    let nm = name.clone();
                    add_binding(&mut info, &nm, k, pat_start, end, false, None);
                }
            }
            "IDENT" => {
                // Enum variant declarations inside an enum body.
                if container_of(i) == Some("enum")
                    && paren_depth[i] == 0
                    && i > 0
                    && matches!(tok_kind(toks, i - 1), "LBRACE" | "COMMA")
                    && matches!(tok_kind(toks, i + 1), "COMMA" | "RBRACE" | "LPAREN" | "EQ")
                {
                    info.non_ref.entry(i).or_insert("variant");
                }
            }
            _ => {}
        }
    }
    info
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum Occ {
    Binding(usize),
    Category(&'static str),
    Unresolved,
}

fn resolve_occurrence(info: &ScopeInfo, toks: &[ailc_lexer::Token], i: usize) -> Occ {
    if let Some(&id) = info.decl_of.get(&i) {
        return Occ::Binding(id);
    }
    if let Some(&cat) = info.non_ref.get(&i) {
        return Occ::Category(cat);
    }
    let prev = if i > 0 { tok_kind(toks, i - 1) } else { "" };
    let next = tok_kind(toks, i + 1);
    if prev == "DOT" {
        return Occ::Category("field");
    }
    if prev == "COLONCOLON" {
        return Occ::Category("path");
    }
    if prev == "AT" {
        return Occ::Category("attr");
    }
    // Struct-literal / pattern field name: `{ x: ... }`, `, x: ...`.
    if next == "COLON" && matches!(prev, "LBRACE" | "COMMA") {
        return Occ::Category("field");
    }
    let name = &toks[i].value;
    let capitalized = name
        .chars()
        .next()
        .map(|c| c.is_ascii_uppercase())
        .unwrap_or(false);
    // Type position / path head / struct literal name: only a
    // top-level declaration can be meant, never a local.
    let type_position = matches!(prev, "COLON" | "ARROW" | "AS") && capitalized
        || next == "COLONCOLON"
        || (capitalized && matches!(next, "LBRACE" | "LT"));
    if type_position {
        if let Some(id) = info
            .bindings
            .iter()
            .position(|b| b.top && b.name == *name)
        {
            return Occ::Binding(id);
        }
        return Occ::Category("type");
    }
    // Innermost visible binding: latest visibility start wins; ties
    // go to the smaller interval.
    let mut best: Option<usize> = None;
    for (id, b) in info.bindings.iter().enumerate() {
        if b.name != *name || !(b.start <= i && i < b.end) {
            continue;
        }
        best = Some(match best {
            None => id,
            Some(cur) => {
                let c = &info.bindings[cur];
                if b.start > c.start || (b.start == c.start && b.end < c.end) {
                    id
                } else {
                    cur
                }
            }
        });
    }
    match best {
        Some(id) => Occ::Binding(id),
        None => Occ::Unresolved,
    }
}

/// Token indices of every occurrence of the same binding (or same
/// non-reference category / unresolved name) as the token at
/// `cursor`, in document order.
fn scoped_occurrences(
    info: &ScopeInfo,
    toks: &[ailc_lexer::Token],
    cursor: usize,
    include_decl: bool,
) -> Vec<usize> {
    let word = &toks[cursor].value;
    let target = resolve_occurrence(info, toks, cursor);
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        if t.kind != "IDENT" || t.value != *word {
            continue;
        }
        if resolve_occurrence(info, toks, i) != target {
            continue;
        }
        if !include_decl {
            if let Occ::Binding(id) = target {
                if info.bindings[id].decl == i {
                    continue;
                }
            }
        }
        out.push(i);
    }
    out
}

/// Find the IDENT token for `word` at an LSP position, if any.
fn token_at_position(
    toks: &[ailc_lexer::Token],
    text: &str,
    line0: usize,
    utf16_col0: usize,
    word: &str,
) -> Option<usize> {
    let line = text.lines().nth(line0).unwrap_or("");
    let byte_col = utf16_to_byte_col(line, utf16_col0);
    toks.iter().position(|t| {
        t.kind == "IDENT"
            && t.value == word
            && t.span.line.saturating_sub(1) == line0
            && byte_col >= t.span.col.saturating_sub(1)
            && byte_col <= t.span.col.saturating_sub(1) + word.len()
    })
}

/// textDocument/references: scope-aware. Only occurrences resolving
/// to the same binding as the one under the cursor are returned
/// (shadowing, other functions' params/locals, and locals shadowing a
/// top-level name are not conflated); the declaration itself is
/// included iff `context.includeDeclaration` is true.
fn handle_references(uri: &str, text: &str, line0: usize, char0: usize, include_decl: bool) -> String {
    let word = match word_at_position(text, line0, char0) {
        Some(w) if !KEYWORDS.contains(&w.as_str()) => w,
        _ => return "[]".to_string(),
    };
    let toks = match ailc_lexer::tokenize(text) {
        Ok(t) => t,
        Err(_) => return "[]".to_string(),
    };
    let cursor = match token_at_position(&toks, text, line0, char0, &word) {
        Some(c) => c,
        None => return "[]".to_string(),
    };
    let info = collect_scopes(&toks);
    let locs: Vec<String> = scoped_occurrences(&info, &toks, cursor, include_decl)
        .iter()
        .map(|&i| {
            let t = &toks[i];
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

/// textDocument/documentHighlight: occurrences of the same binding
/// as the identifier under the cursor in this document (scope-aware,
/// same resolution as references). Kind is Write (3) for a
/// declaration site or an assignment target (before =/+=/-=/*=/\/=/%=),
/// Read (2) otherwise.
fn handle_document_highlight(text: &str, line0: usize, char0: usize) -> String {
    let word = match word_at_position(text, line0, char0) {
        Some(w) if !KEYWORDS.contains(&w.as_str()) => w,
        _ => return "[]".to_string(),
    };
    let toks = match ailc_lexer::tokenize(text) {
        Ok(t) => t,
        Err(_) => return "[]".to_string(),
    };
    let cursor = match token_at_position(&toks, text, line0, char0, &word) {
        Some(c) => c,
        None => return "[]".to_string(),
    };
    let info = collect_scopes(&toks);
    let mut out: Vec<String> = Vec::new();
    for i in scoped_occurrences(&info, &toks, cursor, true) {
        let t = &toks[i];
        let next = tok_kind(&toks, i + 1);
        let is_write = info.decl_of.contains_key(&i)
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

// ── Inlay hints ─────────────────────────────────────────────────────────
//
// textDocument/inlayHint (LSP 3.17): two conservative hint kinds,
// only where the answer is known without full type inference — a
// wrong hint is worse than none.
//   - Type hints (kind 1, `: T` after the binding name) for `let`
//     bindings without an annotation whose initializer is a literal
//     (i64/f64/bool/str), a numeric-literal arithmetic expression, a
//     comparison/logical expression (bool), a call to a uniquely
//     declared local function with a declared return type, a cast
//     (`as T`), a struct literal of a declared struct, or a single
//     identifier whose binding type is annotated or was itself
//     inferred by these rules earlier in the file.
//   - Parameter-name hints (kind 2, `name:` before the argument) at
//     call sites of uniquely declared local functions, skipping
//     `self`, arguments that are already an identifier of the same
//     name, shadowed callees, method calls, and builtins/imports
//     (no local signature to name parameters from).
// Hints are restricted to the requested range; positions are UTF-16.

fn handle_inlay_hint(
    text: &str,
    range_start: (usize, usize),
    range_end: (usize, usize),
) -> String {
    let toks = match ailc_lexer::tokenize(text) {
        Ok(t) => t,
        Err(_) => return "[]".to_string(),
    };
    let prog = match ailc_parser::parse(&toks) {
        Ok(p) => p,
        Err(_) => return "[]".to_string(),
    };
    // Unique local function signatures by name; ambiguous names
    // (e.g. same-named methods on different types) get no hints.
    let mut sigs: HashMap<String, Option<(Vec<String>, String)>> = HashMap::new();
    let add_sig = |f: &ailc_parser::FnDecl, sigs: &mut HashMap<String, Option<(Vec<String>, String)>>| {
        let params: Vec<String> = f
            .param_types
            .iter()
            .map(|(n, _)| n.clone())
            .filter(|n| n != "self")
            .collect();
        let sig = (params, f.return_type.clone());
        match sigs.get(&f.name) {
            None => {
                sigs.insert(f.name.clone(), Some(sig));
            }
            Some(Some(existing)) if *existing != sig => {
                sigs.insert(f.name.clone(), None);
            }
            _ => {}
        }
    };
    for f in prog.functions.iter().chain(prog.extern_fns.iter()) {
        add_sig(f, &mut sigs);
    }
    for imp in &prog.impls {
        for m in &imp.methods {
            add_sig(m, &mut sigs);
        }
    }
    for t in &prog.traits {
        for m in &t.methods {
            add_sig(m, &mut sigs);
        }
    }
    let struct_names: std::collections::HashSet<&str> =
        prog.structs.iter().map(|s| s.name.as_str()).collect();
    let info = collect_scopes(&toks);
    let matches = bracket_matches(&toks);
    let n = toks.len();

    // (line0, utf16_col, label, kind, padding_right)
    let mut hints: Vec<(usize, usize, String, u32, bool)> = Vec::new();
    let pos_of = |tok_idx: usize, byte_extra: usize| -> (usize, usize) {
        let t = &toks[tok_idx];
        let line0 = t.span.line.saturating_sub(1);
        let line = text.lines().nth(line0).unwrap_or("");
        (
            line0,
            byte_to_utf16_col(line, t.span.col.saturating_sub(1) + byte_extra),
        )
    };

    // Type hints for unannotated `let` bindings, in document order so
    // `let b = a;` can reuse a type inferred for `a` above.
    let mut inferred_ty: HashMap<usize, String> = HashMap::new();
    for i in 0..n {
        if tok_kind(&toks, i) != "LET" {
            continue;
        }
        let mut j = i + 1;
        if tok_kind(&toks, j) == "MUT" {
            j += 1;
        }
        if tok_kind(&toks, j) != "IDENT" || tok_kind(&toks, j + 1) != "EQ" {
            continue; // annotated, destructuring, or malformed: no hint
        }
        // Initializer token range [rhs, semi).
        let rhs = j + 2;
        let mut semi = rhs;
        let mut depth = 0usize;
        while semi < n {
            match tok_kind(&toks, semi) {
                "LPAREN" | "LBRACE" | "LBRACKET" => depth += 1,
                "RPAREN" | "RBRACKET" => depth = depth.saturating_sub(1),
                "RBRACE" => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                "SEMI" if depth == 0 => break,
                _ => {}
            }
            semi += 1;
        }
        if rhs >= semi {
            continue;
        }
        let ty: Option<String> = infer_let_type(
            &toks, rhs, semi, &info, &sigs, &struct_names, &matches, &inferred_ty,
        );
        if let Some(ty) = ty {
            if let Some(&bid) = info.decl_of.get(&j) {
                inferred_ty.insert(bid, ty.clone());
            }
            let (line0, col) = pos_of(j, toks[j].value.len());
            hints.push((line0, col, format!(": {}", ty), 1, false));
        }
    }

    // Parameter-name hints at call sites.
    for i in 0..n {
        if tok_kind(&toks, i) != "IDENT" || tok_kind(&toks, i + 1) != "LPAREN" {
            continue;
        }
        let prev = if i > 0 { tok_kind(&toks, i - 1) } else { "" };
        if matches!(prev, "FN" | "DOT" | "COLONCOLON" | "AT") {
            continue;
        }
        let sig = match sigs.get(&toks[i].value) {
            Some(Some(sig)) => sig.clone(),
            _ => continue,
        };
        // Callee must resolve to the top-level declaration, not a
        // local/parameter shadowing it.
        match resolve_occurrence(&info, &toks, i) {
            Occ::Binding(id) if info.bindings[id].top => {}
            _ => continue,
        }
        let rp = match matches.get(&(i + 1)) {
            Some(&rp) => rp,
            None => continue,
        };
        // Argument ranges split on top-level commas.
        let mut args: Vec<(usize, usize)> = Vec::new();
        let mut seg = i + 2;
        let mut depth = 0usize;
        for k in i + 2..rp {
            match tok_kind(&toks, k) {
                "LPAREN" | "LBRACE" | "LBRACKET" => depth += 1,
                "RPAREN" | "RBRACE" | "RBRACKET" => depth = depth.saturating_sub(1),
                "COMMA" if depth == 0 => {
                    args.push((seg, k));
                    seg = k + 1;
                }
                _ => {}
            }
        }
        args.push((seg, rp));
        for (arg_idx, (s, e)) in args.iter().enumerate() {
            let param = match sig.0.get(arg_idx) {
                Some(p) if !p.is_empty() && p != "_" => p,
                _ => continue,
            };
            if s >= e {
                continue;
            }
            // Argument already named like the parameter: no hint.
            if e - s == 1 && tok_kind(&toks, *s) == "IDENT" && toks[*s].value == *param {
                continue;
            }
            let (line0, col) = pos_of(*s, 0);
            hints.push((line0, col, format!("{}:", param), 2, true));
        }
    }

    hints.retain(|(line0, col, _, _, _)| {
        (*line0, *col) >= range_start && (*line0, *col) < range_end
    });
    hints.sort_by(|a, b| (a.0, a.1, a.3).cmp(&(b.0, b.1, b.3)));
    let items: Vec<String> = hints
        .iter()
        .map(|(line0, col, label, kind, pad_right)| {
            format!(
                "{{\"position\":{{\"line\":{},\"character\":{}}},\"label\":\"{}\",\"kind\":{},\"paddingLeft\":false,\"paddingRight\":{}}}",
                line0,
                col,
                esc_json(label),
                kind,
                pad_right
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

/// Conservative initializer type inference for inlay hints; see
/// `handle_inlay_hint` for the exact rules. Returns None whenever
/// the type is not certain from the initializer alone.
#[allow(clippy::too_many_arguments)]
fn infer_let_type(
    toks: &[ailc_lexer::Token],
    rhs: usize,
    semi: usize,
    info: &ScopeInfo,
    sigs: &HashMap<String, Option<(Vec<String>, String)>>,
    struct_names: &std::collections::HashSet<&str>,
    matches: &HashMap<usize, usize>,
    inferred_ty: &HashMap<usize, String>,
) -> Option<String> {
    let len = semi - rhs;
    // Cast: `<expr> as T` at top level.
    {
        let mut depth = 0usize;
        for k in rhs..semi {
            match tok_kind(toks, k) {
                "LPAREN" | "LBRACE" | "LBRACKET" => depth += 1,
                "RPAREN" | "RBRACE" | "RBRACKET" => depth = depth.saturating_sub(1),
                "AS" if depth == 0 => {
                    return type_text(toks, k + 1..semi);
                }
                _ => {}
            }
        }
    }
    // Single literal / identifier.
    if len == 1 {
        return match tok_kind(toks, rhs) {
            "INT" => Some("i64".to_string()),
            "FLOAT" => Some("f64".to_string()),
            "STRING" => Some("str".to_string()),
            "TRUE" | "FALSE" => Some("bool".to_string()),
            "IDENT" => match resolve_occurrence(info, toks, rhs) {
                Occ::Binding(id) => info.bindings[id]
                    .ty
                    .clone()
                    .or_else(|| inferred_ty.get(&id).cloned()),
                _ => None,
            },
            _ => None,
        };
    }
    // Unary minus on a numeric literal.
    if len == 2 && tok_kind(toks, rhs) == "MINUS" {
        return match tok_kind(toks, rhs + 1) {
            "INT" => Some("i64".to_string()),
            "FLOAT" => Some("f64".to_string()),
            _ => None,
        };
    }
    // Call to a uniquely declared local function: declared return type.
    if tok_kind(toks, rhs) == "IDENT"
        && tok_kind(toks, rhs + 1) == "LPAREN"
        && matches.get(&(rhs + 1)) == Some(&(semi - 1))
    {
        if let Occ::Binding(id) = resolve_occurrence(info, toks, rhs) {
            if info.bindings[id].top {
                if let Some(Some((_, ret))) = sigs.get(&toks[rhs].value) {
                    if !ret.is_empty() && ret != "void" && ret.len() <= 40 {
                        return Some(ret.clone());
                    }
                }
            }
        }
        return None;
    }
    // Struct literal of a declared struct.
    if tok_kind(toks, rhs) == "IDENT"
        && tok_kind(toks, rhs + 1) == "LBRACE"
        && matches.get(&(rhs + 1)) == Some(&(semi - 1))
        && struct_names.contains(toks[rhs].value.as_str())
    {
        return Some(toks[rhs].value.clone());
    }
    // Top-level comparison/logical operator: bool. Numeric-literal
    // arithmetic: f64 if any float literal, else i64.
    let mut depth = 0usize;
    let mut all_numeric = true;
    let mut any_float = false;
    let mut any_number = false;
    for k in rhs..semi {
        match tok_kind(toks, k) {
            "LPAREN" | "LBRACKET" => depth += 1,
            "RPAREN" | "RBRACKET" => depth = depth.saturating_sub(1),
            "EQEQ" | "NEQ" | "LT" | "GT" | "LE" | "GE" | "ANDAND" | "OROR"
                if depth == 0 =>
            {
                return Some("bool".to_string());
            }
            "INT" => any_number = true,
            "FLOAT" => {
                any_number = true;
                any_float = true;
            }
            "PLUS" | "MINUS" | "STAR" | "SLASH" | "PERCENT" => {}
            _ => all_numeric = false,
        }
    }
    if all_numeric && any_number {
        return Some(if any_float { "f64" } else { "i64" }.to_string());
    }
    None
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

/// Range formatting (`textDocument/rangeFormatting`) via the same
/// canonical formatter as document formatting, through its line map
/// (`ailc_tools::format_source_mapped`) so the rules cannot fork:
/// the formatted lines for the requested input lines are exactly the
/// lines full formatting would produce for them (brace depth and
/// block-comment state from preceding lines included; string/comment
/// interiors verbatim, so a range inside a string or comment can
/// only change that line's indentation, never its contents).
///
/// Semantics, chosen to match this server's existing handlers:
/// - The range expands to whole lines (the formatter is line-based);
///   an end at column 0 excludes that line, and an empty range
///   formats the single line it sits on.
/// - A range covering the whole document delegates to
///   `handle_formatting`, so it returns the full-formatting result.
/// - Already-formatted ranges return [] (same no-op as full
///   formatting); a reversed range also returns [] rather than an
///   error (handlers here fall back to []/null on bad input).
/// - Out-of-bounds lines/characters clamp to the document (same
///   clamping as `utf16_to_byte_col`); positions are UTF-16, which
///   matters for the edit end on an emoji/Persian final line.
/// - Blank runs inside the range collapse like full formatting;
///   lines outside the range are never touched, so a blank run
///   straddling the boundary may stay duplicated on the outside.
/// - When the range reaches the final line, the canonical trailing
///   newline is ensured; otherwise the newline after the range is
///   left as-is. `options` (tabSize/insertSpaces) are ignored, as in
///   document formatting: the canonical style is fixed 4 spaces.
/// - Line endings: a partial range preserves the document's CRLF
///   endings (the edit's newText uses `\r\n` when the touched lines
///   do, and an already-formatted CRLF range is []), so formatting a
///   selection never leaves mixed endings. A whole-document range
///   delegates to full formatting, which normalizes to LF like
///   `ailc-rs fmt`.
fn handle_range_formatting(
    text: &str,
    start: (usize, usize),
    end: (usize, usize),
) -> String {
    let n = text.split('\n').count();
    let (first, last) = match normalize_format_range(n, start, end) {
        Some(v) => v,
        None => return "[]".to_string(),
    };
    if first == 0 && last >= n - 1 {
        return handle_formatting(text);
    }
    match range_format_edit(text, first, last) {
        Some(edit) => format!("[{}]", edit),
        None => "[]".to_string(),
    }
}

/// Multi-range formatting (`textDocument/rangesFormatting`, LSP 3.18):
/// each range gets exactly the single-range semantics above, with
/// three set-level rules so the returned edits are always applicable
/// together (LSP forbids overlapping edits):
/// - Ranges are normalized to whole lines, sorted, and overlapping,
///   duplicate, or adjacent ranges merge into one span (adjacent
///   ranges are one contiguous selection).
/// - Reversed ranges are dropped; already-formatted spans produce no
///   edit. An empty `ranges` list is [] (no-op, not an error).
/// - If the merged spans are a single span covering the whole
///   document (same test as single-range), it delegates to
///   `handle_formatting`. Edits are returned in ascending line order
///   regardless of input order; CRLF preservation is per span.
fn handle_ranges_formatting(
    text: &str,
    ranges: &[((usize, usize), (usize, usize))],
) -> String {
    let n = text.split('\n').count();
    let mut spans: Vec<(usize, usize)> = ranges
        .iter()
        .filter_map(|(s, e)| normalize_format_range(n, *s, *e))
        .collect();
    spans.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (first, last) in spans {
        match merged.last_mut() {
            Some((_, prev_last)) if first <= *prev_last + 1 => {
                *prev_last = (*prev_last).max(last);
            }
            _ => merged.push((first, last)),
        }
    }
    if merged.len() == 1 && merged[0].0 == 0 && merged[0].1 >= n - 1 {
        return handle_formatting(text);
    }
    let edits: Vec<String> = merged
        .iter()
        .filter_map(|(first, last)| range_format_edit(text, *first, *last))
        .collect();
    format!("[{}]", edits.join(","))
}

/// Normalize a requested range to whole lines `(first, last)`, or
/// `None` for a reversed range. Out-of-bounds lines clamp; an end at
/// column 0 excludes that line; an empty range is its single line.
fn normalize_format_range(
    n: usize,
    start: (usize, usize),
    end: (usize, usize),
) -> Option<(usize, usize)> {
    if start > end {
        return None;
    }
    let first = start.0.min(n - 1);
    let end_line = end.0.min(n - 1);
    let last = if end.1 == 0 && end_line > first {
        end_line - 1
    } else {
        end_line
    };
    Some((first, last))
}

/// One whole-line formatting edit for lines `first..=last`, or `None`
/// when already formatted. Caller handles whole-document delegation.
fn range_format_edit(text: &str, first: usize, last: usize) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let n = lines.len();
    let (formatted, map) = ailc_tools::format_source_mapped(text);
    let mut fmt_lines: Vec<&str> = formatted.split('\n').collect();
    fmt_lines.pop(); // final empty element after the trailing newline
    let mut new_lines: Vec<&str> = Vec::new();
    for i in first..=last {
        if let Some(Some(j)) = map.get(i) {
            if let Some(l) = fmt_lines.get(*j) {
                new_lines.push(l);
            }
        }
    }
    // Preserve CRLF: `lines` come from split('\n'), so a CRLF line
    // still carries its '\r'. The ensured trailing newline at EOF
    // also follows the document ending when the final line itself
    // has no terminator yet.
    let eol = if lines[first..=last].iter().any(|l| l.ends_with('\r'))
        || (last + 1 >= n && text.contains("\r\n"))
    {
        "\r\n"
    } else {
        "\n"
    };
    let joined = new_lines.join(eol);
    // Edit span covers whole lines including their newlines, except
    // at EOF where it ends at the final line's UTF-16 length.
    let (end_pos, new_text, orig_span) = if last + 1 < n {
        let new_text = if joined.is_empty() {
            String::new()
        } else {
            format!("{}{}", joined, eol)
        };
        (
            (last + 1, 0),
            new_text,
            format!("{}\n", lines[first..=last].join("\n")),
        )
    } else {
        let new_text = if joined.is_empty() {
            String::new()
        } else {
            format!("{}{}", joined, eol)
        };
        (
            (last, utf16_len(lines[last])),
            new_text,
            lines[first..=last].join("\n"),
        )
    };
    if new_text == orig_span {
        return None;
    }
    Some(format!(
        "{{\"range\":{{\"start\":{{\"line\":{},\"character\":0}},\"end\":{{\"line\":{},\"character\":{}}}}},\"newText\":\"{}\"}}",
        first,
        end_pos.0,
        end_pos.1,
        esc_json(&new_text)
    ))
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

const INITIALIZE_RESULT_JSON: &str = r#"{"capabilities":{"textDocumentSync":{"openClose":true,"change":2,"save":{"includeText":true}},"definitionProvider":true,"hoverProvider":true,"codeActionProvider":{"codeActionKinds":["quickfix"]},"documentSymbolProvider":true,"completionProvider":{"triggerCharacters":[".","@"]},"referencesProvider":true,"renameProvider":{"prepareProvider":true},"documentHighlightProvider":true,"foldingRangeProvider":true,"selectionRangeProvider":true,"inlayHintProvider":true,"codeLensProvider":{"resolveProvider":false},"workspaceSymbolProvider":true,"signatureHelpProvider":{"triggerCharacters":["(",","]},"documentFormattingProvider":true,"documentRangeFormattingProvider":{"rangesSupport":true},"semanticTokensProvider":{"legend":{"tokenTypes":["keyword","function","variable","type","string","number","comment","parameter","property","enumMember"],"tokenModifiers":[]},"full":true}},"serverInfo":{"name":"ailc-rs","version":"2.0.1"}}"#;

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
            "textDocument/codeLens" => {
                if let Some(id_s) = id_opt {
                    let result = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str())
                        .and_then(|uri| {
                            docs.get(uri).map(|text| handle_code_lens(uri, text))
                        })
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
                    let include_decl = params
                        .and_then(|p| p.get("context"))
                        .and_then(|v| v.as_obj())
                        .and_then(|c| c.get("includeDeclaration"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    let result = extract_uri_pos(params)
                        .and_then(|(uri, line0, char0)| {
                            docs.get(&uri).map(|text| {
                                handle_references(&uri, text, line0, char0, include_decl)
                            })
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
            "textDocument/rangeFormatting" => {
                if let Some(id_s) = id_opt {
                    let uri = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str())
                        .map(|u| u.to_string());
                    let pos = |key: &str| -> Option<(usize, usize)> {
                        let o = params?
                            .get("range")?
                            .as_obj()?
                            .get(key)?
                            .as_obj()?;
                        Some((
                            o.get("line")?.as_u64()? as usize,
                            o.get("character")?.as_u64()? as usize,
                        ))
                    };
                    let result = match (uri, pos("start"), pos("end")) {
                        (Some(u), Some(s), Some(e)) => docs
                            .get(&u)
                            .map(|text| handle_range_formatting(text, s, e))
                            .unwrap_or_else(|| "[]".to_string()),
                        _ => "[]".to_string(),
                    };
                    let resp = jsonrpc_ok(&id_s, &result);
                    let _ = write_lsp_message(&mut out, &resp);
                }
            }
            "textDocument/rangesFormatting" => {
                if let Some(id_s) = id_opt {
                    let uri = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str())
                        .map(|u| u.to_string());
                    // Malformed range entries are skipped, matching
                    // this server's []-on-bad-input convention.
                    let ranges: Vec<((usize, usize), (usize, usize))> = params
                        .and_then(|p| p.get("ranges"))
                        .and_then(|v| v.as_arr())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|r| {
                                    let o = r.as_obj()?;
                                    let pos = |key: &str| -> Option<(usize, usize)> {
                                        let p = o.get(key)?.as_obj()?;
                                        Some((
                                            p.get("line")?.as_u64()? as usize,
                                            p.get("character")?.as_u64()? as usize,
                                        ))
                                    };
                                    Some((pos("start")?, pos("end")?))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let result = uri
                        .and_then(|u| {
                            docs.get(&u)
                                .map(|text| handle_ranges_formatting(text, &ranges))
                        })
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
            "textDocument/inlayHint" => {
                if let Some(id_s) = id_opt {
                    let uri = params
                        .and_then(|p| p.get("textDocument"))
                        .and_then(|v| v.as_obj())
                        .and_then(|td| td.get("uri"))
                        .and_then(|v| v.as_str())
                        .map(|u| u.to_string());
                    let pos = |key: &str| -> (usize, usize) {
                        params
                            .and_then(|p| p.get("range"))
                            .and_then(|v| v.as_obj())
                            .and_then(|r| r.get(key))
                            .and_then(|v| v.as_obj())
                            .map(|o| {
                                (
                                    o.get("line").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                                    o.get("character").and_then(|v| v.as_u64()).unwrap_or(0)
                                        as usize,
                                )
                            })
                            .unwrap_or((0, 0))
                    };
                    let (range_start, range_end) = (pos("start"), pos("end"));
                    let result = uri
                        .and_then(|u| {
                            docs.get(&u)
                                .map(|text| handle_inlay_hint(text, range_start, range_end))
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
