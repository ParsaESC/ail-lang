//! AIL developer tools (`ailc-tools`, v2 Phase 2): canonical formatter
//! (`ailc-rs fmt`) and static linter (`ailc-rs lint`), ported from the
//! Python compiler's `ailc/fmt.py` and `ailc/lint.py` so deleting Python
//! does not regress the agent loop. Zero external crates.

extern crate ailc_lexer;
extern crate ailc_parser;

pub mod fuzz_gen;

use ailc_parser::{Diag, Expr, ProgramSummary, Stmt};
use std::collections::{BTreeMap, BTreeSet, HashSet};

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
    format_source_mapped(source).0
}

/// `format_source` plus a line map for range formatting: `map[i]` is
/// the index of the formatted line produced by input line `i` (input
/// lines are `source.split('\n')`, so a CRLF line still counts once),
/// or `None` when the line is dropped (collapsed/leading/trailing
/// blank). Formatted line indices count content lines only, i.e.
/// `formatted.split('\n')` without its final empty element. Every
/// non-blank input line produces exactly one formatted line, so the
/// map is monotonic and range formatting can reuse this engine
/// verbatim instead of forking the rules.
pub fn format_source_mapped(source: &str) -> (String, Vec<Option<usize>>) {
    let normalized = source.replace("\r\n", "\n");
    let mut out: Vec<String> = Vec::new();
    // Input line that produced each output line (to unmap the
    // trailing blank popped at the end).
    let mut out_src: Vec<usize> = Vec::new();
    let mut map: Vec<Option<usize>> = Vec::new();
    let mut indent: i64 = 0;
    let mut prev_blank = false;
    let mut in_block_comment = false;

    for (line_idx, raw) in normalized.split('\n').enumerate() {
        let stripped = raw.trim();
        if stripped.is_empty() {
            if !prev_blank && !out.is_empty() {
                map.push(Some(out.len()));
                out.push(String::new());
                out_src.push(line_idx);
                prev_blank = true;
            } else {
                map.push(None);
            }
            continue;
        }
        prev_blank = false;
        map.push(Some(out.len()));
        out_src.push(line_idx);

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
        if let Some(src_line) = out_src.pop() {
            map[src_line] = None;
        }
    }
    let mut result = out.join("\n");
    result.push('\n');
    (result, map)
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
        Expr::Cast { expr, .. } => collect_reads(expr, reads),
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
            // Interpolated identifiers are reads; re-parse each
            // interpolation (nested f-strings recurse) instead of
            // scanning raw text, which counted string-literal
            // contents and the nested `f` prefix as reads.
            for e in ailc_parser::fstring_interpolation_exprs(raw) {
                collect_reads(&e, reads);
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
            Stmt::ForEach { iter, body, .. } => {
                collect_reads(iter, reads);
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
            Stmt::ForEach { vars, iter, body, line, col } => {
                collect_reads(iter, reads);
                for v in vars {
                    declared.push(Declared { name: v.clone(), is_mut: false, line: *line, col: *col });
                }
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

// ── Agent-core commands (v2 Phase 2 slice 3) ────────────────────────────
// Ported from Python `ailc/agent_tools.py` (`explain_error`, `index_project`,
// `generate_agent_context`, `refactor_rename`, `query_symbol`) so deleting
// Python does not regress the agent loop. Pure functions over
// `(relative_path, source)` pairs; CLI/MCP own filesystem access.

pub fn escape_json(s: &str) -> String {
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

fn json_str_array(items: &[String]) -> String {
    let inner: Vec<String> = items
        .iter()
        .map(|s| format!("\"{}\"", escape_json(s)))
        .collect();
    format!("[{}]", inner.join(","))
}

// ── explain: diagnostic catalog ─────────────────────────────────────────

pub struct ExplainEntry {
    pub code: &'static str,
    pub title: &'static str,
    pub explanation: &'static str,
    pub failing: &'static str,
    pub passing: &'static str,
    pub fix: &'static str,
}

/// Catalog ported from Python `ailc/api.py` ERROR_CATALOG, extended with
/// codes Python lacked (W0001-W0004 lint, W0403, W0601/W0602 honesty
/// warnings) and corrected where Rust semantics differ (E0501 is the
/// package-manifest code in ailc-rs, not Python's spawn race check).
pub const ERROR_CATALOG: &[ExplainEntry] = &[
    ExplainEntry { code: "E0001", title: "Lexical Error",
        explanation: "The lexer encountered an invalid character or unterminated string/comment literal.",
        failing: "fn main() { let s = \"unterminated; }",
        passing: "fn main() { let s = \"terminated\"; }",
        fix: "Close the string/comment or remove the invalid character at the reported span." },
    ExplainEntry { code: "E0002", title: "Syntax Error",
        explanation: "The parser encountered an unexpected token that violates AIL's unambiguous grammar. Also covers unknown or not-yet-supported attributes.",
        failing: "fn main() { let x = ; }",
        passing: "fn main() { let x = 42; }",
        fix: "Fix the token at the reported span; `ailc-rs fix --all` repairs missing semicolons mechanically." },
    ExplainEntry { code: "E0101", title: "Unknown Derive Macro",
        explanation: "A struct referenced a @derive(...) macro that is not registered. Known derives: Debug, Clone, Eq, Serialize.",
        failing: "@derive(NonExistent)\nstruct S { x: i64 }",
        passing: "@derive(Debug, Clone)\nstruct S { x: i64 }",
        fix: "Use only Debug, Clone, Eq, Serialize in @derive(...)." },
    ExplainEntry { code: "E0201", title: "Type Mismatch",
        explanation: "An expression's inferred type does not match the expected type (AIL forbids silent implicit coercions). Also covers missing return values and missing struct fields.",
        failing: "fn main() { let x: i64 = \"hello\"; }",
        passing: "fn main() { let x: i64 = 42; }",
        fix: "Change the value or the declared type so they agree; add an explicit conversion instead of relying on coercion." },
    ExplainEntry { code: "E0202", title: "Undefined Identifier or Function",
        explanation: "A variable, struct, function, or method was referenced without being declared or imported (including unknown methods on builtin receivers such as str/String/VecI64).",
        failing: "fn main() { let y = missing_fn(1); }",
        passing: "use std::math;\nfn main() { let y = sigmoid_f64(1.0); }",
        fix: "Declare it, import its module with `use`, or fix the spelling; `ailc-rs fix --all` repairs typos and missing stdlib imports." },
    ExplainEntry { code: "E0203", title: "Wrong Function Arity",
        explanation: "A function or method call passed a different number of arguments than the signature requires (including builtin methods such as str.as_str).",
        failing: "fn add(a: i64, b: i64) -> i64 { return a + b; }\nfn main() { let z = add(1); }",
        passing: "fn add(a: i64, b: i64) -> i64 { return a + b; }\nfn main() { let z = add(1, 2); }",
        fix: "Pass exactly the declared number of arguments; check the signature with `ailc-rs query <fn>`." },
    ExplainEntry { code: "E0204", title: "Non-Exhaustive Match Expression",
        explanation: "A `match` expression does not cover all possible variants or values; add the missing arms or a wildcard `_` arm.",
        failing: "enum Color { Red, Blue }\nfn f(c: Color) -> i64 { return match c { Color::Red => 1 }; }",
        passing: "enum Color { Red, Blue }\nfn f(c: Color) -> i64 { return match c { Color::Red => 1, Color::Blue => 2 }; }",
        fix: "Add an arm per missing variant; `ailc-rs fix --all` inserts stub arms." },
    ExplainEntry { code: "E0205", title: "Generic Instantiation Depth or Trait Bound Error",
        explanation: "A generic instantiation exceeded the maximum recursion depth or failed to satisfy a required trait bound.",
        failing: "fn bad<T: Add>(a: T, b: T) -> T { return a.add(b); }\nstruct NoAdd { x: i64 }\nfn main() { bad(NoAdd { x: 1 }, NoAdd { x: 2 }); }",
        passing: "trait Add { fn add(&self, other: Self) -> Self; }",
        fix: "Implement the required trait for the type, or relax the bound." },
    ExplainEntry { code: "E0301", title: "Compile-Time Tensor Shape Mismatch",
        explanation: "Static tensor dimensions are incompatible for matmul (@), elementwise arithmetic, or assignment.",
        failing: "fn main() { let a = tensor_zeros(2, 3); let b = tensor_zeros(5, 4); let c = a @ b; }",
        passing: "fn main() { let a = tensor_zeros(2, 3); let b = tensor_zeros(3, 4); let c = a @ b; }",
        fix: "Make inner dimensions agree for matmul and shapes identical for elementwise ops." },
    ExplainEntry { code: "E0302", title: "Compile-Time Tensor Dtype Mismatch",
        explanation: "Two tensors with incompatible element dtypes (e.g. f32 vs f64) were combined without explicit conversion.",
        failing: "fn main() { let a: Tensor<f32, [2, 2]> = tensor_zeros(2, 2); let b: Tensor<f64, [2, 2]> = tensor_zeros(2, 2); let c = a + b; }",
        passing: "fn main() { let a: Tensor<f64, [2, 2]> = tensor_zeros(2, 2); let b: Tensor<f64, [2, 2]> = tensor_zeros(2, 2); let c = a + b; }",
        fix: "Use one dtype across the expression or convert explicitly." },
    ExplainEntry { code: "E0401", title: "Use of Moved Value",
        explanation: "A non-Copy resource (String, Vec, Map, Tensor, Arena, struct) was moved to another binding and then used again.",
        failing: "fn main() { let a = string_new(\"x\"); let b = a; println(a.as_str()); }",
        passing: "fn main() { let a = string_new(\"x\"); let b = a.clone(); println(a.as_str()); }",
        fix: "Clone at the move site, borrow with &x, or reorder so the last use is the move; `ailc-rs fix --all` inserts .clone()." },
    ExplainEntry { code: "E0402", title: "Aliasing Mutable Borrow Conflict",
        explanation: "A value was mutably borrowed (&mut) while another borrow (& or &mut) was already active.",
        failing: "fn main() { let mut x = 1; let r1 = &mut x; let r2 = &mut x; }",
        passing: "fn main() { let mut x = 1; let r1 = &x; let r2 = &x; }",
        fix: "End the first borrow (last use) before taking &mut; many shared & borrows may coexist, only one &mut." },
    ExplainEntry { code: "E0403", title: "Mutation of Immutable Binding",
        explanation: "Attempted to assign to or mutably borrow a variable declared without `mut`.",
        failing: "fn main() { let x = 1; x = 2; }",
        passing: "fn main() { let mut x = 1; x = 2; }",
        fix: "Declare the binding `let mut`; `ailc-rs fix --all` adds it mechanically." },
    ExplainEntry { code: "E0501", title: "Package Manifest Error",
        explanation: "ail.toml / ail.lock is malformed, a dependency path escapes the project, or --locked verification failed. E0501 is also the spawn data-race / non-Send Tape capture code (Python parity, v2 slice 5).",
        failing: "[package]\nname = \"../escape\"",
        passing: "[package]\nname = \"my_app\"",
        fix: "Manifest: fix ail.toml fields/paths, then regenerate the lockfile with `ailc-rs lock`. Spawn: wrap shared state in MutexI64/ChannelI64 and do not capture a Tape or mutate outer variables inside `spawn`." },
    ExplainEntry { code: "E0502", title: "Dependency Version Conflict",
        explanation: "One package name resolved to two different versions or sources (a diamond dependency), or no available version satisfies every constraint. AIL locks exactly one version per package; the diagnostic names both requirers and their constraints.",
        failing: "a = { path = \"../a\" } # a requires x 1.0.0, b requires x 2.0.0",
        passing: "a = { path = \"../a\" } # a and b both accept x ^1.0.0",
        fix: "Align the conflicting constraints so one version satisfies every requirer, then re-run `ailc-rs lock`. `ailc-rs pkg tree` shows the resolved graph." },
    ExplainEntry { code: "E0503", title: "Package Audit Finding",
        explanation: "`ailc-rs pkg audit` found the lockfile missing, unparseable, drifted from the resolved graph (including a tampered dependency), or a remote source without its sha256/tree pin. Audit is fails-closed and never rewrites ail.lock.",
        failing: "ailc-rs pkg audit   # E0503 lock drift for 'mathlib'",
        passing: "ailc-rs lock && ailc-rs pkg audit   # audit ok",
        fix: "Restore the locked content, or re-run `ailc-rs lock` only if the change is intended, then audit again." },
    ExplainEntry { code: "E0601", title: "Native Linker Error",
        explanation: "The system linker failed to produce the native binary or shared library, usually an unresolved extern \"C\" symbol.",
        failing: "extern \"C\" fn nonexistent_sym() -> i64;\nfn main() -> i64 { return nonexistent_sym(); }",
        passing: "extern \"C\" fn puts(s: str) -> i32;\nfn main() -> i64 { puts(\"ok\"); return 0; }",
        fix: "Check the extern symbol name/signature against the C library being linked." },
    ExplainEntry { code: "E0603", title: "Unsupported Codegen Feature",
        explanation: "The selected backend does not support lowering this construct (e.g. @kernel GPU code), a closure captured a borrowed value (which would dangle once it escapes), a non-Send heap value (Tensor/Vec/String) was captured across a `spawn` thread boundary, or the program uses a capability/builtin outside the wasm32-wasi subset (@fs/@net, spawn, extern, tensor/AD, libm transcendentals; see docs/wasi.md).",
        failing: "@kernel\nfn k() { }",
        passing: "fn k() { }",
        fix: "Rewrite using supported constructs (see GAPS.md); clone or move an owned value into the closure, and share across `spawn` only via Mutex/Channel." },
    ExplainEntry { code: "E0701", title: "Missing Capability Effect",
        explanation: "A fn called a capability builtin (fs_*/net_*/proc_*/env_*/extern) or an effectful fn without declaring the matching @fs/@net/@proc/@env/@unsafe annotation, or an effectful handle flowed into a slot whose fn-type effect row does not cover it. Unannotated fns and plain fn(T) -> R handles are pure; main/@test are entry grants and must declare what they use.",
        failing: "fn load(p: str) -> String { return fs_read_to_string(p); }",
        passing: "@fs fn load(p: str) -> String { return fs_read_to_string(p); }",
        fix: "Add the named annotation to the caller, annotate the handle slot as @fs fn(T) -> R, or move the capability call behind an annotated fn." },
    ExplainEntry { code: "W0001", title: "Lint: Function Name Not snake_case",
        explanation: "Function names use snake_case by AIL convention.",
        failing: "fn BadFunction() -> i64 { return 1; }",
        passing: "fn bad_function() -> i64 { return 1; }",
        fix: "Rename the function to snake_case (`ailc-rs refactor rename <file> BadFunction bad_function`)." },
    ExplainEntry { code: "W0002", title: "Lint: Struct Name Not PascalCase",
        explanation: "Struct names use PascalCase by AIL convention.",
        failing: "struct bad_name { x: i64 }",
        passing: "struct BadName { x: i64 }",
        fix: "Rename the struct to PascalCase." },
    ExplainEntry { code: "W0003", title: "Lint: mut Binding Never Mutated",
        explanation: "A variable is declared `mut` but never mutated, hiding intent from readers and agents.",
        failing: "fn main() { let mut x = 1; println(x); }",
        passing: "fn main() { let x = 1; println(x); }",
        fix: "Remove `mut`, or mutate the binding where intended." },
    ExplainEntry { code: "W0004", title: "Lint: Unused Variable",
        explanation: "A local binding is declared but never read.",
        failing: "fn main() { let unused = 1; println(2); }",
        passing: "fn main() { let _unused = 1; println(2); }",
        fix: "Use it, remove it, or prefix the name with _." },
    ExplainEntry { code: "W0403", title: "Auto-Fix Warning: Redundant mut Removed",
        explanation: "The auto-fixer removed a redundant `mut` (same root cause as lint W0003, reported by `ailc-rs fix`).",
        failing: "fn main() { let mut x = 1; println(x); }",
        passing: "fn main() { let x = 1; println(x); }",
        fix: "No action needed after fix; declare `mut` only when the binding is mutated." },
    ExplainEntry { code: "W0601", title: "spawn Threading (retired warning)",
        explanation: "Historical: spawn used to execute inline sequentially. Since v2 slice 5 spawn runs on a real thread (task group, joined before the next non-spawn statement / return), so W0601 is no longer emitted.",
        failing: "fn main() { spawn { println(1); } println(2); } // order of 1/2 is now unspecified",
        passing: "fn main() { spawn { println(1); } println(2); } // joined before return",
        fix: "Synchronize shared state with MutexI64/ChannelI64; do not rely on spawn print ordering." },
    ExplainEntry { code: "W0602", title: "async/await Not Lowered",
        explanation: "`async fn` and `.await` are parsed but never lowered to an executor; calls run synchronously.",
        failing: "async fn f() -> i64 { return 1; }\nfn main() { println(f().await); }",
        passing: "fn f() -> i64 { return 1; }\nfn main() { println(f()); }",
        fix: "Write synchronous code; async is reserved syntax until an executor exists." },
];

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut curr = vec![i];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            curr.push(std::cmp::min(
                std::cmp::min(prev[j] + 1, curr[j - 1] + 1),
                prev[j - 1] + cost,
            ));
        }
        prev = curr;
    }
    prev[b.len()]
}

/// Closest catalog code by edit distance (for unknown-code suggestions).
pub fn explain_suggestion(code: &str) -> Option<&'static str> {
    let key = code.to_uppercase();
    ERROR_CATALOG
        .iter()
        .map(|e| (levenshtein(&key, e.code), e.code))
        .filter(|(d, _)| *d <= 2)
        .min()
        .map(|(_, c)| c)
}

pub fn explain_lookup(code: &str) -> Option<&'static ExplainEntry> {
    let key = code.to_uppercase();
    ERROR_CATALOG.iter().find(|e| e.code == key)
}

