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
const SERVER_VERSION: &str = "1.0.0";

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
    let lines: Vec<&str> = text.lines().collect();
    let items: Vec<String> = diags
        .iter()
        .map(|d| {
            let line0 = d.line.saturating_sub(1);
            let col0 = d.col.saturating_sub(1);
            let line_len = lines.get(line0).map(|l| l.len()).unwrap_or(0);
            let start_char = col0.min(line_len);
            let end_char = if line_len > start_char {
                // Highlight the token at start_char or to end of line
                let slice = &lines[line0][start_char..];
                let tok_len = slice
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .count();
                if tok_len > 0 {
                    (start_char + tok_len).min(line_len)
                } else {
                    (start_char + 1).min(line_len)
                }
            } else {
                start_char
            };
            let full_msg = if d.fix.is_empty() {
                d.msg.clone()
            } else {
                format!("{} (fix: {})", d.msg, d.fix)
            };
            format!(
                "{{\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"severity\":1,\"code\":\"{}\",\"source\":\"ailc-rs\",\"message\":\"{}\"}}",
                line0,
                start_char,
                line0,
                end_char,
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

fn word_at_position(text: &str, line0: usize, char0: usize) -> Option<String> {
    let line = text.lines().nth(line0)?;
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
    let prefix = if f.is_pub { "pub fn" } else { "fn" };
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

fn lsp_range_json(line0: usize, start_col: usize, end_col: usize) -> String {
    format!(
        "{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}",
        line0, start_col, line0, end_col
    )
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
        let r = lsp_range_json(l, c0, c1);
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
        let r = lsp_range_json(l, c0, c1);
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
        let r = lsp_range_json(l, c0, c1);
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
        let r = lsp_range_json(l, c0, c1);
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
        let r = lsp_range_json(l, c0, c1);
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
            let r = lsp_range_json(l, c0, c1);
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
                    lsp_range_json(l, c0, c1)
                );
            }
            if prog.structs.iter().any(|s| s.name == word) {
                let (l, c0, c1) = find_decl_span_in_text(text, "struct", &word);
                return format!(
                    "{{\"uri\":\"{}\",\"range\":{}}}",
                    esc_json(uri),
                    lsp_range_json(l, c0, c1)
                );
            }
            if prog.enums.iter().any(|e| e.name == word) {
                let (l, c0, c1) = find_decl_span_in_text(text, "enum", &word);
                return format!(
                    "{{\"uri\":\"{}\",\"range\":{}}}",
                    esc_json(uri),
                    lsp_range_json(l, c0, c1)
                );
            }
            if prog.traits.iter().any(|t| t.name == word) {
                let (l, c0, c1) = find_decl_span_in_text(text, "trait", &word);
                return format!(
                    "{{\"uri\":\"{}\",\"range\":{}}}",
                    esc_json(uri),
                    lsp_range_json(l, c0, c1)
                );
            }
            if prog.consts.iter().any(|c| c.name == word) {
                let (l, c0, c1) = find_decl_span_in_text(text, "const", &word);
                return format!(
                    "{{\"uri\":\"{}\",\"range\":{}}}",
                    esc_json(uri),
                    lsp_range_json(l, c0, c1)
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
                    lsp_range_json(l, c0, c1)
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
    let end_char = lines.last().map(|l| l.len()).unwrap_or(0);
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

// ── Main LSP Server Loop ────────────────────────────────────────────────

const INITIALIZE_RESULT_JSON: &str = r#"{"capabilities":{"textDocumentSync":{"openClose":true,"change":1,"save":{"includeText":true}},"definitionProvider":true,"hoverProvider":true,"codeActionProvider":{"codeActionKinds":["quickfix"]},"documentSymbolProvider":true},"serverInfo":{"name":"ailc-rs","version":"1.0.0"}}"#;

pub fn run_lsp_stdio() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut out = stdout.lock();

    let mut docs: HashMap<String, String> = HashMap::new();
    let mut shutdown_requested = false;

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
                        if let Some(last_text) = changes
                            .last()
                            .and_then(|c| c.as_obj())
                            .and_then(|c| c.get("text"))
                            .and_then(|v| v.as_str())
                        {
                            docs.insert(uri.to_string(), last_text.to_string());
                            let res = analyze_buffer(uri, last_text);
                            let diag_params =
                                build_publish_diagnostics_json(uri, last_text, &res.diags);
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
