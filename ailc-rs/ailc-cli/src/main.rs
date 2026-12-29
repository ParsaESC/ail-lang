//! AIL v1.0.0 Native Rust Compiler CLI (`ailc-rs`, Full Frontend + Strict ISO C11 Backend + MCP/LSP + Package Manager).
//! Modes:
//!   ailc-rs lex <file>                                             -> prints token kinds + values
//!   ailc-rs parse <file>                                           -> prints JSON summary
//!   ailc-rs ast <file>                                             -> prints full AST JSON
//!   ailc-rs hir [--json] [-I <dir>] <file>                         -> resolves imports + dumps HIR JSON & SHA-256 fingerprint
//!   ailc-rs check [--compact-json] [-I <dir>] <file>               -> full HIR + typeck + borrow check
//!   ailc-rs --compact-json [-I <dir>] <file>                       -> alias for `check --compact-json <file>`
//!   ailc-rs fix [--all] [--json] [-I <dir>] <file>                 -> native idempotent auto-fix
//!   ailc-rs emit-c <file> [-o out.c] [--release] [-I <dir>]        -> emit strict ISO C11
//!   ailc-rs build <file> [-o out] [--release] [-I <dir>]           -> compile to native binary via cc/gcc
//!   ailc-rs run <file> [--release] [-I <dir>] [-- args...]         -> compile to temp binary, execute, clean up
//!   ailc-rs bench [file-or-dir] [iters] [--json]                   -> run @bench fns (warmup + timed iters, ns/iter)
//!   ailc-rs bench --check <file> [iters]                           -> time N frontend check iterations, median ms
//!   ailc-rs test [file-or-dir] [--json] [--repro SEED] [-I <dir>]  -> run @test/@prop cases (per-test isolation)
//!   ailc-rs fmt [file-or-dir|-] [--check] [--json]                 -> canonical formatter (in place; `-` = stdin->stdout)
//!   ailc-rs lint [file-or-dir] [--json] [--deny-warnings]          -> W0001-W0004 static lint warnings
//!   ailc-rs map <file>                                             -> compact symbol map
//!   ailc-rs mcp                                                    -> JSON-RPC 2.0 stdio MCP server
//!   ailc-rs lsp                                                    -> LSP 3.17 stdio Language Server

extern crate ailc_borrow;
extern crate ailc_codegen;
extern crate ailc_hir;
extern crate ailc_lexer;
extern crate ailc_lsp;
extern crate ailc_mcp;
extern crate ailc_parser;
extern crate ailc_pkg;
extern crate ailc_tools;
extern crate ailc_typeck;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

fn format_diags_compact(diags: &[ailc_parser::Diag]) -> String {
    let items: Vec<String> = diags
        .iter()
        .map(|d| {
            format!(
                "{{\"c\":\"{}\",\"l\":{},\"col\":{},\"m\":\"{}\",\"fix\":\"{}\"}}",
                d.code,
                d.line,
                d.col,
                escape_json(&d.msg),
                escape_json(&d.fix),
            )
        })
        .collect();
    format!("{{\"ok\":false,\"e\":[{}]}}", items.join(","))
}

struct CliOpts {
    mode: String,
    path: Option<String>,
    out_path: Option<String>,
    release: bool,
    locked: bool,
    template: String,
    search_paths: Vec<PathBuf>,
    bench_iters: Option<usize>,
    run_args: Vec<String>,
    json: bool,
    check_only: bool,
    deny_warnings: bool,
    seed: Option<i64>,
}

fn parse_cli_args(args: &[String]) -> CliOpts {
    let mode = args[1].clone();
    let mut path: Option<String> = None;
    let mut out_path: Option<String> = None;
    let mut release = false;
    let mut locked = false;
    let mut template = "cli".to_string();
    let mut search_paths: Vec<PathBuf> = Vec::new();
    let mut bench_iters: Option<usize> = None;
    let mut run_args: Vec<String> = Vec::new();
    let mut json = false;
    let mut check_only = false;
    let mut deny_warnings = false;
    let mut seed: Option<i64> = None;
    let mut i = 2usize;
    let mut after_sep = false;

    while i < args.len() {
        let a = args[i].as_str();
        if after_sep {
            run_args.push(args[i].clone());
            i += 1;
            continue;
        }
        if a == "--" {
            after_sep = true;
            i += 1;
            continue;
        }
        if a == "--compact-json" || a == "--json" {
            json = true;
            i += 1;
            continue;
        }
        if a == "--all" {
            i += 1;
            continue;
        }
        if a == "--check" {
            check_only = true;
            i += 1;
            continue;
        }
        if a == "--deny-warnings" {
            deny_warnings = true;
            i += 1;
            continue;
        }
        if (a == "--seed" || a == "--repro") && i + 1 < args.len() {
            seed = args[i + 1].parse().ok();
            i += 2;
            continue;
        }
        if let Some(rest) = a.strip_prefix("--seed=").or_else(|| a.strip_prefix("--repro=")) {
            seed = rest.parse().ok();
            i += 1;
            continue;
        }
        if a == "--release" {
            release = true;
            i += 1;
            continue;
        }
        if a == "--locked" {
            locked = true;
            i += 1;
            continue;
        }
        if a == "--template" && i + 1 < args.len() {
            template = args[i + 1].clone();
            i += 2;
            continue;
        }
        if let Some(rest) = a.strip_prefix("--template=") {
            template = rest.to_string();
            i += 1;
            continue;
        }
        if a == "-o" && i + 1 < args.len() {
            out_path = Some(args[i + 1].clone());
            i += 2;
            continue;
        }
        if a == "-I" && i + 1 < args.len() {
            search_paths.push(PathBuf::from(&args[i + 1]));
            i += 2;
            continue;
        }
        if let Some(rest) = a.strip_prefix("-I") {
            if !rest.is_empty() {
                search_paths.push(PathBuf::from(rest));
                i += 1;
                continue;
            }
        }
        if path.is_none() {
            path = Some(args[i].clone());
        } else if mode == "bench" && bench_iters.is_none() {
            bench_iters = args[i].parse().ok();
        } else if mode == "run" {
            run_args.push(args[i].clone());
        }
        i += 1;
    }

    CliOpts {
        mode,
        path,
        out_path,
        release,
        locked,
        template,
        search_paths,
        bench_iters,
        run_args,
        json,
        check_only,
        deny_warnings,
        seed,
    }
}