pub fn explain_json(code: &str) -> String {
    match explain_lookup(code) {
        Some(e) => format!(
            "{{\"ok\":true,\"code\":\"{}\",\"title\":\"{}\",\"explanation\":\"{}\",\"failing\":\"{}\",\"passing\":\"{}\",\"fix\":\"{}\"}}",
            e.code,
            escape_json(e.title),
            escape_json(e.explanation),
            escape_json(e.failing),
            escape_json(e.passing),
            escape_json(e.fix)
        ),
        None => {
            let key = code.to_uppercase();
            let suggestion = explain_suggestion(code)
                .map(|s| format!(",\"suggestion\":\"{}\"", s))
                .unwrap_or_default();
            let available: Vec<String> =
                ERROR_CATALOG.iter().map(|e| e.code.to_string()).collect();
            format!(
                "{{\"ok\":false,\"code\":\"{}\",\"error\":\"Unknown error code '{}'\"{},\"available_codes\":{}}}",
                escape_json(&key),
                escape_json(&key),
                suggestion,
                json_str_array(&available)
            )
        }
    }
}

// ── diagnostics JSON schema v1 ──────────────────────────────────────────
//
// Stable, versioned envelope for machine consumers (agents, editors, CI).
// Contract (docs/DIAGNOSTICS_JSON.md, docs/diagnostics-v1.schema.json):
//   {"schema":"ail-diagnostics","version":1,"ok":bool,
//    "diagnostics":[{"code","severity":"error"|"warning","message",
//      "span":{"file","start":{"line","column"},"end":{"line","column"}},
//      "fix_hint","example":string|null}]}
// Lines/columns are 1-based; columns are UTF-8 byte columns (the lexer's
// native span unit — LSP converts to UTF-16 at its boundary). Within v1,
// fields are only ever added, never removed or retyped; a breaking change
// bumps `version`. `example` is the catalog failing example for the code,
// or null for codes not in the catalog. `fix_hint` falls back to the
// catalog fix when the diagnostic carries none.

