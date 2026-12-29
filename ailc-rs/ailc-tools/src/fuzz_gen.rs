//! Deterministic mutation & structure-aware fuzz case generator
//! (`ailc-rs fuzz-gen`), ported from `tools/fuzz_ailc_rs.py` so CI fuzzing
//! no longer needs Python. Zero external crates.
//!
//! The generator emits the exact record format `ailc-rs fuzz-batch`
//! consumes on stdin: a little-endian `u32` payload length followed by the
//! payload bytes, repeated. Keeping generation a separate command (rather
//! than generating inside `fuzz-batch`) leaves the batch protocol untouched
//! and makes a corpus independently reproducible/inspectable:
//!
//! ```text
//! ailc-rs fuzz-gen --seed 4180 --count 15000 | ailc-rs fuzz-batch
//! ```
//!
//! Determinism: a splitmix64 PRNG seeded from `--seed` drives every choice;
//! the same seed over the same seed corpus yields a byte-identical stream.
//! The seed corpus mirrors the Python driver (`examples/*.ail`,
//! `apps/*/src/*.ail`, `stdlib/*.ail` under the repo root, sorted); when no
//! checkout is found, a small embedded corpus is used instead.
//!
//! Case mix mirrors the Python campaign's two `fuzz-batch` stages: hostile
//! lex/parse inputs and mutated corpus programs in their original 40:45
//! proportion (interleaved, after the fixed boundary cases, so even a tiny
//! `--count` exercises both). The Python driver's other stages (`fix` on
//! files, MCP/LSP JSON-RPC framing, C11 JSON under ASan) do not fit the
//! `fuzz-batch` record protocol and are not generated here.

use std::fs;
use std::path::{Path, PathBuf};

/// Keywords sampled by token-soup / token-substitution mutations
/// (verbatim from `tools/fuzz_ailc_rs.py`).
const FUZZ_KEYWORDS: &[&str] = &[
    "fn", "let", "mut", "struct", "enum", "trait", "impl", "use", "pub",
    "return", "if", "else", "while", "for", "in", "loop", "match", "break",
    "continue", "true", "false", "async", "await", "spawn", "as", "const",
    "i64", "f64", "bool", "str", "VecI64", "MapI64", "Tensor", "Option",
    "Result",
];

/// Operators sampled by token-soup / token-substitution mutations
/// (verbatim from `tools/fuzz_ailc_rs.py`).
const FUZZ_OPS: &[&str] = &[
    "(", ")", "{", "}", "[", "]", "<", ">", ";", ":", "::", ",", ".", "..",
    "..=", "->", "=>", "+", "-", "*", "/", "%", "=", "==", "!=", "<=", ">=",
    "&&", "||", "!", "&", "&mut", "?", "@", "<<<", ">>>", "|", "^", "~",
];

/// Embedded fallback seed corpus, used only when no repo checkout with
/// `examples/`/`apps/`/`stdlib/` sources is found. Small but feature-wide
/// (structs, enums, match, f-strings, borrows, loops) so every mutation
/// class still has material to work on.
const EMBEDDED_CORPUS: &[&str] = &[
    "fn main() -> i64 { return 0; }\n",
    "struct Point { x: i64, y: i64 }\nfn main() -> i64 {\n    let p = Point { x: 3, y: 4 };\n    let s = f\"({p.x}, {p.y})\";\n    println(s);\n    return p.x + p.y;\n}\n",
    "enum Shape { Circle, Square }\nfn area(s: Shape) -> i64 {\n    return match s { Shape::Circle => 3, Shape::Square => 4 };\n}\nfn main() -> i64 { return area(Shape::Square); }\n",
    "fn main() -> i64 {\n    let mut total = 0;\n    for i in 0..10 {\n        if i % 2 == 0 { total = total + i; } else { continue; }\n    }\n    let r = &total;\n    while total > 100 { total = total - 1; }\n    return total;\n}\n",
];