fn find_runtime_dir(input_file: &Path) -> Option<PathBuf> {
    if let Ok(rt) = env::var("AIL_RUNTIME_DIR") {
        let p = PathBuf::from(rt);
        if p.join("src/ail_runtime.c").is_file() {
            return Some(p);
        }
    }
    if let Ok(home) = env::var("AIL_HOME") {
        let p = PathBuf::from(home).join("runtime");
        if p.join("src/ail_runtime.c").is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            for rel in ["../share/ail/runtime", "share/ail/runtime", "runtime"] {
                let cand = bin_dir.join(rel);
                if cand.join("src/ail_runtime.c").is_file() {
                    return Some(cand);
                }
            }
        }
    }
    // Search upward from executable
    if let Ok(exe) = env::current_exe() {
        let mut cur = exe;
        for _ in 0..8 {
            let cand = cur.join("runtime");
            if cand.join("src/ail_runtime.c").is_file() {
                return Some(cand);
            }
            if !cur.pop() {
                break;
            }
        }
    }
    // Search upward from cwd
    if let Ok(mut cur) = env::current_dir() {
        for _ in 0..8 {
            let cand = cur.join("runtime");
            if cand.join("src/ail_runtime.c").is_file() {
                return Some(cand);
            }
            if !cur.pop() {
                break;
            }
        }
    }
    // Search upward from input file
    let mut cur = if input_file.is_file() {
        input_file.parent().unwrap_or(Path::new(".")).to_path_buf()
    } else {
        input_file.to_path_buf()
    };
    for _ in 0..8 {
        let cand = cur.join("runtime");
        if cand.join("src/ail_runtime.c").is_file() {
            return Some(cand);
        }
        if !cur.pop() {
            break;
        }
    }
    if let Ok(home) = env::var("HOME") {
        let cand = PathBuf::from(home).join(".local/share/ail/runtime");
        if cand.join("src/ail_runtime.c").is_file() {
            return Some(cand);
        }
    }
    None
}

fn run_frontend_checks(
    path: &Path,
    load_opts: &ailc_hir::HirLoadOptions,
) -> Result<ailc_hir::HirProgram, Vec<ailc_parser::Diag>> {
    let hir = ailc_hir::load_and_lower(path, load_opts)?;
    // Honesty warnings (spawn/async sequential semantics) go to stderr so
    // --compact-json stdout stays machine-readable; exit code is unchanged.
    for w in ailc_parser::concurrency_warnings(&hir.merged) {
        eprintln!("warning {}:{}:{}: {} (fix: {})", w.code, w.line, w.col, w.msg, w.fix);
    }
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

fn compile_c_to_binary(
    c_path: &Path,
    out_bin: &Path,
    runtime_dir: &Path,
    release: bool,
) -> Result<(), String> {
    let cc = env::var("AIL_CC").unwrap_or_else(|_| "gcc".to_string());
    let rt_c = runtime_dir.join("src/ail_runtime.c");
    let ai_c = runtime_dir.join("src/ail_ai.c");
    let rt_inc = runtime_dir.join("include");
    let opt_flag = if release { "-O3" } else { "-O2" };
    let extra_flags: Vec<String> = env::var("AIL_CC_FLAGS")
        .map(|v| v.split_whitespace().map(|x| x.to_string()).collect())
        .unwrap_or_default();

    // Step 1: Compile generated C11 strictly with -std=c11 -Wall -Wextra -Werror
    let obj_path = c_path.with_extension("o");
    let mut cmd1 = Command::new(&cc);
    cmd1.arg("-std=c11")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Werror")
        .arg(opt_flag)
        .arg("-c");
    for flag in &extra_flags {
        cmd1.arg(flag);
    }
    cmd1.arg("-I").arg(&rt_inc).arg(c_path).arg("-o").arg(&obj_path);
    let out1 = cmd1
        .output()
        .map_err(|e| format!("failed to invoke C compiler '{}': {}", cc, e))?;
    if !out1.status.success() {
        let _ = fs::remove_file(&obj_path);
        let stderr = String::from_utf8_lossy(&out1.stderr);
        return Err(format!("C compilation failed ({}):\n{}", out1.status, stderr));
    }

    // Step 2: Link object with ail_runtime.c
    let mut cmd = Command::new(&cc);
    cmd.arg("-std=c11")
        .arg("-Wno-unknown-pragmas")
        .arg(opt_flag);
    for flag in &extra_flags {
        cmd.arg(flag);
    }
    cmd.arg("-I")
        .arg(&rt_inc)
        .arg(&obj_path)
        .arg(&rt_c);
    if ai_c.is_file() { cmd.arg(&ai_c); }
    cmd
        .arg("-o")
        .arg(out_bin)
        .arg("-lm")
        .arg("-lpthread");

    let output = cmd
        .output();
    let _ = fs::remove_file(&obj_path);
    let output = output
        .map_err(|e| format!("failed to invoke C compiler '{}': {}", cc, e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "C compilation failed ({}):\n{}",
            output.status, stderr
        ));
    }
    Ok(())
}

fn unique_tmp_stem(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = process::id();
    env::temp_dir().join(format!("{}_{}_{}", prefix, pid, nanos))
}