pub const DIAGNOSTICS_SCHEMA: &str = "ail-diagnostics";
pub const DIAGNOSTICS_VERSION: u32 = 1;

/// Refined span (start_col, end_col_exclusive; 1-based byte columns) for
/// a diagnostic given its source line. Most diagnostics already point at
/// their token; E0202 from the type checker points at the enclosing
/// call/statement (ident expressions carry no span), so when the message
/// names the identifier (`undefined variable X` / `undefined fn X`) the
/// span is refined to that identifier's first occurrence at or after the
/// reported column. Without source, a 1-column span at the reported col.
pub fn diag_span_refined(d: &Diag, source: Option<&str>) -> (usize, usize) {
    let start = d.col.max(1);
    let src = match source {
        Some(s) => s,
        None => return (start, start + 1),
    };
    let line = match src.lines().nth(d.line.saturating_sub(1)) {
        Some(l) => l,
        None => return (start, start + 1),
    };
    let bytes = line.as_bytes();
    let ident_at = |i: usize| -> Option<usize> {
        if i >= bytes.len() || !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
            return None;
        }
        let mut end = i;
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
            end += 1;
        }
        Some(end)
    };
    if let Some(end) = ident_at(start - 1) {
        return (start, end + 1);
    }
    // Named-identifier refinement (E0202): search at/after reported col.
    for pat in ["undefined variable ", "undefined fn "] {
        if let Some(rest) = d.msg.strip_prefix(pat) {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                let mut i = start - 1;
                while i + name.len() <= bytes.len() {
                    if &line[i..i + name.len()] == name.as_str()
                        && (i == 0
                            || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
                        && ident_at(i) == Some(i + name.len())
                    {
                        return (i + 1, i + name.len() + 1);
                    }
                    i += 1;
                }
            }
        }
    }
    (start, start + 1)
}

