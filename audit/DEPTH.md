# AIL v3.3.0 — Honest Framework & Subsystem Depth Audit

> **Historical (pre-v2):** this document describes the retired Python
> compiler era. Python was deleted in v2 Phase 2; see GAPS.md and
> PLAN_V2.md for current truth. Kept as record, not current claims.


Every framework in `frameworks/` is classified honestly by its actual executable capability rather than line or struct counts.

| Framework | Classification | What It Actually Does Today | What Is Not Implemented |
|---|---|---|---|
| `ail_serde` | **working (binary varint codec)** | Real `VecI64` byte-buffer round-trip ULEB128 & ZigZag encode/decode with ADT `DecodeResult`, exhaustive `match`, and rolling frame checksum (self-tested via `./bin/ail run`) | Full JSON/MessagePack/CBOR parser & derive macros |
| `ail_http` | **minimal-working** | Pure-AIL HTTP method/status enums, ADT `RouteOutcome` with exhaustive `match` dispatch, status classification, and capped exponential retry backoff (self-tested via `./bin/ail run`) | Full HTTP/1.1 wire parser, HTTP/2 framing, TLS, socket connection pool |
| `ail_testing` | **minimal-working** | Pure-AIL unit test runner (`passed`/`failed`/`skipped`/exit code) and deterministic LCG PRNG property-testing loop (self-tested via `./bin/ail run`) | Shrinking, coverage instrumentation, snapshot diffing |
| `ail_cli` | **minimal-working** | Pure-AIL `argc()`/`argv()` flag (`-v`, `--verbose`, `-r`, `--release`, `-h`) and subcommand parser (self-tested via `./bin/ail run`) | Auto-generated `--help` formatting, shell completion scripts |
| `ail_winui` | **spec-only / experimental** | Data structures and API sketches for WinUI 3 layout/controls | No live WinUI 3 / XAML / COM execution (Linux sandbox) |
| `ail_gui` | **spec-only / experimental** | Data structures and API sketches for cross-platform GUI | No windowing or GPU renderer backend |
| `ail_web` | **spec-only / experimental** | Data structures and API sketches for web server apps | No live HTTP server framework integration |
| `ail_spa` | **spec-only / experimental** | Data structures and API sketches for WASM SPA | No browser DOM bindings |
| `ail_game` | **spec-only / experimental** | Data structures and API sketches for ECS / game loop | No DX12/Vulkan/audio engine |
| `ail_db` | **spec-only / experimental** | Data structures and API sketches for DB queries/pools | No SQL parser, B-tree storage engine, or wire protocol |
| `ail_rpc` | **spec-only / experimental** | Data structures and API sketches for RPC framing | No gRPC/HTTP2 transport or protobuf codec |
| `ail_plugin` | **spec-only / experimental** | Data structures and API sketches for plugin manifests | No `dlopen`/`LoadLibrary` dynamic plugin loader |
| `ail_ml` | **experimental** | Wraps runtime tensor/autograd primitives | High-level PyTorch-equivalent nn.Module / optimizer ecosystem |

## `ailc-rs` Rust Crate Classification (v3.3.0)
- `ailc-rs/ailc-lexer`: Real Rust tokenizer for all v3.3.0 AIL tokens (`trait`, `match`, `loop`, `=>`, `..=`, `?`, hex literals).
- `ailc-rs/ailc-parser`: **Real recursive-descent AST parser** (parses full top-level declarations AND full function bodies with `Stmt`/`Expr` AST nodes; `skip_balanced` body skipping removed). Verified in differential AST parity against Python `ailc`.
- `ailc-rs/ailc-cli`: CLI driver supporting `lex`, `parse`, `ast` (JSON AST output), and `bench`. Typechecking and codegen remain in Python `ailc/`.


## v4.0.0 — Agent-Native Edition Depth Audit
- **Active Frameworks (`frameworks/`)**: 4 real working libraries (`ail_cli`, `ail_http`, `ail_serde`, `ail_testing`); 9 placeholder frameworks moved to `archive/experimental/`.
- **Agent Tooling**: `AIL_SPEC_MINI.md` (1,048 BPE-proxy tokens), `ail check --json --compact` (41 tokens), `ail fix --all --json` (10/10 bug classes fixed with 0 LLM tokens, 10/10 idempotent), `ail map --compact` (< 500 tokens on `frameworks/`), `ail query <sym>` (< 100 tokens).
- **Correctness**: `@pre`/`@post` contracts (structured JSON `contract_failure` in debug/test, stripped in `--release`), `@prop(N)` seeded property tests (`--repro SEED`), zero-leak `f"..."` string interpolation, 134/134 unit & integration tests passing.
- **Benchmarks**: 15/15 identical-output tasks across AIL, Python, Rust, and C (`benchmarks/AGENT_EFFICIENCY.md`).

## v4.2.0 — Real-World Dogfooding, Capturing Closures & Native Core Depth Audit
- **Pure-AIL Dogfooding (`tools/ail_kv/main.ail`)**: Standalone CLI + HTTP/wire KV server (`GET`/`SET`/`DEL`/`COUNT`/`CLEAR`, `--self-test`, `@test` + 3 `@prop` suites) verified with 0 `-Wall -Wextra` warnings and 0 leaks/UB under ASan/LSan/UBSan; friction log in `audit/V42_FRICTION.md`.
- **Closures & HOFs**: Stack-allocated fat-pointer capturing closures (immutable `Copy` captures, non-escaping) + `.map()`/`.filter()`/`.fold()` verified under strict `gcc -std=c11 -Wall -Wextra -Werror` and ASan/LSan/UBSan (0 leaks).
- **Reverse-Mode Tensor AD**: 8-op tape (`matmul`, `add`, `sub`, `mul`, `relu`, `tanh`, `sum`, `mse`) verified `< 1e-5` (`max_err = 2.21551e-10`) vs central finite differences with 0 strict C11 warnings and 0 leaks.
- **`ailc-rs` Stage 3 (`rustc 1.63.0`)**: Full v4.2 syntax (`f"..."`, `fn = expr;`, struct shorthand, `launch`) + single-file symbol/arity static checker (`E0201`/`E0202`/`E0203`) with `check --compact-json` (28–35 BPE-proxy tokens/error, `<= 50`), passing on 34/34 AIL sources at `0.289 ms` in-process median (`1.22 ms` CLI wall-clock) on `tools/ail_kv/main.ail`.
- **Benchmarks & Spec**: `AIL_SPEC_MINI.md` at 637 BPE-proxy tokens (`< 650`); 15/15 benchmark outputs identical (`AIL=893` vs `Rust=951`, `C11=1,441`, `Python=642`).
