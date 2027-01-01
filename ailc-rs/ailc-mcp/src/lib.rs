//! AIL v4.12.0 Zero-Dependency Built-in stdio MCP (Model Context Protocol) Server (`ailc-mcp`).
//! Compiles directly via `rustc` in `ailc-rs/build.sh` with zero external crates.
//!
//! Protocol: JSON-RPC 2.0 over newline-delimited stdio.
//! Stdout hygiene: ONLY valid JSON-RPC 2.0 messages are written to stdout; child process
//! outputs are captured and returned inside JSON-RPC tool responses.

extern crate ailc_borrow;
extern crate ailc_codegen;
extern crate ailc_hir;
extern crate ailc_lexer;
extern crate ailc_parser;
extern crate ailc_pkg;
extern crate ailc_tools;
extern crate ailc_typeck;

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_JSON_DEPTH: usize = 64;
const SERVER_NAME: &str = "ailc-rs";
const SERVER_VERSION: &str = "2.0.1";
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const EMBEDDED_SPEC_MINI: &str = include_str!("../../../AIL_SPEC_MINI.md");

// ── Hardened Minimal JSON Value & Parser ────────────────────────────────

#[derive(Debug, Clone)]
pub enum JsonVal {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(HashMap<String, JsonVal>),
}

impl JsonVal {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            JsonVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            JsonVal::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_obj(&self) -> Option<&HashMap<String, JsonVal>> {
        match self {
            JsonVal::Obj(m) => Some(m),
            _ => None,
        }
    }

    pub fn as_arr(&self) -> Option<&Vec<JsonVal>> {
        match self {
            JsonVal::Arr(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            JsonVal::Num(n) => n.parse::<u64>().ok(),
            _ => None,
        }
    }

    pub fn to_json_id(&self) -> String {
        match self {
            JsonVal::Null => "null".to_string(),
            JsonVal::Num(n) => n.clone(),
            JsonVal::Str(s) => format!("\"{}\"", esc_json(s)),
            _ => "null".to_string(),
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonVal, String> {
        if depth > MAX_JSON_DEPTH {
            return Err("JSON nesting depth limit exceeded".to_string());
        }
        self.skip_ws();
        let b = self.peek().ok_or_else(|| "unexpected end of JSON".to_string())?;
        match b {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => self.parse_string().map(JsonVal::Str),
            b't' => self.expect_lit(b"true", JsonVal::Bool(true)),
            b'f' => self.expect_lit(b"false", JsonVal::Bool(false)),
            b'n' => self.expect_lit(b"null", JsonVal::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(format!("unexpected byte '{}' at offset {}", b as char, self.pos)),
        }
    }

    fn expect_lit(&mut self, lit: &[u8], val: JsonVal) -> Result<JsonVal, String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(format!("invalid literal at offset {}", self.pos))
        }
    }

    fn parse_number(&mut self) -> Result<JsonVal, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut digits = 0usize;
        while let Some(b'0'..=b'9') = self.peek() {
            self.pos += 1;
            digits += 1;
        }
        if digits == 0 {
            return Err(format!("invalid number at offset {}", start));
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            let mut fdigits = 0usize;
            while let Some(b'0'..=b'9') = self.peek() {
                self.pos += 1;
                fdigits += 1;
            }
            if fdigits == 0 {
                return Err(format!("invalid float at offset {}", start));
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            let mut edigits = 0usize;
            while let Some(b'0'..=b'9') = self.peek() {
                self.pos += 1;
                edigits += 1;
            }
            if edigits == 0 {
                return Err(format!("invalid exponent at offset {}", start));
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid UTF-8 in number".to_string())?;
        Ok(JsonVal::Num(s.to_string()))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err(format!("expected '\"' at offset {}", self.pos));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                if self.pos >= self.bytes.len() {
                    return Err("unterminated escape sequence".to_string());
                }
                let esc = self.bytes[self.pos];
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        if self.pos + 4 > self.bytes.len() {
                            return Err("short \\u escape".to_string());
                        }
                        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                            .map_err(|_| "invalid \\u hex".to_string())?;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| "invalid \\u hex digits".to_string())?;
                        self.pos += 4;
                        if (0xD800..0xDC00).contains(&code) {
                            // High surrogate: combine with a following
                            // \uDC00-\uDFFF escape (clients that escape
                            // astral chars, e.g. emoji, send pairs);
                            // a lone surrogate becomes U+FFFD.
                            let lo = if self.pos + 6 <= self.bytes.len()
                                && &self.bytes[self.pos..self.pos + 2] == b"\\u"
                            {
                                std::str::from_utf8(
                                    &self.bytes[self.pos + 2..self.pos + 6],
                                )
                                .ok()
                                .and_then(|h| u32::from_str_radix(h, 16).ok())
                                .filter(|c| (0xDC00..0xE000).contains(c))
                            } else {
                                None
                            };
                            match lo {
                                Some(lo) => {
                                    self.pos += 6;
                                    let cp = 0x10000
                                        + ((code - 0xD800) << 10)
                                        + (lo - 0xDC00);
                                    out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                                }
                                None => out.push('\u{FFFD}'),
                            }
                        } else if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        } else {
                            out.push('\u{FFFD}');
                        }
                    }
                    _ => return Err(format!("unknown escape \\{}", esc as char)),
                }
            } else if b < 0x20 {
                return Err(format!("unescaped control byte 0x{:02x}", b));
            } else if b < 0x80 {
                // Bulk-copy the ASCII run. Validating the whole remaining
                // input per char (the old code) made parsing O(n^2): a
                // 1 MiB string took ~18 s.
                let start = self.pos;
                while self.pos < self.bytes.len() {
                    let c = self.bytes[self.pos];
                    if !(0x20..0x80).contains(&c) || c == b'"' || c == b'\\' {
                        break;
                    }
                    self.pos += 1;
                }
                let chunk = std::str::from_utf8(&self.bytes[start..self.pos])
                    .map_err(|_| "invalid UTF-8 in string".to_string())?;
                out.push_str(chunk);
            } else {
                // Decode one multi-byte UTF-8 char from a bounded slice
                // (at most 4 bytes), keeping the scan linear.
                let width = if b >= 0xF0 {
                    4
                } else if b >= 0xE0 {
                    3
                } else if b >= 0xC0 {
                    2
                } else {
                    return Err("invalid UTF-8 in string".to_string());
                };
                let end = self.pos + width;
                if end > self.bytes.len() {
                    return Err("invalid UTF-8 in string".to_string());
                }
                let s = std::str::from_utf8(&self.bytes[self.pos..end])
                    .map_err(|_| "invalid UTF-8 in string".to_string())?;
                let ch = s.chars().next().ok_or_else(|| "unexpected EOF".to_string())?;
                if ch.len_utf8() != width {
                    return Err("invalid UTF-8 in string".to_string());
                }
                out.push(ch);
                self.pos = end;
            }
        }
        Err("unterminated JSON string".to_string())
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonVal, String> {
        self.pos += 1; // skip '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Arr(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Arr(items));
                }
                _ => return Err(format!("expected ',' or ']' at offset {}", self.pos)),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonVal, String> {
        self.pos += 1; // skip '{'
        let mut map = HashMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Obj(map));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' at offset {}", self.pos));
            }
            self.pos += 1;
            let val = self.parse_value(depth)?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Obj(map));
                }
                _ => return Err(format!("expected ',' or '}}' at offset {}", self.pos)),
            }
        }
    }
}

pub fn parse_json(input: &str) -> Result<JsonVal, String> {
    let mut p = JsonParser::new(input);
    let val = p.parse_value(0)?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(format!("trailing bytes at offset {}", p.pos));
    }
    Ok(val)
}

pub fn esc_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            _ => out.push(c),
        }
    }
    out
}

pub fn jsonrpc_ok(id_json: &str, result_json: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
        id_json, result_json
    )
}

pub fn jsonrpc_err(id_json: &str, code: i32, msg: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"error\":{{\"code\":{},\"message\":\"{}\"}}}}",
        id_json,
        code,
        esc_json(msg)
    )
}

fn mcp_tool_result(text: &str, is_error: bool) -> String {
    format!(
        "{{\"content\":[{{\"type\":\"text\",\"text\":\"{}\"}}],\"isError\":{}}}",
        esc_json(text),
        if is_error { "true" } else { "false" }
    )
}

// ── Shared Compiler Helpers ─────────────────────────────────────────────

fn format_diags_compact(diags: &[ailc_parser::Diag]) -> String {
    let items: Vec<String> = diags
        .iter()
        .map(|d| {
            format!(
                "{{\"c\":\"{}\",\"l\":{},\"col\":{},\"m\":\"{}\",\"fix\":\"{}\"}}",
                d.code,
                d.line,
                d.col,
                esc_json(&d.msg),
                esc_json(&d.fix),
            )
        })
        .collect();
    format!("{{\"ok\":false,\"e\":[{}]}}", items.join(","))
}

fn run_frontend_checks(
    path: &Path,
    load_opts: &ailc_hir::HirLoadOptions,
) -> Result<ailc_hir::HirProgram, Vec<ailc_parser::Diag>> {
    let hir = ailc_hir::load_and_lower(path, load_opts)?;
    let mut diags = ailc_parser::check_symbols_and_arity(&hir.merged);
    for d in ailc_typeck::check_program(&hir.merged).diags {
        if !diags
            .iter()
            .any(|x| x.code == d.code && x.line == d.line && x.col == d.col)
        {
            diags.push(d);
        }
    }
    for d in ailc_borrow::check_borrows(&hir.merged) {
        if !diags
            .iter()
            .any(|x| x.code == d.code && x.line == d.line && x.col == d.col)
        {
            diags.push(d);
        }
    }
    if !diags.is_empty() {
        return Err(diags);
    }
    Ok(hir)
}