/// One diagnostics-v1 entry. `file` may be empty when unknown.
pub fn diag_json_v1_entry(file: &str, d: &Diag, source: Option<&str>) -> String {
    let entry = explain_lookup(d.code);
    let severity = if d.code.starts_with('W') {
        "warning"
    } else {
        "error"
    };
    let fix_hint = if !d.fix.is_empty() {
        d.fix.as_str()
    } else {
        entry.map(|e| e.fix).unwrap_or("")
    };
    let example = match entry {
        Some(e) => format!("\"{}\"", escape_json(e.failing)),
        None => "null".to_string(),
    };
    let (start_col, end_col) = diag_span_refined(d, source);
    format!(
        "{{\"code\":\"{}\",\"severity\":\"{}\",\"message\":\"{}\",\"span\":{{\"file\":\"{}\",\"start\":{{\"line\":{},\"column\":{}}},\"end\":{{\"line\":{},\"column\":{}}}}},\"fix_hint\":\"{}\",\"example\":{}}}",
        escape_json(d.code),
        severity,
        escape_json(&d.msg),
        escape_json(file),
        d.line.max(1),
        start_col,
        d.line.max(1),
        end_col,
        escape_json(fix_hint),
        example
    )
}

/// Full diagnostics-v1 envelope. `ok` means "no diagnostic that fails
/// this operation": for `check`, errors fail and warnings (W0602) do
/// not; for `lint`, warnings are the findings, so any warning makes
/// `ok` false. Callers pass it explicitly so both share one shape.
pub fn diagnostics_json_v1(items: &[(&str, &Diag, Option<&str>)], ok: bool) -> String {
    let entries: Vec<String> = items
        .iter()
        .map(|(file, d, src)| diag_json_v1_entry(file, d, *src))
        .collect();
    format!(
        "{{\"schema\":\"{}\",\"version\":{},\"ok\":{},\"diagnostics\":[{}]}}",
        DIAGNOSTICS_SCHEMA,
        DIAGNOSTICS_VERSION,
        ok,
        entries.join(",")
    )
}

// ── index / context / query ─────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct IndexSymbol {
    pub kind: &'static str,
    pub name: String,
    pub file: String,
    pub line: usize,
    pub is_pub: bool,
    pub sig: String,
    /// Declared capabilities (@fs/@net/@proc/@env/@unsafe); empty = pure.
    pub effects: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct IndexModule {
    pub file: String,
    pub imports: Vec<String>,
    pub loc: usize,
    pub functions: usize,
    pub structs: usize,
}

#[derive(Debug, Clone, Default)]
pub struct ProjectIndex {
    pub modules: Vec<IndexModule>,
    pub symbols: Vec<IndexSymbol>,
    /// caller "file::fn" -> sorted callees (ident calls and ".method").
    pub call_graph: BTreeMap<String, Vec<String>>,
    /// (file, parse error) for files that did not parse.
    pub errors: Vec<(String, String)>,
}

fn fn_sig(name: &str, f: &ailc_parser::FnDecl) -> String {
    let ps: Vec<String> = f
        .param_types
        .iter()
        .map(|(n, ty)| if ty.is_empty() { n.clone() } else { format!("{}:{}", n, ty) })
        .collect();
    let generics = if f.type_params.is_empty() {
        String::new()
    } else {
        let gs: Vec<String> = f
            .type_params
            .iter()
            .map(|g| {
                if g.bounds.is_empty() {
                    g.name.clone()
                } else {
                    format!("{}:{}", g.name, g.bounds.join("+"))
                }
            })
            .collect();
        format!("<{}>", gs.join(","))
    };
    let eff = if f.effects.is_empty() {
        String::new()
    } else {
        format!("{} ", f.effects.iter().map(|e| format!("@{}", e)).collect::<Vec<_>>().join(" "))
    };
    format!("{}fn {}{}({})->{}", eff, name, generics, ps.join(","), f.return_type)
}

fn extract_calls_expr(e: &Expr, calls: &mut BTreeSet<String>) {
    match e {
        Expr::Call { callee, args, .. } => {
            match &**callee {
                Expr::Ident(n) => {
                    calls.insert(n.clone());
                }
                Expr::Path(p) => {
                    calls.insert(p.join("::"));
                }
                other => extract_calls_expr(other, calls),
            }
            for a in args {
                extract_calls_expr(a, calls);
            }
        }
        Expr::MethodCall { receiver, method, args } => {
            calls.insert(format!(".{}", method));
            extract_calls_expr(receiver, calls);
            for a in args {
                extract_calls_expr(a, calls);
            }
        }
        Expr::Unary { operand, .. } | Expr::Try(operand) => extract_calls_expr(operand, calls),
        Expr::Cast { expr, .. } => extract_calls_expr(expr, calls),
        Expr::Binary { left, right, .. } => {
            extract_calls_expr(left, calls);
            extract_calls_expr(right, calls);
        }
        Expr::Field { object, .. } => extract_calls_expr(object, calls),
        Expr::Index { object, index } => {
            extract_calls_expr(object, calls);
            extract_calls_expr(index, calls);
        }
        Expr::StructLit { fields, .. } => {
            for (_, v) in fields {
                extract_calls_expr(v, calls);
            }
        }
        Expr::ArrayLit(es) | Expr::TupleLit(es) => {
            for x in es {
                extract_calls_expr(x, calls);
            }
        }
        Expr::IfExpr { cond, then_e, else_e } => {
            extract_calls_expr(cond, calls);
            extract_calls_expr(then_e, calls);
            extract_calls_expr(else_e, calls);
        }
        Expr::Match { scrutinee, arm_bodies, .. } => {
            extract_calls_expr(scrutinee, calls);
            for body in arm_bodies {
                extract_calls_stmts(body, calls);
            }
        }
        Expr::Closure { body, .. } => extract_calls_stmts(body, calls),
        Expr::Launch { cfg_args, args, .. } => {
            for a in cfg_args.iter().chain(args.iter()) {
                extract_calls_expr(a, calls);
            }
        }
        _ => {}
    }
}