fn run_fuzz_batch() {
    use std::io::Read;
    let stdin = std::io::stdin();
    let mut rdr = std::io::BufReader::new(stdin.lock());
    let mut cases = 0usize;
    let mut utf8_err = 0usize;
    let mut lex_err = 0usize;
    let mut parse_err = 0usize;
    let mut checked = 0usize;
    let mut codegen_ok = 0usize;
    let mut len_buf = [0u8; 4];
    loop {
        match rdr.read_exact(&mut len_buf) {
            Ok(()) => {}
            Err(_) => break,
        }
        let n = u32::from_le_bytes(len_buf) as usize;
        if n > 2 * 1024 * 1024 {
            eprintln!("fuzz-batch: record too large ({} bytes)", n);
            process::exit(2);
        }
        let mut buf = vec![0u8; n];
        if rdr.read_exact(&mut buf).is_err() {
            break;
        }
        cases += 1;
        let src = match std::str::from_utf8(&buf) {
            Ok(v) => v,
            Err(_) => {
                utf8_err += 1;
                continue;
            }
        };
        let toks = match ailc_lexer::tokenize(src) {
            Ok(t) => t,
            Err(_) => {
                lex_err += 1;
                continue;
            }
        };
        let prog = match ailc_parser::parse(&toks) {
            Ok(p) => p,
            Err(_) => {
                parse_err += 1;
                continue;
            }
        };
        checked += 1;
        let d1 = ailc_parser::check_symbols_and_arity(&prog);
        let tc = ailc_typeck::check_program(&prog);
        let d3 = ailc_borrow::check_borrows(&prog);
        if d1.is_empty() && tc.diags.is_empty() && d3.is_empty() {
            if ailc_codegen::emit_c(&prog, &ailc_codegen::CodegenOptions::default()).is_ok() {
                codegen_ok += 1;
            }
        }
    }
    println!(
        "{{\"ok\":true,\"cases\":{},\"utf8_err\":{},\"lex_err\":{},\"parse_err\":{},\"checked\":{},\"codegen_ok\":{}}}",
        cases, utf8_err, lex_err, parse_err, checked, codegen_ok
    );
}

/// Recursively collect `*.ail` under `target` (or the file itself),
/// sorted, skipping `target/`, `.ail_deps/`, and hidden directories.
fn find_ail_files(target: &Path) -> Vec<PathBuf> {
    if target.is_file() {
        return vec![target.to_path_buf()];
    }
    let mut out = Vec::new();
    let mut stack = vec![target.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if p.is_dir() {
                if name != "target" && name != ".ail_deps" && !name.starts_with('.') {
                    stack.push(p);
                }
            } else if p.extension().and_then(|e| e.to_str()) == Some("ail") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn cmd_fmt(opts: &CliOpts) -> i32 {
    // stdin -> stdout mode: `ailc-rs fmt - [--check]`
    if opts.path.as_deref() == Some("-") {
        use std::io::Read;
        let mut src = String::new();
        if std::io::stdin().read_to_string(&mut src).is_err() {
            eprintln!("error reading stdin");
            return 1;
        }
        let formatted = ailc_tools::format_source(&src);
        let dirty = formatted != src;
        if opts.json {
            println!(
                "{{\"ok\":{},\"check\":{},\"changed\":{}}}",
                if opts.check_only && dirty { "false" } else { "true" },
                opts.check_only,
                if dirty { 1 } else { 0 }
            );
        } else if !opts.check_only {
            print!("{}", formatted);
        }
        return if opts.check_only && dirty { 1 } else { 0 };
    }
    let target = PathBuf::from(opts.path.clone().unwrap_or_else(|| ".".to_string()));
    let files = find_ail_files(&target);
    let mut changed: Vec<String> = Vec::new();
    for f in &files {
        let orig = match fs::read_to_string(f) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error reading {}: {}", f.display(), e);
                return 1;
            }
        };
        let formatted = ailc_tools::format_source(&orig);
        if orig != formatted {
            changed.push(f.to_string_lossy().to_string());
            if opts.check_only {
                if !opts.json {
                    println!("Needs formatting: {}", f.display());
                }
            } else {
                if let Err(e) = fs::write(f, &formatted) {
                    eprintln!("error writing {}: {}", f.display(), e);
                    return 1;
                }
                if !opts.json {
                    println!("Formatted: {}", f.display());
                }
            }
        }
    }
    if opts.json {
        let files_j: Vec<String> = changed
            .iter()
            .map(|f| format!("\"{}\"", escape_json(f)))
            .collect();
        println!(
            "{{\"ok\":{},\"check\":{},\"changed\":{},\"files\":[{}]}}",
            if opts.check_only && !changed.is_empty() { "false" } else { "true" },
            opts.check_only,
            changed.len(),
            files_j.join(",")
        );
    }
    if opts.check_only && !changed.is_empty() {
        1
    } else {
        0
    }
}

fn cmd_lint(opts: &CliOpts) -> i32 {
    let target = PathBuf::from(opts.path.clone().unwrap_or_else(|| ".".to_string()));
    let files = find_ail_files(&target);
    let mut all: Vec<(String, ailc_parser::Diag)> = Vec::new();
    for f in &files {
        let src = match fs::read_to_string(f) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error reading {}: {}", f.display(), e);
                return 1;
            }
        };
        match ailc_tools::lint_source(&src) {
            Ok(diags) => {
                for d in diags {
                    all.push((f.to_string_lossy().to_string(), d));
                }
            }
            Err(e) => {
                if opts.json {
                    println!(
                        "{{\"ok\":false,\"file\":\"{}\",\"error\":\"{}\"}}",
                        escape_json(&f.to_string_lossy()),
                        escape_json(&e)
                    );
                } else {
                    eprintln!("{}: {}", f.display(), e);
                }
                return 1;
            }
        }
    }
    if opts.json {
        let items: Vec<String> = all
            .iter()
            .map(|(file, d)| {
                format!(
                    "{{\"c\":\"{}\",\"l\":{},\"col\":{},\"m\":\"{}\",\"fix\":\"{}\",\"file\":\"{}\"}}",
                    d.code,
                    d.line,
                    d.col,
                    escape_json(&d.msg),
                    escape_json(&d.fix),
                    escape_json(file)
                )
            })
            .collect();
        println!(
            "{{\"ok\":{},\"warnings\":[{}]}}",
            if all.is_empty() { "true" } else { "false" },
            items.join(",")
        );
    } else {
        for (file, d) in &all {
            println!(
                "{}:{}:{}: warning {}: {} (fix: {})",
                file, d.line, d.col, d.code, d.msg, d.fix
            );
        }
        if all.is_empty() {
            println!("Linted {} file(s): 0 warnings.", files.len());
        }
    }
    if opts.deny_warnings && !all.is_empty() {
        1
    } else {
        0
    }
}

struct TestCaseResult {
    file: String,
    name: String,
    kind: &'static str,
    iters: Option<usize>,
    ok: bool,
    duration_ms: f64,
    stdout: String,
    stderr: String,
    failure_json: Option<String>,
}

