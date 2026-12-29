//! AIL developer tools (`ailc-tools`, v2 Phase 2): canonical formatter
//! (`ailc-rs fmt`) and static linter (`ailc-rs lint`), ported from the
//! Python compiler's `ailc/fmt.py` and `ailc/lint.py` so deleting Python
//! does not regress the agent loop. Zero external crates.

extern crate ailc_lexer;
extern crate ailc_parser;

use ailc_parser::{Diag, Expr, ProgramSummary, Stmt};
use std::collections::HashSet;

// ── Formatter ───────────────────────────────────────────────────────────

/// Canonical formatting, equivalent to Python `format_source`: 4-space
/// indentation by brace depth, one blank line max, no leading/trailing
/// blank lines, single trailing newline, CRLF normalized. Line interiors
/// (spacing, comments, string contents) are preserved verbatim, so
/// formatting never changes semantics. Improvements over the Python
/// version: braces inside `/* */` block comments and char literals do not
/// affect indentation. Idempotent: `format_source(format_source(x)) ==
/// format_source(x)`.
pub fn format_source(source: &str) -> String {
    let normalized = source.replace("\r\n", "\n");
    let mut out: Vec<String> = Vec::new();
    let mut indent: i64 = 0;
    let mut prev_blank = false;
    let mut in_block_comment = false;

    for raw in normalized.split('\n') {
        let stripped = raw.trim();
        if stripped.is_empty() {
            if !prev_blank && !out.is_empty() {
                out.push(String::new());
                prev_blank = true;
            }
            continue;
        }
        prev_blank = false;

        // Dedent before leading closing braces (not inside block comments).
        let leading_closes = if in_block_comment {
            0
        } else {
            stripped.chars().take_while(|&c| c == '}').count() as i64
        };
        let cur_indent = (indent - leading_closes).max(0) as usize;
        out.push(format!("{}{}", "    ".repeat(cur_indent), stripped));

        // Count net braces outside strings, char literals, and comments.
        let bytes = stripped.as_bytes();
        let mut opens: i64 = 0;
        let mut closes: i64 = 0;
        let mut i = 0usize;
        while i < bytes.len() {
            let c = bytes[i];
            if in_block_comment {
                if c == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    in_block_comment = false;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            match c {
                b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => break,
                b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                    in_block_comment = true;
                    i += 2;
                }
                b'"' | b'\'' => {
                    // Skip string / char literal (escape-aware). A lone
                    // apostrophe that never closes on the line is treated
                    // as ordinary text from the quote onward.
                    let quote = c;
                    let mut j = i + 1;
                    let mut closed = false;
                    while j < bytes.len() {
                        if bytes[j] == b'\\' {
                            j += 2;
                            continue;
                        }
                        if bytes[j] == quote {
                            closed = true;
                            j += 1;
                            break;
                        }
                        j += 1;
                    }
                    if closed {
                        i = j;
                    } else {
                        i += 1;
                    }
                }
                b'{' => {
                    opens += 1;
                    i += 1;
                }
                b'}' => {
                    closes += 1;
                    i += 1;
                }
                _ => i += 1,
            }
        }
        indent = (indent + opens - closes).max(0);
    }

    while out.last().map(|l| l.is_empty()).unwrap_or(false) {
        out.pop();
    }
    let mut result = out.join("\n");
    result.push('\n');
    result
}

// ── Linter ──────────────────────────────────────────────────────────────

fn is_snake_case(name: &str) -> bool {
    // ^_?[a-z][a-z0-9_]*$
    let s = name.strip_prefix('_').unwrap_or(name);
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_pascal_case(name: &str) -> bool {
    // ^[A-Z][A-Za-z0-9]*$
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_uppercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric())
}