fn extract_calls_stmts(stmts: &[Stmt], calls: &mut BTreeSet<String>) {
    for s in stmts {
        match s {
            Stmt::Let { value, .. } => extract_calls_expr(value, calls),
            Stmt::Assign { target_expr, value, .. } => {
                extract_calls_expr(target_expr, calls);
                extract_calls_expr(value, calls);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    extract_calls_expr(v, calls);
                }
            }
            Stmt::If { cond, then_body, else_body } => {
                extract_calls_expr(cond, calls);
                extract_calls_stmts(then_body, calls);
                extract_calls_stmts(else_body, calls);
            }
            Stmt::While { cond, body } => {
                extract_calls_expr(cond, calls);
                extract_calls_stmts(body, calls);
            }
            Stmt::For { start, end, body, .. } => {
                extract_calls_expr(start, calls);
                extract_calls_expr(end, calls);
                extract_calls_stmts(body, calls);
            }
            Stmt::ForEach { iter, body, .. } => {
                extract_calls_expr(iter, calls);
                extract_calls_stmts(body, calls);
            }
            Stmt::Loop { body } | Stmt::Spawn { body } => extract_calls_stmts(body, calls),
            Stmt::Expr(e) => extract_calls_expr(e, calls),
            Stmt::Break | Stmt::Continue => {}
        }
    }
}

/// First `KEYWORD name` declaration line from tokens (AST lacks spans for
/// struct/enum/trait/const decls).
fn decl_line(tokens: &[ailc_lexer::Token], keyword: &str, name: &str) -> usize {
    for w in tokens.windows(2) {
        if w[0].kind == keyword && w[1].kind == "IDENT" && w[1].value == name {
            return w[1].span.line;
        }
    }
    1
}

/// Build the project index from `(relative_path, source)` pairs. Input is
/// sorted by path and all output collections are deterministically ordered.
pub fn index_sources(files: &[(String, String)]) -> ProjectIndex {
    let mut sorted: Vec<(String, String)> = files.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut idx = ProjectIndex::default();
    for (rel, src) in &sorted {
        let tokens = match ailc_lexer::tokenize(src) {
            Ok(t) => t,
            Err(e) => {
                idx.errors.push((rel.clone(), e));
                continue;
            }
        };
        let prog = match ailc_parser::parse(&tokens) {
            Ok(p) => p,
            Err(e) => {
                idx.errors.push((rel.clone(), e));
                continue;
            }
        };
        let imports: Vec<String> = prog.uses.iter().map(|u| u.path.join("::")).collect();
        let loc = src
            .lines()
            .filter(|l| {
                let t = l.trim();
                !t.is_empty() && !t.starts_with("//")
            })
            .count();
        idx.modules.push(IndexModule {
            file: rel.clone(),
            imports,
            loc,
            functions: prog.functions.len() + prog.extern_fns.len(),
            structs: prog.structs.len(),
        });
        for st in &prog.structs {
            let fields: Vec<String> = st
                .fields
                .iter()
                .map(|(n, ty)| format!("{}:{}", n, ty))
                .collect();
            idx.symbols.push(IndexSymbol {
                kind: "struct",
                name: st.name.clone(),
                file: rel.clone(),
                line: decl_line(&tokens, "STRUCT", &st.name),
                is_pub: st.is_pub,
                sig: format!("struct {}{{{}}}", st.name, fields.join(",")),
                effects: Vec::new(),
            });
        }
        for en in &prog.enums {
            let vars: Vec<String> = en
                .variants
                .iter()
                .map(|v| {
                    if v.payload_types.is_empty() {
                        v.name.clone()
                    } else {
                        format!("{}({})", v.name, v.payload_types.join(","))
                    }
                })
                .collect();
            idx.symbols.push(IndexSymbol {
                kind: "enum",
                name: en.name.clone(),
                file: rel.clone(),
                line: decl_line(&tokens, "ENUM", &en.name),
                is_pub: en.is_pub,
                sig: format!("enum {}{{{}}}", en.name, vars.join(",")),
                effects: Vec::new(),
            });
        }
        for tr in &prog.traits {
            idx.symbols.push(IndexSymbol {
                kind: "trait",
                name: tr.name.clone(),
                file: rel.clone(),
                line: decl_line(&tokens, "TRAIT", &tr.name),
                is_pub: tr.is_pub,
                sig: format!("trait {}{{{}}}", tr.name, tr.method_names.join(",")),
                effects: Vec::new(),
            });
        }
        for c in &prog.consts {
            idx.symbols.push(IndexSymbol {
                kind: "const",
                name: c.name.clone(),
                file: rel.clone(),
                line: decl_line(&tokens, "CONST", &c.name),
                is_pub: c.is_pub,
                sig: format!("const {}:{}", c.name, c.ty),
                effects: Vec::new(),
            });
        }
        for f in prog.functions.iter().chain(prog.extern_fns.iter()) {
            let mut calls = BTreeSet::new();
            extract_calls_stmts(&f.body, &mut calls);
            for (cond, _, _) in f.pre_conds.iter().chain(f.post_conds.iter()) {
                extract_calls_expr(cond, &mut calls);
            }
            idx.call_graph
                .insert(format!("{}::{}", rel, f.name), calls.into_iter().collect());
            idx.symbols.push(IndexSymbol {
                kind: "fn",
                name: f.name.clone(),
                file: rel.clone(),
                line: f.line,
                is_pub: f.is_pub,
                sig: fn_sig(&f.name, f),
                effects: f.effects.clone(),
            });
        }
        for imp in &prog.impls {
            for m in &imp.methods {
                let mut calls = BTreeSet::new();
                extract_calls_stmts(&m.body, &mut calls);
                idx.call_graph.insert(
                    format!("{}::{}::{}", rel, imp.target, m.name),
                    calls.into_iter().collect(),
                );
                idx.symbols.push(IndexSymbol {
                    kind: "method",
                    name: format!("{}::{}", imp.target, m.name),
                    file: rel.clone(),
                    line: m.line,
                    is_pub: m.is_pub,
                    sig: fn_sig(&format!("{}::{}", imp.target, m.name), m),
                    effects: m.effects.clone(),
                });
            }
        }
    }
    idx.symbols
        .sort_by(|a, b| (&a.file, a.line, &a.name).cmp(&(&b.file, b.line, &b.name)));
    idx
}

/// Compact JSON for agent context budgets: short keys, no whitespace.
pub fn index_json(idx: &ProjectIndex, root: &str) -> String {
    let mods: Vec<String> = idx
        .modules
        .iter()
        .map(|m| {
            format!(
                "{{\"f\":\"{}\",\"imp\":{},\"loc\":{},\"fn\":{},\"st\":{}}}",
                escape_json(&m.file),
                json_str_array(&m.imports),
                m.loc,
                m.functions,
                m.structs
            )
        })
        .collect();
    let syms: Vec<String> = idx
        .symbols
        .iter()
        .map(|s| {
            let eff = if s.effects.is_empty() {
                String::new()
            } else {
                format!(",\"eff\":{}", json_str_array(&s.effects))
            };
            format!(
                "{{\"k\":\"{}\",\"n\":\"{}\",\"f\":\"{}\",\"l\":{},\"pub\":{},\"sig\":\"{}\"{}}}",
                s.kind,
                escape_json(&s.name),
                escape_json(&s.file),
                s.line,
                s.is_pub,
                escape_json(&s.sig),
                eff
            )
        })
        .collect();
    let calls: Vec<String> = idx
        .call_graph
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("\"{}\":{}", escape_json(k), json_str_array(v)))
        .collect();
    let errs: Vec<String> = idx
        .errors
        .iter()
        .map(|(f, e)| format!("{{\"f\":\"{}\",\"e\":\"{}\"}}", escape_json(f), escape_json(e)))
        .collect();
    format!(
        "{{\"ok\":{},\"root\":\"{}\",\"mods\":[{}],\"syms\":[{}],\"calls\":{{{}}},\"errs\":[{}]}}",
        idx.errors.is_empty(),
        escape_json(root),
        mods.join(","),
        syms.join(","),
        calls.join(","),
        errs.join(",")
    )
}

