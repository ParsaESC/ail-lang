# Changelog — AIL (`ail-lang`)

All notable releases of AIL are documented here. Entries below v2 are
historical record from the Python-compiler era and are kept verbatim.

## [Unreleased] — integration branch (backup/progress branch, not a release)

- LSP: `textDocument/rangesFormatting` (LSP 3.18 multi-range
  formatting; `documentRangeFormattingProvider.rangesSupport: true`).
  Each range gets the single-range semantics (whole-line expansion,
  CRLF preserved per span, already-formatted spans produce no edit);
  overlapping/duplicate/adjacent ranges merge so edits never overlap,
  reversed ranges are dropped, an empty list is `[]`, edits return in
  ascending line order, and a set covering the whole document equals
  full formatting.

- Diagnostics: unknown method on a builtin receiver (`s.bogus()` on
  `str`/`String`/`VecI64`/`MapI64`/`Tensor`/`i64`/…) is now E0202
  and wrong-arity builtin method calls (`s.as_str(1, 2)`,
  `v.push(1, 2)`, generic `Vec<T>`/`HashMap` and `dyn` included)
  are E0203, at check and again at codegen lowering — previously
  silent `0` with unevaluated arguments. `VecI64`/`VecF64.contains`
  gained runtime helpers (was undeclared C), `.free()` on
  `String`/vecs/`MapI64` really frees, `Option`/`Result` builtin
  methods are typed in typeck, and iterator adapters outside a
  for-each head error explicitly. Cases:
  `tests-rs/cases/builtin_method_diag/` (21).

- LSP: `textDocument/codeLens` (`codeLensProvider`,
  `resolveProvider: false`) — "Run file" above top-level `fn main`
  and "Run tests in file" above `@test`/`@prop` fns only (plain fns,
  impl/trait methods, `extern fn`s, and `@bench` fns get no lens;
  the CLI cannot run them individually and has no per-test filter).
  The VS Code extension now contributes and registers the
  `ail.runFile`/`ail.runTests` commands behind the lenses, running
  `ailc-rs run|test <file>` in a reused terminal (dirty files saved
  first). Range formatting in a CRLF document now preserves CRLF
  endings for partial ranges (was: touched lines converted to LF,
  leaving mixed endings, plus a spurious edit on already-formatted
  CRLF ranges); whole-document formatting still normalizes to LF.
  `as_str` semantics defined in GAPS.md (identity on `str`/f-strings,
  no diagnostic; unknown-method silent-0 on builtin receivers remains
  an open gap, autofix does not mask it).

- Stdlib: `std::collections` depth 2 — VecI64 swap/rotate/fill/
  slice/min-max index/starts-ends_with; VecF64 and VecStr parity
  (first/last/clone/extend/equals/insert/remove_at/is_sorted/
  last_index/count/dedup_sorted); MapI64 sorted_keys/values_vec/
  equals/min-max value; BitSet64 toggle/complement/symmetric
  difference/disjoint/superset/lowest/highest/to-from vec;
  I64Stack contains/snapshot/swap_top/dup_top; I64Queue contains/
  snapshot/peek_back/rotate. New `vec_f64_pop` builtin (native +
  WASI; it was the only vec type without pop), and `vec_f64_clone`
  added to the WASI allowlist (runtime already implemented it).
- LSP: scope-aware `textDocument/references` (lexical binding
  resolution — shadowing, per-function params/locals, closure/`for`/
  match bindings, fields and shadowed builtins not conflated;
  `context.includeDeclaration` honored) and scope-aware
  `documentHighlight`; `textDocument/inlayHint` with conservative
  inferred `let` type hints and parameter-name hints at call sites
  of uniquely declared local functions (range-restricted, UTF-16).
