# AIL Roadmap (`v1.0.0` GA → Self-Hosting)

## Completed in `v1.0.0` (Current GA Release)

- **Zero-dependency native Rust compiler (`ailc-rs`)**: 10 crates compiled directly with `rustc` (zero external crates, zero `cargo`), including lexer, recursive-descent parser, multi-file HIR loader with SHA-256 transitive fingerprints, type checker, NLL borrow & `Send`/`Sync` checker, idempotent auto-fixer, strict ISO C11 backend, package manager (`ail.toml` / `ail.lock`), stdio MCP server (`ailc-rs mcp`), and LSP 3.17 server (`ailc-rs lsp`).
- **Agent-native ergonomics**: `AIL_SPEC_MINI.md` (`< 650` tokens), ~34-token compact JSON diagnostics, `10/10` idempotent zero-token auto-fixes, `@pre`/`@post` contracts, `@prop` property testing, `f"..."` strings, closures, ADTs (`Option`/`Result`), `?`, traits, and generics.
- **Safety & runtime**: Strict ISO C11 (`-std=c11 -Wall -Wextra -Werror`), RAII ownership/drop flags, `0` leaks/UB under ASan/LSan/UBSan, bounded RFC 8259 `std::json`, cross-platform `std::net` (`poll()`/`EINTR` + Winsock2), `std::fs`/`std::env`/`std::process`/`std::time`, reverse-mode autodiff, SafeTensors/GGUF v3, and quantized inference primitives.
- **Distribution & verification**: 3 real dogfood apps (`kv_server`, `log_analyzer`, `mlp_trainer`), `install.sh`/`install.ps1`/Homebrew formula, VS Code/Cursor extension (`extensions/vscode-ail/`), multi-OS GitHub Actions CI, and 261 tests.

## `v1.1.0` (Near-Term Tooling & Backends)

- Expand `ailc/windows_toolchain.py` (`WIN32_SHIM_H`) to cover `VecStr`, `MapI64`, `String`, `std::fs`, `std::json`, and `std::net` for seamless MinGW-w64 cross-compilation.
- LLVM backend parity: short-circuit `&&`/`||`, multi-field enum payloads, and `FStringExpr` lowering.
- Complete CUDA/ROCm `__device__` helper emission and GPU runner CI verification.
- Versioned remote package registry protocol building on `ail.lock` SHA-256 pinning.

## Phase 7 — Self-Hosting Bootstrap (`ailc-self`)

- **Stage 0**: `ailc-rs` (`v1.0.0`, static zero-dep Rust binary).
- **Stage 1**: `ailc-self` written in pure AIL (`lexer → parser → HIR → typeck → borrow → C11 emitter`), compiled by `ailc-rs`.
- **Stage 2**: `ailc-self` compiled by Stage 1.
- **Stage 3**: `ailc-self` compiled by Stage 2 with byte/output SHA-256 parity gate against Stage 2.