/// splitmix64: tiny, fast, fully deterministic PRNG (no external crates).
/// Period 2^64; seed 0 is valid (the increment decorrelates it).
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        SplitMix64 { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform-ish value in `0..n` (Lemire multiply-shift; `n` must be > 0).
    fn below(&mut self, n: u64) -> u64 {
        debug_assert!(n > 0);
        ((self.next_u64() as u128 * n as u128) >> 64) as u64
    }

    /// Value in `lo..=hi` (inclusive, like Python `randint`).
    fn randint(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }

    fn choice<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

/// The fixed boundary/depth-cap cases that head the Python hostile stage,
/// byte-for-byte.
fn fixed_hostile_cases() -> Vec<Vec<u8>> {
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0, 0, 0],
        b"\xef\xbb\xbffn main() -> i64 { return 0; }\n".to_vec(),
        b"\xff\xfe\xfd\x80\x81fn main() {}".to_vec(),
        "fn main() -> i64 { let x = +\u{1F680}; return 0; }\n"
            .as_bytes()
            .to_vec(),
        "fn main() -> i64 { let s = \"\u{1F680}\u{20AC}\"; return 0; }\n"
            .as_bytes()
            .to_vec(),
        format!(
            "fn main() -> i64 {{ return {}1{}; }}\n",
            "(".repeat(160),
            ")".repeat(160)
        )
        .into_bytes(),
        format!(
            "fn main() -> i64 {{ {}return 1; {}return 0; }}\n",
            "if true { ".repeat(150),
            "} ".repeat(150)
        )
        .into_bytes(),
        format!("fn main() -> i64 {{ return {}1; }}\n", "-".repeat(160)).into_bytes(),
        format!(
            "fn main() -> i64 {{ let s = f\"{{{}1{}}}\"; return 0; }}\n",
            "f\\\"{".repeat(20),
            "}\\\"".repeat(20)
        )
        .into_bytes(),
        format!("fn main() -> i64 {{ let x = {}; return x; }}\n", "9".repeat(500))
            .into_bytes(),
        format!("fn main() -> i64 {{ let x = 0x{}; return x; }}\n", "F".repeat(400))
            .into_bytes(),
        b"fn main() -> f64 { let x = 1e9999999999; return x; }\n".to_vec(),
        b"fn main() { let s = \"unterminated string\n".to_vec(),
        b"fn main() { let s = f\"unterminated {x + 1\n".to_vec(),
        b"fn main() { /* unterminated block comment\n".to_vec(),
        b"fn main() { let x = 1;\x00 let y = 2; }\n".to_vec(),
        format!("fn f(x: {}i64{}) {{}}\n", "fn(".repeat(150), ")".repeat(150))
            .into_bytes(),
    ];
    debug_assert_eq!(cases.len(), 18);
    cases
}

/// One random hostile lex/parse case; `kind` selects among the Python
/// generator's 8 classes.
fn hostile_case(rng: &mut SplitMix64) -> Vec<u8> {
    match rng.below(8) {
        0 => {
            // Random token soup.
            let n = rng.randint(1, 35);
            let mut toks: Vec<String> = Vec::new();
            for _ in 0..n {
                match rng.below(5) {
                    0 => toks.push(rng.choice(FUZZ_KEYWORDS).to_string()),
                    1 => toks.push(rng.choice(FUZZ_OPS).to_string()),
                    2 => toks.push(rng.below(1_000_000_000_000_000_001).to_string()),
                    3 => toks.push(format!("\"s{}\"", rng.below(100))),
                    _ => {
                        let inner = rng.choice(&["x", "1+2", "a.b()", ""]);
                        toks.push(format!("f\"v={{{}}}\"", inner))
                    }
                }
            }
            toks.join(" ").into_bytes()
        }
        1 => {
            // Deep random nesting.
            let d = rng.randint(5, 160) as usize;
            let (op, cl) = *rng.choice(&[("(", ")"), ("{", "}"), ("[", "]"), ("if true {", "}")]);
            format!("fn main() {{ {} 1 {} }}", op.repeat(d), cl.repeat(d)).into_bytes()
        }
        2 => {
            // Hostile f-strings.
            let d = rng.randint(1, 22) as usize;
            let closes = rng.randint(0, (d + 2) as u64) as usize;
            format!(
                "fn main() {{ let s = f\"{}x{}\"; }}",
                "{".repeat(d),
                "}".repeat(closes)
            )
            .into_bytes()
        }
        3 => {
            // Malformed UTF-8 / control / NUL bytes.
            let n = rng.randint(1, 64) as usize;
            (0..n).map(|_| rng.below(256) as u8).collect()
        }
        4 => {
            // Huge/malformed numeric literals.
            let pref = rng.choice(&["", "0x", "0X", "-", "0.", "1e", "1e+", "1e-"]);
            let charset: Vec<char> = "0123456789_abcdefg.".chars().collect();
            let n = rng.randint(1, 80) as usize;
            let digits: String = (0..n).map(|_| *rng.choice(&charset)).collect();
            format!("fn main() {{ let n = {}{}; }}", pref, digits).into_bytes()
        }
        5 => {
            // Multi-byte UTF-8 / control chars mixed with operators.
            let u = rng.choice(&[
                "\u{20AC}", "\u{1F680}", "\u{3BB}", "\u{4E2D}", "\u{E9}", "\u{0}",
                "\u{7}", "\u{1B}",
            ]);
            let op = rng.choice(FUZZ_OPS);
            format!("fn main() {{ let x = {}{}{}; }}", op, u, op).into_bytes()
        }
        6 => {
            // Unterminated strings / comments / escapes.
            let frag = rng.choice(&[
                "\"abc\\",
                "f\"{a",
                "/* * / *",
                "/// doc\nfn ",
                "\"\\0\\n\\x\\\"",
                "f\"{{{{{{",
            ]);
            format!("fn main() {{ {}", frag).into_bytes()
        }
        _ => {
            // Synthetic mini-program with random types/values.
            let a = rng.choice(&["i64", "f64", "str", "bool", "VecI64", "UnknownT"]);
            let b = rng.choice(&["1", "\"hi\"", "true", "3.14", "x", "(1, 2)", "[1, 2]"]);
            format!(
                "struct S {{ a: {} }}\nfn main() -> {} {{ let mut x: {} = {}; return x; }}\n",
                a, a, a, b
            )
            .into_bytes()
        }
    }
}

