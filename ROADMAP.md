# AIL Roadmap (`v2.0.1` Python-free → Self-Hosting)

## Completed in `v1.0.0` GA, then v2 Phase 1-2 (2026-12-29)

- **Zero-dependency native Rust compiler (`ailc-rs`)**: 10 crates compiled directly with `rustc` (zero external crates, zero `cargo`), including lexer, recursive-descent parser, multi-file HIR loader with SHA-256 transitive fingerprints, type checker, NLL borrow & `Send`/`Sync` checker, idempotent auto-fixer, strict ISO C11 backend, package manager (`ail.toml` / `ail.lock`), stdio MCP server (`ailc-rs mcp`), and LSP 3.17 server (`ailc-rs lsp`).
- **Agent-native ergonomics**: `AIL_SPEC_MINI.md` (`< 650` tokens), ~25-token compact JSON diagnostics (agent benchmark v2), `10/10` idempotent zero-token auto-fixes, `@pre`/`@post` contracts, `@prop` property testing, `f"..."` strings, closures, ADTs (`Option`/`Result`), `?`, traits, and generics.
- **Safety & runtime**: Strict ISO C11 (`-std=c11 -Wall -Wextra -Werror`), RAII ownership/drop flags, `0` leaks/UB under ASan/LSan/UBSan, bounded RFC 8259 `std::json`, cross-platform `std::net` (`poll()`/`EINTR` + Winsock2), `std::fs`/`std::env`/`std::process`/`std::time`, reverse-mode autodiff, SafeTensors/GGUF v3, and quantized inference primitives.
- **Distribution & verification**: 3 real dogfood apps (`kv_server`, `log_analyzer`, `mlp_trainer`), `install.sh`/`install.ps1`/Homebrew formula, VS Code/Cursor extension (`extensions/vscode-ail/`), multi-OS GitHub Actions CI. **v2 Phase 2 deleted Python entirely**: `ailc/`, `bin/ail`, Python tests/scripts/benchmark runners are gone; `test`/`fmt`/`lint`/`verify`/`explain`/`index`/`context`/`query`/`refactor`/`repl`/`doc`, `@derive`/`@bench`, 10-class auto-fix, `--shared`/`--debug`/`--link-c`, and native fuzz generation are all in `ailc-rs`; the test net is `tests-rs/` (honesty + toolchain suites + 120 frozen behavior cases); CI/release run with no Python step.

## Retired in v2 (not ported)

- LLVM, CUDA, ROCm, and the old WASM backend (emit-only or
  scalar-subset; see `archive/retired-examples/` and GAPS.md). The
  WASM path that replaced it goes through the C11 backend exactly as
  planned here: `--target wasm32-wasi` compiles the emitted C11
  freestanding against `runtime/wasi/` (docs/wasi.md), with
  deny-by-default E0603 capability mapping.
- Python plugin API (`CompilerPass`/`CodegenBackend`/`DeriveMacro`),
  bindgen, `package`/`service`/`setup` verbs, AgentLockManager.

## Phase 3 — Language strength for agents (completed in v2.0.0, see PLAN_V2.md)

- Iterators, generic collections, escaping closures, `dyn Trait`,
  effect/capability annotations, LSP completion + incremental sync,
  MCP HTTP transport, remote package registry on `ail.lock` SHA-256
  pinning, agent benchmark v2.

## Phase 7 — Self-Hosting Bootstrap (`ailc-self`)

- **Stage 0**: `ailc-rs` (static zero-dep Rust binary).
- **Stage 1**: `ailc-self` written in pure AIL (`lexer → parser → HIR → typeck → borrow → C11 emitter`), compiled by `ailc-rs`.
- **Stage 2**: `ailc-self` compiled by Stage 1.
- **Stage 3**: `ailc-self` compiled by Stage 2 with byte/output SHA-256 parity gate against Stage 2.
