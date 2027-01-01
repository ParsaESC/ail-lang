//! AIL v1.0.0 Native Rust Compiler CLI (`ailc-rs`, Full Frontend + Strict ISO C11 Backend + MCP/LSP + Package Manager).
//! Modes:
//!   ailc-rs lex <file>                                             -> prints token kinds + values
//!   ailc-rs parse <file>                                           -> prints JSON summary
//!   ailc-rs ast <file>                                             -> prints full AST JSON
//!   ailc-rs hir [--json] [-I <dir>] <file>                         -> resolves imports + dumps HIR JSON & SHA-256 fingerprint
//!   ailc-rs check [--compact-json|--diag-json] [-I <dir>] <file>               -> full HIR + typeck + borrow check
//!   ailc-rs --compact-json [-I <dir>] <file>                       -> alias for `check --compact-json <file>`
//!   ailc-rs fix [--all] [--json] [-I <dir>] <file>                 -> native idempotent auto-fix
//!   ailc-rs emit-c <file> [-o out.c] [--release] [--target native|wasm32-wasi] [-I <dir>] -> emit strict ISO C11
//!   ailc-rs build <file> [-o out] [--release] [--debug] [--shared] [--link-c f.c]... [-I <dir>] -> native binary/shared lib via cc/gcc
//!   ailc-rs build --target wasm32-wasi <file> [-o out.wasm]        -> WASI command module via clang (docs/wasi.md)
//!   ailc-rs run <file> [--release] [--debug] [--link-c f.c]... [-I <dir>] [-- args...] -> compile to temp binary, execute, clean up
//!   ailc-rs doc [file-or-dir] [-o out.md] [--title T] [--json]     -> Markdown API docs from /// comments
//!   ailc-rs bench [file-or-dir] [iters] [--json]                   -> run @bench fns (warmup + timed iters, ns/iter)
//!   ailc-rs bench --check <file> [iters]                           -> time N frontend check iterations, median ms
//!   ailc-rs test [file-or-dir] [--json] [--repro SEED] [-I <dir>]  -> run @test/@prop cases (per-test isolation)
//!   ailc-rs fmt [file-or-dir|-] [--check] [--json]                 -> canonical formatter (in place; `-` = stdin->stdout)
//!   ailc-rs lint [file-or-dir] [--json|--diag-json] [--deny-warnings]          -> W0001-W0004 static lint warnings
//!   ailc-rs map <file>                                             -> compact symbol map
//!   ailc-rs mcp                                                    -> JSON-RPC 2.0 stdio MCP server
//!   ailc-rs lsp                                                    -> LSP 3.17 stdio Language Server
//!   ailc-rs fuzz-gen [--seed N] [--count M] [--corpus-root DIR]    -> deterministic fuzz cases (u32-LE records) to stdout
//!   ailc-rs fuzz-batch                                             -> run fuzz-gen records from stdin through the full pipeline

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
    positionals: Vec<String>,
    dry_run: bool,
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
    diag_json: bool,
    seed: Option<i64>,
    shared: bool,
    debug: bool,
    link_c: Vec<PathBuf>,
    title: Option<String>,
    target: Option<String>,
}