fn find_repo_root(hint: Option<&Path>) -> Option<PathBuf> {
    if let Ok(home) = env::var("AIL_HOME") {
        let p = PathBuf::from(home);
        if p.join("runtime/src/ail_runtime.c").is_file() {
            return Some(p);
        }
    }
    if let Some(p) = hint {
        let mut cur = if p.is_file() {
            p.parent().unwrap_or(Path::new(".")).to_path_buf()
        } else {
            p.to_path_buf()
        };
        for _ in 0..8 {
            if cur.join("runtime/src/ail_runtime.c").is_file() {
                return Some(cur);
            }
            if !cur.pop() {
                break;
            }
        }
    }
    if let Ok(mut cur) = env::current_dir() {
        for _ in 0..8 {
            if cur.join("runtime/src/ail_runtime.c").is_file() {
                return Some(cur);
            }
            if !cur.pop() {
                break;
            }
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            for rel in ["../share/ail", "share/ail"] {
                let cand = bin_dir.join(rel);
                if cand.join("runtime/src/ail_runtime.c").is_file() {
                    return Some(cand);
                }
            }
        }
        let mut cur = exe;
        for _ in 0..8 {
            if cur.join("runtime/src/ail_runtime.c").is_file() {
                return Some(cur);
            }
            if !cur.pop() {
                break;
            }
        }
    }
    if let Ok(home) = env::var("HOME") {
        let cand = PathBuf::from(home).join(".local/share/ail");
        if cand.join("runtime/src/ail_runtime.c").is_file() {
            return Some(cand);
        }
    }
    None
}

fn unique_tmp_stem(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    env::temp_dir().join(format!("{}_{}_{}", prefix, process::id(), nanos))
}

/// Compile + link generated C under one shared deadline
/// (`compile_timeout_ms` covers both stages together) and a per-stream
/// output cap on compiler diagnostics. A stage that exceeds the
/// remaining budget has its whole process group killed (the compiler
/// driver spawns cc1/as/ld children).
fn compile_c_to_bin(
    c_path: &Path,
    out_bin: &Path,
    runtime_dir: &Path,
    release: bool,
    compile_timeout_ms: u64,
    cap: usize,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_millis(compile_timeout_ms);
    let remaining = |stage: &str| -> Result<Duration, String> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            Err(format!(
                "C compile timed out after {} ms ({} stage); process tree killed",
                compile_timeout_ms, stage
            ))
        } else {
            Ok(left)
        }
    };
    let stage_error = |stage: &str, out: &RunOutcome| -> String {
        let mut msg = format!(
            "C {} failed: {}",
            stage,
            String::from_utf8_lossy(&out.stderr)
        );
        if out.stderr_truncated {
            msg.push_str(&format!(
                "\n[compiler output truncated at {} bytes; {} bytes total]",
                cap, out.stderr_bytes
            ));
        }
        msg
    };
    let cc = env::var("AIL_CC").unwrap_or_else(|_| "gcc".to_string());
    let rt_c = runtime_dir.join("src/ail_runtime.c");
    let ai_c = runtime_dir.join("src/ail_ai.c");
    let rt_inc = runtime_dir.join("include");
    let opt_flag = if release { "-O3" } else { "-O2" };
    let extra_flags: Vec<String> = env::var("AIL_CC_FLAGS")
        .map(|v| v.split_whitespace().map(|x| x.to_string()).collect())
        .unwrap_or_default();

    let obj_path = c_path.with_extension("o");
    let mut cmd1 = Command::new(&cc);
    cmd1.arg("-std=c11")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Werror")
        .arg(opt_flag)
        .arg("-c");
    for f in &extra_flags {
        cmd1.arg(f);
    }
    cmd1.arg("-I").arg(&rt_inc).arg(c_path).arg("-o").arg(&obj_path);
    let out1 = run_bounded(cmd1, remaining("compile")?, cap)
        .map_err(|e| format!("failed to run {}: {}", cc, e))?;
    if out1.timed_out {
        let _ = fs::remove_file(&obj_path);
        return Err(format!(
            "C compile timed out after {} ms (compile stage); process tree killed",
            compile_timeout_ms
        ));
    }
    if out1.exit_code != Some(0) {
        let _ = fs::remove_file(&obj_path);
        return Err(stage_error("compile", &out1));
    }

    let mut cmd2 = Command::new(&cc);
    cmd2.arg("-std=c11").arg("-Wno-unknown-pragmas").arg(opt_flag);
    for f in &extra_flags {
        cmd2.arg(f);
    }
    cmd2.arg("-I").arg(&rt_inc).arg(&obj_path).arg(&rt_c);
    if ai_c.is_file() {
        cmd2.arg(&ai_c);
    }
    cmd2.arg("-o").arg(out_bin).arg("-lm").arg("-lpthread");
    let out2 = run_bounded(cmd2, remaining("link")?, cap);
    let _ = fs::remove_file(&obj_path);
    let out2 = out2.map_err(|e| format!("failed to link with {}: {}", cc, e))?;
    if out2.timed_out {
        return Err(format!(
            "C compile timed out after {} ms (link stage); process tree killed",
            compile_timeout_ms
        ));
    }
    if out2.exit_code != Some(0) {
        return Err(stage_error("link", &out2));
    }
    Ok(())
}

// ── MCP Path Sandbox ────────────────────────────────────────────────────
//
// Every caller-supplied path (`path`, `include_dirs`/`search_paths`,
// `ail_build`'s `output`) is confined to the workspace root: the
// `AIL_MCP_WORKSPACE_ROOT` directory when set, else the server's current
// working directory (launch the server from the project directory).
// `../` traversal, absolute paths outside the root, and symlinks whose
// target leaves the root are rejected before any file is read or
// written. Paths the toolchain itself derives are not caller-supplied
// and stay exempt: inline-`source` temp files, the repo `runtime/` and
// stdlib, and dependency search paths declared by the project's own
// `ail.toml`. Confinement is check-then-use, so a local actor racing to
// swap a path component for a symlink between the check and the use is
// out of scope (the connected agent already runs as the user).

fn workspace_root() -> Result<PathBuf, String> {
    let raw = match env::var("AIL_MCP_WORKSPACE_ROOT") {
        Ok(v) if !v.trim().is_empty() => PathBuf::from(v),
        _ => env::current_dir()
            .map_err(|e| format!("cannot determine MCP workspace root (cwd): {}", e))?,
    };
    let canon = fs::canonicalize(&raw).map_err(|e| {
        format!(
            "invalid MCP workspace root '{}' (AIL_MCP_WORKSPACE_ROOT or cwd): {}",
            raw.display(),
            e
        )
    })?;
    if !canon.is_dir() {
        return Err(format!(
            "invalid MCP workspace root '{}': not a directory",
            raw.display()
        ));
    }
    Ok(canon)
}

/// Lexically resolve `.`/`..` in an absolute path without touching the
/// filesystem (non-existent components cannot be symlinks, so this is
/// exact for the tail beyond the longest existing ancestor).
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolve `raw` (relative to the workspace root, or absolute) to a
/// canonical path inside the root, or reject it as an escape. The
/// longest existing ancestor is canonicalized, which resolves every
/// symlink in the existing portion; the non-existent tail (e.g. an
/// `ail_build` output not yet written) is appended after lexical
/// normalization, so it cannot contain `..` or a symlink.
fn confine_path(raw: &Path) -> Result<PathBuf, String> {
    let root = workspace_root()?;
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        root.join(raw)
    };
    let normalized = normalize_lexical(&joined);
    let escape = || {
        format!(
            "path '{}' escapes MCP workspace root '{}'",
            raw.display(),
            root.display()
        )
    };
    let mut ancestor: &Path = &normalized;
    loop {
        // symlink_metadata (not exists): a broken symlink still counts as
        // existing, so writing through it to an outside target is caught
        // by the canonicalize below failing / landing outside the root.
        if fs::symlink_metadata(ancestor).is_ok() {
            break;
        }
        match ancestor.parent() {
            Some(parent) => ancestor = parent,
            None => return Err(escape()),
        }
    }
    let canon_ancestor = fs::canonicalize(ancestor).map_err(|_| escape())?;
    let tail = normalized.strip_prefix(ancestor).map_err(|_| escape())?;
    // join("") would append a trailing separator, turning a file path
    // into "file.ail/" (Not a directory on read).
    let resolved = if tail.as_os_str().is_empty() {
        canon_ancestor
    } else {
        canon_ancestor.join(tail)
    };
    if resolved.starts_with(&root) {
        Ok(resolved)
    } else {
        Err(escape())
    }
}

