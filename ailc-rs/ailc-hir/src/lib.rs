//! AIL v4.7.0 Native Rust HIR & Multi-File Module Loader (`ailc-hir`).
//! Zero external crate dependencies — compiles directly via `rustc` in `ailc-rs/build.sh`.
//!
//! Responsibilities:
//! - Canonical multi-file `use` import resolution (relative, `-I <dir>`, `stdlib/`, `frameworks/`).
//! - Canonical deduplication and circular import detection (`E0002`, exit code 1).
//! - Transitive SHA-256 fingerprint across root file + all transitively imported files.
//! - Canonical AST -> `HirProgram` lowering with prelude `Option<T>` / `Result<T, E>` (non-shadowing).
//! - Cross-module merged `ProgramSummary` for Stage 4 symbol/arity/type checking with zero false `E0202`.

extern crate ailc_lexer;
extern crate ailc_parser;

use ailc_parser::{Diag, EnumDecl, EnumVariant, GenericParam, ProgramSummary};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Lexer/parser errors are strings prefixed with their diagnostic code
/// (`"E0002: ... at L:C"`). Preserve that code (so e.g. an unknown
/// `@derive` stays E0101, not generic E0002) and attach the catalogued
/// fix hint for it; `fallback` applies when there is no known prefix.
fn frontend_diag(msg: String, fallback: &'static str) -> Diag {
    let (code, fix): (&'static str, &'static str) = match msg.get(..6) {
        Some("E0001:") => ("E0001", "close the string/comment/char literal or remove the invalid character at the reported span; see `ailc-rs explain E0001`"),
        Some("E0101:") => ("E0101", "use only @derive(Debug, Clone, Eq, Serialize); see `ailc-rs explain E0101`"),
        Some("E0002:") => ("E0002", "fix the token/attribute at the reported span; see `ailc-rs explain E0002`"),
        _ if fallback == "E0001" => ("E0001", "close the string/comment/char literal or remove the invalid character at the reported span; see `ailc-rs explain E0001`"),
        _ => ("E0002", "fix the token/attribute at the reported span; see `ailc-rs explain E0002`"),
    };
    Diag { code, line: 1, col: 1, msg, fix: fix.to_string() }
}

#[derive(Debug, Clone)]
pub struct HirLoadOptions {
    pub search_paths: Vec<PathBuf>,
    pub stdlib_dir: Option<PathBuf>,
    pub repo_root: Option<PathBuf>,
}