fn collect_reads(expr: &Expr, reads: &mut HashSet<String>) {
    match expr {
        Expr::Ident(name) => {
            reads.insert(name.clone());
        }
        Expr::Unary { operand, .. } => collect_reads(operand, reads),
        Expr::Binary { left, right, .. } => {
            collect_reads(left, reads);
            collect_reads(right, reads);
        }
        Expr::Call { callee, args, .. } => {
            collect_reads(callee, reads);
            for a in args {
                collect_reads(a, reads);
            }
        }
        Expr::Launch { cfg_args, args, .. } => {
            for a in cfg_args.iter().chain(args.iter()) {
                collect_reads(a, reads);
            }
        }
        Expr::MethodCall { receiver, args, .. } => {
            collect_reads(receiver, reads);
            for a in args {
                collect_reads(a, reads);
            }
        }
        Expr::Field { object, .. } => collect_reads(object, reads),
        Expr::Index { object, index } => {
            collect_reads(object, reads);
            collect_reads(index, reads);
        }
        Expr::StructLit { fields, .. } => {
            for (_, v) in fields {
                collect_reads(v, reads);
            }
        }
        Expr::ArrayLit(items) | Expr::TupleLit(items) => {
            for it in items {
                collect_reads(it, reads);
            }
        }
        Expr::Try(inner) => collect_reads(inner, reads),
        Expr::IfExpr { cond, then_e, else_e } => {
            collect_reads(cond, reads);
            collect_reads(then_e, reads);
            collect_reads(else_e, reads);
        }
        Expr::Match { scrutinee, arm_bodies, .. } => {
            collect_reads(scrutinee, reads);
            for body in arm_bodies {
                collect_stmt_reads(body, reads);
            }
        }
        Expr::Closure { body, .. } => collect_stmt_reads(body, reads),
        Expr::FString(raw) => {
            // Interpolated identifiers are reads; the AST keeps f-strings
            // raw, so scan `{...}` segments (skipping `{{`/`}}` escapes
            // and field names after `.`).
            let bytes = raw.as_bytes();
            let mut i = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'{' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    i += 2;
                    continue;
                }
                if bytes[i] != b'{' {
                    i += 1;
                    continue;
                }
                let mut depth = 1usize;
                let mut j = i + 1;
                let mut prev = 0u8;
                while j < bytes.len() && depth > 0 {
                    let c = bytes[j];
                    if c == b'{' {
                        depth += 1;
                    } else if c == b'}' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    } else if (c.is_ascii_alphabetic() || c == b'_') && prev != b'.' {
                        let start = j;
                        while j < bytes.len()
                            && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_')
                        {
                            j += 1;
                        }
                        reads.insert(raw[start..j].to_string());
                        prev = bytes[j - 1];
                        continue;
                    }
                    if !c.is_ascii_whitespace() {
                        prev = c;
                    }
                    j += 1;
                }
                i = j + 1;
            }
        }
        Expr::Int(_) | Expr::Float(_) | Expr::Bool(_) | Expr::Str(_)
        | Expr::Path(_) => {}
    }
}

/// Reads inside nested statement bodies (match arms, closures) without
/// registering their declarations in the enclosing function.
fn collect_stmt_reads(stmts: &[Stmt], reads: &mut HashSet<String>) {
    for s in stmts {
        match s {
            Stmt::Let { value, .. } => collect_reads(value, reads),
            Stmt::Assign { target_expr, value, .. } => {
                collect_reads(target_expr, reads);
                collect_reads(value, reads);
            }
            Stmt::Return { value: Some(v), .. } => collect_reads(v, reads),
            Stmt::If { cond, then_body, else_body } => {
                collect_reads(cond, reads);
                collect_stmt_reads(then_body, reads);
                collect_stmt_reads(else_body, reads);
            }
            Stmt::While { cond, body } => {
                collect_reads(cond, reads);
                collect_stmt_reads(body, reads);
            }
            Stmt::For { start, end, body, .. } => {
                collect_reads(start, reads);
                collect_reads(end, reads);
                collect_stmt_reads(body, reads);
            }
            Stmt::Loop { body } | Stmt::Spawn { body } => collect_stmt_reads(body, reads),
            Stmt::Expr(e) => collect_reads(e, reads),
            _ => {}
        }
    }
}

struct Declared {
    name: String,
    is_mut: bool,
    line: usize,
    col: usize,
}