/// Deterministic `AIL.agent.md` equivalent: stable ordering everywhere, no
/// timestamps, so regenerating produces a clean (empty) diff.
pub fn agent_context_markdown(idx: &ProjectIndex, root_label: &str) -> String {
    let mut out = String::new();
    out.push_str("# AIL Agent Context (`AIL.agent.md`)\n\n");
    out.push_str(&format!("Project root: `{}`\n\n", root_label));
    out.push_str("## Fast Agent Commands\n");
    out.push_str("- Verify everything: `ailc-rs verify --json`\n");
    out.push_str("- Fast check + auto-fix: `ailc-rs check <file> --compact-json`, `ailc-rs fix <file> --all --json`\n");
    out.push_str("- Explain a diagnostic: `ailc-rs explain <CODE> --json`\n");
    out.push_str("- Symbol + call graph: `ailc-rs index --json`; one symbol: `ailc-rs query <symbol>`\n");
    out.push_str("- Language spec (prompt-sized): `AIL_SPEC_MINI.md`\n\n");
    out.push_str(&format!(
        "## Project Graph ({} modules, {} symbols)\n",
        idx.modules.len(),
        idx.symbols.len()
    ));
    for m in &idx.modules {
        let imps = if m.imports.is_empty() {
            "none".to_string()
        } else {
            m.imports.join(", ")
        };
        out.push_str(&format!(
            "- `{}` (imports: {}; {} fns, {} structs, {} loc)\n",
            m.file, imps, m.functions, m.structs, m.loc
        ));
    }
    let entry_points: Vec<&IndexSymbol> = idx
        .symbols
        .iter()
        .filter(|s| s.kind == "fn" && s.name == "main")
        .collect();
    out.push_str("\n## Entry Points\n");
    if entry_points.is_empty() {
        out.push_str("- none (library project)\n");
    } else {
        for s in entry_points {
            out.push_str(&format!("- `main` (`{}:{}`)\n", s.file, s.line));
        }
    }
    out.push_str("\n## Public API Surface\n");
    let mut any_pub = false;
    for s in idx.symbols.iter().filter(|s| s.is_pub) {
        any_pub = true;
        out.push_str(&format!(
            "- `{}` (`{}:{}`)\n",
            s.sig, s.file, s.line
        ));
    }
    if !any_pub {
        out.push_str("- no `pub` declarations; see `ailc-rs index --json` for all symbols\n");
    }
    out.push_str("\n## Capabilities (effects)\n");
    let effectful: Vec<&IndexSymbol> = idx.symbols.iter().filter(|s| !s.effects.is_empty()).collect();
    if effectful.is_empty() {
        out.push_str("- all indexed fns are pure (no @fs/@net/@proc/@env/@unsafe)\n");
    } else {
        for s in effectful {
            out.push_str(&format!(
                "- `{}` needs {} (`{}:{}`)\n",
                s.name,
                s.effects.iter().map(|e| format!("@{}", e)).collect::<Vec<_>>().join(" "),
                s.file,
                s.line
            ));
        }
    }
    out.push_str("\n## Conventions\n");
    out.push_str("- Run `ailc-rs verify --json` before committing (fmt + lint + check gate).\n");
    out.push_str("- Diagnostics are compact JSON with stable codes; `ailc-rs explain <CODE>` documents each.\n");
    out.push_str("- Regenerate this file with `ailc-rs context --out AIL.agent.md`; output is deterministic.\n");
    if !idx.errors.is_empty() {
        out.push_str("\n## Parse Errors\n");
        for (f, e) in &idx.errors {
            out.push_str(&format!("- `{}`: {}\n", f, e));
        }
    }
    out
}

/// Exact-symbol query (Python `query_symbol` parity): definition, signature,
/// callers, callees. Returns compact JSON.
pub fn query_json(idx: &ProjectIndex, symbol: &str) -> String {
    let defn = idx
        .symbols
        .iter()
        .find(|s| s.name == symbol)
        .or_else(|| {
            idx.symbols
                .iter()
                .find(|s| s.name.rsplit("::").next() == Some(symbol))
        });
    let defn = match defn {
        Some(d) => d,
        None => {
            return format!(
                "{{\"ok\":false,\"sym\":\"{}\",\"err\":\"not_found\"}}",
                escape_json(symbol)
            )
        }
    };
    let bare = defn.name.rsplit("::").next().unwrap_or(&defn.name);
    let mut callers: Vec<String> = Vec::new();
    let mut callees: Vec<String> = Vec::new();
    for (caller, calls) in &idx.call_graph {
        if calls.iter().any(|c| c == bare || c == &defn.name) {
            callers.push(caller.clone());
        }
        let caller_bare = caller.rsplit("::").next().unwrap_or(caller);
        if caller_bare == bare {
            callees.extend(calls.iter().cloned());
        }
    }
    callees.sort();
    callees.dedup();
    let mut out = format!(
        "{{\"ok\":true,\"sym\":\"{}\",\"kind\":\"{}\",\"def\":\"{}:{}\",\"sig\":\"{}\"",
        escape_json(symbol),
        defn.kind,
        escape_json(&defn.file),
        defn.line,
        escape_json(&defn.sig)
    );
    if !defn.effects.is_empty() {
        out.push_str(&format!(",\"eff\":{}", json_str_array(&defn.effects)));
    }
    if !callers.is_empty() {
        out.push_str(&format!(",\"callers\":{}", json_str_array(&callers)));
    }
    if !callees.is_empty() {
        out.push_str(&format!(",\"callees\":{}", json_str_array(&callees)));
    }
    out.push('}');
    out
}

// ── refactor rename (scope-aware, token-based) ──────────────────────────

#[derive(Debug, Clone)]
pub struct RenameOutcome {
    pub new_source: String,
    /// (line, col) of each edit, in source order.
    pub edits: Vec<(usize, usize)>,
}