/// One mutated corpus program; mode selects among the Python mutator's 6
/// classes.
fn mutate_program(rng: &mut SplitMix64, src: &str) -> Vec<u8> {
    let lines: Vec<&str> = src.lines().collect();
    if lines.is_empty() {
        return src.as_bytes().to_vec();
    }
    match rng.below(6) {
        0 => {
            // Delete / duplicate / swap lines (1-3 operations).
            let mut out: Vec<&str> = lines.clone();
            for _ in 0..rng.randint(1, 3) {
                if out.is_empty() {
                    break;
                }
                let op = rng.below(3);
                let idx = rng.below(out.len() as u64) as usize;
                match op {
                    0 => {
                        out.remove(idx);
                    }
                    1 => {
                        let line = out[idx];
                        out.insert(idx, line);
                    }
                    _ => {
                        let j = rng.below(out.len() as u64) as usize;
                        out.swap(idx, j);
                    }
                }
            }
            format!("{}\n", out.join("\n")).into_bytes()
        }
        1 => {
            // Token-level splice / substitution (1-4 tokens).
            let mut toks: Vec<String> =
                src.split_whitespace().map(|t| t.to_string()).collect();
            if toks.is_empty() {
                return src.as_bytes().to_vec();
            }
            let extras = ["\"mut\"", "f\"{x}\"", "0", "9999999999999999999"];
            for _ in 0..rng.randint(1, 4) {
                let i = rng.below(toks.len() as u64) as usize;
                let pool = rng.below((FUZZ_KEYWORDS.len() + FUZZ_OPS.len() + extras.len()) as u64)
                    as usize;
                toks[i] = if pool < FUZZ_KEYWORDS.len() {
                    FUZZ_KEYWORDS[pool].to_string()
                } else if pool < FUZZ_KEYWORDS.len() + FUZZ_OPS.len() {
                    FUZZ_OPS[pool - FUZZ_KEYWORDS.len()].to_string()
                } else {
                    extras[pool - FUZZ_KEYWORDS.len() - FUZZ_OPS.len()].to_string()
                };
            }
            format!("{}\n", toks.join(" ")).into_bytes()
        }
        2 => {
            // Truncate at a random character offset.
            let total = src.chars().count();
            let cut = rng.randint(0, total as u64) as usize;
            src.chars().take(cut).collect::<String>().into_bytes()
        }
        3 => {
            // Byte-level bitflips on the UTF-8 bytes (1-4 flips).
            let mut b = src.as_bytes().to_vec();
            for _ in 0..rng.randint(1, 4) {
                if !b.is_empty() {
                    let pos = rng.below(b.len() as u64) as usize;
                    b[pos] ^= 1u8 << rng.below(8);
                }
            }
            b
        }
        4 => {
            // Inject an f-string / borrow / match / assignment line.
            let idx = rng.below(lines.len() as u64) as usize;
            let inj = rng.choice(&[
                "    let _z = f\"{x}\";",
                "    let _r = &mut x;",
                "    match x { 0 => 1, _ => 2 };",
                "    x = x + 1;",
                "    return (x, x);",
            ]);
            let mut out: Vec<&str> = lines[..idx].to_vec();
            out.push(inj);
            out.extend_from_slice(&lines[idx..]);
            format!("{}\n", out.join("\n")).into_bytes()
        }
        _ => {
            // Rotate: combine the two slices at a random line boundary.
            let mid = rng.randint(0, lines.len() as u64) as usize;
            let mut out: Vec<&str> = lines[mid..].to_vec();
            out.extend_from_slice(&lines[..mid]);
            format!("{}\n", out.join("\n")).into_bytes()
        }
    }
}

