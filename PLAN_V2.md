# AIL v2 Plan — Python-Free, Agent-First, Self-Hosting

Owner directive (2026-12-29): remove or minimize Python, make AIL better than
Rust (and newer agent-era languages) for coding agents such as Muse, Codex,
and Claude Code, keep it working on every OS, then strengthen the language
until its own compiler is written in AIL. Work in small verified pieces.
Every phase ends green or does not end.

Status (2026-12-30): Phases 1-4 complete and released as v2.0.0. CI green on
Linux x86_64, Windows x86_64, and macOS aarch64. Phase 5 (self-hosting)
remains planned below and starts on the owner's word.

## Ground truth at start (verified 2026-12-29)

- `ailc-rs` (Rust, 10 crates, zero external crates, built with plain `rustc`)
  builds clean on Linux and runs examples end to end. Binary 1.82 MB.
- Python still lives in: `ailc/` (second full compiler, incl. LLVM/WASM/CUDA/
  ROCm backends that exist only in Python), `tests/` (39 files, 261 tests,
  35 importing `ailc`), `scripts/`, benchmarks, fuzz tools.
- Known language gaps (from GAPS.md): escaping/`FnMut` closures, `dyn Trait`,
  explicit lifetimes, generic `HashMap<K,V>`, `for item in vec` iterators,
  remote package registry, LSP completion + incremental sync, MCP HTTP.
- Self-hosting is already sketched as ROADMAP Phase 7 (Stage 0/1/2/3).

## Design principles for beating Rust for agents

1. Feedback loop first: sub-ms check, <=45-token diagnostics, idempotent
   auto-fix. Never regress these budgets; gate them in CI.
2. One obvious way: no macro soup, no lifetime annotation tax in the common
   case, inference that finishes the job, errors that name the fix.
3. Machine-readable everything: every command has `--json`, every diagnostic
   has a stable code, a span, and a machine-applicable fix when one exists.
4. Capability honesty: effects and permissions (fs, net, process, unsafe)
   visible in types/signatures so an agent can prove what code cannot do.
5. Spec fits in a prompt: `AIL_SPEC_MINI.md` stays under 650 tokens; every
   new feature must pay its spec-token rent or ship as library, not syntax.
6. No silent wrongness: contracts, property tests, exhaustive match, and
   checked arithmetic stay; panics are bugs with regression tests.

## Phase 1 — Audit and freeze (audit done 2026-12-29)

Audit verdicts (code-verified, three parallel reviews):

- Silent wrongness found first: Rust parser ignores unknown attributes, so
  `@derive`/`@test`/`@prop`/`@bench`/`@kernel` pass check and do nothing.
  `spawn` executes inline sequentially. `async`/`await` parse, never lower.
  Auto-fix is 3 classes in Rust, not the advertised 10. Spec-mini advertises
  `ail test`/`fmt`/`query` commands the Rust CLI does not have. Fixing the
  honesty bugs is the first code slice, before any deletion.
- Port to Rust: `@derive`, `@test`/`@prop`/`@bench` + `ailc-rs test`, `fmt`,
  `lint`, `verify`, `explain`, `index`, `context`, `refactor`, `repl`,
  widen `fix` to the 10 Python classes, fuzz generator, verify-release,
  LSP completion/rename/references, WASM backend (small, bounded).
- Port to AIL (dogfood): `doc`, agent-efficiency benchmark.
- Retire honestly: LLVM backend (C11 via clang already optimizes; revisit
  post-self-hosting), CUDA/ROCm emit-only backends, bindgen, `package`/
  `service`/`setup` verbs, AgentLockManager, plugin API, legacy
  linux/macos/windows workflows, stale release.yml tarball.
- Tests: 261 Python tests split 69 move-in-spirit, 125 rewrite-harness
  (freeze cases as data first), 67 die with Python features. Honest
  post-migration suite is about 194 tests, not 261.
- `ailc-rs test` + `fmt` are Phase 2 deletion blockers, not polish.
- Self-hosting prerequisites: iterators, generic collections, escaping
  closures (Phase 3 items 1-3) plus a verdict on the 3,060-line C runtime.

## Phase 2 — Python removal (complete 2026-12-29, slice 6)

- Port or retire LLVM/WASM/CUDA/ROCm backends per Phase 1 verdicts.
  CUDA/ROCm emit-only code that never ran on hardware is a retire candidate.
- Move the test suite to Rust/AIL-driven tests (`ailc-rs test` runner).
- Replace Python scripts (install, checksums, release verify, fuzz) with
  shell/PowerShell/Rust equivalents.
- Delete `ailc/`, drop Python from CI, update README/GAPS/ROADMAP honestly.
- Gate: fresh clone builds, tests, and runs with no Python installed.

## Phase 3 — Language strength for agents

Order by agent pain, each with spec-mini budget check and benchmark delta:

1. `for item in vec` iterators + iterator combinators without closure pain.
2. Generic `HashMap<K,V>` and generic collections beyond `MapI64`. (slice 2 done: Vec<T>/HashMap<K,V> monomorphized, see GAPS.md)
3. Escaping closures (`FnMut`/`FnOnce`) with owned captures. (slice 3 done: heap env handles, see GAPS.md)
4. `dyn Trait` trait objects with vtables. (slice 4 done: owned box+vtable in fields/Vec/params/returns/Option, object-safety E0205, see GAPS.md)
5. Explicit lifetimes only where inference cannot finish. (slice 4 done: borrowed-view struct fields + tied reference returns, dangling E0402, see GAPS.md)
6. Effect/capability annotations (`@fs`, `@net`, `@proc`, `@unsafe`) checked
   by the compiler, surfaced in MCP/LSP. (slice 5 done: E0701 transitive,
   see GAPS.md)
7. LSP completion + incremental sync; MCP streamable HTTP transport.
   (slice 5 done: completion/references/rename/semantic tokens, change:2,
   `mcp --http` localhost-only, see GAPS.md)
8. Remote package registry protocol on top of `ail.lock` SHA-256 pinning. (slice 6 done: git + static-index registry, publish --dry-run, see GAPS.md)
9. Agent benchmark v2: multi-file tasks, fix-loop turns-to-green, and
   diagnostic-token cost vs Rust, measured, published, honest. (slice 6 done:
   benchmarks/agent_v2/run.sh, 20/20 correct all languages, see RESULTS.md)

## Phase 4 — Every OS, verified by execution

- CI matrix Linux/Windows/macOS x86_64 + aarch64 where runners exist.
- Installers and release archives per OS with checksums and provenance.
- Windows runtime paths executed on Windows runners, not only audited.
- Gate: hello-world + 3 dogfood apps run green on all three OSes in CI.

## Phase 5 — Self-hosting (`ailc-self`)

- Stage 0: `ailc-rs` as bootstrap compiler.
- Stage 1: lexer, parser, HIR, typeck, borrow, C11 emitter written in AIL,
  compiled by Stage 0. Grow the language only where the compiler needs it,
  each addition passing Phase 3 principles.
- Stage 2: `ailc-self` compiled by Stage 1.
- Stage 3: `ailc-self` compiled by Stage 2; byte/output SHA-256 parity gate
  against Stage 2. Then Rust compiler becomes bootstrap-only, kept frozen.

## Working rules

- Branch `feat/v2-python-free-selfhost`; small commits, each green.
- Regression test first for every bug; exact commands reported.
- Docs never claim what execution has not verified. GAPS.md stays honest.
- No force-push, no publishing, no PR without the owner's explicit word.