fn is_valid_ident(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .next()
            .map(|c| c.is_ascii_alphabetic() || c == '_')
            .unwrap_or(false)
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

const KEYWORDS: &[&str] = &[
    "fn", "let", "mut", "struct", "impl", "enum", "use", "pub", "extern", "return", "if",
    "else", "while", "for", "in", "break", "continue", "true", "false", "async", "await",
    "spawn", "as", "launch", "const", "trait", "match", "loop",
];

/// Byte offset of a 1-based (line, col); lexer cols count chars, so walk
/// chars. Returns None if out of range.
fn offset_of(source: &str, line: usize, col: usize) -> Option<usize> {
    let mut cur_line = 1usize;
    let mut cur_col = 1usize;
    for (i, c) in source.char_indices() {
        if cur_line == line && cur_col == col {
            return Some(i);
        }
        if c == '\n' {
            cur_line += 1;
            cur_col = 1;
        } else {
            cur_col += 1;
        }
    }
    if cur_line == line && cur_col == col {
        Some(source.len())
    } else {
        None
    }
}

/// Scope-aware rename of a top-level symbol (fn/struct/enum/trait/const) in
/// one file. Token-based, so strings and comments are never touched.
/// Skips: field/method positions (`.old`), field/param declarations
/// (`old:`), and occurrences shadowed by a local binding of the same name
/// (`let old`, fn/closure params, `for old`) from the binding to the end of
/// its brace block. Refuses on invalid new name, keyword, name collision
/// with an existing top-level declaration, or when `old` has no top-level
/// declaration in the file. F-string interpolations `{old}` are renamed.
pub fn rename_symbol(source: &str, old: &str, new: &str) -> Result<RenameOutcome, String> {
    if !is_valid_ident(new) || KEYWORDS.contains(&new) {
        return Err(format!("invalid new name '{}'", new));
    }
    if old == new {
        return Err("old and new names are identical".to_string());
    }
    let tokens = ailc_lexer::tokenize(source)?;
    let prog = ailc_parser::parse(&tokens)?;

    let mut top_level: BTreeSet<String> = BTreeSet::new();
    for f in prog.functions.iter().chain(prog.extern_fns.iter()) {
        top_level.insert(f.name.clone());
    }
    for s in &prog.structs {
        top_level.insert(s.name.clone());
    }
    for e in &prog.enums {
        top_level.insert(e.name.clone());
    }
    for t in &prog.traits {
        top_level.insert(t.name.clone());
    }
    for c in &prog.consts {
        top_level.insert(c.name.clone());
    }
    if !top_level.contains(old) {
        return Err(format!(
            "no top-level declaration named '{}' in this file",
            old
        ));
    }
    if top_level.contains(new) {
        return Err(format!(
            "collision: '{}' is already declared at top level",
            new
        ));
    }

    // Shadow intervals in token-index space: [start, end) where `old` is a
    // local binding, not the top-level symbol.
    // Brace-block end lookup: matching `}` token index for each `{`.
    let mut brace_match: BTreeMap<usize, usize> = BTreeMap::new();
    let mut stack: Vec<usize> = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        match t.kind.as_str() {
            "LBRACE" => stack.push(i),
            "RBRACE" => {
                if let Some(open) = stack.pop() {
                    brace_match.insert(open, i);
                }
            }
            _ => {}
        }
    }
    // Innermost brace block containing token i -> its closing index.
    let block_end = |i: usize, brace_match: &BTreeMap<usize, usize>| -> usize {
        let mut best: Option<(usize, usize)> = None;
        for (open, close) in brace_match.iter() {
            if *open < i && i < *close {
                if best.map(|(o, _)| *open > o).unwrap_or(true) {
                    best = Some((*open, *close));
                }
            }
        }
        best.map(|(_, c)| c).unwrap_or(tokens.len())
    };

    let mut shadow: Vec<(usize, usize)> = Vec::new();
    let is_old = |i: usize| tokens.get(i).map(|t| t.kind == "IDENT" && t.value == old).unwrap_or(false);
    let kind_is = |i: usize, k: &str| tokens.get(i).map(|t| t.kind == k).unwrap_or(false);
    for i in 0..tokens.len() {
        // let [mut] old
        if kind_is(i, "LET") {
            let j = if kind_is(i + 1, "MUT") { i + 2 } else { i + 1 };
            if is_old(j) {
                shadow.push((j, block_end(j, &brace_match)));
            }
        }
        // for old in
        if kind_is(i, "FOR") && is_old(i + 1) {
            shadow.push((i + 1, block_end(i + 1, &brace_match)));
        }
        // fn name(params...) — param named old shadows the body block.
        if kind_is(i, "FN") {
            if let Some(lp) = (i + 1..tokens.len()).find(|&k| kind_is(k, "LPAREN") || kind_is(k, "LBRACE") || kind_is(k, "SEMI")) {
                if kind_is(lp, "LPAREN") {
                    let mut depth = 0usize;
                    let mut rp = lp;
                    for k in lp..tokens.len() {
                        if kind_is(k, "LPAREN") {
                            depth += 1;
                        } else if kind_is(k, "RPAREN") {
                            depth -= 1;
                            if depth == 0 {
                                rp = k;
                                break;
                            }
                        }
                    }
                    let param_shadow = (lp + 1..rp).any(|k| {
                        is_old(k)
                            && (kind_is(k + 1, "COLON")
                                || (kind_is(k - 1, "MUT") && kind_is(k + 1, "COLON")))
                    });
                    if param_shadow {
                        // Body block: first LBRACE after rp before next FN/SEMI
                        // at depth 0; expression fns (`= expr;`) shadow to SEMI.
                        let mut end = tokens.len();
                        for k in rp + 1..tokens.len() {
                            if kind_is(k, "LBRACE") {
                                end = brace_match.get(&k).copied().unwrap_or(tokens.len());
                                break;
                            }
                            if kind_is(k, "SEMI") {
                                end = k;
                                break;
                            }
                        }
                        shadow.push((lp, end));
                    }
                }
            }
        }
        // closure params |old| / |old: T| — shadow to end of enclosing block
        // (conservative: closure body is inside it).
        if kind_is(i, "PIPE") {
            let mut j = i + 1;
            let mut found = false;
            while j < tokens.len() && !kind_is(j, "PIPE") && j - i <= 24 {
                if is_old(j) {
                    found = true;
                }
                j += 1;
            }
            if found && j < tokens.len() && kind_is(j, "PIPE") {
                shadow.push((i, block_end(i, &brace_match)));
            }
        }
    }
    let shadowed = |i: usize| shadow.iter().any(|(a, b)| i >= *a && i < *b);

    // Collect edits as (byte_offset, byte_len, line, col).
    let mut edits: Vec<(usize, usize, usize, usize)> = Vec::new();
    for i in 0..tokens.len() {
        let t = &tokens[i];
        if t.kind == "FSTRING" && !shadowed(i) {
            // Rename {old} / {old...} interpolations only.
            if let Some(start) = offset_of(source, t.span.line, t.span.col) {
                // Raw token text in source: f"..." — scan its bytes.
                let raw = &source[start..];
                if let Some(endq) = raw[2..].find('"') {
                    let text = &raw[..endq + 3];
                    let bytes = text.as_bytes();
                    let mut k = 0usize;
                    while k < bytes.len() {
                        if bytes[k] == b'{' && (k + 1 >= bytes.len() || bytes[k + 1] != b'{') {
                            let inner_start = k + 1;
                            let mut depth = 1usize;
                            let mut m = inner_start;
                            while m < bytes.len() && depth > 0 {
                                if bytes[m] == b'{' {
                                    depth += 1;
                                } else if bytes[m] == b'}' {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                }
                                m += 1;
                            }
                            let inner = &text[inner_start..m.min(text.len())];
                            // word-boundary occurrences of old inside inner,
                            // not preceded by '.' (field access)
                            let ib = inner.as_bytes();
                            let mut p = 0usize;
                            while p + old.len() <= ib.len() {
                                if &inner[p..p + old.len()] == old {
                                    let before_ok = p == 0
                                        || !(ib[p - 1].is_ascii_alphanumeric()
                                            || ib[p - 1] == b'_'
                                            || ib[p - 1] == b'.');
                                    let after = p + old.len();
                                    let after_ok = after >= ib.len()
                                        || !(ib[after].is_ascii_alphanumeric()
                                            || ib[after] == b'_');
                                    if before_ok && after_ok {
                                        edits.push((
                                            start + inner_start + p,
                                            old.len(),
                                            t.span.line,
                                            t.span.col + inner_start + p,
                                        ));
                                    }
                                    p += old.len();
                                } else {
                                    p += 1;
                                }
                            }
                            k = m + 1;
                            continue;
                        }
                        k += 1;
                    }
                }
            }
            continue;
        }
        if t.kind != "IDENT" || t.value != old {
            continue;
        }
        if shadowed(i) {
            continue;
        }
        // Field/method position: .old
        if i > 0 && kind_is(i - 1, "DOT") {
            continue;
        }
        // Field/param declaration or struct-literal field: old:
        // (but `old::Variant` path and match arms use COLONCOLON, kept).
        if kind_is(i + 1, "COLON") {
            continue;
        }
        // use-path segment: use old; / use x::old; — module names are not
        // the symbol.
        if i > 0 && (kind_is(i - 1, "USE") || kind_is(i - 1, "COLONCOLON")) {
            // `Enum::Variant` references keep renaming when old is the enum
            // (prev is not COLONCOLON then); a segment after :: is a
            // variant/module, not the top-level symbol itself.
            continue;
        }
        if let Some(off) = offset_of(source, t.span.line, t.span.col) {
            if source[off..].starts_with(old) {
                edits.push((off, old.len(), t.span.line, t.span.col));
            }
        }
    }

    if edits.is_empty() {
        return Err(format!("no renameable occurrences of '{}'", old));
    }
    edits.sort();
    let mut out = String::with_capacity(source.len());
    let mut cursor = 0usize;
    let mut positions: Vec<(usize, usize)> = Vec::new();
    for (off, len, line, col) in &edits {
        out.push_str(&source[cursor..*off]);
        out.push_str(new);
        cursor = off + len;
        positions.push((*line, *col));
    }
    out.push_str(&source[cursor..]);
    // Safety net: renamed source must still parse.
    let toks = ailc_lexer::tokenize(&out)?;
    ailc_parser::parse(&toks).map_err(|e| format!("rename would break parsing: {}", e))?;
    Ok(RenameOutcome {
        new_source: out,
        edits: positions,
    })
}