/// `ailc-rs bench [file-or-dir] [iters] [--json]` runs `@bench` fns with
/// warmup + timed iterations (v2 Phase 2, Python bench-mode parity plus
/// ns/iter). The pre-v2 check-timing behavior moved to
/// `ailc-rs bench --check <file> [iters]`.
fn cmd_bench(opts: &CliOpts) -> i32 {
    if opts.check_only {
        let path = match &opts.path {
            Some(p) => p.clone(),
            None => {
                eprintln!("Usage: ailc-rs bench --check <file> [iters]");
                return 2;
            }
        };
        let load_opts = ailc_hir::HirLoadOptions {
            search_paths: opts.search_paths.clone(),
            stdlib_dir: None,
            repo_root: None,
        };
        let iters: usize = opts.bench_iters.unwrap_or(20).max(1);
        let mut times: Vec<f64> = Vec::with_capacity(iters);
        let mut last_tokens = 0usize;
        let mut last_fns = 0usize;
        for _ in 0..iters {
            let t0 = Instant::now();
            let hir = match ailc_hir::load_and_lower(Path::new(&path), &load_opts) {
                Ok(h) => h,
                Err(diags) => {
                    println!("{}", format_diags_compact(&diags));
                    return 1;
                }
            };
            let _diags = ailc_parser::check_symbols_and_arity(&hir.merged);
            let _tc = ailc_typeck::check_program(&hir.merged);
            let _bd = ailc_borrow::check_borrows(&hir.merged);
            times.push(t0.elapsed().as_secs_f64() * 1000.0);
            last_tokens = hir.merged.token_count;
            last_fns = hir.merged.functions.len();
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let median = times[times.len() / 2];
        println!(
            "{{\"mode\":\"check\",\"iters\":{},\"tokens\":{},\"functions\":{},\"median_ms\":{:.4}}}",
            iters, last_tokens, last_fns, median
        );
        return 0;
    }

    let target_label = opts.path.clone().unwrap_or_else(|| ".".to_string());
    let target = PathBuf::from(&target_label);
    let iters: usize = opts.bench_iters.unwrap_or(10000).max(1);
    let files = find_ail_files(&target);
    // (file, name, iters, warmup, ns_per_iter, total_ns)
    let mut results: Vec<(String, String, i64, i64, f64, i64)> = Vec::new();
    let mut failures: Vec<String> = Vec::new();

    for f in &files {
        let src = match fs::read_to_string(f) {
            Ok(s) => s,
            Err(_) => continue,
        };
        if !src.contains("@bench") {
            continue;
        }
        let cases: Vec<String> =
            match ailc_lexer::tokenize(&src).and_then(|t| ailc_parser::parse(&t)) {
                Ok(prog) => prog
                    .functions
                    .iter()
                    .filter(|fndecl| fndecl.is_bench)
                    .map(|fndecl| fndecl.name.clone())
                    .collect(),
                Err(_) => Vec::new(),
            };
        let mut search_paths = opts.search_paths.clone();
        if let Some(proj_dir) = ailc_pkg::find_project_root(f) {
            if let Ok(ws) = ailc_pkg::load_workspace(&proj_dir, opts.locked) {
                for sp in ws.search_paths {
                    if !search_paths.contains(&sp) {
                        search_paths.push(sp);
                    }
                }
            }
        }
        let load_opts = ailc_hir::HirLoadOptions {
            search_paths,
            stdlib_dir: None,
            repo_root: None,
        };
        let hir = match run_frontend_checks(f, &load_opts) {
            Ok(h) => h,
            Err(diags) => {
                failures.push(format!(
                    "{}: {}",
                    f.display(),
                    format_diags_compact(&diags)
                ));
                continue;
            }
        };
        if cases.is_empty() {
            continue;
        }
        let cg_opts = ailc_codegen::CodegenOptions {
            release: true,
            source_file: f.to_string_lossy().to_string(),
            test_mode: false,
            bench_mode: true,
        };
        let c_code = match ailc_codegen::emit_c(&hir.merged, &cg_opts) {
            Ok(c) => c,
            Err(e) => {
                failures.push(format!("{}: codegen error: {}", f.display(), e));
                continue;
            }
        };
        let runtime_dir = match find_runtime_dir(f) {
            Some(d) => d,
            None => {
                eprintln!("error: could not locate AIL runtime/src/ail_runtime.c");
                return 1;
            }
        };
        let stem = unique_tmp_stem("ailc_rs_bench");
        let tmp_c = stem.with_extension("c");
        let tmp_bin = stem.with_extension(if cfg!(windows) { "exe" } else { "out" });
        if fs::write(&tmp_c, &c_code).is_err() {
            eprintln!("error writing temp C file");
            return 1;
        }
        let comp = compile_c_to_binary(&tmp_c, &tmp_bin, &runtime_dir, true);
        let _ = fs::remove_file(&tmp_c);
        if let Err(e) = comp {
            let _ = fs::remove_file(&tmp_bin);
            failures.push(format!("{}: {}", f.display(), e));
            continue;
        }
        for name in &cases {
            let output = Command::new(&tmp_bin)
                .arg("--ail-bench")
                .arg(name)
                .arg(iters.to_string())
                .output();
            match output {
                Ok(o) if o.status.success() => {
                    let stdout = String::from_utf8_lossy(&o.stdout).to_string();
                    let line = stdout
                        .lines()
                        .map(|l| l.trim())
                        .find(|l| l.starts_with('{') && l.contains("\"ns_per_iter\""));
                    match line {
                        Some(l) => {
                            let num = |key: &str| -> f64 {
                                l.split(&format!("\"{}\":", key))
                                    .nth(1)
                                    .and_then(|rest| {
                                        rest.trim_start()
                                            .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
                                            .next()
                                            .and_then(|n| n.parse::<f64>().ok())
                                    })
                                    .unwrap_or(0.0)
                            };
                            results.push((
                                f.to_string_lossy().to_string(),
                                name.clone(),
                                num("iters") as i64,
                                num("warmup") as i64,
                                num("ns_per_iter"),
                                num("total_ns") as i64,
                            ));
                        }
                        None => failures.push(format!(
                            "{}: bench {} produced no result: {}",
                            f.display(),
                            name,
                            stdout.trim()
                        )),
                    }
                }
                Ok(o) => failures.push(format!(
                    "{}: bench {} exited {}: {}",
                    f.display(),
                    name,
                    o.status.code().unwrap_or(1),
                    String::from_utf8_lossy(&o.stderr).trim()
                )),
                Err(e) => failures.push(format!(
                    "{}: failed to run bench binary: {}",
                    f.display(),
                    e
                )),
            }
        }
        let _ = fs::remove_file(&tmp_bin);
    }

    if opts.json {
        let items: Vec<String> = results
            .iter()
            .map(|(file, name, it, warm, ns, total)| {
                format!(
                    "{{\"file\":\"{}\",\"name\":\"{}\",\"iters\":{},\"warmup\":{},\"ns_per_iter\":{:.1},\"total_ns\":{}}}",
                    escape_json(file),
                    escape_json(name),
                    it,
                    warm,
                    ns,
                    total
                )
            })
            .collect();
        let fails: Vec<String> = failures
            .iter()
            .map(|e| format!("\"{}\"", escape_json(e)))
            .collect();
        println!(
            "{{\"ok\":{},\"benches\":[{}],\"failures\":[{}]}}",
            failures.is_empty(),
            items.join(","),
            fails.join(",")
        );
    } else if results.is_empty() && failures.is_empty() {
        println!("No @bench functions found.");
    } else {
        for (_, name, it, warm, ns, _) in &results {
            println!(
                "bench {}: {:.1} ns/iter ({} iters, {} warmup)",
                name, ns, it, warm
            );
        }
        for e in &failures {
            eprintln!("error: {}", e);
        }
    }
    if failures.is_empty() {
        0
    } else {
        1
    }
}

fn cmd_test(opts: &CliOpts) -> i32 {
    let target_label = opts.path.clone().unwrap_or_else(|| ".".to_string());
    let target = PathBuf::from(&target_label);
    let seed: i64 = opts.seed.unwrap_or(20261220);
    let files = find_ail_files(&target);
    let mut results: Vec<TestCaseResult> = Vec::new();
    let total_start = Instant::now();

    for f in &files {
        let src = match fs::read_to_string(f) {
            Ok(s) => s,
            Err(_) => continue,
        };
        if !src.contains("@test") && !src.contains("@prop") {
            continue;
        }
        // Case list from the entry file itself (imports' tests run when
        // their own file is targeted, avoiding duplicates in dir mode).
        let cases: Vec<(String, &'static str, Option<usize>)> =
            match ailc_lexer::tokenize(&src).and_then(|t| ailc_parser::parse(&t)) {
                Ok(prog) => prog
                    .functions
                    .iter()
                    .filter_map(|fndecl| {
                        if fndecl.is_test {
                            Some((fndecl.name.clone(), "test", None))
                        } else {
                            fndecl.prop_iters.map(|n| (fndecl.name.clone(), "prop", Some(n)))
                        }
                    })
                    .collect(),
                Err(_) => Vec::new(), // frontend checks below report it
            };

        let mut search_paths = opts.search_paths.clone();
        if let Some(proj_dir) = ailc_pkg::find_project_root(f) {
            if let Ok(ws) = ailc_pkg::load_workspace(&proj_dir, opts.locked) {
                for sp in ws.search_paths {
                    if !search_paths.contains(&sp) {
                        search_paths.push(sp);
                    }
                }
            }
        }
        let load_opts = ailc_hir::HirLoadOptions {
            search_paths,
            stdlib_dir: None,
            repo_root: None,
        };
        let hir = match run_frontend_checks(f, &load_opts) {
            Ok(h) => h,
            Err(diags) => {
                results.push(TestCaseResult {
                    file: f.to_string_lossy().to_string(),
                    name: "<compile>".to_string(),
                    kind: "test",
                    iters: None,
                    ok: false,
                    duration_ms: 0.0,
                    stdout: String::new(),
                    stderr: format_diags_compact(&diags),
                    failure_json: None,
                });
                continue;
            }
        };
        if cases.is_empty() {
            continue;
        }
        let cg_opts = ailc_codegen::CodegenOptions {
            release: false,
            source_file: f.to_string_lossy().to_string(),
            test_mode: true,
            bench_mode: false,
        };
        let c_code = match ailc_codegen::emit_c(&hir.merged, &cg_opts) {
            Ok(c) => c,
            Err(e) => {
                results.push(TestCaseResult {
                    file: f.to_string_lossy().to_string(),
                    name: "<compile>".to_string(),
                    kind: "test",
                    iters: None,
                    ok: false,
                    duration_ms: 0.0,
                    stdout: String::new(),
                    stderr: format!("codegen error: {}", e),
                    failure_json: None,
                });
                continue;
            }
        };
        let runtime_dir = match find_runtime_dir(f) {
            Some(d) => d,
            None => {
                eprintln!("error: could not locate AIL runtime/src/ail_runtime.c");
                return 1;
            }
        };
        let stem = unique_tmp_stem("ailc_rs_test");
        let tmp_c = stem.with_extension("c");
        let tmp_bin = stem.with_extension(if cfg!(windows) { "exe" } else { "out" });
        if fs::write(&tmp_c, &c_code).is_err() {
            eprintln!("error writing temp C file");
            return 1;
        }
        let comp = compile_c_to_binary(&tmp_c, &tmp_bin, &runtime_dir, false);
        let _ = fs::remove_file(&tmp_c);
        if let Err(e) = comp {
            let _ = fs::remove_file(&tmp_bin);
            results.push(TestCaseResult {
                file: f.to_string_lossy().to_string(),
                name: "<compile>".to_string(),
                kind: "test",
                iters: None,
                ok: false,
                duration_ms: 0.0,
                stdout: String::new(),
                stderr: e,
                failure_json: None,
            });
            continue;
        }
        // Per-case process isolation: one assert failure cannot hide the rest.
        for (name, kind, iters) in &cases {
            let t0 = Instant::now();
            let output = Command::new(&tmp_bin)
                .arg("--ail-run")
                .arg(name)
                .env("AIL_TEST_SEED", seed.to_string())
                .output();
            let duration_ms = t0.elapsed().as_secs_f64() * 1000.0;
            match output {
                Ok(o) => {
                    let stdout = String::from_utf8_lossy(&o.stdout).to_string();
                    let stderr = String::from_utf8_lossy(&o.stderr).to_string();
                    let failure_json = stderr
                        .lines()
                        .map(|l| l.trim())
                        .find(|l| {
                            l.starts_with('{')
                                && (l.contains("\"prop_failure\"")
                                    || l.contains("\"contract_failure\""))
                        })
                        .map(|l| l.to_string());
                    results.push(TestCaseResult {
                        file: f.to_string_lossy().to_string(),
                        name: name.clone(),
                        kind,
                        iters: *iters,
                        ok: o.status.success(),
                        duration_ms,
                        stdout,
                        stderr,
                        failure_json,
                    });
                }
                Err(e) => results.push(TestCaseResult {
                    file: f.to_string_lossy().to_string(),
                    name: name.clone(),
                    kind,
                    iters: *iters,
                    ok: false,
                    duration_ms,
                    stdout: String::new(),
                    stderr: format!("failed to run test binary: {}", e),
                    failure_json: None,
                }),
            }
        }
        let _ = fs::remove_file(&tmp_bin);
    }

    let passed = results.iter().filter(|r| r.ok).count();
    let failed = results.len() - passed;
    let total_ms = total_start.elapsed().as_secs_f64() * 1000.0;
    if opts.json {
        let items: Vec<String> = results
            .iter()
            .map(|r| {
                let iters = r
                    .iters
                    .map(|n| format!(",\"iters\":{}", n))
                    .unwrap_or_default();
                let failure = r
                    .failure_json
                    .as_ref()
                    .map(|j| format!(",\"failure\":{}", j))
                    .unwrap_or_default();
                format!(
                    "{{\"file\":\"{}\",\"name\":\"{}\",\"kind\":\"{}\"{},\"ok\":{},\"duration_ms\":{:.2},\"stdout\":\"{}\",\"stderr\":\"{}\"{}}}",
                    escape_json(&r.file),
                    escape_json(&r.name),
                    r.kind,
                    iters,
                    r.ok,
                    r.duration_ms,
                    escape_json(&r.stdout),
                    escape_json(&r.stderr),
                    failure
                )
            })
            .collect();
        println!(
            "{{\"ok\":{},\"passed\":{},\"failed\":{},\"duration_ms\":{:.2},\"seed\":{},\"repro_cmd\":\"ailc-rs test {} --repro {}\",\"tests\":[{}]}}",
            failed == 0,
            passed,
            failed,
            total_ms,
            seed,
            escape_json(&target_label),
            seed,
            items.join(",")
        );
    } else if results.is_empty() {
        println!("No @test functions found.");
    } else {
        println!("Running {} AIL tests...", results.len());
        for r in &results {
            let label = match r.iters {
                Some(n) => format!("prop {} ({} iters)", r.name, n),
                None => format!("test {}", r.name),
            };
            if r.ok {
                println!("  {} ... ok", label);
            } else {
                println!("  {} ... FAILED", label);
                for line in r.stderr.lines() {
                    println!("    {}", line);
                }
                for line in r.stdout.lines() {
                    if !line.contains("...") {
                        println!("    {}", line);
                    }
                }
            }
        }
        if failed == 0 {
            println!("test result: ok. {} passed; 0 failed", passed);
        } else {
            println!(
                "test result: FAILED. {} passed; {} failed (seed {}, repro: ailc-rs test {} --repro {})",
                passed, failed, seed, target_label, seed
            );
        }
    }
    if failed == 0 {
        0
    } else {
        1
    }
}

pub const AIL_VERSION: &str = "1.0.0";

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() >= 2 && (args[1] == "--version" || args[1] == "-V" || args[1] == "version") {
        println!("ailc-rs {}", AIL_VERSION);
        return;
    }
    if args.len() >= 2 && args[1] == "mcp" {
        ailc_mcp::run_mcp_stdio();
        return;
    }
    if args.len() >= 2 && args[1] == "lsp" {
        ailc_lsp::run_lsp_stdio();
        return;
    }
    if args.len() >= 2 && args[1] == "fuzz-batch" {
        run_fuzz_batch();
        return;
    }
    if args.len() < 2 {
        eprintln!("Usage: ailc-rs <init|lock|lex|parse|ast|hir|check|fix|emit-c|build|run|bench|test|fmt|lint|map|mcp|lsp> [options] [file]");
        process::exit(2);
    }
    let mut opts = parse_cli_args(&args);

    if opts.mode == "init" {
        let target = match opts.path {
            Some(ref p) => PathBuf::from(p),
            None => {
                println!("{}", ailc_pkg::format_pkg_error_json("missing project name for 'init'", 1, "run: ailc-rs init <name> [--template cli|lib]"));
                process::exit(1);
            }
        };
        match ailc_pkg::init_project(&target, &opts.template) {
            Ok(res) => {
                let files_j: Vec<String> = res.files_created.iter().map(|f| format!("\"{}\"", escape_json(f))).collect();
                println!(
                    "{{\"ok\":true,\"name\":\"{}\",\"template\":\"{}\",\"dir\":\"{}\",\"files\":[{}]}}",
                    escape_json(&res.name),
                    escape_json(&res.template),
                    escape_json(&res.project_dir.to_string_lossy()),
                    files_j.join(",")
                );
                return;
            }
            Err(e) => {
                println!("{}", ailc_pkg::format_pkg_error_json(&e, 1, "choose an empty or non-existent directory"));
                process::exit(1);
            }
        }
    }

    if opts.mode == "lock" {
        let proj_dir = opts
            .path
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        match ailc_pkg::write_lockfile(&proj_dir) {
            Ok(lock) => {
                println!(
                    "{{\"ok\":true,\"packages\":{},\"lockfile\":\"{}\"}}",
                    lock.packages.len(),
                    escape_json(&proj_dir.join("ail.lock").to_string_lossy())
                );
                return;
            }
            Err(e) => {
                println!("{}", ailc_pkg::format_pkg_error_json(&e, 1, "verify ail.toml and dependency paths"));
                process::exit(1);
            }
        }
    }

    // Tool commands take a file-or-dir (or `-` for fmt stdin) and must not
    // go through workspace entry-file resolution.
    match opts.mode.as_str() {
        "test" => process::exit(cmd_test(&opts)),
        "bench" => process::exit(cmd_bench(&opts)),
        "fmt" => process::exit(cmd_fmt(&opts)),
        "lint" => process::exit(cmd_lint(&opts)),
        _ => {}
    }

    // Workspace-aware resolution for check / build / run / emit-c / hir
    let mut resolved_path: Option<String> = opts.path.clone();
    let workspace_candidate: Option<PathBuf> = match resolved_path.as_deref() {
        None => {
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            if cwd.join("ail.toml").is_file() {
                Some(cwd)
            } else {
                None
            }
        }
        Some(p) => {
            let pp = Path::new(p);
            if pp.is_dir() && pp.join("ail.toml").is_file() {
                Some(pp.to_path_buf())
            } else if pp.file_name().and_then(|n| n.to_str()) == Some("ail.toml") {
                pp.parent().map(|par| par.to_path_buf())
            } else {
                None
            }
        }
    };

    if let Some(proj_dir) = workspace_candidate {
        match ailc_pkg::load_workspace(&proj_dir, opts.locked) {
            Ok(ws) => {
                resolved_path = Some(ws.entry_file.to_string_lossy().to_string());
                for sp in ws.search_paths {
                    if !opts.search_paths.contains(&sp) {
                        opts.search_paths.push(sp);
                    }
                }
                if ws.manifest.release {
                    opts.release = true;
                }
            }
            Err(e) => {
                println!("{}", ailc_pkg::format_pkg_error_json(&e, 1, "check ail.toml or regenerate ail.lock"));
                process::exit(1);
            }
        }
    } else if let Some(ref p) = resolved_path {
        // If a .ail file inside a workspace is passed directly, still attach dep search paths
        if let Some(proj_dir) = ailc_pkg::find_project_root(Path::new(p)) {
            match ailc_pkg::load_workspace(&proj_dir, opts.locked) {
                Ok(ws) => {
                    for sp in ws.search_paths {
                        if !opts.search_paths.contains(&sp) {
                            opts.search_paths.push(sp);
                        }
                    }
                }
                Err(e) if opts.locked => {
                    println!("{}", ailc_pkg::format_pkg_error_json(&e, 1, "check ail.lock or run ailc-rs lock"));
                    process::exit(1);
                }
                Err(_) => {}
            }
        }
    }

    let path = match resolved_path {
        Some(p) => p,
        None => {
            eprintln!("Usage: ailc-rs <init|lock|lex|parse|ast|hir|check|fix|emit-c|build|run|bench|test|fmt|lint|map|mcp|lsp> [options] [file]");
            process::exit(2);
        }
    };

    let load_opts = ailc_hir::HirLoadOptions {
        search_paths: opts.search_paths,
        stdlib_dir: None,
        repo_root: None,
    };

    match opts.mode.as_str() {
        "emit-c" => {
            let hir = match run_frontend_checks(Path::new(&path), &load_opts) {
                Ok(h) => h,
                Err(diags) => {
                    println!("{}", format_diags_compact(&diags));
                    process::exit(1);
                }
            };
            let cg_opts = ailc_codegen::CodegenOptions {
                release: opts.release,
                source_file: path.clone(),
                test_mode: false,
            bench_mode: false,
            };
            let c_code = match ailc_codegen::emit_c(&hir.merged, &cg_opts) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("codegen error: {}", e);
                    process::exit(1);
                }
            };
            if let Some(out_file) = opts.out_path {
                if let Err(e) = fs::write(&out_file, &c_code) {
                    eprintln!("error writing {}: {}", out_file, e);
                    process::exit(1);
                }
            } else {
                print!("{}", c_code);
            }
            return;
        }
        "build" => {
            let hir = match run_frontend_checks(Path::new(&path), &load_opts) {
                Ok(h) => h,
                Err(diags) => {
                    println!("{}", format_diags_compact(&diags));
                    process::exit(1);
                }
            };
            let cg_opts = ailc_codegen::CodegenOptions {
                release: opts.release,
                source_file: path.clone(),
                test_mode: false,
            bench_mode: false,
            };
            let c_code = match ailc_codegen::emit_c(&hir.merged, &cg_opts) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("codegen error: {}", e);
                    process::exit(1);
                }
            };
            let runtime_dir = match find_runtime_dir(Path::new(&path)) {
                Some(d) => d,
                None => {
                    eprintln!("error: could not locate AIL runtime/src/ail_runtime.c");
                    process::exit(1);
                }
            };
            let out_bin = opts.out_path.map(PathBuf::from).unwrap_or_else(|| {
                let p = Path::new(&path);
                if cfg!(windows) { p.with_extension("exe") } else { p.with_extension("") }
            });
            let tmp_c = unique_tmp_stem("ailc_rs_build").with_extension("c");
            if let Err(e) = fs::write(&tmp_c, &c_code) {
                eprintln!("error writing temp C file: {}", e);
                process::exit(1);
            }
            let res = compile_c_to_binary(&tmp_c, &out_bin, &runtime_dir, opts.release);
            let _ = fs::remove_file(&tmp_c);
            if let Err(e) = res {
                eprintln!("{}", e);
                process::exit(1);
            }
            return;
        }
        "run" => {
            let hir = match run_frontend_checks(Path::new(&path), &load_opts) {
                Ok(h) => h,
                Err(diags) => {
                    println!("{}", format_diags_compact(&diags));
                    process::exit(1);
                }
            };
            let cg_opts = ailc_codegen::CodegenOptions {
                release: opts.release,
                source_file: path.clone(),
                test_mode: false,
            bench_mode: false,
            };
            let c_code = match ailc_codegen::emit_c(&hir.merged, &cg_opts) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("codegen error: {}", e);
                    process::exit(1);
                }
            };
            let runtime_dir = match find_runtime_dir(Path::new(&path)) {
                Some(d) => d,
                None => {
                    eprintln!("error: could not locate AIL runtime/src/ail_runtime.c");
                    process::exit(1);
                }
            };
            let stem = unique_tmp_stem("ailc_rs_run");
            let tmp_c = stem.with_extension("c");
            let tmp_bin = stem.with_extension(if cfg!(windows) { "exe" } else { "out" });
            if let Err(e) = fs::write(&tmp_c, &c_code) {
                eprintln!("error writing temp C file: {}", e);
                process::exit(1);
            }
            let comp = compile_c_to_binary(&tmp_c, &tmp_bin, &runtime_dir, opts.release);
            let _ = fs::remove_file(&tmp_c);
            if let Err(e) = comp {
                let _ = fs::remove_file(&tmp_bin);
                eprintln!("{}", e);
                process::exit(1);
            }
            let status = Command::new(&tmp_bin)
                .args(&opts.run_args)
                .status();
            let _ = fs::remove_file(&tmp_bin);
            match status {
                Ok(st) => process::exit(st.code().unwrap_or(1)),
                Err(e) => {
                    eprintln!("failed to run compiled binary: {}", e);
                    process::exit(1);
                }
            }
        }
        "fix" => {
            let source = match fs::read_to_string(&path) {
                Ok(s) => s,
                Err(e) => {
                    println!("{{\"ok\":false,\"e\":[{{\"c\":\"E0001\",\"l\":1,\"col\":1,\"m\":\"{}\",\"fix\":\"check path\"}}]}}", escape_json(&e.to_string()));
                    process::exit(1);
                }
            };
            let outcome = ailc_borrow::fix_source(&source);
            if outcome.changed {
                if let Err(e) = fs::write(&path, &outcome.fixed_source) {
                    println!("{{\"ok\":false,\"e\":[{{\"c\":\"E0001\",\"l\":1,\"col\":1,\"m\":\"{}\",\"fix\":\"check write perms\"}}]}}", escape_json(&e.to_string()));
                    process::exit(1);
                }
            }
            let remaining = match run_frontend_checks(Path::new(&path), &load_opts) {
                Ok(_) => Vec::new(),
                Err(ds) => ds,
            };
            let fixes_j: Vec<String> = outcome
                .fixes_applied
                .iter()
                .map(|fx| format!("{{\"code\":\"{}\",\"action\":\"{}\"}}", escape_json(&fx.code), escape_json(&fx.action)))
                .collect();
            let rem_j: Vec<String> = remaining
                .iter()
                .map(|d| format!("{{\"c\":\"{}\",\"l\":{},\"col\":{},\"m\":\"{}\"}}", d.code, d.line, d.col, escape_json(&d.msg)))
                .collect();
            println!(
                "{{\"ok\":{},\"file\":\"{}\",\"fixes_applied\":[{}],\"changed\":{},\"remaining_diagnostics\":[{}]}}",
                if remaining.is_empty() { "true" } else { "false" },
                escape_json(&path),
                fixes_j.join(","),
                if outcome.changed { "true" } else { "false" },
                rem_j.join(",")
            );
            return;
        }
        "hir" => {
            let t0 = Instant::now();
            match ailc_hir::load_and_lower(Path::new(&path), &load_opts) {
                Err(diags) => {
                    println!("{}", format_diags_compact(&diags));
                    process::exit(1);
                }
                Ok(hir) => {
                    let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    println!("{}", hir.to_hir_json(dt_ms));
                }
            }
            return;
        }
        "check" | "--compact-json" => {
            let t0 = Instant::now();
            match run_frontend_checks(Path::new(&path), &load_opts) {
                Err(diags) => {
                    println!("{}", format_diags_compact(&diags));
                    process::exit(1);
                }
                Ok(hir) => {
                    let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    println!(
                        "{{\"ok\":true,\"tok\":{},\"fn\":{},\"st\":{},\"mod\":{},\"fp\":\"{}\",\"ms\":{:.4}}}",
                        hir.merged.token_count,
                        hir.merged.functions.len(),
                        hir.merged.structs.len(),
                        hir.modules.len(),
                        &hir.fingerprint[..16],
                        dt_ms
                    );
                }
            }
            return;
        }
        _ => {}
    }

    let source = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error reading {}: {}", path, e);
            process::exit(1);
        }
    };

    match opts.mode.as_str() {
        "lex" => {
            let tokens = ailc_lexer::tokenize(&source).unwrap_or_else(|e| {
                eprintln!("{}", e);
                process::exit(1);
            });
            for t in &tokens {
                println!("{}\t{}", t.kind, escape_json(&t.value));
            }
        }
        "parse" => {
            let t0 = Instant::now();
            let tokens = ailc_lexer::tokenize(&source).unwrap_or_else(|e| {
                eprintln!("{}", e);
                process::exit(1);
            });
            let prog = ailc_parser::parse(&tokens).unwrap_or_else(|e| {
                eprintln!("{}", e);
                process::exit(1);
            });
            let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let uses_json: Vec<String> = prog
                .uses
                .iter()
                .map(|u| format!("\"{}\"", escape_json(&u.path.join("::"))))
                .collect();
            let structs_json: Vec<String> = prog
                .structs
                .iter()
                .map(|s| format!("\"{}\"", escape_json(&s.name)))
                .collect();
            let fns_json: Vec<String> = prog
                .functions
                .iter()
                .map(|f| format!("\"{}\"", escape_json(&f.name)))
                .collect();
            println!(
                "{{\"ok\":true,\"tokens\":{},\"uses\":[{}],\"structs\":[{}],\"functions\":[{}],\"stmt_count\":{},\"expr_count\":{},\"elapsed_ms\":{:.4}}}",
                prog.token_count,
                uses_json.join(","),
                structs_json.join(","),
                fns_json.join(","),
                prog.stmt_count,
                prog.expr_count,
                dt_ms
            );
        }
        "ast" => {
            let tokens = ailc_lexer::tokenize(&source).unwrap_or_else(|e| {
                eprintln!("{}", e);
                process::exit(1);
            });
            let prog = ailc_parser::parse(&tokens).unwrap_or_else(|e| {
                eprintln!("{}", e);
                process::exit(1);
            });
            println!("{}", prog.to_ast_json());
        }
        "map" => {
            let tokens = ailc_lexer::tokenize(&source).unwrap_or_else(|e| {
                eprintln!("{}", e);
                process::exit(1);
            });
            let prog = ailc_parser::parse(&tokens).unwrap_or_else(|e| {
                eprintln!("{}", e);
                process::exit(1);
            });
            let mut items: Vec<String> = Vec::new();
            for s in &prog.structs {
                items.push(format!("struct {}", s.name));
            }
            for f in &prog.functions {
                items.push(format!("fn {}", f.name));
            }
            println!("{}: {}", path, items.join(", "));
        }
        _ => {
            eprintln!("Unknown mode: {}", opts.mode);
            process::exit(2);
        }
    }
}