impl Default for HirLoadOptions {
    fn default() -> Self {
        Self {
            search_paths: Vec::new(),
            stdlib_dir: None,
            repo_root: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HirModuleInfo {
    pub path: String,
    pub size_bytes: usize,
    pub imports: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct HirFn {
    pub name: String,
    pub module: String,
    pub is_pub: bool,
    pub is_extern: bool,
    pub is_diff: bool,
    pub params: Vec<(String, String)>,
    pub return_type: String,
}

#[derive(Debug, Clone)]
pub struct HirStruct {
    pub name: String,
    pub module: String,
    pub is_pub: bool,
    pub fields: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct HirEnum {
    pub name: String,
    pub module: String,
    pub is_pub: bool,
    pub is_prelude: bool,
    pub variants: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Clone)]
pub struct HirTrait {
    pub name: String,
    pub module: String,
    pub is_pub: bool,
    pub methods: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct HirConst {
    pub name: String,
    pub module: String,
    pub is_pub: bool,
    pub ty: String,
}

#[derive(Debug, Clone)]
pub struct HirProgram {
    pub modules: Vec<HirModuleInfo>,
    pub imports: Vec<String>,
    pub functions: Vec<HirFn>,
    pub structs: Vec<HirStruct>,
    pub enums: Vec<HirEnum>,
    pub traits: Vec<HirTrait>,
    pub consts: Vec<HirConst>,
    pub fingerprint: String,
    pub merged: ProgramSummary,
}

// ── Pure-Rust Zero-Dep SHA-256 ──────────────────────────────────────────

pub struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bits: u64,
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_bits: 0,
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
            0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
            0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
            0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
            0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
            0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
            0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
        ];
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    pub fn update(&mut self, data: &[u8]) {
        self.total_bits = self.total_bits.wrapping_add((data.len() as u64) * 8);
        let mut idx = 0;
        while idx < data.len() {
            let take = (64 - self.buf_len).min(data.len() - idx);
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[idx..idx + take]);
            self.buf_len += take;
            idx += take;
            if self.buf_len == 64 {
                let blk = self.buf;
                self.compress(&blk);
                self.buf_len = 0;
            }
        }
    }

    pub fn finish_hex(mut self) -> String {
        let bits = self.total_bits;
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let blk = self.buf;
            self.compress(&blk);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bits.to_be_bytes());
        let blk = self.buf;
        self.compress(&blk);
        let mut out = String::with_capacity(64);
        for word in &self.state {
            out.push_str(&format!("{:08x}", word));
        }
        out
    }
}

// ── Repo / Stdlib Auto-Discovery ────────────────────────────────────────

fn find_repo_root(start: &Path) -> Option<PathBuf> {
    if let Ok(home) = std::env::var("AIL_HOME") {
        let p = PathBuf::from(home);
        if p.join("stdlib").is_dir() {
            return Some(p);
        }
    }
    let mut cur = if start.is_file() {
        start.parent()?.to_path_buf()
    } else {
        start.to_path_buf()
    };
    for _ in 0..8 {
        if cur.join("stdlib").is_dir() && cur.join("ailc-rs").is_dir() {
            return Some(cur);
        }
        if !cur.pop() {
            break;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            for rel in ["../share/ail", "share/ail"] {
                let cand = bin_dir.join(rel);
                if cand.join("stdlib").is_dir() {
                    return Some(cand);
                }
            }
        }
        let mut ecur = exe;
        for _ in 0..6 {
            if ecur.join("stdlib").is_dir() && ecur.join("ailc-rs").is_dir() {
                return Some(ecur);
            }
            if !ecur.pop() {
                break;
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let cand = PathBuf::from(home).join(".local/share/ail");
        if cand.join("stdlib").is_dir() {
            return Some(cand);
        }
    }
    None
}

fn canonical_str(p: &Path) -> String {
    fs::canonicalize(p)
        .unwrap_or_else(|_| p.to_path_buf())
        .to_string_lossy()
        .to_string()
}

fn resolve_use_candidate(
    use_path: &[String],
    cur_dir: &Path,
    opts: &HirLoadOptions,
    repo_root: Option<&Path>,
) -> Option<PathBuf> {
    if use_path.is_empty() {
        return None;
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    let stdlib_dir = opts
        .stdlib_dir
        .clone()
        .or_else(|| repo_root.map(|r| r.join("stdlib")));

    if use_path[0] == "std" && use_path.len() >= 2 {
        if let Some(ref sd) = stdlib_dir {
            let mut rel = PathBuf::new();
            for seg in &use_path[1..] {
                rel.push(seg);
            }
            rel.set_extension("ail");
            candidates.push(sd.join(&rel));
            candidates.push(sd.join(format!("{}.ail", use_path[1])));
        }
    }
    if use_path[0] == "frameworks" && use_path.len() >= 2 {
        if let Some(rr) = repo_root {
            candidates.push(rr.join("frameworks").join(&use_path[1]).join("src").join("lib.ail"));
            candidates.push(rr.join("frameworks").join(&use_path[1]).join("src").join("main.ail"));
        }
    }

    let mut dirs: Vec<PathBuf> = vec![cur_dir.to_path_buf()];
    dirs.extend(opts.search_paths.iter().cloned());
    if let Some(rr) = repo_root {
        dirs.push(rr.to_path_buf());
    }

    for sp in &dirs {
        let mut p = sp.clone();
        for seg in use_path {
            p.push(seg);
        }
        let mut with_ext = p.clone();
        with_ext.set_extension("ail");
        candidates.push(with_ext);
        candidates.push(sp.join(format!("{}.ail", use_path[use_path.len() - 1])));
        candidates.push(p.join("lib.ail"));
        candidates.push(sp.join(&use_path[0]).join("src").join("lib.ail"));
        candidates.push(sp.join(&use_path[0]).join("src").join("main.ail"));
    }

    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    None
}

struct Loader {
    opts: HirLoadOptions,
    repo_root: Option<PathBuf>,
    visiting: Vec<String>,
    loaded_order: Vec<String>,
    loaded_set: HashSet<String>,
    parsed: HashMap<String, (ProgramSummary, Vec<u8>, Vec<String>)>,
}

impl Loader {
    fn load_file(&mut self, path: &Path) -> Result<String, Vec<Diag>> {
        let canon = canonical_str(path);
        if let Some(pos) = self.visiting.iter().position(|p| p == &canon) {
            let mut chain: Vec<String> = self.visiting[pos..]
                .iter()
                .map(|p| Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or(p).to_string())
                .collect();
            let cur_name = Path::new(&canon)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&canon)
                .to_string();
            chain.push(cur_name);
            return Err(vec![Diag {
                code: "E0002",
                line: 1,
                col: 1,
                msg: format!("Circular import detected: {}", chain.join(" -> ")),
                fix: "Break the import cycle between modules".to_string(),
            }]);
        }
        if self.loaded_set.contains(&canon) {
            return Ok(canon);
        }

        let bytes = fs::read(path).map_err(|e| {
            vec![Diag {
                code: "E0002",
                line: 1,
                col: 1,
                msg: format!("Cannot read '{}': {}", path.display(), e),
                fix: "Check file path or -I search path".to_string(),
            }]
        })?;
        let source = String::from_utf8_lossy(&bytes).to_string();
        let tokens = ailc_lexer::tokenize(&source)
            .map_err(|e| vec![frontend_diag(e, "E0001")])?;
        let prog = ailc_parser::parse(&tokens)
            .map_err(|e| vec![frontend_diag(e, "E0002")])?;

        self.visiting.push(canon.clone());
        let cur_dir = Path::new(&canon).parent().unwrap_or_else(|| Path::new("."));
        let mut direct_imports: Vec<String> = Vec::new();
        for u in &prog.uses {
            if let Some(target) = resolve_use_candidate(&u.path, cur_dir, &self.opts, self.repo_root.as_deref()) {
                let target_canon = self.load_file(&target)?;
                if !direct_imports.contains(&target_canon) {
                    direct_imports.push(target_canon);
                }
            }
        }
        self.visiting.pop();

        self.loaded_set.insert(canon.clone());
        self.loaded_order.push(canon.clone());
        self.parsed.insert(canon.clone(), (prog, bytes, direct_imports));
        Ok(canon)
    }
}

pub fn load_and_lower(entry_path: &Path, opts: &HirLoadOptions) -> Result<HirProgram, Vec<Diag>> {
    let repo_root = opts.repo_root.clone().or_else(|| find_repo_root(entry_path));
    let mut loader = Loader {
        opts: opts.clone(),
        repo_root,
        visiting: Vec::new(),
        loaded_order: Vec::new(),
        loaded_set: HashSet::new(),
        parsed: HashMap::new(),
    };
    let root_canon = loader.load_file(entry_path)?;

    // Compute transitive SHA-256 fingerprint over sorted (canonical_path, size, bytes)
    let mut fp_paths: Vec<String> = loader.loaded_order.clone();
    fp_paths.sort();
    let mut hasher = Sha256::new();
    for p in &fp_paths {
        if let Some((_, bytes, _)) = loader.parsed.get(p) {
            hasher.update(p.as_bytes());
            hasher.update(b"\0");
            hasher.update(&(bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
            hasher.update(b"\n");
        }
    }
    let fingerprint = hasher.finish_hex();

    // Build HIR + merged ProgramSummary (root first, then imported modules deduplicated)
    let (root_prog, root_bytes, root_direct) = loader.parsed.get(&root_canon).unwrap().clone();
    let mut modules: Vec<HirModuleInfo> = Vec::new();
    let mut imports: Vec<String> = Vec::new();
    let mut functions: Vec<HirFn> = Vec::new();
    let mut structs: Vec<HirStruct> = Vec::new();
    let mut enums: Vec<HirEnum> = Vec::new();
    let mut traits: Vec<HirTrait> = Vec::new();
    let mut consts: Vec<HirConst> = Vec::new();

    let mut merged = ProgramSummary {
        uses: root_prog.uses.clone(),
        structs: Vec::new(),
        enums: Vec::new(),
        traits: Vec::new(),
        consts: Vec::new(),
        impls: Vec::new(),
        functions: Vec::new(),
        extern_fns: Vec::new(),
        token_count: root_prog.token_count,
        stmt_count: root_prog.stmt_count,
        expr_count: root_prog.expr_count,
    };

    let mut seen_fn: HashSet<String> = HashSet::new();
    let mut seen_extern: HashSet<String> = HashSet::new();
    let mut seen_struct: HashSet<String> = HashSet::new();
    let mut seen_enum: HashSet<String> = HashSet::new();
    let mut seen_trait: HashSet<String> = HashSet::new();
    let mut seen_const: HashSet<String> = HashSet::new();

    let mut merge_module = |mod_path: &str, prog: &ProgramSummary, is_root: bool| {
        for s in &prog.structs {
            if seen_struct.insert(s.name.clone()) {
                merged.structs.push(s.clone());
                structs.push(HirStruct {
                    name: s.name.clone(),
                    module: mod_path.to_string(),
                    is_pub: s.is_pub,
                    fields: s.fields.clone(),
                });
            }
        }
        for e in &prog.enums {
            if seen_enum.insert(e.name.clone()) {
                merged.enums.push(e.clone());
                enums.push(HirEnum {
                    name: e.name.clone(),
                    module: mod_path.to_string(),
                    is_pub: e.is_pub,
                    is_prelude: false,
                    variants: e
                        .variants
                        .iter()
                        .map(|v| (v.name.clone(), v.payload_types.clone()))
                        .collect(),
                });
            }
        }
        for t in &prog.traits {
            if seen_trait.insert(t.name.clone()) {
                merged.traits.push(t.clone());
                traits.push(HirTrait {
                    name: t.name.clone(),
                    module: mod_path.to_string(),
                    is_pub: t.is_pub,
                    methods: t.method_names.clone(),
                });
            }
        }
        for c in &prog.consts {
            if seen_const.insert(c.name.clone()) {
                merged.consts.push(c.clone());
                consts.push(HirConst {
                    name: c.name.clone(),
                    module: mod_path.to_string(),
                    is_pub: c.is_pub,
                    ty: c.ty.clone(),
                });
            }
        }
        for imp in &prog.impls {
            merged.impls.push(imp.clone());
        }
        for ex in &prog.extern_fns {
            if seen_extern.insert(ex.name.clone()) {
                merged.extern_fns.push(ex.clone());
                functions.push(HirFn {
                    name: ex.name.clone(),
                    module: mod_path.to_string(),
                    is_pub: ex.is_pub,
                    is_extern: true,
                    is_diff: false,
                    params: ex.param_types.clone(),
                    return_type: ex.return_type.clone(),
                });
            }
        }
        for f in &prog.functions {
            if !is_root && f.name == "main" {
                continue;
            }
            let newly_seen = seen_fn.insert(f.name.clone());
            if is_root || newly_seen {
                merged.functions.push(f.clone());
            }
            if newly_seen {
                functions.push(HirFn {
                    name: f.name.clone(),
                    module: mod_path.to_string(),
                    is_pub: f.is_pub,
                    is_extern: false,
                    is_diff: f.is_diff,
                    params: f.param_types.clone(),
                    return_type: f.return_type.clone(),
                });
            }
        }
    };

    modules.push(HirModuleInfo {
        path: root_canon.clone(),
        size_bytes: root_bytes.len(),
        imports: root_direct,
    });
    merge_module(&root_canon, &root_prog, true);

    for p in &loader.loaded_order {
        if p == &root_canon {
            continue;
        }
        imports.push(p.clone());
        if let Some((prog, bytes, direct)) = loader.parsed.get(p) {
            modules.push(HirModuleInfo {
                path: p.clone(),
                size_bytes: bytes.len(),
                imports: direct.clone(),
            });
            merge_module(p, prog, false);
        }
    }

    // Inject prelude Option<T> and Result<T, E> when not shadowed
    if !seen_enum.contains("Option") {
        let opt_decl = EnumDecl {
            name: "Option".to_string(),
            is_pub: true,
            type_params: vec![GenericParam { name: "T".to_string(), bounds: Vec::new() }],
            variants: vec![
                EnumVariant { name: "Some".to_string(), payload_types: vec!["T".to_string()], value: None },
                EnumVariant { name: "None".to_string(), payload_types: vec![], value: None },
            ],
        };
        merged.enums.push(opt_decl);
        enums.push(HirEnum {
            name: "Option".to_string(),
            module: "<prelude>".to_string(),
            is_pub: true,
            is_prelude: true,
            variants: vec![
                ("Some".to_string(), vec!["T".to_string()]),
                ("None".to_string(), vec![]),
            ],
        });
    }
    if !seen_enum.contains("Result") {
        let res_decl = EnumDecl {
            name: "Result".to_string(),
            is_pub: true,
            type_params: vec![
                GenericParam { name: "T".to_string(), bounds: Vec::new() },
                GenericParam { name: "E".to_string(), bounds: Vec::new() },
            ],
            variants: vec![
                EnumVariant { name: "Ok".to_string(), payload_types: vec!["T".to_string()], value: None },
                EnumVariant { name: "Err".to_string(), payload_types: vec!["E".to_string()], value: None },
            ],
        };
        merged.enums.push(res_decl);
        enums.push(HirEnum {
            name: "Result".to_string(),
            module: "<prelude>".to_string(),
            is_pub: true,
            is_prelude: true,
            variants: vec![
                ("Ok".to_string(), vec!["T".to_string()]),
                ("Err".to_string(), vec!["E".to_string()]),
            ],
        });
    }

    // Cross-module visibility (E0202): root code may not call a private
    // fn of an imported module. Private fns stay merged (their own module
    // calls them); only direct root references are rejected.
    {
        let root_fn_names: HashSet<&str> = root_prog.functions.iter().map(|f| f.name.as_str()).collect();
        let mut private_imported: HashSet<String> = HashSet::new();
        for p in &loader.loaded_order {
            if p == &root_canon {
                continue;
            }
            if let Some((prog, _, _)) = loader.parsed.get(p) {
                for f in &prog.functions {
                    if !f.is_pub && f.name != "main" && !root_fn_names.contains(f.name.as_str()) {
                        private_imported.insert(f.name.clone());
                    }
                }
            }
        }
        if !private_imported.is_empty() {
            let mut called = HashSet::new();
            for f in &root_prog.functions {
                collect_stmts_idents(&f.body, &mut called);
            }
            for imp in &root_prog.impls {
                for m in &imp.methods {
                    collect_stmts_idents(&m.body, &mut called);
                }
            }
            for c in &root_prog.consts {
                collect_expr_idents(&c.value, &mut called);
            }
            let mut bad: Vec<&String> = private_imported.intersection(&called).collect();
            bad.sort();
            if let Some(name) = bad.first() {
                return Err(vec![Diag {
                    code: "E0202",
                    line: 1,
                    col: 1,
                    msg: format!("fn {} is private to its module", name),
                    fix: "mark it pub or call a pub wrapper".to_string(),
                }]);
            }
        }
    }

    Ok(HirProgram {
        modules,
        imports,
        functions,
        structs,
        enums,
        traits,
        consts,
        fingerprint,
        merged,
    })
}

fn esc_json(s: &str) -> String {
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

impl HirProgram {
    pub fn to_hir_json(&self, elapsed_ms: f64) -> String {
        let mods_j: Vec<String> = self
            .modules
            .iter()
            .map(|m| {
                let imps: Vec<String> = m.imports.iter().map(|i| format!("\"{}\"", esc_json(i))).collect();
                format!(
                    "{{\"path\":\"{}\",\"bytes\":{},\"imports\":[{}]}}",
                    esc_json(&m.path),
                    m.size_bytes,
                    imps.join(",")
                )
            })
            .collect();
        let imps_j: Vec<String> = self.imports.iter().map(|i| format!("\"{}\"", esc_json(i))).collect();
        let fns_j: Vec<String> = self
            .functions
            .iter()
            .map(|f| {
                let ps: Vec<String> = f
                    .params
                    .iter()
                    .map(|(n, t)| format!("\"{}:{}\"", esc_json(n), esc_json(t)))
                    .collect();
                format!(
                    "{{\"name\":\"{}\",\"ret\":\"{}\",\"params\":[{}],\"extern\":{},\"diff\":{}}}",
                    esc_json(&f.name),
                    esc_json(&f.return_type),
                    ps.join(","),
                    f.is_extern,
                    f.is_diff
                )
            })
            .collect();
        let sts_j: Vec<String> = self
            .structs
            .iter()
            .map(|s| {
                let fs: Vec<String> = s
                    .fields
                    .iter()
                    .map(|(n, t)| format!("\"{}:{}\"", esc_json(n), esc_json(t)))
                    .collect();
                format!("{{\"name\":\"{}\",\"fields\":[{}]}}", esc_json(&s.name), fs.join(","))
            })
            .collect();
        let ens_j: Vec<String> = self
            .enums
            .iter()
            .map(|e| {
                let vs: Vec<String> = e.variants.iter().map(|(v, _)| format!("\"{}\"", esc_json(v))).collect();
                format!(
                    "{{\"name\":\"{}\",\"prelude\":{},\"variants\":[{}]}}",
                    esc_json(&e.name),
                    e.is_prelude,
                    vs.join(",")
                )
            })
            .collect();
        let trs_j: Vec<String> = self
            .traits
            .iter()
            .map(|t| format!("\"{}\"", esc_json(&t.name)))
            .collect();
        let cs_j: Vec<String> = self
            .consts
            .iter()
            .map(|c| format!("{{\"name\":\"{}\",\"ty\":\"{}\"}}", esc_json(&c.name), esc_json(&c.ty)))
            .collect();
        format!(
            "{{\"ok\":true,\"modules\":[{}],\"imports\":[{}],\"functions\":[{}],\"structs\":[{}],\"enums\":[{}],\"traits\":[{}],\"consts\":[{}],\"fingerprint\":\"{}\",\"ms\":{:.4}}}",
            mods_j.join(","),
            imps_j.join(","),
            fns_j.join(","),
            sts_j.join(","),
            ens_j.join(","),
            trs_j.join(","),
            cs_j.join(","),
            self.fingerprint,
            elapsed_ms
        )
    }
}

fn collect_stmts_idents(stmts: &[ailc_parser::Stmt], out: &mut HashSet<String>) {
    use ailc_parser::Stmt;
    for st in stmts {
        match st {
            Stmt::Let { value, .. } => collect_expr_idents(value, out),
            Stmt::Assign { target_expr, value, .. } => {
                collect_expr_idents(target_expr, out);
                collect_expr_idents(value, out);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    collect_expr_idents(v, out);
                }
            }
            Stmt::If { cond, then_body, else_body } => {
                collect_expr_idents(cond, out);
                collect_stmts_idents(then_body, out);
                collect_stmts_idents(else_body, out);
            }
            Stmt::While { cond, body } => {
                collect_expr_idents(cond, out);
                collect_stmts_idents(body, out);
            }
            Stmt::For { start, end, body, .. } => {
                collect_expr_idents(start, out);
                collect_expr_idents(end, out);
                collect_stmts_idents(body, out);
            }
            Stmt::ForEach { iter, body, .. } => {
                collect_expr_idents(iter, out);
                collect_stmts_idents(body, out);
            }
            Stmt::Loop { body } | Stmt::Spawn { body } => collect_stmts_idents(body, out),
            Stmt::Expr(e) => collect_expr_idents(e, out),
            Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn collect_expr_idents(e: &ailc_parser::Expr, out: &mut HashSet<String>) {
    use ailc_parser::Expr;
    match e {
        Expr::Ident(n) => {
            out.insert(n.clone());
        }
        Expr::Binary { left, right, .. } => {
            collect_expr_idents(left, out);
            collect_expr_idents(right, out);
        }
        Expr::Unary { operand, .. } => collect_expr_idents(operand, out),
        Expr::Call { callee, args, .. } => {
            collect_expr_idents(callee, out);
            for a in args {
                collect_expr_idents(a, out);
            }
        }
        Expr::MethodCall { receiver, args, .. } => {
            collect_expr_idents(receiver, out);
            for a in args {
                collect_expr_idents(a, out);
            }
        }
        Expr::Field { object, .. } => collect_expr_idents(object, out),
        Expr::Index { object, index } => {
            collect_expr_idents(object, out);
            collect_expr_idents(index, out);
        }
        Expr::StructLit { fields, .. } => {
            for (_, v) in fields {
                collect_expr_idents(v, out);
            }
        }
        Expr::ArrayLit(els) | Expr::TupleLit(els) => {
            for el in els {
                collect_expr_idents(el, out);
            }
        }
        Expr::Closure { body, .. } => collect_stmts_idents(body, out),
        Expr::Match { scrutinee, arm_bodies, .. } => {
            collect_expr_idents(scrutinee, out);
            for b in arm_bodies {
                collect_stmts_idents(b, out);
            }
        }
        Expr::IfExpr { cond, then_e, else_e } => {
            collect_expr_idents(cond, out);
            collect_expr_idents(then_e, out);
            collect_expr_idents(else_e, out);
        }
        Expr::Try(inner) => collect_expr_idents(inner, out),
        Expr::Cast { expr, .. } => collect_expr_idents(expr, out),
        Expr::Launch { cfg_args, args, .. } => {
            for a in cfg_args.iter().chain(args.iter()) {
                collect_expr_idents(a, out);
            }
        }
        _ => {}
    }
}