fn extract_include_dirs(args: &HashMap<String, JsonVal>) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for key in &["include_dirs", "search_paths"] {
        if let Some(arr) = args.get(*key).and_then(|v| v.as_arr()) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    out.push(confine_path(Path::new(s))?);
                }
            }
        }
    }
    if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
        // `path` itself is confined by the caller; re-confine here so the
        // project lookup never follows an escaping path either.
        if let Ok(confined) = confine_path(Path::new(p)) {
            if let Some(proj_dir) = ailc_pkg::find_project_root(&confined) {
                if let Ok(ws) = ailc_pkg::load_workspace(&proj_dir, false) {
                    for sp in ws.search_paths {
                        if !out.contains(&sp) {
                            out.push(sp);
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

// ── Bounded Child Processes: Timeout, Process-Group Kill, Output Cap ──
//
// Every child the MCP server spawns (the C compiler/linker for
// `ail_build`/`ail_run`, and the executed program for `ail_run`) runs
// under three bounds:
//   * a timeout (run: `timeout_ms` arg, else `AIL_MCP_RUN_TIMEOUT_MS`,
//     else 30 s; compile+link together: `compile_timeout_ms` arg, else
//     `AIL_MCP_COMPILE_TIMEOUT_MS`, else 120 s; both 1..=600_000 ms),
//   * a per-stream output cap (`max_output_bytes` arg, else
//     `AIL_MCP_MAX_OUTPUT_BYTES`, else 1 MiB; 1 KiB..=64 MiB) — excess
//     output is drained and discarded so the child cannot deadlock on
//     a full pipe or exhaust server memory, and the result reports
//     `stdout_truncated`/`stderr_truncated` plus total byte counts,
//   * process-tree teardown: on Unix the child starts in its own
//     process group and a timeout (or a grandchild still holding the
//     output pipes after the child exits) SIGKILLs the whole group, so
//     grandchildren a program spawns do not outlive the call. A
//     grandchild that calls setsid() itself escapes the group; that
//     and the Windows fallback (direct child only, no job object) are
//     documented limits, not a sandbox.
// Out-of-range limit values are rejected rather than clamped, so a
// caller never silently gets a different limit than it asked for. The
// in-process frontend (check/codegen) is not covered by the compile
// timeout; it is bounded by the parser/typeck recursion caps.

const DEFAULT_RUN_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_COMPILE_TIMEOUT_MS: u64 = 120_000;
const MAX_TIMEOUT_MS: u64 = 600_000;
const DEFAULT_MAX_OUTPUT_BYTES: u64 = 1_048_576;
const MIN_MAX_OUTPUT_BYTES: u64 = 1_024;
const MAX_MAX_OUTPUT_BYTES: u64 = 67_108_864;

fn bounded_limit(
    args: &HashMap<String, JsonVal>,
    arg_name: &str,
    env_name: &str,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, String> {
    let check = |v: u64, what: &str| -> Result<u64, String> {
        if (min..=max).contains(&v) {
            Ok(v)
        } else {
            Err(format!(
                "{} must be an integer {} between {} and {} (got {})",
                what, arg_name, min, max, v
            ))
        }
    };
    if let Some(v) = args.get(arg_name) {
        return match v.as_u64() {
            Some(n) => check(n, arg_name),
            None => Err(format!(
                "{} must be an integer between {} and {}",
                arg_name, min, max
            )),
        };
    }
    if let Ok(env_val) = env::var(env_name) {
        if !env_val.trim().is_empty() {
            return match env_val.trim().parse::<u64>() {
                Ok(n) => check(n, env_name),
                Err(_) => Err(format!(
                    "{} must be an integer {} between {} and {} (got '{}')",
                    env_name, arg_name, min, max, env_val
                )),
            };
        }
    }
    Ok(default)
}

fn run_timeout_ms(args: &HashMap<String, JsonVal>) -> Result<u64, String> {
    bounded_limit(
        args,
        "timeout_ms",
        "AIL_MCP_RUN_TIMEOUT_MS",
        DEFAULT_RUN_TIMEOUT_MS,
        1,
        MAX_TIMEOUT_MS,
    )
}

fn compile_timeout_ms(args: &HashMap<String, JsonVal>) -> Result<u64, String> {
    bounded_limit(
        args,
        "compile_timeout_ms",
        "AIL_MCP_COMPILE_TIMEOUT_MS",
        DEFAULT_COMPILE_TIMEOUT_MS,
        1,
        MAX_TIMEOUT_MS,
    )
}

fn max_output_bytes(args: &HashMap<String, JsonVal>) -> Result<usize, String> {
    bounded_limit(
        args,
        "max_output_bytes",
        "AIL_MCP_MAX_OUTPUT_BYTES",
        DEFAULT_MAX_OUTPUT_BYTES,
        MIN_MAX_OUTPUT_BYTES,
        MAX_MAX_OUTPUT_BYTES,
    )
    .map(|n| n as usize)
}

struct RunOutcome {
    exit_code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    stdout_truncated: bool,
    stderr_truncated: bool,
    stdout_bytes: u64,
    stderr_bytes: u64,
    timed_out: bool,
}

/// SIGKILL a whole Unix process group (negative pid). Zero-dependency:
/// `kill(2)` is declared directly instead of pulling in libc.
#[cfg(unix)]
fn kill_process_group(pid: u32) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    if pid > 1 && pid <= i32::MAX as u32 {
        // SAFETY: kill(2) with a negative pid targets the process
        // group led by our spawned child; SIGKILL is 9 on every Unix.
        unsafe {
            kill(-(pid as i32), 9);
        }
    }
}

/// Kill the child and, on Unix, its whole process group. On Windows
/// there is no zero-dependency job-object wrapper here, so only the
/// direct child is killed (documented limit).
fn kill_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    kill_process_group(child.id());
    let _ = child.kill();
}

type DrainResult = (Vec<u8>, bool, u64);

/// Run a command capturing stdout/stderr under a timeout and a
/// per-stream output cap. Pipes are drained on threads (excess bytes
/// counted and discarded) so a chatty child cannot deadlock on a full
/// pipe buffer or exhaust memory; stdin is null so the child cannot
/// consume JSON-RPC frames meant for the server. On Unix the child
/// leads its own process group; a timeout kills the whole group, and
/// if a grandchild still holds the pipes 500 ms after the child exits,
/// the group is killed so the call cannot hang on inherited pipes.
fn run_bounded(
    mut cmd: Command,
    timeout: Duration,
    cap: usize,
) -> Result<RunOutcome, String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = std::sync::mpsc::channel::<DrainResult>();
        std::thread::spawn(move || {
            let mut buf: Vec<u8> = Vec::new();
            let mut total: u64 = 0;
            if let Some(mut p) = pipe {
                let mut chunk = [0u8; 8192];
                loop {
                    match p.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            total += n as u64;
                            if buf.len() < cap {
                                let keep = (cap - buf.len()).min(n);
                                buf.extend_from_slice(&chunk[..keep]);
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
            let _ = tx.send((buf, total > cap as u64, total));
        });
        rx
    };
    let out_rx = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err_rx = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    kill_process_tree(&mut child);
                    break child.wait().map_err(|e| e.to_string())?;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => {
                kill_process_tree(&mut child);
                return Err(e.to_string());
            }
        }
    };
    // Collect drain results; if a grandchild inherited the pipes and
    // keeps them open after the child exited, kill the group after a
    // short grace period instead of blocking forever.
    let grace_deadline = Instant::now() + Duration::from_millis(500);
    let collect = |rx: &std::sync::mpsc::Receiver<DrainResult>,
                       child: &mut std::process::Child|
     -> DrainResult {
        let remaining = grace_deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining) {
            Ok(v) => v,
            Err(_) => {
                kill_process_tree(child);
                rx.recv().unwrap_or_default()
            }
        }
    };
    let (stdout, stdout_truncated, stdout_bytes) = collect(&out_rx, &mut child);
    let (stderr, stderr_truncated, stderr_bytes) = collect(&err_rx, &mut child);
    Ok(RunOutcome {
        exit_code: status.code(),
        stdout,
        stderr,
        stdout_truncated,
        stderr_truncated,
        stdout_bytes,
        stderr_bytes,
        timed_out,
    })
}

/// Run `bin` under the `ail_run` timeout and output cap.
fn run_with_timeout(
    bin: &Path,
    prog_args: &[String],
    timeout_ms: u64,
    cap: usize,
) -> Result<RunOutcome, String> {
    let mut cmd = Command::new(bin);
    cmd.args(prog_args);
    run_bounded(cmd, Duration::from_millis(timeout_ms), cap)
}

fn hir_opts(args: &HashMap<String, JsonVal>) -> Result<ailc_hir::HirLoadOptions, String> {
    Ok(ailc_hir::HirLoadOptions {
        search_paths: extract_include_dirs(args)?,
        stdlib_dir: None,
        repo_root: None,
    })
}

struct InputFile {
    path: PathBuf,
    is_temp: bool,
}

impl InputFile {
    fn as_path(&self) -> &Path {
        &self.path
    }
    fn display_str(&self) -> String {
        self.path.to_string_lossy().to_string()
    }
}

impl Drop for InputFile {
    fn drop(&mut self) {
        if self.is_temp {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn resolve_input_file(args: &HashMap<String, JsonVal>) -> Result<InputFile, String> {
    if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
        if !p.is_empty() {
            let pp = confine_path(Path::new(p))?;
            if pp.is_dir() && pp.join("ail.toml").is_file() {
                let ws = ailc_pkg::load_workspace(&pp, false)?;
                return Ok(InputFile {
                    // The manifest entry must stay inside the root too
                    // (a symlinked entry file must not escape).
                    path: confine_path(&ws.entry_file)?,
                    is_temp: false,
                });
            }
            if pp.file_name().and_then(|n| n.to_str()) == Some("ail.toml") {
                if let Some(par) = pp.parent() {
                    let ws = ailc_pkg::load_workspace(par, false)?;
                    return Ok(InputFile {
                        path: confine_path(&ws.entry_file)?,
                        is_temp: false,
                    });
                }
            }
            return Ok(InputFile {
                path: pp,
                is_temp: false,
            });
        }
    }
    if let Some(code) = args.get("source").and_then(|v| v.as_str()) {
        let tmp = unique_tmp_stem("ailc_mcp_src").with_extension("ail");
        fs::write(&tmp, code).map_err(|e| format!("failed to write temp source: {}", e))?;
        return Ok(InputFile {
            path: tmp,
            is_temp: true,
        });
    }
    Err("missing required parameter 'path' or 'source'".to_string())
}

// ── MCP Tools Catalog & Dispatch ────────────────────────────────────────

const TOOLS_LIST_JSON: &str = r#"{"tools":[{"name":"ail_check","description":"Type, symbol, and borrow check an AIL file or inline source; returns compact JSON diagnostics, or diagnostics JSON schema v1 with diagnostics:\"v1\".","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"source":{"type":"string"},"diagnostics":{"type":"string","enum":["compact","v1"]},"include_dirs":{"type":"array","items":{"type":"string"}},"search_paths":{"type":"array","items":{"type":"string"}}}}},{"name":"ail_fix","description":"Apply idempotent deterministic auto-fixes (e.g. missing mut) and re-check an AIL file or inline source.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"source":{"type":"string"},"include_dirs":{"type":"array","items":{"type":"string"}},"search_paths":{"type":"array","items":{"type":"string"}}}}},{"name":"ail_hir","description":"Resolve transitive imports and emit HIR JSON + SHA-256 fingerprint.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"source":{"type":"string"},"include_dirs":{"type":"array","items":{"type":"string"}},"search_paths":{"type":"array","items":{"type":"string"}}}}},{"name":"ail_map","description":"Return a compact symbol map (structs, enums, traits, consts, functions) for an AIL file or inline source.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"source":{"type":"string"},"compact":{"type":"boolean"}}}},{"name":"ail_query","description":"Search AIL declarations matching a symbol name in a file, inline source, or across stdlib/tools/examples.","inputSchema":{"type":"object","properties":{"symbol":{"type":"string"},"path":{"type":"string"},"source":{"type":"string"}},"required":["symbol"]}},{"name":"ail_emit_c","description":"Emit strict ISO C11 code for an AIL file or inline source.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"source":{"type":"string"},"release":{"type":"boolean"},"include_dirs":{"type":"array","items":{"type":"string"}},"search_paths":{"type":"array","items":{"type":"string"}}}}},{"name":"ail_build","description":"Compile an AIL file or inline source to a native binary via strict ISO C11. Compile+link killed after compile_timeout_ms (default 120000, env AIL_MCP_COMPILE_TIMEOUT_MS); compiler output capped at max_output_bytes per stream (default 1048576, env AIL_MCP_MAX_OUTPUT_BYTES).","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"source":{"type":"string"},"output":{"type":"string"},"output_path":{"type":"string"},"release":{"type":"boolean"},"compile_timeout_ms":{"type":"integer","minimum":1,"maximum":600000},"max_output_bytes":{"type":"integer","minimum":1024,"maximum":67108864},"include_dirs":{"type":"array","items":{"type":"string"}},"search_paths":{"type":"array","items":{"type":"string"}}}}},{"name":"ail_run","description":"Compile and execute an AIL file or inline source in a temp binary, returning exit code and captured stdout/stderr. Program process tree killed after timeout_ms (default 30000, env AIL_MCP_RUN_TIMEOUT_MS); compile+link killed after compile_timeout_ms (default 120000, env AIL_MCP_COMPILE_TIMEOUT_MS); stdout/stderr each capped at max_output_bytes (default 1048576, env AIL_MCP_MAX_OUTPUT_BYTES) with stdout_truncated/stderr_truncated flags and total byte counts. Paths are confined to the MCP workspace root.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"source":{"type":"string"},"release":{"type":"boolean"},"timeout_ms":{"type":"integer","minimum":1,"maximum":600000},"compile_timeout_ms":{"type":"integer","minimum":1,"maximum":600000},"max_output_bytes":{"type":"integer","minimum":1024,"maximum":67108864},"args":{"type":"array","items":{"type":"string"}},"include_dirs":{"type":"array","items":{"type":"string"}},"search_paths":{"type":"array","items":{"type":"string"}}}}},{"name":"ail_explain","description":"Explain a diagnostic code (e.g. E0401, E0701, W0003): title, explanation, failing/passing examples, fix guidance.","inputSchema":{"type":"object","properties":{"code":{"type":"string"}},"required":["code"]}},{"name":"ail_index","description":"Compact project symbol + call graph index (modules, symbols with signatures, call edges) for a file or directory.","inputSchema":{"type":"object","properties":{"path":{"type":"string"}}}},{"name":"ail_verify","description":"Agent pre-commit gate: fmt check + lint + type/borrow check per file, compact JSON per stage.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"include_dirs":{"type":"array","items":{"type":"string"}},"search_paths":{"type":"array","items":{"type":"string"}}}}},{"name":"ail_context","description":"Generate deterministic AIL.agent.md project context (graph, entry points, public API, conventions) as markdown text.","inputSchema":{"type":"object","properties":{"path":{"type":"string"}}}},{"name":"ail_spec_mini","description":"Return AIL_SPEC_MINI.md (<650 tokens) to bootstrap agent AIL syntax/type knowledge in 1 call.","inputSchema":{"type":"object","properties":{}}},{"name":"ail_test","description":"Run @test/@prop cases in an AIL file, directory, or inline source via the native test runner; returns the CLI test JSON {ok,passed,failed,seed,results}. Process tree killed after timeout_ms (default 120000).","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"source":{"type":"string"},"seed":{"type":"integer","minimum":0},"timeout_ms":{"type":"integer","minimum":1,"maximum":600000},"max_output_bytes":{"type":"integer","minimum":1024,"maximum":67108864}}}},{"name":"ail_fmt","description":"Canonical formatter. With source, returns {ok,changed,formatted}; with path, reports {ok,changed,written,file} and rewrites only with write:true. check:true never writes and ok=false when formatting would change the input.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"source":{"type":"string"},"check":{"type":"boolean"},"write":{"type":"boolean"}}}},{"name":"ail_lint","description":"Static lint warnings W0001-W0004 for an AIL file, directory, or inline source, returned as diagnostics JSON schema v1 (see docs/DIAGNOSTICS_JSON.md).","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"source":{"type":"string"}}}}]}"#;

fn handle_tool_call(
    id_json: &str,
    tool_name: &str,
    args: &HashMap<String, JsonVal>,
) -> String {
    match tool_name {
        "ail_explain" => {
            let code = match args.get("code").and_then(|v| v.as_str()) {
                Some(c) if !c.is_empty() => c,
                _ => return jsonrpc_err(id_json, -32602, "missing required parameter 'code'"),
            };
            let txt = ailc_tools::explain_json(code);
            let is_err = ailc_tools::explain_lookup(code).is_none();
            jsonrpc_ok(id_json, &mcp_tool_result(&txt, is_err))
        }
        "ail_index" | "ail_context" | "ail_verify" => {
            let target = match confine_path(Path::new(
                args.get("path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("."),
            )) {
                Ok(t) => t,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let sources = match collect_sources_mcp(&target) {
                Ok(s) => s,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            if tool_name == "ail_verify" {
                let mut issues: Vec<String> = Vec::new();
                let mut stage_ok = [true, true, true]; // fmt, lint, check
                for (rel, src) in &sources {
                    if ailc_tools::format_source(src) != *src {
                        stage_ok[0] = false;
                        issues.push(format!(
                            "{{\"stage\":\"fmt\",\"file\":\"{}\",\"c\":\"FMT\"}}",
                            esc_json(rel)
                        ));
                    }
                    match ailc_tools::lint_source(src) {
                        Ok(diags) => {
                            for d in diags {
                                stage_ok[1] = false;
                                issues.push(format!(
                                    "{{\"stage\":\"lint\",\"file\":\"{}\",\"c\":\"{}\",\"m\":\"{}:{} {}\"}}",
                                    esc_json(rel),
                                    d.code,
                                    d.line,
                                    d.col,
                                    esc_json(&d.msg)
                                ));
                            }
                        }
                        Err(e) => {
                            stage_ok[1] = false;
                            issues.push(format!(
                                "{{\"stage\":\"lint\",\"file\":\"{}\",\"c\":\"E0002\",\"m\":\"{}\"}}",
                                esc_json(rel),
                                esc_json(&e)
                            ));
                        }
                    }
                    let file_path = match confine_path(&if target.is_dir() {
                        target.join(rel)
                    } else {
                        target.clone()
                    }) {
                        Ok(p) => p,
                        Err(e) => return jsonrpc_err(id_json, -32602, &e),
                    };
                    let opts = match hir_opts(args) {
                        Ok(o) => o,
                        Err(e) => return jsonrpc_err(id_json, -32602, &e),
                    };
                    if let Err(diags) = run_frontend_checks(&file_path, &opts) {
                        stage_ok[2] = false;
                        for d in diags {
                            issues.push(format!(
                                "{{\"stage\":\"check\",\"file\":\"{}\",\"c\":\"{}\",\"m\":\"{}:{} {}\"}}",
                                esc_json(rel),
                                d.code,
                                d.line,
                                d.col,
                                esc_json(&d.msg)
                            ));
                        }
                    }
                }
                let ok = stage_ok.iter().all(|b| *b);
                let txt = format!(
                    "{{\"ok\":{},\"files_checked\":{},\"issue_count\":{},\"stages\":{{\"fmt\":{{\"ok\":{}}},\"lint\":{{\"ok\":{}}},\"check\":{{\"ok\":{}}}}},\"issues\":[{}]}}",
                    ok,
                    sources.len(),
                    issues.len(),
                    stage_ok[0],
                    stage_ok[1],
                    stage_ok[2],
                    issues.join(",")
                );
                return jsonrpc_ok(id_json, &mcp_tool_result(&txt, !ok));
            }
            let idx = ailc_tools::index_sources(&sources);
            if tool_name == "ail_index" {
                let txt = ailc_tools::index_json(&idx, &target.to_string_lossy());
                jsonrpc_ok(id_json, &mcp_tool_result(&txt, !idx.errors.is_empty()))
            } else {
                let md =
                    ailc_tools::agent_context_markdown(&idx, &target.to_string_lossy());
                jsonrpc_ok(id_json, &mcp_tool_result(&md, false))
            }
        }
        "ail_spec_mini" => {
            let text = find_repo_root(None)
                .and_then(|r| fs::read_to_string(r.join("AIL_SPEC_MINI.md")).ok())
                .unwrap_or_else(|| EMBEDDED_SPEC_MINI.to_string());
            jsonrpc_ok(id_json, &mcp_tool_result(&text, false))
        }
        "ail_fmt" => {
            // Canonical formatter. `source` -> formatted text returned;
            // `path` -> report only unless write:true (check:true never
            // writes and ok=false when formatting would change the file).
            let check = args.get("check").and_then(|v| v.as_bool()).unwrap_or(false);
            let write = args.get("write").and_then(|v| v.as_bool()).unwrap_or(false);
            if check && write {
                return jsonrpc_err(
                    id_json,
                    -32602,
                    "ail_fmt: 'check' and 'write' are mutually exclusive",
                );
            }
            let has_path = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(|p| !p.is_empty())
                .unwrap_or(false);
            if has_path {
                let input = match resolve_input_file(args) {
                    Ok(f) => f,
                    Err(e) => return jsonrpc_err(id_json, -32602, &e),
                };
                let src = match fs::read_to_string(input.as_path()) {
                    Ok(s) => s,
                    Err(e) => {
                        let txt = format!(
                            "{{\"ok\":false,\"error\":\"{}\"}}",
                            esc_json(&e.to_string())
                        );
                        return jsonrpc_ok(id_json, &mcp_tool_result(&txt, true));
                    }
                };
                let formatted = ailc_tools::format_source(&src);
                let changed = formatted != src;
                let mut written = false;
                if write && changed {
                    match fs::write(input.as_path(), &formatted) {
                        Ok(()) => written = true,
                        Err(e) => {
                            let txt = format!(
                                "{{\"ok\":false,\"error\":\"{}\"}}",
                                esc_json(&e.to_string())
                            );
                            return jsonrpc_ok(id_json, &mcp_tool_result(&txt, true));
                        }
                    }
                }
                let ok = !check || !changed;
                let txt = format!(
                    "{{\"ok\":{},\"changed\":{},\"written\":{},\"file\":\"{}\"}}",
                    ok,
                    changed,
                    written,
                    esc_json(&input.display_str())
                );
                jsonrpc_ok(id_json, &mcp_tool_result(&txt, !ok))
            } else if let Some(src) = args.get("source").and_then(|v| v.as_str()) {
                let formatted = ailc_tools::format_source(src);
                let changed = formatted != src;
                let ok = !check || !changed;
                let txt = format!(
                    "{{\"ok\":{},\"changed\":{},\"formatted\":\"{}\"}}",
                    ok,
                    changed,
                    esc_json(&formatted)
                );
                jsonrpc_ok(id_json, &mcp_tool_result(&txt, !ok))
            } else {
                jsonrpc_err(id_json, -32602, "missing required parameter 'path' or 'source'")
            }
        }
        "ail_lint" => {
            // Static lint (W0001-W0004) as diagnostics JSON v1.
            let has_path = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(|p| !p.is_empty())
                .unwrap_or(false);
            let sources: Vec<(String, String)> = if !has_path {
                match args.get("source").and_then(|v| v.as_str()) {
                    Some(src) => vec![("<source>".to_string(), src.to_string())],
                    None => {
                        return jsonrpc_err(
                            id_json,
                            -32602,
                            "missing required parameter 'path' or 'source'",
                        )
                    }
                }
            } else {
                let target = match confine_path(Path::new(
                    args.get("path").and_then(|v| v.as_str()).unwrap_or("."),
                )) {
                    Ok(t) => t,
                    Err(e) => return jsonrpc_err(id_json, -32602, &e),
                };
                match collect_sources_mcp(&target) {
                    Ok(s) => s,
                    Err(e) => return jsonrpc_err(id_json, -32602, &e),
                }
            };
            let mut owned: Vec<(String, ailc_parser::Diag, String)> = Vec::new();
            for (rel, src) in &sources {
                match ailc_tools::lint_source(src) {
                    Ok(diags) => {
                        for d in diags {
                            owned.push((rel.clone(), d, src.clone()));
                        }
                    }
                    Err(e) => owned.push((
                        rel.clone(),
                        ailc_parser::Diag {
                            code: "E0002",
                            line: 1,
                            col: 1,
                            msg: e,
                            fix: "fix the syntax error, then re-lint".to_string(),
                        },
                        src.clone(),
                    )),
                }
            }
            let items: Vec<(&str, &ailc_parser::Diag, Option<&str>)> = owned
                .iter()
                .map(|(f, d, s)| (f.as_str(), d, Some(s.as_str())))
                .collect();
            let ok = owned.is_empty();
            let txt = ailc_tools::diagnostics_json_v1(&items, ok);
            jsonrpc_ok(id_json, &mcp_tool_result(&txt, !ok))
        }
        "ail_test" => {
            // @test/@prop runner: delegate to this same binary's
            // `test --json` so MCP and CLI results cannot drift. Bounded
            // by timeout_ms (default 120s: test compilation is slower
            // than ail_run) and max_output_bytes, process-group killed
            // on expiry like ail_run.
            let timeout = if args.contains_key("timeout_ms") {
                match run_timeout_ms(args) {
                    Ok(v) => v,
                    Err(e) => return jsonrpc_err(id_json, -32602, &e),
                }
            } else {
                120_000
            };
            let cap = match max_output_bytes(args) {
                Ok(v) => v,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let input = match resolve_input_file(args) {
                Ok(f) => f,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let exe = match env::current_exe() {
                Ok(e) => e,
                Err(e) => {
                    return jsonrpc_err(
                        id_json,
                        -32603,
                        &format!("ail_test: cannot locate own executable: {}", e),
                    )
                }
            };
            let mut cmd = Command::new(&exe);
            cmd.arg("test").arg(input.as_path()).arg("--json");
            if let Some(seed) = args.get("seed").and_then(|v| v.as_u64()) {
                cmd.arg("--repro").arg(seed.to_string());
            }
            if let Ok(root) = workspace_root() {
                cmd.current_dir(root);
            }
            match run_bounded(cmd, Duration::from_millis(timeout), cap) {
                Ok(outcome) => {
                    let stdout = String::from_utf8_lossy(&outcome.stdout).trim().to_string();
                    if outcome.timed_out {
                        let txt = format!(
                            "{{\"ok\":false,\"timeout\":true,\"timeout_ms\":{},\"error\":\"ail_test timed out after {} ms; process tree killed\",\"stdout\":\"{}\"}}",
                            timeout,
                            timeout,
                            esc_json(&stdout)
                        );
                        return jsonrpc_ok(id_json, &mcp_tool_result(&txt, true));
                    }
                    let is_err = outcome.exit_code != Some(0);
                    if stdout.starts_with('{') {
                        // The CLI test JSON is the contract; pass it through.
                        jsonrpc_ok(id_json, &mcp_tool_result(&stdout, is_err))
                    } else {
                        let stderr = String::from_utf8_lossy(&outcome.stderr).trim().to_string();
                        let txt = format!(
                            "{{\"ok\":false,\"exit_code\":{},\"stdout\":\"{}\",\"stderr\":\"{}\"}}",
                            outcome
                                .exit_code
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| "null".to_string()),
                            esc_json(&stdout),
                            esc_json(&stderr)
                        );
                        jsonrpc_ok(id_json, &mcp_tool_result(&txt, true))
                    }
                }
                Err(e) => jsonrpc_err(id_json, -32603, &format!("ail_test: {}", e)),
            }
        }
        "ail_check" => {
            let input = match resolve_input_file(args) {
                Ok(f) => f,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let opts = match hir_opts(args) {
                Ok(o) => o,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let diag_v1 = args
                .get("diagnostics")
                .and_then(|v| v.as_str())
                .map(|d| d == "v1")
                .unwrap_or(false);
            let t0 = Instant::now();
            match run_frontend_checks(input.as_path(), &opts) {
                Ok(hir) => {
                    if diag_v1 {
                        let warnings = ailc_parser::concurrency_warnings(&hir.merged);
                        let src = fs::read_to_string(input.as_path()).ok();
                        let file = input.display_str();
                        let items: Vec<(&str, &ailc_parser::Diag, Option<&str>)> = warnings
                            .iter()
                            .map(|d| (file.as_str(), d, src.as_deref()))
                            .collect();
                        let txt = ailc_tools::diagnostics_json_v1(&items, true);
                        return jsonrpc_ok(id_json, &mcp_tool_result(&txt, false));
                    }
                    let ms = t0.elapsed().as_secs_f64() * 1000.0;
                    let txt = format!(
                        "{{\"ok\":true,\"tok\":{},\"fn\":{},\"st\":{},\"mod\":{},\"fp\":\"{}\",\"ms\":{:.4}}}",
                        hir.merged.token_count,
                        hir.merged.functions.len(),
                        hir.merged.structs.len(),
                        hir.modules.len(),
                        &hir.fingerprint[..16],
                        ms
                    );
                    jsonrpc_ok(id_json, &mcp_tool_result(&txt, false))
                }
                Err(diags) => {
                    let txt = if diag_v1 {
                        let src = fs::read_to_string(input.as_path()).ok();
                        let file = input.display_str();
                        let items: Vec<(&str, &ailc_parser::Diag, Option<&str>)> = diags
                            .iter()
                            .map(|d| (file.as_str(), d, src.as_deref()))
                            .collect();
                        ailc_tools::diagnostics_json_v1(&items, false)
                    } else {
                        format_diags_compact(&diags)
                    };
                    jsonrpc_ok(id_json, &mcp_tool_result(&txt, true))
                }
            }
        }
        "ail_fix" => {
            let input = match resolve_input_file(args) {
                Ok(f) => f,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let path_str = input.display_str();
            let path = path_str.as_str();
            let source = match fs::read_to_string(input.as_path()) {
                Ok(s) => s,
                Err(e) => {
                    let txt = format!("{{\"ok\":false,\"error\":\"{}\"}}", esc_json(&e.to_string()));
                    return jsonrpc_ok(id_json, &mcp_tool_result(&txt, true));
                }
            };
            let outcome = ailc_borrow::fix_source(&source);
            if outcome.changed {
                if let Err(e) = fs::write(input.as_path(), &outcome.fixed_source) {
                    let txt = format!("{{\"ok\":false,\"error\":\"{}\"}}", esc_json(&e.to_string()));
                    return jsonrpc_ok(id_json, &mcp_tool_result(&txt, true));
                }
            }
            let opts = match hir_opts(args) {
                Ok(o) => o,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let remaining = match run_frontend_checks(input.as_path(), &opts) {
                Ok(_) => Vec::new(),
                Err(ds) => ds,
            };
            let fixes_j: Vec<String> = outcome
                .fixes_applied
                .iter()
                .map(|fx| {
                    format!(
                        "{{\"code\":\"{}\",\"action\":\"{}\"}}",
                        esc_json(&fx.code),
                        esc_json(&fx.action)
                    )
                })
                .collect();
            let rem_j: Vec<String> = remaining
                .iter()
                .map(|d| {
                    format!(
                        "{{\"c\":\"{}\",\"l\":{},\"col\":{},\"m\":\"{}\"}}",
                        d.code,
                        d.line,
                        d.col,
                        esc_json(&d.msg)
                    )
                })
                .collect();
            let txt = format!(
                "{{\"ok\":{},\"file\":\"{}\",\"fixes_applied\":[{}],\"changed\":{},\"source\":\"{}\",\"remaining_diagnostics\":[{}]}}",
                if remaining.is_empty() { "true" } else { "false" },
                esc_json(path),
                fixes_j.join(","),
                if outcome.changed { "true" } else { "false" },
                esc_json(&outcome.fixed_source),
                rem_j.join(",")
            );
            jsonrpc_ok(id_json, &mcp_tool_result(&txt, false))
        }
        "ail_hir" => {
            let input = match resolve_input_file(args) {
                Ok(f) => f,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let opts = match hir_opts(args) {
                Ok(o) => o,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let t0 = Instant::now();
            match ailc_hir::load_and_lower(input.as_path(), &opts) {
                Ok(hir) => {
                    let ms = t0.elapsed().as_secs_f64() * 1000.0;
                    jsonrpc_ok(id_json, &mcp_tool_result(&hir.to_hir_json(ms), false))
                }
                Err(diags) => jsonrpc_ok(id_json, &mcp_tool_result(&format_diags_compact(&diags), true)),
            }
        }
        "ail_map" => {
            let input = match resolve_input_file(args) {
                Ok(f) => f,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let path_str = input.display_str();
            let path = path_str.as_str();
            let compact = args.get("compact").and_then(|v| v.as_bool()).unwrap_or(true);
            let source = match fs::read_to_string(input.as_path()) {
                Ok(s) => s,
                Err(e) => return jsonrpc_ok(id_json, &mcp_tool_result(&e.to_string(), true)),
            };
            let toks = match ailc_lexer::tokenize(&source) {
                Ok(t) => t,
                Err(e) => return jsonrpc_ok(id_json, &mcp_tool_result(&e, true)),
            };
            let prog = match ailc_parser::parse(&toks) {
                Ok(p) => p,
                Err(e) => return jsonrpc_ok(id_json, &mcp_tool_result(&e, true)),
            };
            if compact {
                let mut items = Vec::new();
                for s in &prog.structs {
                    items.push(format!("struct {}", s.name));
                }
                for e in &prog.enums {
                    items.push(format!("enum {}", e.name));
                }
                for t in &prog.traits {
                    items.push(format!("trait {}", t.name));
                }
                for c in &prog.consts {
                    items.push(format!("const {}:{}", c.name, c.ty));
                }
                for f in &prog.functions {
                    let ps: Vec<String> = f
                        .param_types
                        .iter()
                        .map(|(n, ty)| if ty.is_empty() { n.clone() } else { format!("{}:{}", n, ty) })
                        .collect();
                    items.push(format!("fn {}({})->{}", f.name, ps.join(","), f.return_type));
                }
                let txt = format!("{}: {}", path, items.join("; "));
                jsonrpc_ok(id_json, &mcp_tool_result(&txt, false))
            } else {
                let structs_j: Vec<String> = prog.structs.iter().map(|s| format!("\"{}\"", esc_json(&s.name))).collect();
                let enums_j: Vec<String> = prog.enums.iter().map(|e| format!("\"{}\"", esc_json(&e.name))).collect();
                let traits_j: Vec<String> = prog.traits.iter().map(|t| format!("\"{}\"", esc_json(&t.name))).collect();
                let consts_j: Vec<String> = prog.consts.iter().map(|c| format!("\"{}\"", esc_json(&c.name))).collect();
                let fns_j: Vec<String> = prog.functions.iter().map(|f| format!("\"{}\"", esc_json(&f.name))).collect();
                let txt = format!(
                    "{{\"path\":\"{}\",\"structs\":[{}],\"enums\":[{}],\"traits\":[{}],\"consts\":[{}],\"functions\":[{}]}}",
                    esc_json(path),
                    structs_j.join(","),
                    enums_j.join(","),
                    traits_j.join(","),
                    consts_j.join(","),
                    fns_j.join(",")
                );
                jsonrpc_ok(id_json, &mcp_tool_result(&txt, false))
            }
        }
        "ail_query" => {
            let symbol = match args.get("symbol").and_then(|v| v.as_str()) {
                Some(s) if !s.is_empty() => s,
                _ => return jsonrpc_err(id_json, -32602, "missing required parameter 'symbol'"),
            };
            let mut files_to_scan = Vec::new();
            let _temp_guard: Option<InputFile>;
            if args.get("path").is_some() || args.get("source").is_some() {
                match resolve_input_file(args) {
                    Ok(f) => {
                        files_to_scan.push(f.path.clone());
                        _temp_guard = Some(f);
                    }
                    Err(e) => return jsonrpc_err(id_json, -32602, &e),
                }
            } else if let Some(root) = find_repo_root(None) {
                _temp_guard = None;
                for sub in &["stdlib", "tools", "examples"] {
                    collect_ail_files(&root.join(sub), &mut files_to_scan);
                }
            } else {
                _temp_guard = None;
            }
            let sym_lc = symbol.to_lowercase();
            let mut matches = Vec::new();
            for fp in files_to_scan {
                if let Ok(src) = fs::read_to_string(&fp) {
                    if let Ok(toks) = ailc_lexer::tokenize(&src) {
                        if let Ok(prog) = ailc_parser::parse(&toks) {
                            let fstr = fp.to_string_lossy().to_string();
                            for f in &prog.functions {
                                if f.name.to_lowercase().contains(&sym_lc) {
                                    let ps: Vec<String> = f
                                        .param_types
                                        .iter()
                                        .map(|(n, ty)| format!("{}: {}", n, ty))
                                        .collect();
                                    matches.push(format!(
                                        "{{\"kind\":\"fn\",\"name\":\"{}\",\"sig\":\"fn {}({}) -> {}\",\"file\":\"{}\",\"line\":{}}}",
                                        esc_json(&f.name),
                                        esc_json(&f.name),
                                        esc_json(&ps.join(", ")),
                                        esc_json(&f.return_type),
                                        esc_json(&fstr),
                                        f.line
                                    ));
                                }
                            }
                            for s in &prog.structs {
                                if s.name.to_lowercase().contains(&sym_lc) {
                                    matches.push(format!(
                                        "{{\"kind\":\"struct\",\"name\":\"{}\",\"file\":\"{}\"}}",
                                        esc_json(&s.name),
                                        esc_json(&fstr)
                                    ));
                                }
                            }
                            for e in &prog.enums {
                                if e.name.to_lowercase().contains(&sym_lc) {
                                    matches.push(format!(
                                        "{{\"kind\":\"enum\",\"name\":\"{}\",\"file\":\"{}\"}}",
                                        esc_json(&e.name),
                                        esc_json(&fstr)
                                    ));
                                }
                            }
                        }
                    }
                }
                if matches.len() >= 25 {
                    break;
                }
            }
            let txt = format!(
                "{{\"symbol\":\"{}\",\"found\":{},\"count\":{},\"matches\":[{}]}}",
                esc_json(symbol),
                if !matches.is_empty() { "true" } else { "false" },
                matches.len(),
                matches.join(",")
            );
            jsonrpc_ok(id_json, &mcp_tool_result(&txt, false))
        }
        "ail_emit_c" => {
            let input = match resolve_input_file(args) {
                Ok(f) => f,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let path_str = input.display_str();
            let path = path_str.as_str();
            let release = args.get("release").and_then(|v| v.as_bool()).unwrap_or(false);
            let opts = match hir_opts(args) {
                Ok(o) => o,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let hir = match run_frontend_checks(Path::new(path), &opts) {
                Ok(h) => h,
                Err(diags) => return jsonrpc_ok(id_json, &mcp_tool_result(&format_diags_compact(&diags), true)),
            };
            let cg_opts = ailc_codegen::CodegenOptions {
                release,
                source_file: path.to_string(),
                test_mode: false,
                bench_mode: false,
                target: ailc_codegen::Target::Native,
            };
            match ailc_codegen::emit_c(&hir.merged, &cg_opts) {
                Ok(c_code) => jsonrpc_ok(id_json, &mcp_tool_result(&c_code, false)),
                Err(e) => jsonrpc_ok(id_json, &mcp_tool_result(&e, true)),
            }
        }
        "ail_build" => {
            let input = match resolve_input_file(args) {
                Ok(f) => f,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let path_str = input.display_str();
            let path = path_str.as_str();
            let release = args.get("release").and_then(|v| v.as_bool()).unwrap_or(false);
            let out_bin = match args
                .get("output")
                .or_else(|| args.get("output_path"))
                .and_then(|v| v.as_str())
            {
                Some(o) => match confine_path(Path::new(o)) {
                    Ok(p) => p,
                    Err(e) => return jsonrpc_err(id_json, -32602, &e),
                },
                // Default: beside the input file (inside the root). For
                // inline source the input is a temp file outside the
                // root, so the binary goes to <root>/ail_out instead.
                None if input.is_temp => match workspace_root() {
                    Ok(root) => root.join(if cfg!(windows) { "ail_out.exe" } else { "ail_out" }),
                    Err(e) => return jsonrpc_err(id_json, -32602, &e),
                },
                None => {
                    let p = Path::new(path);
                    if cfg!(windows) { p.with_extension("exe") } else { p.with_extension("") }
                }
            };
            let compile_ms = match compile_timeout_ms(args) {
                Ok(t) => t,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let cap = match max_output_bytes(args) {
                Ok(c) => c,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let opts = match hir_opts(args) {
                Ok(o) => o,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let t0 = Instant::now();
            let hir = match run_frontend_checks(Path::new(path), &opts) {
                Ok(h) => h,
                Err(diags) => return jsonrpc_ok(id_json, &mcp_tool_result(&format_diags_compact(&diags), true)),
            };
            let cg_opts = ailc_codegen::CodegenOptions {
                release,
                source_file: path.to_string(),
                test_mode: false,
                bench_mode: false,
                target: ailc_codegen::Target::Native,
            };
            let c_code = match ailc_codegen::emit_c(&hir.merged, &cg_opts) {
                Ok(c) => c,
                Err(e) => return jsonrpc_ok(id_json, &mcp_tool_result(&e, true)),
            };
            let rt_dir = match find_repo_root(Some(Path::new(path))) {
                Some(r) => r.join("runtime"),
                None => return jsonrpc_ok(id_json, &mcp_tool_result("could not locate AIL runtime/", true)),
            };
            let tmp_c = unique_tmp_stem("ailc_mcp_build").with_extension("c");
            if let Err(e) = fs::write(&tmp_c, &c_code) {
                return jsonrpc_ok(id_json, &mcp_tool_result(&e.to_string(), true));
            }
            let res = compile_c_to_bin(&tmp_c, &out_bin, &rt_dir, release, compile_ms, cap);
            let _ = fs::remove_file(&tmp_c);
            match res {
                Ok(()) => {
                    let bytes = fs::metadata(&out_bin).map(|m| m.len()).unwrap_or(0);
                    let ms = t0.elapsed().as_secs_f64() * 1000.0;
                    let out_s = out_bin.to_string_lossy().to_string();
                    let txt = format!(
                        "{{\"ok\":true,\"binary\":\"{}\",\"output_path\":\"{}\",\"bytes\":{},\"ms\":{:.2}}}",
                        esc_json(&out_s),
                        esc_json(&out_s),
                        bytes,
                        ms
                    );
                    jsonrpc_ok(id_json, &mcp_tool_result(&txt, false))
                }
                Err(e) => jsonrpc_ok(id_json, &mcp_tool_result(&e, true)),
            }
        }
        "ail_run" => {
            let input = match resolve_input_file(args) {
                Ok(f) => f,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let path_str = input.display_str();
            let path = path_str.as_str();
            let release = args.get("release").and_then(|v| v.as_bool()).unwrap_or(false);
            let timeout_ms = match run_timeout_ms(args) {
                Ok(t) => t,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let compile_ms = match compile_timeout_ms(args) {
                Ok(t) => t,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let cap = match max_output_bytes(args) {
                Ok(c) => c,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let mut prog_args = Vec::new();
            if let Some(arr) = args.get("args").and_then(|v| v.as_arr()) {
                for a in arr {
                    if let Some(s) = a.as_str() {
                        prog_args.push(s.to_string());
                    }
                }
            }
            let opts = match hir_opts(args) {
                Ok(o) => o,
                Err(e) => return jsonrpc_err(id_json, -32602, &e),
            };
            let hir = match run_frontend_checks(Path::new(path), &opts) {
                Ok(h) => h,
                Err(diags) => return jsonrpc_ok(id_json, &mcp_tool_result(&format_diags_compact(&diags), true)),
            };
            let cg_opts = ailc_codegen::CodegenOptions {
                release,
                source_file: path.to_string(),
                test_mode: false,
                bench_mode: false,
                target: ailc_codegen::Target::Native,
            };
            let c_code = match ailc_codegen::emit_c(&hir.merged, &cg_opts) {
                Ok(c) => c,
                Err(e) => return jsonrpc_ok(id_json, &mcp_tool_result(&e, true)),
            };
            let rt_dir = match find_repo_root(Some(Path::new(path))) {
                Some(r) => r.join("runtime"),
                None => return jsonrpc_ok(id_json, &mcp_tool_result("could not locate AIL runtime/", true)),
            };
            let stem = unique_tmp_stem("ailc_mcp_run");
            let tmp_c = stem.with_extension("c");
            let tmp_bin = stem.with_extension(if cfg!(windows) { "exe" } else { "out" });
            if let Err(e) = fs::write(&tmp_c, &c_code) {
                return jsonrpc_ok(id_json, &mcp_tool_result(&e.to_string(), true));
            }
            let comp = compile_c_to_bin(&tmp_c, &tmp_bin, &rt_dir, release, compile_ms, cap);
            let _ = fs::remove_file(&tmp_c);
            if let Err(e) = comp {
                let _ = fs::remove_file(&tmp_bin);
                return jsonrpc_ok(id_json, &mcp_tool_result(&e, true));
            }
            let out = run_with_timeout(&tmp_bin, &prog_args, timeout_ms, cap);
            let _ = fs::remove_file(&tmp_bin);
            match out {
                Ok(o) if o.timed_out => {
                    let stdout_s = String::from_utf8_lossy(&o.stdout);
                    let stderr_s = String::from_utf8_lossy(&o.stderr);
                    let txt = format!(
                        "{{\"ok\":false,\"timeout\":true,\"timeout_ms\":{},\"exit_code\":null,\"error\":\"ail_run timed out after {} ms; process tree killed\",\"stdout\":\"{}\",\"stderr\":\"{}\",\"stdout_truncated\":{},\"stderr_truncated\":{},\"stdout_bytes\":{},\"stderr_bytes\":{}}}",
                        timeout_ms,
                        timeout_ms,
                        esc_json(&stdout_s),
                        esc_json(&stderr_s),
                        o.stdout_truncated,
                        o.stderr_truncated,
                        o.stdout_bytes,
                        o.stderr_bytes
                    );
                    jsonrpc_ok(id_json, &mcp_tool_result(&txt, true))
                }
                Ok(o) => {
                    let code = o.exit_code.unwrap_or(1);
                    let stdout_s = String::from_utf8_lossy(&o.stdout);
                    let stderr_s = String::from_utf8_lossy(&o.stderr);
                    let txt = format!(
                        "{{\"ok\":{},\"timeout\":false,\"exit_code\":{},\"stdout\":\"{}\",\"stderr\":\"{}\",\"stdout_truncated\":{},\"stderr_truncated\":{},\"stdout_bytes\":{},\"stderr_bytes\":{}}}",
                        if code == 0 { "true" } else { "false" },
                        code,
                        esc_json(&stdout_s),
                        esc_json(&stderr_s),
                        o.stdout_truncated,
                        o.stderr_truncated,
                        o.stdout_bytes,
                        o.stderr_bytes
                    );
                    jsonrpc_ok(id_json, &mcp_tool_result(&txt, code != 0))
                }
                Err(e) => jsonrpc_ok(id_json, &mcp_tool_result(&e, true)),
            }
        }
        _ => jsonrpc_err(id_json, -32602, &format!("unknown tool '{}'", tool_name)),
    }
}

/// `(relative_path, source)` pairs for a file-or-dir target, sorted.
/// A collected file that resolves outside the workspace root (symlinked
/// `.ail` file) is an escape error, not a silent skip: `ail_verify`
/// must not pass a gate by ignoring a file it was asked to check.
fn collect_sources_mcp(target: &Path) -> Result<Vec<(String, String)>, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    if target.is_file() {
        files.push(target.to_path_buf());
    } else {
        collect_ail_files(target, &mut files);
    }
    files.sort();
    let mut out: Vec<(String, String)> = Vec::new();
    for f in &files {
        let confined = confine_path(f)?;
        if let Ok(src) = fs::read_to_string(&confined) {
            let rel = if target.is_dir() {
                f.strip_prefix(target)
                    .unwrap_or(f)
                    .to_string_lossy()
                    .replace('\\', "/")
            } else {
                f.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| f.to_string_lossy().to_string())
            };
            out.push((rel, src));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

const MAX_COLLECT_DEPTH: usize = 32;

fn collect_ail_files(dir: &Path, out: &mut Vec<PathBuf>) {
    collect_ail_files_depth(dir, out, 0);
}

fn collect_ail_files_depth(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > MAX_COLLECT_DEPTH {
        return;
    }
    if let Ok(rd) = fs::read_dir(dir) {
        // Keep each entry's file_type: it does not follow symlinks, so a
        // symlinked directory (e.g. a cycle back to an ancestor) is never
        // descended into. The explicitly named root may still be a symlink.
        let mut entries: Vec<(PathBuf, bool, bool)> = rd
            .filter_map(|e| e.ok())
            .map(|x| {
                let ft = x.file_type().ok();
                (
                    x.path(),
                    ft.map(|f| f.is_dir()).unwrap_or(false),
                    ft.map(|f| f.is_symlink()).unwrap_or(false),
                )
            })
            .collect();
        entries.sort();
        for (p, is_dir, is_symlink) in entries {
            if is_dir {
                if let Some(nm) = p.file_name().and_then(|n| n.to_str()) {
                    if matches!(nm, "target" | ".ail_cache" | "__pycache__") {
                        continue;
                    }
                }
                collect_ail_files_depth(&p, out, depth + 1);
            } else if is_symlink && p.is_dir() {
                // Symlinked directory: do not follow (cycle / escape risk).
                continue;
            } else if p.extension().and_then(|e| e.to_str()) == Some("ail") {
                out.push(p);
            }
        }
    }
}

// ── Main JSON-RPC 2.0 Stdio Server Loop ─────────────────────────────────

pub fn handle_jsonrpc_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let val = match parse_json(trimmed) {
        Ok(v) => v,
        Err(e) => return Some(jsonrpc_err("null", -32700, &format!("Parse error: {}", e))),
    };
    let obj = match val.as_obj() {
        Some(o) => o,
        None => return Some(jsonrpc_err("null", -32600, "Invalid Request: expected JSON object")),
    };
    let id_opt = obj.get("id");
    let method = match obj.get("method").and_then(|v| v.as_str()) {
        Some(m) => m,
        None => {
            let id_j = id_opt.map(|v| v.to_json_id()).unwrap_or_else(|| "null".to_string());
            return Some(jsonrpc_err(&id_j, -32600, "Invalid Request: missing 'method'"));
        }
    };

    // Notifications (no id, or notifications/*) produce no response
    if id_opt.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let id_json = id_opt.unwrap().to_json_id();

    match method {
        "initialize" => {
            let proto = obj
                .get("params")
                .and_then(|p| p.as_obj())
                .and_then(|m| m.get("protocolVersion"))
                .and_then(|v| v.as_str())
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let res = format!(
                "{{\"protocolVersion\":\"{}\",\"capabilities\":{{\"tools\":{{}}}},\"serverInfo\":{{\"name\":\"{}\",\"version\":\"{}\"}}}}",
                esc_json(proto),
                SERVER_NAME,
                SERVER_VERSION
            );
            Some(jsonrpc_ok(&id_json, &res))
        }
        "ping" => Some(jsonrpc_ok(&id_json, "{}")),
        "tools/list" => Some(jsonrpc_ok(&id_json, TOOLS_LIST_JSON)),
        "tools/call" => {
            let params = match obj.get("params").and_then(|v| v.as_obj()) {
                Some(p) => p,
                None => return Some(jsonrpc_err(&id_json, -32602, "Invalid params: expected object")),
            };
            let tool_name = match params.get("name").and_then(|v| v.as_str()) {
                Some(n) => n,
                None => return Some(jsonrpc_err(&id_json, -32602, "Invalid params: missing tool 'name'")),
            };
            let empty_args = HashMap::new();
            let tool_args = params
                .get("arguments")
                .and_then(|v| v.as_obj())
                .unwrap_or(&empty_args);
            Some(handle_tool_call(&id_json, tool_name, tool_args))
        }
        _ => Some(jsonrpc_err(
            &id_json,
            -32601,
            &format!("Method not found: {}", method),
        )),
    }
}

// ── Streamable HTTP transport (v2 Phase 3 slice 5) ─────────────────────
//
// Minimal MCP streamable-HTTP: POST a JSON-RPC message, get the JSON-RPC
// response as `application/json`; notifications get 202 with no body.
// Binds 127.0.0.1 only and has NO authentication: local-only by design,
// never expose this port. Stdio remains the primary transport. One
// request per connection (`Connection: close`), 1 MiB body cap.
//
// Binding loopback alone does not stop a web page in the user's browser
// from POSTing here (CSRF / DNS rebinding into tools like ail_run), so
// every request must also carry a loopback `Host` header and, when an
// `Origin` header is present (browsers always send one on POST fetches),
// a loopback Origin. Non-browser local clients send no Origin and a
// 127.0.0.1/localhost Host, so they keep working unchanged.

/// True for a `Host` header value (or Origin authority) naming loopback:
/// `127.0.0.1`, `localhost`, or `[::1]`, each with an optional `:port`.
fn is_loopback_authority(authority: &str) -> bool {
    let a = authority.trim().to_ascii_lowercase();
    if a.is_empty() || a.chars().any(|c| c.is_whitespace() || c == '@' || c == '/') {
        return false;
    }
    let host: &str = if let Some(rest) = a.strip_prefix('[') {
        // Bracketed IPv6 literal: only ::1, then optional :port.
        match rest.split_once(']') {
            Some((h, "")) => h,
            Some((h, tail))
                if tail.starts_with(':')
                    && tail[1..].chars().all(|c| c.is_ascii_digit())
                    && tail.len() > 1 =>
            {
                h
            }
            _ => return false,
        }
    } else {
        match a.rsplit_once(':') {
            Some((h, port))
                if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) =>
            {
                h
            }
            _ => a.as_str(),
        }
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// True only for an `Origin` value of the form `http(s)://<loopback>`.
/// `null` (sandboxed frames), other schemes, and any non-loopback host
/// are rejected.
fn is_loopback_origin(origin: &str) -> bool {
    let o = origin.trim();
    let authority = match o
        .strip_prefix("http://")
        .or_else(|| o.strip_prefix("https://"))
    {
        Some(rest) => rest,
        None => return false,
    };
    // Origin is scheme + authority only; tolerate a lone trailing slash.
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    !authority.contains(['/', '?', '#']) && is_loopback_authority(authority)
}

/// Validate Host/Origin of one HTTP request head. Returns Err(reason)
/// when the request must be rejected with 403 before any tool runs.
fn check_http_host_origin(headers: &str) -> Result<(), &'static str> {
    let mut seen_host = false;
    for line in headers.lines().skip(1) {
        let (name, value) = match line.split_once(':') {
            Some(kv) => kv,
            None => continue,
        };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("host") {
            seen_host = true;
            if !is_loopback_authority(value) {
                return Err("forbidden Host header (loopback only)");
            }
        } else if name.eq_ignore_ascii_case("origin") {
            if !is_loopback_origin(value) {
                return Err("forbidden Origin header (loopback only)");
            }
        }
    }
    if !seen_host {
        return Err("missing Host header (loopback only)");
    }
    Ok(())
}

pub fn run_mcp_http(port: u16) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("ailc-rs mcp --http: cannot bind 127.0.0.1:{}: {}", port, e);
            std::process::exit(1);
        }
    };
    eprintln!(
        "ailc-rs mcp streamable HTTP on http://127.0.0.1:{}/mcp (localhost only, no auth)",
        port
    );
    for stream in listener.incoming() {
        let mut stream = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
        // Read headers up to the blank line, then Content-Length body.
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break Some(pos + 4);
            }
            if buf.len() > 64 * 1024 {
                break None;
            }
            match stream.read(&mut chunk) {
                Ok(0) => break None,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => break None,
            }
        };
        let header_end = match header_end {
            Some(h) => h,
            None => continue,
        };
        let headers = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        // CSRF / DNS-rebinding guard: reject non-loopback Host/Origin
        // before reading the body or dispatching any tool.
        if let Err(reason) = check_http_host_origin(&headers) {
            let payload = format!("{{\"error\":\"{}\"}}", reason);
            let response = format!(
                "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
            continue;
        }
        let mut lines = headers.lines();
        let request_line = lines.next().unwrap_or("");
        let method = request_line.split_whitespace().next().unwrap_or("");
        let content_length: usize = headers
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.trim().parse().ok())
            .unwrap_or(0);
        if content_length > 1024 * 1024 {
            let _ = stream.write_all(
                b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            continue;
        }
        while buf.len() < header_end + content_length {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => break,
            }
        }
        let body = String::from_utf8_lossy(
            &buf[header_end..(header_end + content_length).min(buf.len())],
        )
        .into_owned();
        let (status, payload): (&str, String) = if method != "POST" {
            (
                "405 Method Not Allowed",
                "{\"error\":\"POST JSON-RPC to /mcp\"}".to_string(),
            )
        } else {
            match handle_jsonrpc_line(&body) {
                Some(resp) => ("200 OK", resp),
                None => ("202 Accepted", String::new()),
            }
        };
        let response = format!(
            "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            status,
            payload.len(),
            payload
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    }
}

pub fn run_mcp_stdio() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = io::BufReader::new(stdin.lock());
    let mut out = io::BufWriter::new(stdout.lock());
    // Read raw bytes line by line: `BufRead::lines` errors on invalid
    // UTF-8 and used to kill the server, dropping every later request.
    // A bad line now gets a JSON-RPC parse error and serving continues.
    let mut raw: Vec<u8> = Vec::new();
    loop {
        raw.clear();
        match input.read_until(b'\n', &mut raw) {
            Ok(0) => break, // EOF
            Ok(_) => {}
            Err(e) => {
                eprintln!("ailc-rs mcp stdin error: {}", e);
                break;
            }
        }
        let resp = match std::str::from_utf8(&raw) {
            Ok(line) => handle_jsonrpc_line(line),
            Err(_) => Some(jsonrpc_err("null", -32700, "Parse error: invalid UTF-8")),
        };
        if let Some(resp) = resp {
            if let Err(e) = writeln!(out, "{}", resp).and_then(|_| out.flush()) {
                eprintln!("ailc-rs mcp stdout error: {}", e);
                break;
            }
        }
    }
}