fn parse_cli_args(args: &[String]) -> CliOpts {
    let mode = args[1].clone();
    let mut path: Option<String> = None;
    let mut positionals: Vec<String> = Vec::new();
    let mut dry_run = false;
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
    let mut diag_json = false;
    let mut seed: Option<i64> = None;
    let mut shared = false;
    let mut debug = false;
    let mut link_c: Vec<PathBuf> = Vec::new();
    let mut title: Option<String> = None;
    let mut target: Option<String> = None;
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
        if a == "--diag-json" {
            diag_json = true;
            json = true;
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
        if a == "--shared" {
            shared = true;
            i += 1;
            continue;
        }
        if a == "--debug" {
            debug = true;
            i += 1;
            continue;
        }
        if a == "--link-c" && i + 1 < args.len() {
            link_c.push(PathBuf::from(&args[i + 1]));
            i += 2;
            continue;
        }
        if let Some(rest) = a.strip_prefix("--link-c=") {
            link_c.push(PathBuf::from(rest));
            i += 1;
            continue;
        }
        if a == "--title" && i + 1 < args.len() {
            title = Some(args[i + 1].clone());
            i += 2;
            continue;
        }
        if let Some(rest) = a.strip_prefix("--title=") {
            title = Some(rest.to_string());
            i += 1;
            continue;
        }
        if a == "--target" && i + 1 < args.len() {
            target = Some(args[i + 1].clone());
            i += 2;
            continue;
        }
        if let Some(rest) = a.strip_prefix("--target=") {
            target = Some(rest.to_string());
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
        if (a == "-o" || a == "--out" || a == "--output") && i + 1 < args.len() {
            out_path = Some(args[i + 1].clone());
            i += 2;
            continue;
        }
        if let Some(rest) = a
            .strip_prefix("--out=")
            .or_else(|| a.strip_prefix("--output="))
        {
            out_path = Some(rest.to_string());
            i += 1;
            continue;
        }
        if a == "--dry-run" {
            dry_run = true;
            i += 1;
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
        positionals.push(args[i].clone());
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
        positionals,
        dry_run,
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
        diag_json,
        seed,
        shared,
        debug,
        link_c,
        title,
        target,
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
    // Honesty warnings (async not lowered, W0602) go to stderr so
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

/// Native-build options shared by build/run/test/bench (v2 Phase 2:
/// `--shared`/`--debug`/`--link-c` ported from the retired Python linker).
#[derive(Clone, Default)]
struct CompileOpts {
    release: bool,
    debug: bool,
    shared: bool,
    link_c: Vec<PathBuf>,
}

fn compile_c_to_binary(
    c_path: &Path,
    out_bin: &Path,
    runtime_dir: &Path,
    copts: &CompileOpts,
) -> Result<(), String> {
    let release = copts.release;
    // AIL_CC wins; otherwise probe PATH (gcc absent on stock macOS where
    // cc is clang, and on Windows unless MinGW is installed).
    let cc = env::var("AIL_CC").unwrap_or_else(|_| {
        for cand in ["gcc", "cc", "clang"] {
            let ok = Command::new(cand)
                .arg("--version")
                .stdout(process::Stdio::null())
                .stderr(process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                return cand.to_string();
            }
        }
        "gcc".to_string()
    });
    let rt_c = runtime_dir.join("src/ail_runtime.c");
    let ai_c = runtime_dir.join("src/ail_ai.c");
    let rt_inc = runtime_dir.join("include");
    let opt_flag = if copts.debug { "-O0" } else if release { "-O3" } else { "-O2" };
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
        .arg(opt_flag);
    if copts.debug {
        cmd1.arg("-g");
    }
    if copts.shared {
        cmd1.arg("-fPIC");
    }
    cmd1.arg("-c");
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
    if copts.debug {
        cmd.arg("-g");
    }
    if copts.shared {
        cmd.arg("-fPIC").arg("-shared");
    }
    for flag in &extra_flags {
        cmd.arg(flag);
    }
    cmd.arg("-I")
        .arg(&rt_inc)
        .arg(&obj_path)
        .arg(&rt_c);
    if ai_c.is_file() { cmd.arg(&ai_c); }
    for extra in &copts.link_c {
        cmd.arg(extra);
    }
    cmd
        .arg("-o")
        .arg(out_bin)
        .arg("-lm")
        .arg("-lpthread");
    if cfg!(windows) {
        // Runtime links Winsock2 (std::net) unconditionally on Windows.
        cmd.arg("-lws2_32");
    }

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

/// Resolve `--target` for build/emit-c. Unknown targets and targets on
/// modes that cannot honor them are hard errors naming the supported
/// set — never silently ignored.
fn resolve_target(opts: &CliOpts) -> ailc_codegen::Target {
    match opts.target.as_deref() {
        None => ailc_codegen::Target::Native,
        Some(t) => match ailc_codegen::Target::parse(t) {
            Some(parsed) => {
                if parsed != ailc_codegen::Target::Native
                    && opts.mode != "build" && opts.mode != "emit-c"
                {
                    eprintln!(
                        "error: --target {} is only supported for `build` and `emit-c`, not `{}` (supported targets: native, wasm32-wasi)",
                        t, opts.mode
                    );
                    process::exit(2);
                }
                parsed
            }
            None => {
                eprintln!(
                    "error: unknown --target '{}' (supported targets: native, wasm32-wasi)",
                    t
                );
                process::exit(2);
            }
        },
    }
}

/// Compile emitted C11 to a WASI command module: clang --target=wasm32,
/// freestanding (`-nostdlib`), linked only against the WASI runtime
/// subset in `runtime/wasi/` (implemented over wasi_snapshot_preview1
/// imports; see docs/wasi.md). No wasi-sdk/libc is required.
fn compile_wasi_wasm(
    c_path: &Path,
    out_wasm: &Path,
    runtime_dir: &Path,
    release: bool,
) -> Result<(), String> {
    let wasi_dir = runtime_dir.join("wasi");
    let rt_c = wasi_dir.join("ail_wasi.c");
    let rt_inc = wasi_dir.join("include");
    if !rt_c.is_file() {
        return Err(format!(
            "error: WASI runtime not found at {} (expected runtime/wasi/ail_wasi.c)",
            rt_c.display()
        ));
    }
    let clang = env::var("AIL_CLANG").unwrap_or_else(|_| "clang".to_string());
    let opt_flag = if release { "-O3" } else { "-O2" };
    let output = Command::new(&clang)
        .arg("--target=wasm32")
        .arg("-std=c11")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Werror")
        .arg(opt_flag)
        .arg("-nostdlib")
        .arg("-I").arg(&rt_inc)
        .arg(c_path)
        .arg(&rt_c)
        .arg("-Wl,--no-entry")
        .arg("-Wl,--export=_start")
        .arg("-Wl,--export-memory")
        .arg("-Wl,-z,stack-size=1048576")
        .arg("-o").arg(out_wasm)
        .output()
        .map_err(|e| format!(
            "error: --target wasm32-wasi needs clang with the wasm32 target (set AIL_CLANG to its path): failed to invoke '{}': {}",
            clang, e
        ))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "error: clang wasm32 compilation failed ({}):\n{}",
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

const FUZZ_GEN_USAGE: &str = "Usage: ailc-rs fuzz-gen [--seed N] [--count M] [--corpus-root DIR]\n\
    Deterministic mutation/structure-aware fuzz case generator (native port of\n\
    tools/fuzz_ailc_rs.py; defaults --seed 4170 --count 60000). Writes cases to\n\
    stdout as u32 little-endian length-prefixed records, the exact format\n\
    `ailc-rs fuzz-batch` consumes, so generation stays separate from execution\n\
    and a corpus is reproducible from its seed alone:\n\
    \n    ailc-rs fuzz-gen --seed 4180 --count 15000 | ailc-rs fuzz-batch\n\
    \n\
    Mutated cases draw on the repo seed corpus (examples/*.ail,\n\
    apps/*/src/*.ail, stdlib/*.ail) found from the current directory or the\n\
    executable's checkout; --corpus-root DIR pins that root explicitly.\n\
    Without a checkout, a small embedded corpus is used.";

/// `ailc-rs fuzz-gen`: stream generated cases to stdout in fuzz-batch
/// record format. Exit 0 on success (including a downstream closed pipe),
/// 2 on bad arguments, 1 on write failure.
fn run_fuzz_gen(args: &[String]) -> i32 {
    use std::io::Write;
    let mut seed: u64 = 4170;
    let mut count: usize = 60000;
    let mut corpus_root: Option<PathBuf> = None;
    let mut i = 2usize;
    while i < args.len() {
        let a = args[i].as_str();
        let (flag, inline_val): (&str, Option<String>) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a, None),
        };
        let take_val = |i: &mut usize| -> Option<String> {
            if let Some(v) = &inline_val {
                return Some(v.clone());
            }
            *i += 1;
            args.get(*i).cloned()
        };
        match flag {
            "--help" | "-h" => {
                println!("{}", FUZZ_GEN_USAGE);
                return 0;
            }
            "--seed" => match take_val(&mut i).and_then(|v| v.parse::<u64>().ok()) {
                Some(v) => seed = v,
                None => {
                    eprintln!("fuzz-gen: --seed needs a non-negative integer\n{}", FUZZ_GEN_USAGE);
                    return 2;
                }
            },
            "--count" => match take_val(&mut i).and_then(|v| v.parse::<usize>().ok()) {
                Some(v) => count = v,
                None => {
                    eprintln!("fuzz-gen: --count needs a non-negative integer\n{}", FUZZ_GEN_USAGE);
                    return 2;
                }
            },
            "--corpus-root" => match take_val(&mut i) {
                Some(v) => corpus_root = Some(PathBuf::from(v)),
                None => {
                    eprintln!("fuzz-gen: --corpus-root needs a directory\n{}", FUZZ_GEN_USAGE);
                    return 2;
                }
            },
            _ => {
                eprintln!("fuzz-gen: unknown argument '{}'\n{}", a, FUZZ_GEN_USAGE);
                return 2;
            }
        }
        i += 1;
    }

    let corpus = match &corpus_root {
        Some(root) => {
            let corpus = ailc_tools::fuzz_gen::load_seed_corpus(root);
            if corpus.is_empty() {
                eprintln!(
                    "fuzz-gen: no seed corpus (examples/*.ail, apps/*/src/*.ail, stdlib/*.ail) under {}",
                    root.display()
                );
                return 2;
            }
            corpus
        }
        None => match ailc_tools::fuzz_gen::find_corpus_root() {
            Some(root) => ailc_tools::fuzz_gen::load_seed_corpus(&root),
            None => Vec::new(), // embedded fallback inside FuzzGen
        },
    };

    let mut gen = ailc_tools::fuzz_gen::FuzzGen::new(seed, count, corpus);
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    while let Some(case) = gen.next_case() {
        let len = (case.len() as u32).to_le_bytes();
        if let Err(e) = out.write_all(&len).and_then(|()| out.write_all(&case)) {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                return 0;
            }
            eprintln!("fuzz-gen: writing stdout failed: {}", e);
            return 1;
        }
    }
    match out.flush() {
        Ok(()) => 0,
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => 0,
        Err(e) => {
            eprintln!("fuzz-gen: writing stdout failed: {}", e);
            1
        }
    }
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

/// `ailc-rs doc [file-or-dir] [-o out.md] [--title T] [--json]`:
/// Markdown API docs from `///` comments (native port of the retired
/// Python docgen; HTML output retired). Stdout unless `-o` is given;
/// a directory `-o` writes `<dir>/api.md` (old Makefile behavior).
fn cmd_doc(opts: &CliOpts) -> i32 {
    let target = PathBuf::from(opts.path.clone().unwrap_or_else(|| ".".to_string()));
    let files = find_ail_files(&target);
    if files.is_empty() {
        eprintln!("doc: no .ail files under {}", target.display());
        return 1;
    }
    let mut modules: Vec<(String, String)> = Vec::new();
    for f in &files {
        match fs::read_to_string(f) {
            Ok(src) => {
                let name = f
                    .file_stem()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "module".to_string());
                modules.push((name, src));
            }
            Err(e) => {
                eprintln!("error reading {}: {}", f.display(), e);
                return 1;
            }
        }
    }
    let title = opts.title.clone().unwrap_or_else(|| "AIL API Documentation".to_string());
    let md = match ailc_tools::doc_markdown(&title, &modules) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("doc: {}", e);
            return 1;
        }
    };
    if let Some(out) = &opts.out_path {
        let out_path = {
            let p = PathBuf::from(out);
            if p.is_dir() || out.ends_with('/') {
                p.join("api.md")
            } else {
                p
            }
        };
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        if let Err(e) = fs::write(&out_path, &md) {
            eprintln!("error writing {}: {}", out_path.display(), e);
            return 1;
        }
        if opts.json {
            println!(
                "{{\"ok\":true,\"modules\":{},\"out\":\"{}\",\"bytes\":{}}}",
                modules.len(),
                escape_json(&out_path.to_string_lossy()),
                md.len()
            );
        } else {
            println!("Wrote {} ({} modules)", out_path.display(), modules.len());
        }
    } else if opts.json {
        println!(
            "{{\"ok\":true,\"modules\":{},\"bytes\":{}}}",
            modules.len(),
            md.len()
        );
    } else {
        print!("{}", md);
    }
    0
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
    if opts.diag_json {
        let items: Vec<(&str, &ailc_parser::Diag, Option<&str>)> =
            all.iter().map(|(f, d)| (f.as_str(), d, None)).collect();
        println!(
            "{}",
            ailc_tools::diagnostics_json_v1(&items, all.is_empty())
        );
    } else if opts.json {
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
            target: ailc_codegen::Target::Native,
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
        let comp = compile_c_to_binary(&tmp_c, &tmp_bin, &runtime_dir, &CompileOpts { release: true, ..Default::default() });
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
            target: ailc_codegen::Target::Native,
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
        let comp = compile_c_to_binary(&tmp_c, &tmp_bin, &runtime_dir, &CompileOpts::default());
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

// ── Agent-core commands (v2 Phase 2 slice 3) ────────────────────────────

/// `(relative_path, source)` pairs for a file-or-dir target, sorted.
fn collect_sources(target: &Path) -> Vec<(String, String)> {
    let files = find_ail_files(target);
    let mut out: Vec<(String, String)> = Vec::new();
    for f in &files {
        if let Ok(src) = fs::read_to_string(f) {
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
    out
}

/// HIR module graph for an entry file (multi-file `use` resolution), as a
/// compact JSON fragment; empty string when no entry resolves.
fn hir_fragment(entry: Option<&Path>, search_paths: &[PathBuf]) -> String {
    let entry = match entry {
        Some(e) if e.is_file() => e,
        _ => return String::new(),
    };
    let load_opts = ailc_hir::HirLoadOptions {
        search_paths: search_paths.to_vec(),
        stdlib_dir: None,
        repo_root: None,
    };
    match ailc_hir::load_and_lower(entry, &load_opts) {
        Ok(hir) => {
            let mods: Vec<String> = hir
                .modules
                .iter()
                .map(|m| format!("\"{}\"", escape_json(&m.path)))
                .collect();
            format!(
                ",\"hir\":{{\"entry\":\"{}\",\"modules\":[{}],\"fp\":\"{}\"}}",
                escape_json(&entry.to_string_lossy()),
                mods.join(","),
                &hir.fingerprint[..16.min(hir.fingerprint.len())]
            )
        }
        Err(_) => String::new(),
    }
}

fn index_entry_file(target: &Path) -> Option<PathBuf> {
    if target.is_file() {
        return Some(target.to_path_buf());
    }
    for cand in ["main.ail", "src/main.ail"] {
        let p = target.join(cand);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn cmd_explain(opts: &CliOpts) -> i32 {
    let code = match opts.positionals.first() {
        Some(c) => c.clone(),
        None => {
            eprintln!("Usage: ailc-rs explain <CODE> [--json]");
            return 2;
        }
    };
    if opts.json {
        println!("{}", ailc_tools::explain_json(&code));
    } else {
        match ailc_tools::explain_lookup(&code) {
            Some(e) => {
                println!(
                    "[{}] {}\n\n{}\n\nFailing:\n{}\n\nPassing:\n{}\n\nFix: {}",
                    e.code, e.title, e.explanation, e.failing, e.passing, e.fix
                );
            }
            None => {
                eprintln!("Unknown error code '{}'", code.to_uppercase());
                if let Some(s) = ailc_tools::explain_suggestion(&code) {
                    eprintln!("Did you mean {}?", s);
                }
                return 1;
            }
        }
    }
    if ailc_tools::explain_lookup(&code).is_some() {
        0
    } else {
        1
    }
}

fn cmd_index(opts: &CliOpts) -> i32 {
    let target_label = opts.path.clone().unwrap_or_else(|| ".".to_string());
    let target = PathBuf::from(&target_label);
    let sources = collect_sources(&target);
    let idx = ailc_tools::index_sources(&sources);
    if opts.json {
        let base = ailc_tools::index_json(&idx, &target_label);
        let frag = hir_fragment(index_entry_file(&target).as_deref(), &opts.search_paths);
        if frag.is_empty() {
            println!("{}", base);
        } else {
            println!("{}{}}}", &base[..base.len() - 1], frag);
        }
    } else {
        println!(
            "index {}: {} module(s), {} symbol(s), {} call edge(s), {} parse error(s)",
            target_label,
            idx.modules.len(),
            idx.symbols.len(),
            idx.call_graph.values().map(|v| v.len()).sum::<usize>(),
            idx.errors.len()
        );
        for m in &idx.modules {
            println!(
                "  {} ({} loc, {} fns, {} structs, imports: {})",
                m.file,
                m.loc,
                m.functions,
                m.structs,
                if m.imports.is_empty() {
                    "none".to_string()
                } else {
                    m.imports.join(", ")
                }
            );
        }
        for (f, e) in &idx.errors {
            eprintln!("  parse error {}: {}", f, e);
        }
    }
    if idx.errors.is_empty() {
        0
    } else {
        1
    }
}

fn cmd_context(opts: &CliOpts) -> i32 {
    let target_label = opts.path.clone().unwrap_or_else(|| ".".to_string());
    let target = PathBuf::from(&target_label);
    let sources = collect_sources(&target);
    let idx = ailc_tools::index_sources(&sources);
    let md = ailc_tools::agent_context_markdown(&idx, &target_label);
    match &opts.out_path {
        Some(out) => match fs::write(out, &md) {
            Ok(()) => {
                if opts.json {
                    println!(
                        "{{\"ok\":true,\"out\":\"{}\",\"modules\":{},\"symbols\":{}}}",
                        escape_json(out),
                        idx.modules.len(),
                        idx.symbols.len()
                    );
                } else {
                    println!("Generated agent context -> {}", out);
                }
                0
            }
            Err(e) => {
                eprintln!("error writing {}: {}", out, e);
                1
            }
        },
        None => {
            print!("{}", md);
            0
        }
    }
}

fn cmd_query(opts: &CliOpts) -> i32 {
    let symbol = match opts.positionals.first() {
        Some(s) => s.clone(),
        None => {
            eprintln!("Usage: ailc-rs query <symbol> [dir] [--json]");
            return 2;
        }
    };
    let target_label = opts
        .positionals
        .get(1)
        .cloned()
        .unwrap_or_else(|| ".".to_string());
    let target = PathBuf::from(&target_label);
    let sources = collect_sources(&target);
    let idx = ailc_tools::index_sources(&sources);
    let json = ailc_tools::query_json(&idx, &symbol);
    let found = json.contains("\"ok\":true");
    if opts.json {
        println!("{}", json);
    } else if found {
        // Human form from the same data.
        if let Some(s) = idx
            .symbols
            .iter()
            .find(|s| s.name == symbol)
            .or_else(|| {
                idx.symbols
                    .iter()
                    .find(|s| s.name.rsplit("::").next() == Some(symbol.as_str()))
            })
        {
            println!("{} {} ({}:{})", s.kind, s.sig, s.file, s.line);
        }
        println!("{}", json);
    } else {
        eprintln!("symbol '{}' not found under {}", symbol, target_label);
    }
    if found {
        0
    } else {
        1
    }
}

fn cmd_refactor(opts: &CliOpts) -> i32 {
    // ailc-rs refactor rename <file> <old> <new> [--dry-run] [--json]
    let sub = opts.positionals.first().map(|s| s.as_str()).unwrap_or("");
    if sub != "rename" {
        eprintln!("Usage: ailc-rs refactor rename <file> <old> <new> [--dry-run] [--json]");
        eprintln!("note: `refactor extract` is not implemented (Python never shipped it either; see GAPS.md)");
        return 2;
    }
    let (file, old, new) = match (
        opts.positionals.get(1),
        opts.positionals.get(2),
        opts.positionals.get(3),
    ) {
        (Some(f), Some(o), Some(n)) => (f.clone(), o.clone(), n.clone()),
        _ => {
            eprintln!("Usage: ailc-rs refactor rename <file> <old> <new> [--dry-run] [--json]");
            return 2;
        }
    };
    let source = match fs::read_to_string(&file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error reading {}: {}", file, e);
            return 1;
        }
    };
    match ailc_tools::rename_symbol(&source, &old, &new) {
        Ok(outcome) => {
            if !opts.dry_run {
                if let Err(e) = fs::write(&file, &outcome.new_source) {
                    eprintln!("error writing {}: {}", file, e);
                    return 1;
                }
            }
            if opts.json {
                let edits: Vec<String> = outcome
                    .edits
                    .iter()
                    .map(|(l, c)| format!("{{\"l\":{},\"col\":{}}}", l, c))
                    .collect();
                println!(
                    "{{\"ok\":true,\"action\":\"rename\",\"file\":\"{}\",\"old\":\"{}\",\"new\":\"{}\",\"dry_run\":{},\"edits\":[{}]}}",
                    escape_json(&file),
                    escape_json(&old),
                    escape_json(&new),
                    opts.dry_run,
                    edits.join(",")
                );
            } else {
                println!(
                    "rename {} -> {} in {}: {} edit(s){}",
                    old,
                    new,
                    file,
                    outcome.edits.len(),
                    if opts.dry_run { " (dry run)" } else { "" }
                );
                for (l, c) in &outcome.edits {
                    println!("  {}:{}:{}", file, l, c);
                }
            }
            0
        }
        Err(e) => {
            if opts.json {
                println!(
                    "{{\"ok\":false,\"action\":\"rename\",\"error\":\"{}\"}}",
                    escape_json(&e)
                );
            } else {
                eprintln!("rename refused: {}", e);
            }
            1
        }
    }
}

/// Agent pre-commit gate: fmt --check + lint + check per file, one exit code.
fn cmd_verify(opts: &CliOpts) -> i32 {
    let target_label = opts.path.clone().unwrap_or_else(|| ".".to_string());
    let target = PathBuf::from(&target_label);
    let files = find_ail_files(&target);
    // (stage, file, code, message)
    let mut issues: Vec<(&'static str, String, String, String)> = Vec::new();
    for f in &files {
        let label = f.to_string_lossy().to_string();
        let src = match fs::read_to_string(f) {
            Ok(s) => s,
            Err(e) => {
                issues.push(("check", label, "E0001".to_string(), e.to_string()));
                continue;
            }
        };
        if ailc_tools::format_source(&src) != src {
            issues.push((
                "fmt",
                label.clone(),
                "FMT".to_string(),
                "File is not canonically formatted (run `ailc-rs fmt`)".to_string(),
            ));
        }
        match ailc_tools::lint_source(&src) {
            Ok(diags) => {
                for d in diags {
                    issues.push((
                        "lint",
                        label.clone(),
                        d.code.to_string(),
                        format!("{}:{} {}", d.line, d.col, d.msg),
                    ));
                }
            }
            Err(e) => issues.push(("lint", label.clone(), "E0002".to_string(), e)),
        }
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
        // Suppress per-file honesty warnings on stderr during verify by
        // checking directly instead of run_frontend_checks.
        let check_diags: Vec<ailc_parser::Diag> =
            match ailc_hir::load_and_lower(f, &load_opts) {
                Ok(hir) => {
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
                    diags
                }
                Err(ds) => ds,
            };
        for d in check_diags {
            issues.push((
                "check",
                label.clone(),
                d.code.to_string(),
                format!("{}:{} {}", d.line, d.col, d.msg),
            ));
        }
    }
    let ok = issues.is_empty();
    if opts.json {
        let stage_json = |stage: &str| {
            let items: Vec<String> = issues
                .iter()
                .filter(|(s, _, _, _)| *s == stage)
                .map(|(_, file, code, msg)| {
                    format!(
                        "{{\"file\":\"{}\",\"c\":\"{}\",\"m\":\"{}\"}}",
                        escape_json(file),
                        escape_json(code),
                        escape_json(msg)
                    )
                })
                .collect();
            format!(
                "{{\"ok\":{},\"issues\":[{}]}}",
                items.is_empty(),
                items.join(",")
            )
        };
        println!(
            "{{\"ok\":{},\"files_checked\":{},\"issue_count\":{},\"stages\":{{\"fmt\":{},\"lint\":{},\"check\":{}}}}}",
            ok,
            files.len(),
            issues.len(),
            stage_json("fmt"),
            stage_json("lint"),
            stage_json("check")
        );
    } else {
        for (stage, file, code, msg) in &issues {
            println!("[{}] {} {}: {}", stage, file, code, msg);
        }
        println!(
            "verify: {} ({} files, {} issue(s))",
            if ok { "PASS" } else { "FAIL" },
            files.len(),
            issues.len()
        );
    }
    if ok {
        0
    } else {
        1
    }
}

/// Incremental REPL (Python `ailc/repl.py` parity, plus fn/struct/const/use
/// declarations persist): each line compiles with prior `let`/decl history
/// through the native C11 pipeline and runs. Scripted stdin works: the
/// prompt is printed only on a terminal.
fn cmd_repl(_opts: &CliOpts) -> i32 {
    use std::io::{BufRead, IsTerminal, Write};
    let stdin = std::io::stdin();
    let interactive = stdin.is_terminal();
    if interactive {
        println!("AIL 1.0.0 Interactive REPL (type :help, :quit to exit, :reset to clear state)");
    }
    let mut decls: Vec<String> = Vec::new();
    let mut history: Vec<String> = Vec::new();
    let mut pending = String::new();
    let reader = stdin.lock();
    for line in reader.lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if interactive {
            print!("ail> ");
            let _ = std::io::stdout().flush();
        }
        let trimmed = line.trim().to_string();
        if pending.is_empty() {
            match trimmed.as_str() {
                "" => continue,
                ":quit" | ":q" | "exit" => break,
                ":reset" => {
                    decls.clear();
                    history.clear();
                    println!("Session reset.");
                    continue;
                }
                ":help" => {
                    println!("Enter AIL expressions or statements. `let` bindings and fn/struct/enum/trait/const/use declarations persist. :reset clears state, :quit exits.");
                    continue;
                }
                _ => {}
            }
        }
        if !pending.is_empty() {
            pending.push('\n');
        }
        pending.push_str(&line);
        // Wait for balanced braces before evaluating (multi-line input).
        let opens = pending.matches('{').count();
        let closes = pending.matches('}').count();
        if opens > closes {
            continue;
        }
        let stmt = pending.trim().to_string();
        pending.clear();
        if stmt.is_empty() {
            continue;
        }
        let is_decl = ["fn ", "pub fn ", "struct ", "pub struct ", "enum ", "trait ", "impl ", "const ", "use ", "extern ", "@"]
            .iter()
            .any(|p| stmt.starts_with(p));
        let is_stmt = is_decl
            || stmt.starts_with("let ")
            || stmt.starts_with("if ")
            || stmt.starts_with("while ")
            || stmt.starts_with("for ")
            || stmt.starts_with("loop")
            || stmt.starts_with("spawn")
            || stmt.ends_with(';')
            || stmt.ends_with('}');
        let mut src = String::new();
        for d in &decls {
            src.push_str(d);
            src.push('\n');
        }
        if is_decl {
            src.push_str(&stmt);
            src.push_str("\nfn main() -> i64 { return 0; }\n");
        } else {
            src.push_str("fn main() -> i64 {\n");
            for h in &history {
                src.push_str("    ");
                src.push_str(h);
                src.push('\n');
            }
            if is_stmt {
                src.push_str("    ");
                src.push_str(&stmt);
                if !stmt.ends_with(';') && !stmt.ends_with('}') {
                    src.push(';');
                }
                src.push('\n');
            } else {
                src.push_str(&format!("    println({});\n", stmt));
            }
            src.push_str("    return 0;\n}\n");
        }
        match repl_eval(&src) {
            Ok(out) => {
                if is_decl {
                    decls.push(stmt.clone());
                } else if stmt.starts_with("let ") {
                    history.push(if stmt.ends_with(';') {
                        stmt.clone()
                    } else {
                        format!("{};", stmt)
                    });
                }
                print!("{}", out);
                let _ = std::io::stdout().flush();
            }
            Err(e) => println!("error: {}", e),
        }
    }
    0
}

/// First variable ident in `main` that is neither a local, parameter,
/// top-level declaration, nor enum variant. Callees/methods/fields are
/// checked by the frontend proper and skipped here.
fn repl_undefined_ident(prog: &ailc_parser::ProgramSummary) -> Option<String> {
    use ailc_parser::{Expr, Stmt};
    let mut declared: std::collections::HashSet<String> = std::collections::HashSet::new();
    for f in prog.functions.iter().chain(prog.extern_fns.iter()) {
        declared.insert(f.name.clone());
    }
    for s in &prog.structs {
        declared.insert(s.name.clone());
    }
    for e in &prog.enums {
        declared.insert(e.name.clone());
        for v in &e.variants {
            declared.insert(v.name.clone());
        }
    }
    for c in &prog.consts {
        declared.insert(c.name.clone());
    }
    fn collect_locals(stmts: &[Stmt], declared: &mut std::collections::HashSet<String>) {
        for s in stmts {
            match s {
                Stmt::Let { name, .. } => {
                    declared.insert(name.clone());
                }
                Stmt::For { var, body, .. } => {
                    declared.insert(var.clone());
                    collect_locals(body, declared);
                }
                Stmt::ForEach { vars, body, .. } => {
                    for v in vars { declared.insert(v.clone()); }
                    collect_locals(body, declared);
                }
                Stmt::If { then_body, else_body, .. } => {
                    collect_locals(then_body, declared);
                    collect_locals(else_body, declared);
                }
                Stmt::While { body, .. } | Stmt::Loop { body } | Stmt::Spawn { body } => {
                    collect_locals(body, declared)
                }
                _ => {}
            }
        }
    }
    fn find_undef_expr(
        e: &Expr,
        declared: &std::collections::HashSet<String>,
    ) -> Option<String> {
        match e {
            Expr::Ident(n) => {
                if declared.contains(n) {
                    None
                } else {
                    Some(n.clone())
                }
            }
            Expr::Call { args, .. } => args.iter().find_map(|a| find_undef_expr(a, declared)),
            Expr::MethodCall { receiver, args, .. } => find_undef_expr(receiver, declared)
                .or_else(|| args.iter().find_map(|a| find_undef_expr(a, declared))),
            Expr::Unary { operand, .. } | Expr::Try(operand) => {
                find_undef_expr(operand, declared)
            }
            Expr::Cast { expr, .. } => find_undef_expr(expr, declared),
            Expr::Binary { left, right, .. } => {
                find_undef_expr(left, declared).or_else(|| find_undef_expr(right, declared))
            }
            Expr::Field { object, .. } => find_undef_expr(object, declared),
            Expr::Index { object, index } => find_undef_expr(object, declared)
                .or_else(|| find_undef_expr(index, declared)),
            Expr::StructLit { fields, .. } => fields
                .iter()
                .find_map(|(_, v)| find_undef_expr(v, declared)),
            Expr::ArrayLit(es) | Expr::TupleLit(es) => {
                es.iter().find_map(|x| find_undef_expr(x, declared))
            }
            Expr::IfExpr { cond, then_e, else_e } => find_undef_expr(cond, declared)
                .or_else(|| find_undef_expr(then_e, declared))
                .or_else(|| find_undef_expr(else_e, declared)),
            Expr::Match { scrutinee, arm_bodies, .. } => find_undef_expr(scrutinee, declared)
                .or_else(|| {
                    arm_bodies
                        .iter()
                        .find_map(|b| find_undef_stmts(b, declared))
                }),
            Expr::Closure { params, body, .. } => {
                let mut inner = declared.clone();
                for p in params {
                    inner.insert(p.clone());
                }
                collect_locals(body, &mut inner);
                find_undef_stmts(body, &inner)
            }
            _ => None,
        }
    }
    fn find_undef_stmts(
        stmts: &[Stmt],
        declared: &std::collections::HashSet<String>,
    ) -> Option<String> {
        for s in stmts {
            let found = match s {
                Stmt::Let { value, .. } => find_undef_expr(value, declared),
                Stmt::Assign { value, .. } => find_undef_expr(value, declared),
                Stmt::Return { value, .. } => {
                    value.as_ref().and_then(|v| find_undef_expr(v, declared))
                }
                Stmt::If { cond, then_body, else_body } => find_undef_expr(cond, declared)
                    .or_else(|| find_undef_stmts(then_body, declared))
                    .or_else(|| find_undef_stmts(else_body, declared)),
                Stmt::While { cond, body } => find_undef_expr(cond, declared)
                    .or_else(|| find_undef_stmts(body, declared)),
                Stmt::For { start, end, body, .. } => find_undef_expr(start, declared)
                    .or_else(|| find_undef_expr(end, declared))
                    .or_else(|| find_undef_stmts(body, declared)),
                Stmt::ForEach { iter, body, .. } => find_undef_expr(iter, declared)
                    .or_else(|| find_undef_stmts(body, declared)),
                Stmt::Loop { body } | Stmt::Spawn { body } => {
                    find_undef_stmts(body, declared)
                }
                Stmt::Expr(e) => find_undef_expr(e, declared),
                Stmt::Break | Stmt::Continue => None,
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }
    let main = prog.functions.iter().find(|f| f.name == "main")?;
    collect_locals(&main.body, &mut declared);
    find_undef_stmts(&main.body, &declared)
}

fn repl_eval(src: &str) -> Result<String, String> {
    let stem = unique_tmp_stem("ailc_rs_repl");
    let tmp_ail = stem.with_extension("ail");
    let tmp_c = stem.with_extension("c");
    let tmp_bin = stem.with_extension(if cfg!(windows) { "exe" } else { "out" });
    let cleanup = |extra: &[&Path]| {
        let _ = fs::remove_file(&tmp_ail);
        let _ = fs::remove_file(&tmp_c);
        let _ = fs::remove_file(&tmp_bin);
        for p in extra {
            let _ = fs::remove_file(p);
        }
    };
    fs::write(&tmp_ail, src).map_err(|e| e.to_string())?;
    let load_opts = ailc_hir::HirLoadOptions {
        search_paths: Vec::new(),
        stdlib_dir: None,
        repo_root: None,
    };
    let hir = match ailc_hir::load_and_lower(&tmp_ail, &load_opts) {
        Ok(h) => h,
        Err(ds) => {
            cleanup(&[]);
            return Err(ds
                .iter()
                .map(|d| format!("{} {}:{} {}", d.code, d.line, d.col, d.msg))
                .collect::<Vec<_>>()
                .join("; "));
        }
    };
    let mut diags = ailc_parser::check_symbols_and_arity(&hir.merged);
    diags.extend(ailc_typeck::check_program(&hir.merged).diags);
    diags.extend(ailc_borrow::check_borrows(&hir.merged));
    // The frontend does not yet reject undefined *variables* (only
    // undefined functions), which would surface as a raw C compiler error;
    // guard the REPL so `:reset` + stale name reports E0202 cleanly.
    if let Some(name) = repl_undefined_ident(&hir.merged) {
        cleanup(&[]);
        return Err(format!("E0202 undefined variable '{}'", name));
    }
    if !diags.is_empty() {
        cleanup(&[]);
        return Err(diags
            .iter()
            .map(|d| format!("{} {}:{} {}", d.code, d.line, d.col, d.msg))
            .collect::<Vec<_>>()
            .join("; "));
    }
    let cg_opts = ailc_codegen::CodegenOptions {
        release: false,
        source_file: "<repl>".to_string(),
        test_mode: false,
        bench_mode: false,
        target: ailc_codegen::Target::Native,
    };
    let c_code = ailc_codegen::emit_c(&hir.merged, &cg_opts).map_err(|e| {
        cleanup(&[]);
        e
    })?;
    let runtime_dir = find_runtime_dir(&tmp_ail).ok_or_else(|| {
        cleanup(&[]);
        "could not locate AIL runtime/src/ail_runtime.c".to_string()
    })?;
    fs::write(&tmp_c, &c_code).map_err(|e| e.to_string())?;
    if let Err(e) = compile_c_to_binary(&tmp_c, &tmp_bin, &runtime_dir, &CompileOpts::default()) {
        cleanup(&[]);
        return Err(e);
    }
    let output = Command::new(&tmp_bin).output();
    cleanup(&[]);
    match output {
        Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).to_string()),
        Ok(o) => Err({
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if err.is_empty() {
                format!("exit code {}", o.status.code().unwrap_or(1))
            } else {
                err
            }
        }),
        Err(e) => Err(e.to_string()),
    }
}

pub const AIL_VERSION: &str = "2.0.1";

const USAGE: &str = "Usage: ailc-rs <init|lock|publish|pkg|lex|parse|ast|hir|check|fix|emit-c|build|run|bench|test|fmt|lint|explain|index|context|query|refactor|verify|repl|doc|map|mcp|lsp|fuzz-gen|fuzz-batch> [options] [file]";

/// One-line usage for the subcommands a new user meets first; anything
/// else falls back to the top-level usage line. Printed for
/// `ailc-rs --help`, `ailc-rs help [cmd]`, and `ailc-rs <cmd> --help`
/// (which previously treated `--help` as a project/file path, and for
/// `mcp`/`lsp` silently started the stdio server).
fn print_help(cmd: Option<&str>) {
    let line = match cmd {
        Some("init") => "Usage: ailc-rs init <name> [--template cli|lib]",
        Some("lock") => "Usage: ailc-rs lock [project-dir]",
        Some("pkg") => "Usage: ailc-rs pkg <tree|audit> [--json] [project-dir]",
        Some("check") => "Usage: ailc-rs check [--compact-json] [--locked] [file|project-dir]",
        Some("fix") => "Usage: ailc-rs fix <file> [--all] [--json]",
        Some("build") => "Usage: ailc-rs build [--locked] [--release] [--target native|wasm32-wasi] [file|project-dir] [-o <output>]",
        Some("emit-c") => "Usage: ailc-rs emit-c [--release] [--target native|wasm32-wasi] [file|project-dir] [-o <output.c>]",
        Some("run") => "Usage: ailc-rs run [--locked] [file|project-dir] [-- <program-args>...]",
        Some("test") => "Usage: ailc-rs test [file|dir] [--json] [--repro <seed>]",
        Some("explain") => "Usage: ailc-rs explain <error-code> [--json]  (e.g. ailc-rs explain E0401)",
        Some("verify") => "Usage: ailc-rs verify [file|dir]",
        Some("mcp") => "Usage: ailc-rs mcp [--http [port]]  (stdio MCP server; --http serves 127.0.0.1 only)",
        Some("lsp") => "Usage: ailc-rs lsp  (stdio LSP 3.17 server)",
        _ => USAGE,
    };
    println!("{}", line);
    if cmd.is_none() {
        println!("Run 'ailc-rs <command> --help' for a command's usage; see docs/QUICKSTART.md to get started.");
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() >= 2 && (args[1] == "--version" || args[1] == "-V" || args[1] == "version") {
        println!("ailc-rs {}", AIL_VERSION);
        return;
    }
    if args.len() >= 2 && (args[1] == "--help" || args[1] == "-h" || args[1] == "help") {
        print_help(args.get(2).map(|a| a.as_str()));
        return;
    }
    if args.len() >= 3 && (args[2] == "--help" || args[2] == "-h") {
        print_help(Some(args[1].as_str()));
        return;
    }
    if args.len() >= 2 && args[1] == "mcp" {
        // `ailc-rs mcp` = stdio (primary); `ailc-rs mcp --http [port]` =
        // streamable HTTP on 127.0.0.1 (localhost only, no auth).
        if args.get(2).map(|a| a.as_str()) == Some("--http") {
            let port: u16 = args
                .get(3)
                .and_then(|a| a.parse().ok())
                .unwrap_or(8765);
            ailc_mcp::run_mcp_http(port);
        } else {
            ailc_mcp::run_mcp_stdio();
        }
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
    if args.len() >= 2 && args[1] == "fuzz-gen" {
        process::exit(run_fuzz_gen(&args));
    }
    if args.len() < 2 {
        eprintln!("{}", USAGE);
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
                println!("{}", ailc_pkg::format_pkg_error_json(&e, 1, "verify ail.toml and dependency paths; align conflicting constraints"));
                process::exit(1);
            }
        }
    }

    if opts.mode == "pkg" {
        let sub = opts.positionals.first().map(|s| s.as_str()).unwrap_or("");
        let proj_dir = opts
            .positionals
            .get(1)
            .map(PathBuf::from)
            .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        match sub {
            "tree" => match ailc_pkg::pkg_tree(&proj_dir) {
                Ok(tree) => {
                    if opts.json {
                        println!("{}", ailc_pkg::render_pkg_tree_json(&tree));
                    } else {
                        print!("{}", ailc_pkg::render_pkg_tree_text(&tree));
                    }
                    return;
                }
                Err(e) => {
                    println!("{}", ailc_pkg::format_pkg_error_json(&e, 1, "align the conflicting constraints, then re-run `ailc-rs lock`"));
                    process::exit(1);
                }
            },
            "audit" => {
                let findings = ailc_pkg::pkg_audit(&proj_dir);
                if opts.json {
                    println!("{}", ailc_pkg::render_pkg_audit_json(&findings));
                } else if findings.is_empty() {
                    println!("audit ok: ail.lock matches the resolved dependency graph");
                } else {
                    for f in &findings {
                        println!("{} {}: {}", f.code, f.package, f.message);
                    }
                }
                if findings.is_empty() {
                    return;
                }
                process::exit(1);
            }
            _ => {
                println!("{}", ailc_pkg::format_pkg_error_json(
                    &format!("unknown pkg subcommand '{}'", sub), 1,
                    "run: ailc-rs pkg <tree|audit> [--json] [project-dir]"));
                process::exit(1);
            }
        }
    }

    if opts.mode == "publish" {
        if !opts.dry_run {
            println!("{}", ailc_pkg::format_pkg_error_json("no central registry is hosted yet; publish is dry-run only", 1, "run: ailc-rs publish --dry-run [project-dir]"));
            process::exit(1);
        }
        let proj_dir = opts
            .path
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        match ailc_pkg::publish_dry_run(&proj_dir) {
            Ok(rep) => {
                let files_j: Vec<String> = rep.files.iter().map(|f| format!("\"{}\"", escape_json(f))).collect();
                println!(
                    "{{\"ok\":true,\"dry_run\":true,\"name\":\"{}\",\"version\":\"{}\",\"tarball\":\"{}\",\"sha256\":\"{}\",\"files\":[{}]}}",
                    escape_json(&rep.name),
                    escape_json(&rep.version),
                    escape_json(&rep.tarball.to_string_lossy()),
                    rep.sha256,
                    files_j.join(",")
                );
                return;
            }
            Err(e) => {
                println!("{}", ailc_pkg::format_pkg_error_json(&e, 1, "fix ail.toml and package files, then retry publish --dry-run"));
                process::exit(1);
            }
        }
    }

    // --target is only meaningful for build/emit-c; reject it elsewhere
    // instead of silently ignoring it.
    let _ = resolve_target(&opts);

    // Tool commands take a file-or-dir (or `-` for fmt stdin) and must not
    // go through workspace entry-file resolution.
    match opts.mode.as_str() {
        "test" => process::exit(cmd_test(&opts)),
        "bench" => process::exit(cmd_bench(&opts)),
        "fmt" => process::exit(cmd_fmt(&opts)),
        "lint" => process::exit(cmd_lint(&opts)),
        "explain" => process::exit(cmd_explain(&opts)),
        "index" => process::exit(cmd_index(&opts)),
        "context" => process::exit(cmd_context(&opts)),
        "query" => process::exit(cmd_query(&opts)),
        "refactor" => process::exit(cmd_refactor(&opts)),
        "verify" => process::exit(cmd_verify(&opts)),
        "repl" => process::exit(cmd_repl(&opts)),
        "doc" => process::exit(cmd_doc(&opts)),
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
            eprintln!("Usage: ailc-rs <init|lock|publish|pkg|lex|parse|ast|hir|check|fix|emit-c|build|run|bench|test|fmt|lint|explain|index|context|query|refactor|verify|repl|doc|map|mcp|lsp|fuzz-gen|fuzz-batch> [options] [file]");
            process::exit(2);
        }
    };

    let target = resolve_target(&opts);
    let load_opts = ailc_hir::HirLoadOptions {
        search_paths: opts.search_paths.clone(),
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
                target,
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
                target,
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
            if target == ailc_codegen::Target::Wasm32Wasi && (opts.shared || !opts.link_c.is_empty()) {
                eprintln!("error: --shared/--link-c are not supported with --target wasm32-wasi");
                process::exit(2);
            }
            let out_bin = opts.out_path.map(PathBuf::from).unwrap_or_else(|| {
                let p = Path::new(&path);
                if target == ailc_codegen::Target::Wasm32Wasi {
                    p.with_extension("wasm")
                } else if opts.shared {
                    p.with_extension(if cfg!(windows) { "dll" } else if cfg!(target_os = "macos") { "dylib" } else { "so" })
                } else if cfg!(windows) { p.with_extension("exe") } else { p.with_extension("") }
            });
            let tmp_c = unique_tmp_stem("ailc_rs_build").with_extension("c");
            if let Err(e) = fs::write(&tmp_c, &c_code) {
                eprintln!("error writing temp C file: {}", e);
                process::exit(1);
            }
            let res = if target == ailc_codegen::Target::Wasm32Wasi {
                compile_wasi_wasm(&tmp_c, &out_bin, &runtime_dir, opts.release)
            } else {
                compile_c_to_binary(&tmp_c, &out_bin, &runtime_dir, &CompileOpts { release: opts.release, debug: opts.debug, shared: opts.shared, link_c: opts.link_c.clone() })
            };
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
            target: ailc_codegen::Target::Native,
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
            let comp = compile_c_to_binary(&tmp_c, &tmp_bin, &runtime_dir, &CompileOpts { release: opts.release, debug: opts.debug, shared: false, link_c: opts.link_c.clone() });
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
                    if opts.diag_json {
                        let src = fs::read_to_string(&path).ok();
                        let items: Vec<(&str, &ailc_parser::Diag, Option<&str>)> = diags
                            .iter()
                            .map(|d| (path.as_str(), d, src.as_deref()))
                            .collect();
                        println!("{}", ailc_tools::diagnostics_json_v1(&items, false));
                    } else {
                        println!("{}", format_diags_compact(&diags));
                    }
                    process::exit(1);
                }
                Ok(hir) => {
                    if opts.diag_json {
                        // Surface honesty warnings (W0602) in-band; ok stays
                        // true because warnings are not errors.
                        let warnings = ailc_parser::concurrency_warnings(&hir.merged);
                        let src = fs::read_to_string(&path).ok();
                        let items: Vec<(&str, &ailc_parser::Diag, Option<&str>)> = warnings
                            .iter()
                            .map(|d| (path.as_str(), d, src.as_deref()))
                            .collect();
                        println!("{}", ailc_tools::diagnostics_json_v1(&items, true));
                        return;
                    }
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