fn walk_stmts(
    stmts: &[Stmt],
    declared: &mut Vec<Declared>,
    reads: &mut HashSet<String>,
    mutated: &mut HashSet<String>,
) {
    for s in stmts {
        match s {
            Stmt::Let { name, is_mut, value, line, col, .. } => {
                collect_reads(value, reads);
                // Python dict semantics: redeclare overwrites, keeps order.
                if let Some(d) = declared.iter_mut().find(|d| &d.name == name) {
                    d.is_mut = *is_mut;
                    d.line = *line;
                    d.col = *col;
                } else {
                    declared.push(Declared {
                        name: name.clone(),
                        is_mut: *is_mut,
                        line: *line,
                        col: *col,
                    });
                }
            }
            Stmt::Assign { target, target_expr, value, .. } => {
                if matches!(target_expr, Expr::Ident(n) if n == target) {
                    mutated.insert(target.clone());
                } else {
                    collect_reads(target_expr, reads);
                    // Field/index assignment mutates the root binding.
                    let mut root = target_expr;
                    loop {
                        match root {
                            Expr::Field { object, .. } => root = object,
                            Expr::Index { object, .. } => root = object,
                            Expr::Ident(n) => {
                                mutated.insert(n.clone());
                                break;
                            }
                            _ => break,
                        }
                    }
                }
                collect_reads(value, reads);
            }
            Stmt::Return { value: Some(v), .. } => collect_reads(v, reads),
            Stmt::Expr(e) => {
                collect_reads(e, reads);
                // `&mut x` passed to a call, or a method call on `x`,
                // counts as mutation (Python lint parity).
                match e {
                    Expr::Call { args, .. } => {
                        for a in args {
                            if let Expr::Unary { op, operand } = a {
                                if op == "&mut" {
                                    if let Expr::Ident(n) = operand.as_ref() {
                                        mutated.insert(n.clone());
                                    }
                                }
                            }
                        }
                    }
                    Expr::MethodCall { receiver, .. } => {
                        if let Expr::Ident(n) = receiver.as_ref() {
                            mutated.insert(n.clone());
                        }
                    }
                    _ => {}
                }
            }
            Stmt::If { cond, then_body, else_body } => {
                collect_reads(cond, reads);
                walk_stmts(then_body, declared, reads, mutated);
                walk_stmts(else_body, declared, reads, mutated);
            }
            Stmt::While { cond, body } => {
                collect_reads(cond, reads);
                walk_stmts(body, declared, reads, mutated);
            }
            Stmt::For { start, end, body, .. } => {
                collect_reads(start, reads);
                collect_reads(end, reads);
                walk_stmts(body, declared, reads, mutated);
            }
            Stmt::Loop { body } | Stmt::Spawn { body } => {
                walk_stmts(body, declared, reads, mutated)
            }
            _ => {}
        }
    }
}

/// Lint a parsed program. `struct_lines` maps struct name -> (line, col)
/// for W0002 spans (the AST does not carry struct spans).
pub fn lint_program(
    prog: &ProgramSummary,
    struct_lines: &dyn Fn(&str) -> (usize, usize),
) -> Vec<Diag> {
    let mut warnings: Vec<Diag> = Vec::new();

    for st in &prog.structs {
        if !is_pascal_case(&st.name) {
            let (line, col) = struct_lines(&st.name);
            warnings.push(Diag {
                code: "W0002",
                line,
                col,
                msg: format!("Struct '{}' should use PascalCase", st.name),
                fix: format!("rename struct to PascalCase"),
            });
        }
    }

    for f in &prog.functions {
        if !is_snake_case(&f.name) {
            warnings.push(Diag {
                code: "W0001",
                line: f.line,
                col: f.col,
                msg: format!("Function '{}' should use snake_case", f.name),
                fix: "rename function to snake_case".to_string(),
            });
        }
        let mut declared: Vec<Declared> = Vec::new();
        let mut reads: HashSet<String> = HashSet::new();
        let mut mutated: HashSet<String> = HashSet::new();
        walk_stmts(&f.body, &mut declared, &mut reads, &mut mutated);
        for d in &declared {
            if d.name.starts_with('_') {
                continue;
            }
            if !reads.contains(&d.name) && !mutated.contains(&d.name) {
                warnings.push(Diag {
                    code: "W0004",
                    line: d.line,
                    col: d.col,
                    msg: format!("Unused variable '{}' in function '{}'", d.name, f.name),
                    fix: format!("prefix with _ or remove '{}'", d.name),
                });
            } else if d.is_mut && !mutated.contains(&d.name) {
                warnings.push(Diag {
                    code: "W0003",
                    line: d.line,
                    col: d.col,
                    msg: format!("Variable '{}' is declared `mut` but never mutated", d.name),
                    fix: format!("remove `mut` from '{}'", d.name),
                });
            }
        }
    }
    warnings
}

/// Lint AIL source text. Parse errors are returned as `Err` with the
/// parser's diagnostic string, matching `ailc-rs check` error surfacing.
pub fn lint_source(source: &str) -> Result<Vec<Diag>, String> {
    let tokens = ailc_lexer::tokenize(source)?;
    let prog = ailc_parser::parse(&tokens)?;
    // Struct spans from tokens: STRUCT keyword followed by IDENT name.
    let mut spans: Vec<(String, usize, usize)> = Vec::new();
    for w in tokens.windows(2) {
        if w[0].kind == "STRUCT" && w[1].kind == "IDENT" {
            spans.push((w[1].value.clone(), w[1].span.line, w[1].span.col));
        }
    }
    Ok(lint_program(&prog, &|name| {
        spans
            .iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, l, c)| (*l, *c))
            .unwrap_or((1, 1))
    }))
}