/// Streaming deterministic case generator: fixed boundary cases first, then
/// hostile and mutated-corpus cases interleaved in the Python campaign's
/// 40:45 stage proportion.
pub struct FuzzGen {
    rng: SplitMix64,
    corpus: Vec<String>,
    fixed: std::vec::IntoIter<Vec<u8>>,
    remaining: usize,
}

impl FuzzGen {
    pub fn new(seed: u64, count: usize, corpus: Vec<String>) -> Self {
        let corpus = if corpus.is_empty() {
            EMBEDDED_CORPUS.iter().map(|s| s.to_string()).collect()
        } else {
            corpus
        };
        FuzzGen {
            rng: SplitMix64::new(seed),
            corpus,
            fixed: fixed_hostile_cases().into_iter(),
            remaining: count,
        }
    }

    /// Next case payload, or `None` once `count` cases have been produced.
    pub fn next_case(&mut self) -> Option<Vec<u8>> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        if let Some(case) = self.fixed.next() {
            return Some(case);
        }
        // 40:45 hostile:mutated, as in the Python campaign stages.
        if self.rng.below(17) < 8 {
            Some(hostile_case(&mut self.rng))
        } else {
            let idx = self.rng.below(self.corpus.len() as u64) as usize;
            Some(mutate_program(&mut self.rng, &self.corpus[idx]))
        }
    }
}

fn collect_ail(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut found: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("ail") {
                found.push(p);
            }
        }
    }
    found.sort();
    out.extend(found);
}

/// Seed corpus file paths under a repo root, in the Python driver's order:
/// `examples/*.ail`, then `apps/*/src/*.ail`, then `stdlib/*.ail`, each
/// group sorted by path.
fn seed_corpus_paths(root: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    collect_ail(&root.join("examples"), &mut paths);
    let mut app_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(root.join("apps")) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                app_dirs.push(p);
            }
        }
    }
    app_dirs.sort();
    for app in &app_dirs {
        collect_ail(&app.join("src"), &mut paths);
    }
    collect_ail(&root.join("stdlib"), &mut paths);
    paths
}

/// Load the seed corpus under a repo root, skipping
/// unreadable/non-UTF-8/whitespace-only files. Returns an empty vec when
/// nothing is found.
pub fn load_seed_corpus(root: &Path) -> Vec<String> {
    let mut corpus: Vec<String> = Vec::new();
    for p in &seed_corpus_paths(root) {
        if let Ok(txt) = fs::read_to_string(p) {
            if !txt.trim().is_empty() {
                corpus.push(txt);
            }
        }
    }
    corpus
}

/// Find a repo root holding a seed corpus, searching ancestors of the
/// current directory first, then ancestors of the executable (so
/// `ailc-rs/target/ailc-rs` finds the checkout it was built in). `None`
/// means the caller should use the embedded fallback corpus.
pub fn find_corpus_root() -> Option<PathBuf> {
    let mut starts: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        starts.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            starts.push(dir.to_path_buf());
        }
    }
    for start in &starts {
        let mut dir: Option<&Path> = Some(start.as_path());
        while let Some(d) = dir {
            if !seed_corpus_paths(d).is_empty() {
                return Some(d.to_path_buf());
            }
            dir = d.parent();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(seed: u64, count: usize) -> Vec<Vec<u8>> {
        let mut gen = FuzzGen::new(seed, count, Vec::new());
        let mut out = Vec::new();
        while let Some(case) = gen.next_case() {
            out.push(case);
        }
        out
    }

    #[test]
    fn deterministic_per_seed() {
        assert_eq!(stream(4180, 500), stream(4180, 500));
        assert_ne!(stream(4180, 500), stream(4181, 500));
        assert_eq!(stream(0, 100), stream(0, 100));
    }

    #[test]
    fn count_and_fixed_prefix() {
        assert_eq!(stream(1, 0).len(), 0);
        let cases = stream(1, 18);
        assert_eq!(cases.len(), 18);
        assert!(cases[0].is_empty());
        assert_eq!(cases[1], vec![0, 0, 0]);
        assert_eq!(stream(1, 3000).len(), 3000);
    }

    #[test]
    fn cases_fit_fuzz_batch_record_cap() {
        for case in stream(4180, 3000) {
            assert!(case.len() <= 2 * 1024 * 1024);
        }
    }
}