// ── Documentation generator (v2 Phase 2 slice 6) ────────────────────────
// Native port of the retired Python `ailc/docgen.py` Markdown output
// (the styled-HTML half is retired; Markdown renders everywhere agents
// read). Extracts `///` doc comments attached to top-level declarations
// plus struct/enum/trait/const/fn/extern signatures.

fn doc_comment_before(lines: &[&str], decl_line: usize) -> Vec<String> {
    // decl_line is 1-based; walk upward over attribute lines, then collect
    // the contiguous `///` block immediately above.
    let mut i = decl_line.saturating_sub(2);
    loop {
        let t = lines.get(i).map(|l| l.trim()).unwrap_or("");
        if t.starts_with('@') && i > 0 {
            i -= 1;
            continue;
        }
        break;
    }
    let mut docs: Vec<String> = Vec::new();
    loop {
        let t = lines.get(i).map(|l| l.trim()).unwrap_or("");
        if let Some(rest) = t.strip_prefix("///") {
            docs.push(rest.trim().to_string());
            if i == 0 {
                break;
            }
            i -= 1;
        } else {
            break;
        }
    }
    docs.reverse();
    docs
}

fn find_decl_line(lines: &[&str], needle: &str) -> usize {
    for (idx, l) in lines.iter().enumerate() {
        if l.contains(needle) {
            return idx + 1;
        }
    }
    1
}

/// Generate Markdown API docs for `(module_name, source)` pairs.
pub fn doc_markdown(title: &str, modules: &[(String, String)]) -> Result<String, String> {
    let mut out = format!("# {}\n\n", title);
    let mut sorted: Vec<&(String, String)> = modules.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for (mod_name, src) in sorted {
        let toks = ailc_lexer::tokenize(src)
            .map_err(|e| format!("{}: lex error: {}", mod_name, e))?;
        let prog = ailc_parser::parse(&toks)
            .map_err(|e| format!("{}: parse error: {}", mod_name, e))?;
        let lines: Vec<&str> = src.lines().collect();
        out.push_str(&format!("## Module `{}`\n\n", mod_name));
        // Module doc: leading /// block at top of file.
        let mut lead: Vec<String> = Vec::new();
        for l in &lines {
            let t = l.trim();
            if let Some(rest) = t.strip_prefix("///") {
                lead.push(rest.trim().to_string());
            } else {
                break;
            }
        }
        if !lead.is_empty() {
            out.push_str(&lead.join("\n"));
            out.push_str("\n\n");
        }
        for st in &prog.structs {
            let fields: Vec<String> = st
                .fields
                .iter()
                .map(|(n, t)| format!("{}: {}", n, t))
                .collect();
            out.push_str(&format!("### `struct {} {{ {} }}`\n\n", st.name, fields.join(", ")));
            let line = find_decl_line(&lines, &format!("struct {}", st.name));
            let docs = doc_comment_before(&lines, line);
            if !docs.is_empty() {
                out.push_str(&docs.join("\n"));
                out.push_str("\n\n");
            }
        }
        for en in &prog.enums {
            let vars: Vec<String> = en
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
            out.push_str(&format!("### `enum {} {{ {} }}`\n\n", en.name, vars.join(", ")));
            let line = find_decl_line(&lines, &format!("enum {}", en.name));
            let docs = doc_comment_before(&lines, line);
            if !docs.is_empty() {
                out.push_str(&docs.join("\n"));
                out.push_str("\n\n");
            }
        }
        for tr in &prog.traits {
            out.push_str(&format!(
                "### `trait {} {{ {} }}`\n\n",
                tr.name,
                tr.method_names.join(", ")
            ));
        }
        for c in &prog.consts {
            out.push_str(&format!("### `const {}: {}`\n\n", c.name, c.ty));
        }
        let emit_fn = |f: &ailc_parser::FnDecl, out: &mut String| {
            let params: Vec<String> = f
                .param_types
                .iter()
                .map(|(n, t)| format!("{}: {}", n, t))
                .collect();
            let ret = if f.return_type.is_empty() { "void" } else { &f.return_type };
            out.push_str(&format!("### `fn {}({}) -> {}`\n\n", f.name, params.join(", "), ret));
            let docs = doc_comment_before(&lines, f.line);
            if !docs.is_empty() {
                out.push_str(&docs.join("\n"));
                out.push_str("\n\n");
            }
        };
        for f in &prog.functions {
            emit_fn(f, &mut out);
        }
        for f in &prog.extern_fns {
            emit_fn(f, &mut out);
        }
    }
    Ok(out)
}