- LSP: `textDocument/documentHighlight` (read/write kinds),
  `textDocument/foldingRange` (brace blocks + doc-comment runs),
  `textDocument/selectionRange` (word → line → block → document),
  and `renameProvider.prepareProvider` (`prepareRename` offered only
  for top-level declarations, matching rename's actual scope).

- `wasm32-wasi` target: `ailc-rs build --target wasm32-wasi` compiles
  the emitted C11 freestanding against `runtime/wasi/` over
  `wasi_snapshot_preview1` (no wasi-sdk/libc). Deny-by-default E0603
  capability mapping: `@env` → args/environ, `@fs` → host-granted
  preopen only, `@proc` → `proc_exit` only, `@net`/`spawn`/`extern`
  denied. See docs/wasi.md. Not yet a release/CI-supported backend.
- Playground: target selector runs the real E0603 capability check
  in-browser with an effects→capability panel; prebuilt WASI example
  modules execute through an in-repo preview1 host shim. Edited code
  is checked, not executed.
- Stdlib: `std::json` object/array builders (`object_builder_*` /
  `array_builder_*`), `quote`, `count_objects`; builders escape by
  construction, validate raw fragments, and reject inf/nan.
  `std::serde` `json_quote` was an identity stub and now really
  escapes and quotes (behaviour fix; signature unchanged).
- F-string hardening: `\{`/`\}` are literal braces (were
  interpolations), unclosed `{`/stray `}` are E0002 (were silently
  accepted), nested f-strings type-check (were "undefined variable
  f"), interpolating a struct/enum/Vec/Map/Tensor is E0201 at check
  time (was uncompilable C), `char` interpolates as a character
  (was its code point), `"}"` inside an interpolation string works,
  and `.as_str()` on an f-string/`str` is identity (was silent 0).
- Stdlib: `std::collections` depth — VecI64/VecF64/VecStr search,
  stable merge sort, binary search, dedup, insert/remove_at, clone,
  join; MapI64 get_or/increment/merge/add_counts; full BitSet64
  ops; I64Stack/I64Queue. Procedural `map_i64_*`, `vec_i64_clear`
  and `vec_i64_clone` free functions now lower correctly (missing
  codegen arms emitted uncompilable C).

## [2.0.1] — 2026-12-31 — Docs Honesty Fix
- Corrected stale v1 figures above the v2 benchmark table in README,
  README.fa, and ROADMAP: diagnostic cost is 25 proxy tokens and check
  latency is 5 ms median per agent benchmark v2 (the 34-token /
  sub-millisecond figures were v1 measurements). Flagged by Al Allan
  when merging AIL into the agentlanguages.dev catalog (PR #169).
- README now states the effects limitation plainly (not yet checked
  through function values) and mentions `@pre`/`@post`/`@prop`.
- Version bumped to 2.0.1 in CLI/LSP/MCP; no language changes.

## [2.0.0] — 2026-12-30 — Python-Free, Agent-First, Every-OS Verified
- Language strength (Phase 3): iterators over `Vec`/`HashMap`/`str` with
  `enumerate`/`zip`/`take`/`skip`; generic `Vec<T>`/`HashMap<K,V>`
  (monomorphized, RAII elements); escaping closures (owned captures,
  `Fn`/`FnMut`/`FnOnce`); `dyn Trait` objects with vtables; borrowed-view
  lifetimes (`View<'a>`, dangling-view `E0402`); checked effect annotations
  (`@fs`/`@net`/`@proc`/`@env`/`@unsafe`, transitive `E0701`); git and
  static-registry dependencies with SHA-256 lock verification and
  `publish --dry-run`; LSP completion/incremental sync/references/rename/
  semantic tokens; MCP over stdio and localhost streamable HTTP.
- Every-OS verification (Phase 4): CI green on Linux x86_64, Windows
  x86_64 (native smoke incl. Winsock2/fs/time `.exe`), and macOS aarch64
  (full honesty/toolchain/frozen-case suites). Runtime HTTP server is a
  portable POSIX `poll()` implementation (was Linux-only `epoll`).
- Agent benchmark v2: 20 tasks × AIL/Rust/Python/C, 20/20 correct; see
  `benchmarks/agent_v2/RESULTS.md` for the honest table, including where
  AIL loses (Python source conciseness, C binary size, spec-injection cost).
- Self-hosting (Phase 5) is planned in `PLAN_V2.md` and not part of 2.0.0.
- Deleted the Python compiler (`ailc/`), `bin/ail`, Python tests, scripts,
  and benchmark runners. The toolchain is `ailc-rs` only (Rust, zero
  external crates, plain `rustc`); CI and release workflows run with no
  Python step. Benchmark task subjects under `benchmarks/agent_efficiency/`
  remain as comparison data.
- Native in `ailc-rs`: `test` (`@test`/`@prop`), `fmt`, `lint`, `verify`,
  `explain`, `index`, `context`, `query`, `refactor rename`, `repl`, `doc`
  (Markdown from `///` comments), `@derive`, `@bench`, 10-class idempotent
  auto-fix, `build --shared/--debug/--link-c`, native `fuzz-gen`.
- `spawn` runs on a real thread (task groups, `E0501` race check);
  `async`/`await` still synchronous with `W0602` warning. Unknown
  attributes are hard `E0002` errors.
- Retired honestly, not ported: LLVM/CUDA/ROCm/WASM backends, bindgen,
  Python plugin API, `package`/`service`/`setup` verbs. Examples 07/08/10
  moved to `archive/retired-examples/`.
- Test net is `tests-rs/`: honesty suite, toolchain suite, and 120 frozen
  behavior cases extracted from the retired Python suite.

## [1.0.0] — General Availability (GA)
- Promoted AIL to `1.0.0` GA across Python `ailc`, native `ailc-rs` (`--version`, MCP, LSP), `AIL_SPEC_MINI.md` (`< 650` tokens), `GAPS.md`, `README.md`, `SECURITY.md`, VS Code extension, and Homebrew formula.
- Added standalone installed-prefix discovery (`AIL_HOME`, `<exe>/../share/ail`, `$HOME/.local/share/ail`) in `ailc-cli`, `ailc-hir`, and `ailc-mcp` so clean-room installs work outside the repository tree.
- Added `RELEASE_NOTES_v1.0.0.md` with verified clean-room install timings, full test/ASan/LSan/UBSan/fuzz gate results, honest `GAPS.md` boundaries, dual `MIT OR Apache-2.0` license, and Phase 7 (`ailc-self`) roadmap.

## [1.0.0-rc1] — Phase 6 Release Candidate (Distribution & Public Launch Docs)
- Added cross-platform one-line installers: `scripts/install.sh` (Linux/macOS, `--from-source`, `--verify-sha256`) and `scripts/install.ps1` (Windows PowerShell, `-FromSource`, `-VerifySha256`).
- Added zero-cargo Homebrew formula template (`packaging/homebrew/ail.rb`).
- Rewrote `README.md` with 5-minute quickstart, honest 20-task benchmark table, and complete documentation index.
- Added `docs/INTEROP.md` (C ABI mangling, struct/enum layouts, `extern "C"`, and Python `ctypes` guide) and `CHANGELOG.md`.
- Added `ailc-rs --version` / `-V` and synchronized `1.0.0-rc1` across Python `ailc`, `ailc-rs`, `AIL_SPEC_MINI.md`, and `GAPS.md`.

## [4.19.0] — Phase 5 Complete (Security Audit, Runtime Overflow Hardening & Checksums)
- Truncated huge overflowed integer literals (`> 24` chars) in `E0002` diagnostics (`<= 45` tokens even for 200-digit hostile literals).
- Hardened `runtime/src/ail_runtime.c` with explicit negative/overflow checks before allocations in `ail_tensor_zeros`, `ail_tensor_fill`, `ail_string_reserve`, `ail_string_with_capacity`, and `ail_vec_*_push` (verified under ASan/LSan/UBSan).
- Hardened `ailc-pkg` manifest validation against invalid `package.name`, `build.entry` `..`/absolute/NUL escapes, and multi-level `../..` dependency traversals.
- Added root `SECURITY.md` and deterministic `scripts/gen_checksums.py` (`SHA256SUMS` generator & verifier).

## [4.18.0] — Native Multi-OS CI Matrix + Integer-Literal Overflow Check
- Rejected out-of-range `i64` integer literals cleanly with `E0002` in both Python `ailc` and Rust `ailc-rs`.
- Added zero-cargo Windows PowerShell builder `ailc-rs/build.ps1` and 3-OS native GitHub Actions CI matrix (`.github/workflows/ci.yml` for `ubuntu-latest`, `windows-latest`, `macos-latest`).
- Added cross-platform release gate script `scripts/verify_release.py`.

## [4.17.0] — Grammar & Compiler Fuzzing + `<= 45`-Token Diagnostics
- Enforced bounded recursion caps (`MAX_PARSE_DEPTH = 128`, `MAX_EXPR_DEPTH = 128`, `MAX_FSTRING_DEPTH = 16`, `MAX_JSON_DEPTH = 64`) across `ailc-rs`, Python `ailc`, MCP/LSP, and `std::json`.
- Fixed multi-byte UTF-8 char-boundary slicing panic in `ailc-rs/ailc-lexer`.
- Added deterministic mutation & structure-aware fuzz suite (`tools/fuzz_ailc_rs.py`, `100,000+` inputs, `0` crashes/panics/hangs/leaks/UB).
- Tightened compact diagnostic JSON from `54` -> `34` BPE-proxy tokens (`21.9x` smaller than `rustc`).

## [4.16.0] — Phase 4 Complete (Dual-Compiler Parity + 20-Task Agent Benchmark)
- Fixed all 3 `ailc-rs` vs Python `ailc` divergences (`&mut T` -> `&T` auto-reborrow, 1-arg/2-arg `assert`, bare `Tensor` + `ad_tape_new`/`ad_tape_free`).
- Expanded multi-language benchmark to 20 identical tasks across AIL, Python, Rust, and C11 (`audit/V416_AGENT_EVAL.md`).

## [4.15.0] — 3 Production-Grade Pure-AIL Dogfood Apps
- Built `apps/kv_server`, `apps/log_analyzer`, and `apps/mlp_trainer` with `ail.toml`, reproducible `ail.lock`, and deterministic `--self-test` verification (`0` leaks/UB under ASan/LSan/UBSan).

## [4.12.0 – 4.14.0] — Phase 3 (Agent-Native DX: MCP, LSP & `ailc-pkg`)
- Built zero-dependency stdio MCP server (`ailc-rs mcp`, `docs/MCP_SETUP.md`).
- Built zero-dependency stdio LSP 3.17 server (`ailc-rs lsp`) + VS Code extension (`extensions/vscode-ail/`).
- Built `ailc-pkg` (`ailc-rs init`, strict `ail.toml`, deterministic SHA-256 `ail.lock`, `--locked`, `docs/PROJECTS.md`).

## [4.7.0 – 4.11.0] — Phase 2 (Full Native Rust Compiler `ailc-rs`)
- Implemented `ailc-hir`, `ailc-typeck` (generics/monomorphization, traits, exhaustive `match`, closures, `?`), `ailc-borrow` (ownership/move/NLL/`Send` + `ailc-rs fix`), and `ailc-codegen` (strict ISO C11 + reverse-mode AD) with full differential parity against Python `ailc`.

## [4.0.0 – 4.6.0] — Phase 1 (Language Spec 1.0 Freeze & Core Stdlib)
- Froze AIL 1.0 specification (`docs/SPEC_1_0.md`, `AIL_SPEC_MINI.md < 650` tokens), dual `MIT OR Apache-2.0` licensing, owned `String` RAII, `std::fs`, `std::env`, `std::time`, `std::process`, `std::json`, and `std::net` (POSIX + Winsock2).

## [3.1.0 – 3.5.0] — Compiler Hardening & Early Native Frontends
- Added algebraic data types, exhaustive `match`, traits/generics, NLL borrow checking, `@diff` forward-mode autodiff, `AilTape` reverse-mode AD, LLVM IR & WASM backends, Windows PE32+ cross-compilation, and initial `ailc-rs` lexer/parser prototype.
