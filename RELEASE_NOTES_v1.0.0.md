# AIL v1.0.0 — General Availability (GA) Release Notes

> **Historical (pre-v2):** measurements/record from the Python-compiler
> era; runners deleted in v2 Phase 2, task subjects kept as data.


**Release Date:** 2026-12-23  
**License:** Dual-licensed under **MIT OR Apache-2.0** (`LICENSE-MIT`, `LICENSE-APACHE`)

AIL (`ail-lang`) v1.0.0 is the first General Availability release of the AI-Native Systems & Differentiable Programming Language. AIL combines static typing, ownership/borrow checking, RAII deterministic memory management, built-in reverse-mode automatic differentiation, and native ISO C11 code generation with agent-first tooling (`ailc-rs mcp`, `ailc-rs lsp`, `ail.toml`/`ail.lock`, and `< 650`-token `AIL_SPEC_MINI.md`).

---

## Key Capabilities in v1.0.0

- **Native Zero-Dependency Rust Compiler (`ailc-rs`)**: 10 zero-dependency Rust crates compiling directly via `rustc` (zero `cargo`, zero external crates) across Linux, macOS, and Windows (`ailc-rs/build.sh`, `ailc-rs/build.ps1`), alongside full differential parity with the reference Python compiler (`ailc`).
- **Strict ISO C11 Native Codegen & Runtime**: Emits strict ISO C11 (`gcc -std=c11 -Wall -Wextra -Werror`) with RAII cleanup, overflow-checked `Vec`/`String`/`Tensor` allocations, reverse-mode AD (`AilTape`, `ad_matmul`, `ad_backward`, `ad_sgd_step`), `std::net` TCP/HTTP, `std::json`, `std::fs`, and C/Python `ctypes` interop (`docs/INTEROP.md`).
- **Agent-Native Developer Experience**:
  - `ailc-rs mcp`: Stdio JSON-RPC 2.0 MCP server (`ail_check`, `ail_fix`, `ail_hir`, `ail_map`, `ail_query`, `ail_emit_c`, `ail_build`, `ail_run`, `ail_spec_mini`).
  - `ailc-rs lsp`: Stdio Language Server Protocol implementation (`publishDiagnostics`, hover, go-to-definition, document symbols, quickfix code actions) + VS Code extension (`extensions/vscode-ail`).
  - `ailc-pkg`: Project scaffolding (`ailc-rs init <name> --template cli|lib`), `ail.toml` manifests, and reproducible `ail.lock` builds (`--locked`).
  - **Compact Spec & Diagnostics**: `AIL_SPEC_MINI.md` (`2,418` chars, `604.5` `chars/4`, `< 650` tokens) and compact JSON diagnostics (`34` BPE-proxy tokens for type errors).
- **Zero-Friction Distribution**: POSIX `scripts/install.sh` (`--from-source`, `--verify-sha256`, `--prefix`), Windows `scripts/install.ps1`, zero-cargo Homebrew formula `packaging/homebrew/ail.rb`, and automatic installed-prefix discovery (`AIL_HOME`, `<exe>/../share/ail`, `$HOME/.local/share/ail`).

---

## Clean-Room Install & Smoke Verification (WS2)

Verified on Linux `x86_64` (`gcc 12.2.0`, `rustc 1.63.0`, `python3 3.11.2`) by running `scripts/install.sh --from-source` into a fresh temporary `AIL_INSTALL_DIR` and executing from an empty working directory outside the repository tree (no `AIL_HOME` or `AIL_RUNTIME_DIR` set):

| Check | Measured Result |
| --- | --- |
| `ailc-rs` native binary size | **1,968,528 bytes** (1.88 MiB) |
| `scripts/install.sh --from-source` | **43.49 s** (0 `rustc` warnings) |
| `ailc-rs --version` | `ailc-rs 1.0.0` |
| Cold-start `ailc-rs check` latency | **1.21 ms** cold / **1.03 ms** median / **0.97 ms** min |
| `ailc-rs init hello_ga --template cli` | **1.0 ms** |
| `ailc-rs build --locked` | **1,449.7 ms** (0 warnings) |
| `ailc-rs run --locked` | **1,405.2 ms** (`Hello from hello_ga! count=42`) |
| `hello_ga` under ASan/LSan/UBSan | **PASS** (0 warnings, 0 leaks, 0 UB) |
| `ailc-rs mcp` (`initialize` + `ail_spec_mini`) | **1.3 ms** (`version: 1.0.0`, `2,418` chars, `604.5` chars/4) |
| `ailc-rs lsp` (`initialize` + `shutdown` + `exit`) | **0.8 ms** (exit `0`, `version: 1.0.0`) |

---

## Verification Gates & Benchmarks (WS3)

- **Full `unittest` Suite**: **261 passed, 0 skipped, 0 failed** (`221.377 s`).
- **Release Gate (`scripts/verify_release.py`)**: **PASS** (`stray_artifacts: 0`, `version_sync: True`, `apps_compile: True`, `tarball_audit: 0 issues`).
- **Production Dogfood Apps under `gcc -std=c11 -Wall -Wextra -Werror -fopenmp` + ASan/LSan/UBSan (`ASAN_OPTIONS=detect_leaks=1`)**:
  - `apps/kv_server --self-test`: **PASS** (`1,366 ms`, 0 warnings, 0 leaks, 0 UB)
  - `apps/log_analyzer --self-test`: **PASS** (`1,362 ms`, 0 warnings, 0 leaks, 0 UB)
  - `apps/mlp_trainer --self-test`: **PASS** (`1,332 ms`, `loss_final=2.52892e-05`, `fd_max_err=1.57681e-11`, 0 warnings, 0 leaks, 0 UB)
- **Fuzz Smoke Run (`tools/fuzz_ailc_rs.py --count 5000 --seed 100`)**: **5,009 inputs in 2.447 s** — `0` crashes, `0` panics, `0` hangs (including `589` C11 JSON ASan/UBSan cases, `75` MCP frames, `75` LSP frames).
- **20-Task Multi-Language Evaluation (`audit/V416_AGENT_EVAL.md`)**: Across 20 identical tasks, AIL achieves `1,539` source tokens (vs. `1,640` Rust, `2,330` C11, `1,104` Python), `34`-token type diagnostics (vs. `745` Rust, `283` C11), `10/10` zero-token auto-fixes, and `0.80 ms` median runtime (vs. `1.15 ms` Rust, `0.72 ms` C11, `10.32 ms` Python).

---

## Honest Scope & Known Boundaries (`GAPS.md`)

Full engineering boundaries are tracked transparently in `GAPS.md`:
- **Package Registry**: `ail.toml` / `ail.lock` currently supports reproducible local path dependencies; a centralized remote registry is not part of `v1.0.0`.
- **Concurrency & Runtime**: Loopback TCP/HTTP, OpenMP tensor kernels, and deterministic RAII are supported; full async/await task runtimes and GPU/CUDA backends remain post-`v1.0` work.
- **Language Generics**: Core collections (`Vec*`, `Map*`, `Option`, `Result`) and traits are supported; arbitrary user-defined higher-kinded generics and procedural macros are out of scope for `v1.0.0`.

---

## What's Next: Phase 7 (Post-`v1.0` Self-Hosting Bootstrap)

Following `v1.0.0` GA, optional **Phase 7 (`ailc-self`)** explores bootstrapping a self-hosted AIL compiler written in pure AIL (lexing, parsing, HIR/type checking, and C11 emission compiled by `ailc-rs` and verified via stage-1/stage-2 fixed-point equivalence).
