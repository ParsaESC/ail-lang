# AIL v1.0.0 — Honest Gaps, Limitations & Classification

This document separates what is **implemented & verified by execution**, **emitted but unexecuted in this sandbox**, and **experimental / spec-only**.

## 1. Compiler & Language Limitations
- **Compiler host implementation**: The full type-checker, MIR/LIR pipeline, and codegen backends live in Python 3 (`ailc/`). `ailc-rs` now implements a real Rust lexer (`ailc-lexer`) and real recursive-descent AST parser (`ailc-parser`, including full statement and expression parsing with JSON AST output), plus a zero-dependency native Rust multi-file HIR & import graph loader (`ailc-hir`, with canonical `use` resolution, cycle detection, transitive SHA-256 fingerprinting, prelude `Option`/`Result` injection, and cross-module symbol/arity checking) plus a zero-dependency full type checker & inference crate (`ailc-typeck`: generics/monomorphization, trait bounds & impl checks `E0205`, exhaustive ADT `match` `E0204`, contextual closure inference/capture/escape `E0403`/`E0603`, `?` propagation, and `@pre`/`@post` contract typing), plus a zero-dependency ownership/move/NLL borrow/`Send` checker and native idempotent auto-fixer (`ailc-borrow` + `ailc-rs fix --all --json`), leaving native C11/LLVM codegen in Rust as the final Phase 2 milestone.
- **Closures**: Stack-allocated fat-pointer closures (`|x| x + k`) with immutable `Copy` captures and contextual parameter inference are implemented and verified (0 leaks under ASan/LSan/UBSan, strict ISO C11). Escaping heap-allocated closures and mutable `FnMut`/`FnOnce` traits are not yet implemented.
- **Traits & Generics**: Static-dispatch traits (`trait` + `impl Trait for Type` + `<T: Trait>` bounds) and demand-driven monomorphized generics are implemented and verified. Dynamic trait objects (`dyn Trait` vtables) and associated types are not yet implemented.
- **Ownership & Lifetimes**: NLL last-use borrow expiry, move checking, loop-carried move detection, and `Send`/`Sync` capture checks are implemented. Explicit lifetime annotations (`'a`) on struct fields/function return references and interprocedural alias analysis are not yet implemented.
- **Autodiff**: Compile-time IR-level `@diff` forward-mode dual-number differentiation (`ailc/autodiff.py`) produces exact machine-precision derivatives for scalar `f64` functions, and `AilTape` provides exact reverse-mode AD on tensor computation graphs. Compiler-synthesized reverse-mode AD on arbitrary tensor control-flow graphs is not yet implemented; `ail_grad_scalar` / `ail_jvp_scalar` / `ail_hessian_scalar` remain finite-difference numerical helpers.
- **LLVM Backend**: Host `opt`/`llc` in this sandbox is Debian LLVM 14.0.6, so native `opt`/`llc` execution tests verify LLVM 14 typed-pointer mode while LLVM 15+ opaque-pointer mode (`options={"opaque_pointers": True}`) is verified structurally for clean `ptr` emission (not executed against an LLVM 17+ binary in this container).

## 2. Backend & Platform Verification Boundaries
- **Verified by execution on Linux x86_64**: Native ISO C11 backend (`gcc -std=c11`, including ASan + LSan + UBSan leak/UB verification), LLVM IR backend (`opt -passes=verify` -> `llc` -> native binary), WebAssembly 1.0 numeric/scalar subset (executed in Node.js V8), and `ailc-rs` native Rust frontend (`rustc 1.63.0`).
- **Emitted & cross-compiled, NOT executed**: Windows PE32+ `.exe`/`.dll` binaries via `x86_64-w64-mingw32-gcc` (no Windows OS or MSVC/WinUI/DX12 runtime in this Linux container).
- **Emitted only, NOT compiled or executed**: CUDA `.cu` and ROCm/HIP `.hip` device kernels (no `nvcc`, `hipcc`, or physical GPU in this container).
- **Not available in sandbox**: macOS/iOS/Android native SDK builds, physical GPU benchmarks, Windows kernel driver signing/WDM execution, LLVM 17+ toolchain binaries, `cargo`.

## 3. Framework & Stdlib Honesty
- **Working / minimal-working pure-AIL libraries (4)**: `ail_serde` (real `VecI64` byte-buffer round-trip ULEB128/ZigZag codec + ADT `DecodeResult` + rolling checksum), `ail_http` (ADT `RouteOutcome` + exhaustive `match` routing + status + capped exponential retry backoff), `ail_testing` (unit runner + deterministic PRNG property testing), `ail_cli` (argc/argv flag & subcommand parser).
- **Experimental / Spec-only frameworks (9)**: `ail_winui`, `ail_gui`, `ail_web`, `ail_spa`, `ail_game`, `ail_db`, `ail_rpc`, `ail_plugin`, `ail_ml` remain experimental/spec-only prototypes without real OS GUI, browser DOM, SQL storage engine, or network RPC runtimes.
- **Stdlib**: Core runtime-backed modules (`std::io`, `std::alloc`, `std::sync`, `std::math`, `std::tensor`, `std::test`, `std::collections`) call real C11 runtime primitives; Windows/OS-specific binding modules (`std::windows::*`) are spec-only FFI declarations until linked on Windows.


## v4.0.0 Honest Status & Remaining Gaps

### Resolved in v4.0.0
- Quarantined the 9 experimental placeholder frameworks (`ail_winui`, `ail_gui`, `ail_web`, `ail_spa`, `ail_game`, `ail_db`, `ail_rpc`, `ail_plugin`, `ail_ml`) out of `frameworks/` into `archive/experimental/`.
- Separated runtime-backed `stdlib/*.ail` from OS-specific spec-only `stdlib/windows/*` in `stdlib/README.md`.
- Added `AIL_SPEC_MINI.md` (1,048 BPE-proxy tokens, `< 1,200` tokens), `ail check --json --compact`, 10-class idempotent `ail fix --all --json`, `ail map --compact`, `ail query <symbol>`, `@pre`/`@post` contracts (stripped in `--release`), `@prop` deterministic counterexamples, `f"..."` string interpolation, SHA-256 incremental check cache, and `ailc-rs check --compact-json` + `map`.
- Added 15-task objective multi-language benchmark (`benchmarks/AGENT_EFFICIENCY.md` & `AGENT_EFFICIENCY.json`) verifying identical outputs across AIL, Python, Rust, and C.

### Remaining Known Gaps (Honest)
1. **Python-hosted full compiler**: `ailc/` (HIR, MIR, LIR, C11/LLVM/WASM codegen) is still written in Python. `ailc-rs` covers lex + parse + AST JSON + `--compact-json` syntax check + `map`, not typechecking or codegen yet.
2. **Pretraining familiarity & spec overhead**: LLMs already know Python, Rust, and C with 0 spec tokens; AIL requires injecting `AIL_SPEC_MINI.md` (~1,048 tokens), which only amortizes over multi-file/multi-turn sessions.
3. **Raw token count vs Python/Rust**: Across the 15 benchmark tasks, AIL uses 1,131 tokens vs Python (642), Rust (951), and C (1,441). AIL beats C on source conciseness and beats `rustc`/`gcc` decisively on diagnostic JSON tokens (41 vs 745 / 283) and zero-token auto-fixing, but Python remains shorter for small untyped scripts.
4. **C stdlib identifier collisions**: User functions emitted to C11 share the C namespace with `<stdlib.h>` (e.g., naming a user function `bsearch` collides with C's `bsearch`); full user-function prefix mangling (`__ail_fn_*`) is deferred to v4.1.
5. **Windows PE32+ binaries**: Cross-compiled via MinGW on Linux; never executed on real Windows hardware in this sandbox.

## v4.1.0 Honest Status & Remaining Gaps

### Resolved in v4.1.0
- **Transitive Import Cache Soundness (`ailc/pipeline.py`)**: `_CHECK_CACHE` now stores canonical transitive imported file paths with `(mtime_ns, size, sha256)` fingerprints and hashes `search_paths`, `LANGUAGE_VERSION`, and `release` in `_compute_check_key`. Editing an imported module invalidates the cache immediately.
- **Nested Escaped Quotes & Braces in `f"..."` (`ailc/parser.py`)**: `_parse_fstring` tracks quoted strings, escapes, and brace nesting depth inside `{...}`, rejecting malformed interpolations (`{}`, unclosed `{`, stray `}`) with `E0002`.
- **C11 `<stdlib.h>` Symbol Collision Safety (`ailc/codegen/c_backend.py`)**: All non-`extern "C"` user functions are prefix-mangled (`__ail_fn_<name>`), so `fn bsearch`, `fn atoi`, `fn qsort`, `fn exit`, `fn div`, `fn rand` compile cleanly under `gcc -std=c11 -Wall -Wextra`.
- **Source Token Density Below Rust**: Added concise `fn name(...) -> T = expr;`, shorthand struct init (`Point { x, y }`), contextual closure param type inference (`|x| x * 2`), and zero-cost `static inline` helpers (`min`, `max`, `clamp`, `vec_sum`, `vec_min`, `vec_max`, `Vec*.sum/min/max()`). Across all 15 benchmark tasks, AIL dropped from **1,131** to **893** BPE-proxy tokens (beating **Rust 951** and **C11 1,441**).
- **Spec Compression**: Compressed `AIL_SPEC_MINI.md` from **1,048** to **601** BPE-proxy tokens (`485.0` chars/4, strictly `< 650`).
- **Tooling & Portability**: `ail fix` preserves inline/block comments and Windows `\r\n` line endings idempotently; `ail check --json --compact` includes `fix` hints within `<= 50` tokens per error; `ail test` appends `.exe` on Windows; optional host-toolchain tests (`opt`/`llc`, `mingw-w64`) skip cleanly when absent.

### Remaining Known Gaps (Honest)
1. **Python-hosted full compiler**: `ailc/` (HIR, MIR, LIR, C11/LLVM/WASM codegen) remains Python-hosted; `ailc-rs` covers lex + parse + AST JSON + `--compact-json` syntax check + `map`, not typechecking or codegen yet.
2. **Pretraining familiarity & spec overhead**: LLMs know Python, Rust, and C with 0 spec tokens; AIL still requires `AIL_SPEC_MINI.md` (now 601 tokens), which amortizes over multi-file/multi-turn sessions.
3. **Raw token count vs Python**: AIL v4.1.0 (893 tokens) now beats Rust (951) and C11 (1,441), though dynamically typed Python (642) remains shorter for small untyped scripts.
4. **Sandbox host toolchain note**: On the recreated sandbox VM, `rustc`'s shared library (`librustc_driver`) and optional `opt`/`llc`/`mingw-w64` binaries are absent; `benchmarks/run_agent_efficiency.py` preserves the verified v4.0.0 `rustc 1.63.0` measurements for unchanged `main.rs` files and the 3 optional-toolchain tests skip cleanly (141/144 passed, 3 skipped, 0 failed).

## v4.2.0 Honest Status & Remaining Gaps

### Resolved in v4.2.0
- **Real-World Pure-AIL Dogfooding (`tools/ail_kv/main.ail`, `audit/V42_FRICTION.md`)**: Built a standalone CLI + HTTP/wire KV server purely in AIL and fixed 5 real friction points hit during development: added zero-leak string/hash/parse builtins (`str_starts_with`, `str_find`, `str_slice`, `str_byte_at`, `str_is_i64`, `str_parse_i64`, `str_hash`) and `Vec*::clear()`, improved `f"..."` single-brace JSON repair hints, validated invalid `compile_source` modes (`E0603`), and eliminated `-Wunused-variable` warnings on `match` payload bindings.
- **Environment-Capturing Closures & Higher-Order Combinators**: Implemented stack-allocated fat-pointer closures with immutable `Copy` captures, contextual parameter inference, and zero-leak `.map()` / `.filter()` / `.fold()` (`vec_map`, `vec_filter`, `vec_fold`), with static safety checks (`E0401`, `E0402`, `E0403`, `E0603`), strict `gcc -std=c11 -Wall -Wextra -Werror`, and 0 leaks under ASan/LSan/UBSan.
- **Minimal Reverse-Mode Tensor AD (8 Ops)**: Completed tape-based reverse-mode tensor AD across `matmul`, `add`, `sub`, `mul`, `relu`, `tanh`, `sum`, and `mse` with `&Tensor` auto-deref in `ad_var`. Verified `max_err = 2.21551e-10` (`< 1e-5`) vs central finite differences, 0 strict C11 warnings, and 0 leaks under ASan/LSan/UBSan.
- **`ailc-rs` Stage 3 Native Frontend (`rustc 1.63.0`)**: Added `f"..."`, `fn = expr;`, uppercase struct shorthand, `Expr::Launch`, and single-file symbol/arity static checking (`E0201`, `E0202`, `E0203`) with `check --compact-json` (`28–35` BPE-proxy tokens/error, `<= 50`), passing on `34 / 34` AIL sources (`0.289 ms` in-process median on `tools/ail_kv/main.ail`).

### Remaining Known Gaps (Honest)
1. **Closures — Non-Copy / Mutable / Escaping Captures**: Capturing closures currently support immutable `Copy` captures and non-escaping usage (stack-allocated env structs); heap-allocated escaping closures, mutable `FnMut` captures, and capturing non-`Copy` heap handles (`VecI64`/`Tensor`) are explicitly rejected with `E0403`/`E0603`.
2. **No Owned Heap `String` / `VecStr` / `HashMap` Yet**: String helpers (`str_slice`, `f"..."`) use the zero-leak 32-slot thread-local ring buffer; `tools/ail_kv` stores string keys by 64-bit FNV-1a hash in parallel `VecI64` buffers (documented in `audit/V42_FRICTION.md`).
3. **Python-Hosted Full Compiler**: Full HIR typechecking, borrow checking, MIR/LIR, and C11/LLVM/WASM codegen remain in Python (`ailc/`). `ailc-rs` now covers Stage 3 (lex + parse + AST JSON + single-file symbol/arity checking + compact JSON), not full type inference or codegen yet.
4. **Optional Host Toolchains**: `opt`/`llc` (LLVM) and `x86_64-w64-mingw32-gcc` (MinGW) are not installed on this sandbox host, so those 3 optional-toolchain tests skip cleanly while all 154 active tests pass.

## v4.3.0 Honest Status & Remaining Gaps

### Resolved in v4.3.0
- **Adversarial Hardening (6 Independent v4.2.0 Audit Fixes)**:
  1. `ail check --json --compact` and `ailc-rs` strip optional leading UTF-8 BOM cleanly and always exit with code `1` on any `"ok": false` diagnostic (including `E0001`).
  2. Eliminated dead duplicate closure emission (`struct __ail_env_*` / `__ail_fn___ail_closure_*`) in nested closures without explicit return types (`ailc/hir.py`).
  3. Accurate `E0403` diagnostic message and hint on mutating captured outer variables inside closures (explains immutable `Copy` snapshots instead of suggesting `let mut`).
  4. Hardened `ail_str_is_i64` / `ail_str_parse_i64` to reject leading whitespace (`isspace`) and `strtoll` `ERANGE` overflows.
  5. Added reverse-mode AD safety guards in `ail_ad_mse` / `AIL_OP_MSE` (`size == 0` abort) and `ail_ad_add`/`sub`/`mul` (shape mismatch abort).
  6. Cleaned up stale v3.3.0 header and closure summary in `GAPS.md`.
- **Owned RAII Collections (`VecStr` & `MapI64`)**: Added zero-leak heap-owned `VecStr` and open-addressing `MapI64` (`str -> i64` with exact `strcmp` equality and automatic rehash) to the C11 runtime, HIR, MIR drop elaboration, LIR, and C backend. Migrated `tools/ail_kv/main.ail` to `MapI64`, eliminating the FNV-1a collision workaround with 0 warnings under `gcc -std=c11 -Wall -Wextra -Werror` and 0 leaks/UB under ASan/LSan/UBSan.
- **`ailc-rs` Stage 4 Basic Type Checking**: Extended `ailc-rs` beyond Stage 3 symbol/arity checking with basic scalar, struct-field, struct-literal, enum-variant, call-argument, condition, and function return type checking emitting `--compact-json` (`<= 50` BPE-proxy tokens/error), verified 100% parity (`51 / 51`) across `examples/`, `tools/`, `frameworks/`, and `stdlib/`.

### Remaining Known Gaps (Honest)
1. **Python-hosted full compiler**: Full MIR borrow/move checking, LLVM/WASM/C11 codegen, and monomorphization remain Python-hosted in `ailc/`; `ailc-rs` now covers lex + parse + AST JSON + Stage 3 symbol/arity + Stage 4 basic type checking, not borrow checking or codegen yet.
2. **Escaping / mutable closures**: Stack-allocated closures take immutable `Copy` snapshots and cannot escape their defining frame or mutate outer bindings (`FnMut`/`FnOnce` heap environments deferred).
3. **Generic `HashMap<K, V>`**: `MapI64` covers `str -> i64` with exact owned string keys; general polymorphic `HashMap<K, V>` over arbitrary key/value types is not yet implemented.

## v4.9.0 Honest Status & Phase 2 (Prompt 8) Summary
- **`ailc-rs` Ownership, Move, NLL Borrow & `Send`/`Sync` Checker (`ailc-rs/ailc-borrow/`)**: Added zero-dependency `ailc-borrow` crate compiling directly via `rustc` in `ailc-rs/build.sh` with **0 errors and 0 warnings**. Implements non-`Copy` move tracking (`E0401`) across all compound expressions including `f"{v.len()}"` (`Expr::FString`), sound loop-carried move detection (`E0401`), NLL last-use borrow expiry & aliasing checks (`E0402`), immutability checks on bindings, fields, and mutating methods (`E0403`), and `spawn` non-`Send` capture rejection (`E0603`).
- **Native `ailc-rs fix <file> --all --json`**: Deterministic, idempotent native auto-fixer (missing `mut`, missing `;`, redundant `mut`) preserving inline/block comments and `
` line endings (second run reports `0` fixes / `changed: false`).
- **Differential Parity**: Verified `55 / 55` valid `.ail` files with `0` false positives (~1.0 ms median `ailc-rs` check latency) and negative parity vs Python `ailc` across `E0401`, `E0402` (plus valid NLL reuse), `E0403`, and `E0603` (`<= 50` BPE-proxy tokens/error, exit code `1`).
- **Remaining Phase 2 Roadmap Item**: Native C11/LLVM codegen & drop elaboration in `ailc-rs` (full compilation/execution still uses the Python `ailc/` backend until the final Phase 2 prompt).

## v4.8.0 Honest Status & Phase 2 (Prompt 7) Summary
- **`ailc-rs` Full Type Checker & Inference (`ailc-rs/ailc-typeck/`)**: Added zero-dependency `ailc-typeck` crate (compiles directly via `rustc` in `ailc-rs/build.sh` with zero external crates, zero `cargo`, and portable `wc -c` sizing). Implements demand-driven generic instantiation (`Option<T>`, `Result<T, E>`, user `<T>`), trait impl completeness & `<T: Trait>` bound checking (`E0205`), exhaustive ADT `match` checking (`E0204`) with payload bindings, contextual closure parameter inference + immutable `Copy` capture & escape checks (`E0403`, `E0603`), `?` propagation return-type validation (`E0201`), and `@pre`/`@post` boolean contract checking (with `result` bound in `@post`).
- **Differential Parity**: Verified `55 / 55` valid `.ail` files (`examples/`, `tools/`, `frameworks/`, `stdlib/`) and `14 / 14` negative diagnostic cases (`E0201`, `E0202`, `E0203`, `E0204`, `E0205`, `E0403`, `E0603`) matching Python `ailc check --json --compact` with exit code `1` and `<= 50` BPE-proxy tokens/error.
- **Remaining Phase 2+ Roadmap Items**: Full MIR move/NLL borrow checking (`E0401`/`E0402`) and native C11/LLVM codegen in `ailc-rs` remain slated for upcoming Phase 2 prompts; full compilation/execution still uses the Python `ailc/` backend.

## v4.7.0 Honest Status & Phase 2 (Prompt 6) Summary
- **`ailc-rs` Multi-File HIR & Transitive Import Graph (`ailc-rs/ailc-hir/`)**: Added zero-dependency `ailc-hir` crate (compiles directly via `rustc` in `ailc-rs/build.sh` with zero external crates and zero `cargo` dependency). Implements canonical multi-file `use` resolution (relative, `-I <dir>`, `stdlib/`, `frameworks/`), canonical deduplication, circular import rejection (`E0002`, exit code `1`), pure-Rust transitive SHA-256 fingerprinting, prelude `Option<T>` / `Result<T, E>` non-shadowing injection, `ailc-rs hir <file.ail> --json`, and cross-module `ailc-rs check --compact-json` (zero false `E0202` on imported symbols, `<= 50` BPE-proxy tokens/error).
- **Differential Parity & Performance**: Verified `55 / 55` differential parity between `ailc-rs check --compact-json` and Python `ailc check --json --compact` across `examples/`, `tools/`, `frameworks/`, and `stdlib/` (~1.0 ms median `ailc-rs` check latency).
- **Remaining Phase 2+ Roadmap Items**: MIR ownership/borrow checking and native C11/LLVM codegen in `ailc-rs` remain slated for upcoming Phase 2 prompts; full compilation/execution still uses the Python `ailc/` backend.

## v4.6.0 Honest Status & Phase 1 Freeze Summary
- **Language Surface, C ABI & SemVer Freeze (`docs/SPEC_1_0.md`)**: Core types, owned RAII collections (`String`, `Vec*`, `MapI64`, `Tensor`, `Arena`), `Option`/`Result` + `?`, `@pre`/`@post`, `@prop`, `@diff`, reverse-mode AD, core stdlib (`fs`, `env`, `process`, `time`, `json`, `net`), diagnostic codes (`E0001`–`E0603`), compact JSON schema, and C ABI rules are frozen at `v4.6.0`.
- **Dual License**: Repository root now includes `LICENSE-MIT`, `LICENSE-APACHE`, and dual-license `LICENSE` (`MIT OR Apache-2.0`).
- **`std::net` Hardening**: POSIX wait switched from `select()` to `poll()` (eliminating `FD_SETSIZE` UB on high fd numbers), `EINTR` retry loops added across POSIX `poll`, `accept`, `send`, and `recv`, and ephemeral `port == 0` binding + `net_tcp_local_port(fd)` added (`0..=65535`).
- **Remaining Phase 2+ Roadmap Items**: Full native codegen / MIR ownership checking in `ailc-rs` (currently Stage 4 static type + arity checking with 100% parity across all `.ail` sources) and live MinGW cross-compilation on Windows runners remain slated for Phase 2.

## v4.5.0 Honest Status & Remaining Gaps
- **Windows Runtime Header Guards (`runtime/src/ail_runtime.c`)**: All POSIX-only headers (`unistd.h`, `fcntl.h`, `sys/resource.h`, `sys/socket.h`, `sys/select.h`, `netinet/*`, `arpa/inet.h`, `dirent.h`, `sys/wait.h`) are guarded under `#ifdef _WIN32` / `#else`, and `<immintrin.h>` is guarded under `#if defined(__x86_64__) || defined(_M_X64)`. `ail_fs_read_string` checks `ferror(f)` and resets the buffer on read error (callers should check `fs_exists(path)` to distinguish missing/unreadable files from 0-byte files). Note: `x86_64-w64-mingw32-gcc` is not installed on the Linux release-verification host, so MinGW cross-compilation was not executed live here; Windows `#ifdef _WIN32` paths were audited statically.
- **Bounded, Allocation-Safe `std::json` (`stdlib/json.ail`)**: Strict RFC 8259 validator (`json_is_valid`), escaper (`json_escape`), and top-level object lookup (`json_has_key`, `json_get_str`, `json_get_i64`) with `AIL_MAX_JSON_DEPTH = 64` cap so deeply nested hostile inputs return `false`/empty with zero stack overflow, zero UB, and zero leaks.
- **Cross-Platform TCP (`std::net`, `stdlib/net.ail`)**: Blocking + timeout TCP sockets (`net_tcp_listen`, `net_tcp_accept`, `net_tcp_connect`, `net_tcp_send`, `net_tcp_recv`, `net_tcp_close`) with POSIX sockets and `#ifdef _WIN32` Winsock2 (`WSAStartup`). Legacy `ail_http_serve` is a portable POSIX `poll()` server (`-1` on `_WIN32`).

## v4.4.0 Honest Status & Remaining Gaps
- **Owned RAII `String` (`AilString`)**: Implemented across runtime, HIR, MIR (non-`Copy` move/borrow/immutability/closure-capture checks), LIR, C11 backend, and `ailc-rs` Stage 4. Supports arbitrary lengths (> 64 KB, no 4095-byte ring-buffer truncation) and arbitrary simultaneous live values (no 32-slot ring-buffer overwrite), with automatic `ail_string_free` on scope exit.
- **Core Stdlib (`std::fs`, `std::env`, `std::process`, `std::time`)**: Runtime-backed C11 primitives with `#ifdef _WIN32` / POSIX guards and pure-AIL wrappers in `stdlib/fs.ail`, `stdlib/env.ail`, `stdlib/process.ail`, and `stdlib/time.ail`. Note: `proc_run` invokes the system shell via C11 `system()`; callers must never pass untrusted shell input.
- **Legacy `str` helpers (`ail_vec_str_pop`, `ail_str_slice`, `ail_str_concat`)**: Kept for backward compatibility. `ail_vec_str_pop` and `ail_str_slice` still use thread-local ring buffers (4095-byte cap per slot) when returning borrowed `str`; use owned `String` for arbitrary-length or long-lived heap strings.

## v4.3.1 Honest Status & Remaining Gaps

### Resolved in v4.3.1
- **Critical `FStringExpr` Move/Borrow/NLL Soundness Fix (`ailc/mir.py`)**: Added `FStringExpr` traversal to `OwnershipChecker._check_expr` and `_collect_expr_idents` (plus `ClosureExpr` in `_collect_expr_idents` and `FStringExpr` in constant folding/simplification), closing the use-after-move bypass inside `f"..."` interpolations (`E0401`/`E0402`/`E0403`). Audited all other compound expressions (`TupleLitExpr`, `ArrayLitExpr`, `StructLitExpr`, `TryExpr`, `MatchExpr`, `IfExpr`, `CastExpr`, `AwaitExpr`, `LaunchExpr`) to verify complete coverage.
- **Defensive NULL Guard (`runtime/src/ail_runtime.c`)**: Added `if (!v) return;` at the top of `ail_vec_str_push`.
- **Collection Stress Verification**: Verified heavy `MapI64` insert/delete tombstone churn across multiple rehashes, empty string keys `""`, long strings, deep clone independence, and `VecStr` self-aliasing (`v.set(0, v.get(0))`, `v.push(v.get(0))` across `realloc`) with 0 warnings under strict `gcc -std=c11 -Wall -Wextra -Werror` and 0 leaks/UB under ASan/LSan/UBSan.

### Remaining Known Gaps (Honest)
1. **`ail_vec_str_pop` 4095-byte ring-buffer cap**: Because `str` is currently `const char*` (not a heap-owned RAII `String` value), `ail_vec_str_pop` copies the popped element into the thread-local 32-slot 4096-byte formatting ring buffer (truncating at 4095 bytes) before freeing the heap slot so the returned `const char*` remains leak-free. This cap will be eliminated when owned RAII `String` lands in `v4.4.0`.


## v4.10.0 Honest Status & Phase 2 (Prompt 9) Summary

- **Native Rust ISO C11 Backend (`ailc-rs/ailc-codegen/`)**: Added zero-dependency `ailc-codegen` crate compiling directly via `rustc` in `ailc-rs/build.sh` (0 external crates, 0 `cargo` dependency, 0 `rustc` warnings).
- **Strict ISO C11 + Zero-Leak RAII**: Emits strict ISO C11 (`0` warnings under `gcc -std=c11 -Wall -Wextra -Werror`) with `__ail_fn_<name>` user-function mangling (preventing `<stdlib.h>` collisions), C-like & tagged ADT enums, monomorphized `Option<T>`/`Result<T, E>` and generics, exhaustive `match`, `?` propagation, `f"..."` interpolation, `@pre`/`@post` contracts (JSON trap in debug, stripped under `--release`), `@diff` forward-mode dual-number AD (`_grad`, `_d0`, `_d1`, `grad_scalar`), capturing closures + `.filter().map().fold()` with zero dead duplicates, and RAII `__ail_live_*` drop flags for owned `String`, `Vec*`, `MapI64`, and structs containing owned fields (verified 0 leaks / 0 UB under ASan/LSan/UBSan).
- **CLI Commands**: Added `ailc-rs emit-c`, `ailc-rs build`, and `ailc-rs run` supporting `-o`, `--release`, `-I <dir>`, and program arguments.
- **Remaining Phase 2 Items**: `ailc-rs` native test runner (`ailc-rs test`), GPU `@kernel` CUDA/Vulkan codegen parity, and full Python-free distribution packaging (Prompt 10).


## v4.11.0 Honest Status & Phase 2 Complete Summary (Prompt 10)

- **Phase 2 Complete (`ailc-rs` Full Native Compiler Parity)**: `ailc-rs` now implements the complete zero-dependency native Rust compiler pipeline (`ailc-lexer` → `ailc-parser` → `ailc-hir` → `ailc-typeck` → `ailc-borrow` → `ailc-codegen` → `ailc-cli`) compiling directly via `rustc` in `ailc-rs/build.sh` with `0` external crates and `0` `cargo` dependency.
- **Reverse-Mode AD & Windows `.exe` Support**: Lowered `AilTape` and all reverse-mode AD builtins (`ad_tape_new`/`ad_tape_free`, `ad_var`, `ad_matmul`, `ad_add`, `ad_sub`, `ad_mul`, `ad_relu`, `ad_tanh`, `ad_sigmoid`, `ad_sum`, `ad_mse`, `ad_backward`, `ad_grad`, `ad_value`, `ad_scalar`, `ad_zero_grad`, `ad_sgd_step`) with central finite-difference gradient verification (`max_err < 1e-5`) and `0` leaks / `0` UB under ASan/LSan/UBSan. Added automatic `cfg!(windows)` `.exe` suffix in `ailc-rs build` and `ailc-rs run`.
- **Full Differential Parity Harness (`tests/test_v411_ailc_rs_parity.py`)**: Verified `55 / 55` repository-wide `.ail` check parity (`examples/`, `tools/`, `frameworks/`, `stdlib/`), end-to-end execution parity on runnable examples and `tools/ail_kv/main.ail --self-test`, and `1,050 / 1,050` seeded randomized valid + negative program parity against Python `ailc`.
- **Binary Size & Latency**: Stripped `ailc-rs` binary is `< 2 MB` (target `< 5 MB`) with median cold-start `check` latency `< 5 ms`.
- **Remaining Future Scope (Post-Phase 2)**: GPU `@kernel` CUDA/Vulkan backend parity in `ailc-rs`, native `ailc-rs test` runner, and Windows cross-compilation CI verification.

## v4.12.0 Honest Status & Remaining Gaps

### Resolved in v4.12.0
- **Built-in Native `ailc-rs mcp` Stdio MCP Server (`ailc-rs/ailc-mcp/`)**: Added a zero-dependency newline-delimited JSON-RPC 2.0 MCP server directly inside `ailc-rs` supporting `initialize`, `notifications/initialized`, `ping`, `tools/list`, and `tools/call` across 9 core tools (`ail_check`, `ail_fix`, `ail_hir`, `ail_map`, `ail_query`, `ail_emit_c`, `ail_build`, `ail_run`, `ail_spec_mini`), with strict stdout hygiene, hardened JSON parser (`MAX_JSON_DEPTH = 64`), compact JSON diagnostics (`<= 50` tokens/diag), and clean EOF exit `0`.
- **Agent IDE Setup Guide (`docs/MCP_SETUP.md`)**: Copy-paste 1-block MCP server configs for Claude Code, Cursor, Windsurf, and VS Code / Antigravity.

### Remaining Known Gaps (Honest)
1. **Transport**: `ailc-rs mcp` implements stdio JSON-RPC 2.0 transport (standard for local IDE/CLI agents); HTTP/SSE remote transport is not implemented.
2. **Closures & Dynamic Traits**: Stack-allocated `Copy`-capture closures and static-dispatch traits are supported; heap escaping closures (`FnMut`/`FnOnce`), `dyn Trait` vtables, and explicit `'a` lifetimes remain out of scope for 1.x.
3. **Optional Host Toolchains**: CUDA `.cu`, ROCm `.hip`, and native Windows execution are not executed in this Linux container.

## v4.13.0 Honest Status & Remaining Gaps

### Resolved in v4.13.0
- **Built-in Native `ailc-rs lsp` Stdio Language Server (`ailc-rs/ailc-lsp/`)**: Added a zero-dependency LSP 3.17 language server compiling directly via `rustc` (reusing `ailc-mcp`'s bounded JSON parser), implementing `Content-Length` stdio framing, full document sync (`didOpen`/`didChange`/`didSave`/`didClose`), live `publishDiagnostics` from `ailc-hir` + `ailc-typeck` + `ailc-borrow`, `textDocument/definition` (local & imported), `textDocument/hover`, `textDocument/codeAction` (quick-fixes via `ailc-borrow`), `textDocument/documentSymbol`, and clean `shutdown` -> `exit` (`0`).
- **VS Code / Cursor Extension (`extensions/vscode-ail/`)**: Added clean extension manifest (`package.json`), TextMate grammar (`syntaxes/ail.tmLanguage.json`), `language-configuration.json`, stdio launcher (`extension.js`), and `README.md` with zero bundled `node_modules/`.

### Remaining Known Gaps (Honest)
1. **LSP Incremental Sync & Completions**: `ailc-rs lsp` uses full document sync (`textDocumentSync: 1`) and covers diagnostics, definition, hover, quick-fix code actions, and document symbols; incremental text edits (`change: 2`), autocomplete (`textDocument/completion`), and semantic tokens are not yet implemented.
2. **Closures & Dynamic Traits**: Stack-allocated `Copy`-capture closures and static-dispatch traits are supported; heap escaping closures (`FnMut`/`FnOnce`), `dyn Trait` vtables, and explicit `'a` lifetimes remain out of scope for 1.x.
3. **Optional Host Toolchains**: CUDA `.cu`, ROCm `.hip`, and native Windows execution are not executed in this Linux container.

## v4.14.0 Honest Status & Remaining Gaps (Phase 3 Complete)

### Resolved in v4.14.0
- **Phase 3 (Agent-Native DX) Complete**: Combined native `ailc-rs mcp` stdio MCP server (v4.12.0), native `ailc-rs lsp` stdio Language Server + VS Code/Cursor extension (v4.13.0), and built-in zero-dependency project/package manager `ailc-pkg` (v4.14.0) inside a single stripped zero-crate Rust binary (`ailc-rs`).
- **Project Scaffolding, `ail.toml` & Reproducible `ail.lock` (`ailc-rs/ailc-pkg/`, `docs/PROJECTS.md`)**: Added `ailc-rs init <name> [--template cli|lib]` (refuses non-empty directories), strict minimal `ail.toml` parser (`[package]`, `[dependencies]` local path deps, `[build]`) rejecting malformed manifests with `E0501`, deterministic transitive SHA-256 `ail.lock` (`ailc-rs lock`), strict `--locked` tamper verification, and workspace-aware `check`/`build`/`run` (both CLI and MCP).

### Remaining Known Gaps (Honest)
1. **Remote Registry Dependencies**: `ail.toml` and `ail.lock` support local path dependencies (`{ path = "...", version = "..." }`) with transitive SHA-256 locking; remote HTTP/git registry fetching is intentionally deferred to a future network-package milestone.
2. **LSP Incremental Sync & Completions**: `ailc-rs lsp` uses full document sync (`textDocumentSync: 1`) covering diagnostics, definition, hover, quick-fix code actions, and document symbols; incremental sync and autocomplete are not yet implemented.
3. **Closures & Dynamic Traits**: Stack-allocated `Copy`-capture closures and static-dispatch traits are supported; heap escaping closures (`FnMut`/`FnOnce`), `dyn Trait` vtables, and explicit `'a` lifetimes remain out of scope for 1.x.
4. **Optional Host Toolchains**: CUDA `.cu`, ROCm `.hip`, and native Windows execution are not executed in this Linux container.

## v4.15.0 Honest Status & Remaining Gaps

### Resolved in v4.15.0
- **3 Production-Grade Pure-AIL Dogfood Apps (`apps/kv_server`, `apps/log_analyzer`, `apps/mlp_trainer`)**: Scaffolded via `ailc-rs init`, locked with deterministic `ail.lock`, built via `ailc-rs build --locked` (`0` warnings under strict `gcc -std=c11 -Wall -Wextra -Werror`), and verified via `--self-test` under ASan/LSan/UBSan (`ASAN_OPTIONS=detect_leaks=1`, `0` leaks, `0` UB):
  1. `apps/kv_server`: Persistent loopback TCP/JSON key-value server (`127.0.0.1:0` ephemeral port, PUT/GET/DEL/PERSIST/RELOAD over real TCP).
  2. `apps/log_analyzer`: High-speed CLI JSON-lines log analyzer (`VecStr`, `MapI64`, capturing closures `.map().filter().fold()`, `@pre`/`@post` contracts).
  3. `apps/mlp_trainer`: Reverse-mode tensor AD 2-layer MLP trainer (40 SGD steps, `loss` drops from `0.786` to `2.53e-5`, central finite-difference `max_err = 1.58e-11 < 1e-5`).
- **Dogfooding Friction Fixes (`audit/V415_FRICTION.md`)**: Added zero-leak `str_split_lines(s: str) -> VecStr` across `runtime/`, `ailc-rs`, and `ailc/` (handling `
` and `
`), and documented `tensor_zeros`/`tensor_get`/`tensor_set`/`tensor_clone` in `AIL_SPEC_MINI.md` (`< 650` tokens).

### Remaining Known Gaps (Honest)
1. **Collection Iteration Ergonomics**: Iterating `VecStr`/`VecI64` still uses indexed `for i in 0..v.len()` rather than `for item in v` iterator syntax.
2. **Remote Registry Dependencies**: `ail.toml`/`ail.lock` support local path dependencies with transitive SHA-256 locking; remote HTTP/git registries are not yet implemented.
3. **Optional Host Toolchains**: CUDA `.cu`, ROCm `.hip`, and native Windows execution are not executed in this Linux container.

## v4.16.0 Honest Status & Remaining Gaps (Phase 4 Complete)

### Resolved in v4.16.0
- **Phase 4 Complete**: Fixed all 3 dual-compiler divergences between Python `ailc` and Rust `ailc-rs` (`&mut T` -> `&T` auto-reborrow without `&&mut T`, 1-arg `assert(cond)` and 2-arg `assert(cond, msg)` parity, and bare `Tensor` + `Tensor<f64, [R, C]>` + `ad_tape_new`/`ad_tape_free` parity). All 3 dogfood apps (`apps/kv_server`, `apps/log_analyzer`, `apps/mlp_trainer`) now compile and produce byte-for-byte identical `--self-test` outputs under both compilers.
- **20-Task Multi-Language Agent Efficiency Benchmark (`benchmarks/AGENT_EFFICIENCY.md`, `benchmarks/AGENT_EFFICIENCY.json`, `audit/V416_AGENT_EVAL.md`)**: Expanded from 15 to 20 real tasks (adding owned `String` + `std::fs`, `VecStr` + `str_split_lines` + `MapI64`, `std::json` parse/escape, loopback `std::net` TCP echo, and reverse-mode AD gradient check) with 20/20 identical outputs across AIL (`1,539` tokens, `0.80 ms` median runtime), Python (`1,104` tokens, `10.32 ms`), Rust (`1,640` tokens, `1.15 ms`), and C11 (`2,330` tokens, `0.72 ms`).

### Remaining Known Gaps (Honest)
1. **Pretraining Familiarity & Spec Cost**: LLMs already know Python/Rust/C11 with `0` spec tokens; AIL requires `AIL_SPEC_MINI.md` (~603 BPE-proxy tokens), which amortizes across multi-file/multi-turn sessions.
2. **Remote Package Registry & Collection Iterators**: `ail.toml`/`ail.lock` support local path dependencies; remote HTTP/git registries and `for item in vec` iterator syntax are deferred beyond v4.16.0.
3. **Optional Host Toolchains**: CUDA `.cu`, ROCm `.hip`, and native Windows execution are not executed in this Linux container.

## v4.17.0 (Phase 5 — Prompt 16: Hardening, Fuzzing & <=45-Token Diagnostics)
- **Resolved**:
  - Added explicit bounded recursion & depth caps (`MAX_PARSE_DEPTH = 128`, `MAX_EXPR_DEPTH = 128`, `MAX_FSTRING_DEPTH = 16`, `MAX_JSON_DEPTH = 64`) across `ailc-rs`, Python `ailc`, MCP/LSP, and `std::json` C11 runtime (clean `E0002`, exit `1`, zero panics/stack overflows).
  - Fixed UTF-8 multi-byte char-boundary slicing panic in `ailc-rs/ailc-lexer` on 2/3-char operators and UTF-8 string decoding.
  - Added `tools/fuzz_ailc_rs.py` + `ailc-rs fuzz-batch` exercising `100,000+` deterministic hostile/mutated inputs across lexer/parser/typeck/borrow/codegen, `ailc-rs fix`, MCP/LSP JSON-RPC framing, and C11 `std::json` under ASan/LSan/UBSan (`0` crashes, `0` leaks, `0` UB).
  - Tightened compact diagnostic JSON to `30–36` BPE-proxy tokens (`<= 45` target, down from `54` in v4.16.0) across both `ailc-rs` and Python `ailc`.

## v4.18.0 (Phase 5 — Prompt 17: Native Multi-OS CI Matrix + Integer-Literal Overflow Check)
- **Resolved**:
  - Rejected out-of-range `i64` integer literals (`> 9223372036854775807`, `< -9223372036854775808` negated, and 200-digit / overflow hex literals) cleanly with `E0002` (compact JSON, exit code `1`) in both Python `ailc` and Rust `ailc-rs`.
  - Added zero-cargo Windows PowerShell builder `ailc-rs/build.ps1` mirroring `ailc-rs/build.sh` crate-for-crate (`target/ailc-rs.exe`).
  - Upgraded `.github/workflows/ci.yml` to a native 3-OS matrix (`ubuntu-latest` x86_64, `windows-latest` x86_64, `macos-latest` aarch64) covering `ailc-rs` native builds, `unittest` suite, strict C11 + ASan/LSan/UBSan on all 3 `apps/`, Winsock2/`std::fs`/`std::time` smoke on Windows, fuzz smoke, and `scripts/verify_release.py`.
  - Added zero-dependency cross-platform release gate `scripts/verify_release.py`.
- **Honest Verification Boundary**:
  - Linux `x86_64` CI steps (including `ailc-rs`, full `unittest` suite, strict C11 + ASan/LSan/UBSan on all 3 apps, fuzzing, and `scripts/verify_release.py`) are executed and verified directly in this sandbox; `windows-latest` and `macos-latest` CI jobs are defined and structurally audited here and execute natively on GitHub Actions runners.

## v4.19.0 (Phase 5 Complete — Prompt 18: Security Audit, Runtime Overflow Hardening & Reproducible Checksums)
- **Resolved**:
  - Truncated huge overflowed integer literals (`> 24` chars) in `E0002` messages across both Python `ailc` and Rust `ailc-rs` so hostile 200-digit literals stay `<= 45` BPE-proxy tokens in compact JSON diagnostics.
  - Hardened `runtime/src/ail_runtime.c` with explicit overflow/negative guards before allocations in `ail_tensor_zeros`, `ail_tensor_fill`, `ail_string_reserve`, `ail_string_with_capacity`, `ail_vec_i64_push`, `ail_vec_f64_push`, and `ail_vec_str_push` (verified under ASan/LSan/UBSan: clean `ail_panic`, `0` UB, `0` leaks).
  - Hardened `ailc-pkg` manifest validation to reject invalid `package.name`, `build.entry` `..`/absolute/NUL escapes, and `dependencies` absolute/NUL/multi-level `../..` traversals.
  - Added root `SECURITY.md` (supported versions, vulnerability reporting, honest threat model including `proc_run` shell-injection warning, sandboxing guidance, `std::json`/`std::net` limits) and deterministic `scripts/gen_checksums.py` (`SHA256SUMS` generator & verifier).
  - Enhanced `scripts/verify_release.py` to invoke Python with `-B` / `PYTHONDONTWRITEBYTECODE=1` and report exact `apps_compile` failure details.
- **Phase 5 Status**: Complete (v4.17.0 fuzzing + depth caps + `<=45`-token diagnostics, v4.18.0 multi-OS CI matrix + `build.ps1` + `i64` literal overflow + `verify_release.py`, v4.19.0 runtime overflow hardening + `SECURITY.md` + `gen_checksums.py`).

## v1.0.0-rc1 (Phase 6 — Prompt 19: Zero-Friction Distribution, Installers & Public Docs)
- **Added**:
  - Cross-platform zero-cargo installers (`scripts/install.sh` for Linux/macOS, `scripts/install.ps1` for Windows PowerShell) with `--from-source` and `--verify-sha256` support, plus zero-cargo Homebrew formula template (`packaging/homebrew/ail.rb`).
  - Public launch documentation: rewritten `README.md` (5-minute quickstart + honest 20-task benchmark table), `docs/INTEROP.md` (C ABI & Python `ctypes`), and `CHANGELOG.md` (`v3.1.0` -> `v1.0.0-rc1`).
  - Native `ailc-rs --version` / `-V` flag and synchronized `1.0.0-rc1` version across Python `ailc`, `ailc-rs`, `AIL_SPEC_MINI.md`, and `GAPS.md`.

## v2 Phase 1 — Honesty Fixes (branch `feat/v2-python-free-selfhost`, 2026-12-29)

- **Unknown attributes no longer silently pass**: ailc-rs previously skipped
  every attribute except `@pre`/`@post`/`@diff`. Now unknown attributes are a
  hard `E0002` error (exit 1, compact-JSON shape unchanged), and
  known-but-unimplemented `@derive`/`@test`/`@prop`/`@bench`/`@kernel` error
  as "not yet supported in ailc-rs (planned for v2 Phase 2)". `@pre`/`@post`
  require a parenthesized condition, `@diff` takes no arguments,
  `@pre`/`@post`/`@diff` are fn-only, and attributes on impl methods error
  (contracts/diff are not carried on methods yet). By design this makes
  `examples/05_generic_library` (`@derive`), `examples/07_gpu_kernel`
  (`@kernel`), and `tools/ail_kv` (`@prop`/`@test`) fail `ailc-rs check`
  until Phase 2 implements those attributes; the other 58 repo `.ail` files
  under `examples/ apps/ stdlib/ tools/ frameworks/` still pass. Regression
  coverage: `tests-rs/check_honesty.sh` (12 cases).
- **`spawn`/`async` are sequential, and now say so**: `spawn` bodies execute
  inline in the C11 backend (not on a thread) and `async fn`/`.await` are
  parsed but never lowered. Because `examples/03_async_web_server` and
  `examples/04_systems_program` rely on the current sequential behavior,
  Phase 1 keeps the behavior and emits loud stderr warnings from
  `check`/`build`/`run`/`emit-c` (`W0601` spawn, `W0602` async/await; exit
  code unchanged, `--compact-json` stdout unaffected). Real threads/async
  are not implemented. MCP/LSP do not surface these warnings yet.
- **Auto-fix scope correction**: the native Rust auto-fixer covers 3 fix
  classes (missing semicolon, missing `mut`, redundant `mut`), not 10. The
  10-class figure belongs to the Python compiler being retired in Phase 2.
- **Spec-mini advertises commands ailc-rs does not have yet**:
  `AIL_SPEC_MINI.md` lists `ail test`, `ail fmt --check`, and `ail query SYM`;
  none exist in the Rust CLI today (they are Python-compiler commands).
  Treat spec-mini's command list as aspirational until Phase 2 ports or
  removes them.

## v2 Phase 2 slice 1 — native `test`/`fmt`/`lint` (2026-12-29)

- **`ailc-rs test [file-or-dir] [--json] [--repro SEED]` is native now**:
  `@test`/`@prop(n)` parse with signature validation (test fns take no
  args; prop fns return `bool` with scalar params), compile through the
  C11 backend in test mode, and run with per-case process isolation.
  Prop generation matches the Python compiler (splitmix64, seed env
  `AIL_TEST_SEED`, default 20261220, edge values first, then -1000..=1000,
  state = seed XOR crc32(fn name)); failures report the counterexample as
  `{"prop_failure":{...}}` JSON. Test/prop fns are emitted as ordinary
  functions in normal builds and simply never called by the entrypoint
  (Python exe-mode parity). Verified: `tools/ail_kv/main.ail` 4/4 pass;
  fixtures in `tests-rs/fixtures/` cover passing, failing, isolation, and
  counterexample reporting via `tests-rs/check_toolchain.sh`.
- **`ailc-rs fmt [file-or-dir|-] [--check] [--json]` is native now**
  (new `ailc-tools` crate): canonical 4-space brace-depth formatting,
  idempotent across the whole repo corpus, comments/strings preserved,
  stdin mode via `-`. The repo itself was not reformatted in this slice.
- **`ailc-rs lint [file-or-dir] [--json] [--deny-warnings]` is native
  now**: W0001 snake_case fns, W0002 PascalCase structs, W0003
  never-mutated `mut`, W0004 unused locals, same codes/messages as
  Python `ailc/lint.py`.
- **Still pending**: `@derive`, `@bench`, `@kernel` remain hard `E0002`
  errors ("not yet supported"); `examples/05_generic_library` and
  `examples/07_gpu_kernel` are the only corpus files failing `check`
  (59/61 pass). `ail query` remains MCP-only, so spec-mini no longer
  advertises it as a CLI command.

## v2 Phase 2 slice 2 — native `@derive`/`@bench`, widened auto-fix (2026-12-29)

- **`@derive(Debug, Clone, Eq, Serialize)` is native now** (struct-only;
  unknown derive names and `@derive` on non-structs are hard `E0002`).
  Expansion mirrors Python `ailc/macros.py`: `debug_print()` prints
  `Name { f: v, ... }` (collection fields as `[len=N]`), `clone()` deep-
  clones owned fields (new runtime `ail_vec_i64_clone`/`ail_vec_f64_clone`
  plus existing String/VecStr/Map clones), `eq(other)` compares field-wise
  (String by content, Vec by length + elements; `other` is borrowed
  `&Name`, unlike Python's by-value param, so owned structs are neither
  moved nor double-dropped — call sites identical), and `schema_json()`
  returns exactly `{"struct":"Name","fields":"a,b"}`. A user-written impl
  method wins over a generated one with the same name.
  `examples/05_generic_library` now checks/builds/runs in ailc-rs with
  byte-identical output to the Python compiler.
- **`@bench` + `ailc-rs bench [file-or-dir] [iters] [--json]` are native
  now**: bench fns take no arguments (validated like `@test`), compile in
  release bench mode, and run per-bench isolated with warmup
  (iters/10, clamped 1..=1000) plus timed iterations reporting ns/iter.
  The pre-v2 check-timing behavior moved to `ailc-rs bench --check
  <file> [iters]` (`{"mode":"check",...,"median_ms":...}`).
- **Auto-fix widened from 3 to 10 classes** (Python `fix_source` parity):
  missing `;`, missing `mut`, redundant `mut`, use-after-move ->
  `.clone()` at the move site, missing return (new typeck `E0201`
  "may exit without returning" diagnostic; fix inserts `return <var>;`
  or a typed default), non-exhaustive match stub arms (enum payload
  bindings and bool), missing struct field with typed default, typo
  rename via Levenshtein <= 2 (function and field names), and missing
  stdlib import (`use std::<module>;` from the Python symbol index).
  Each fix is idempotent and preserves comments/CRLF; `--json` reports
  `fixes_applied` actions. Fixtures: `tests-rs/fixtures/fix_*.ail`.
- **Still pending**: `@kernel` remains a hard `E0002` error
  ("not yet supported"; CUDA/ROCm backends are retiring, not porting).
  `examples/07_gpu_kernel` is now the only corpus file failing `check`
  (60/61 pass).

## v2 Phase 2 slice 3 — agent-core commands native (2026-12-29)

- **`explain`/`index`/`context`/`query`/`refactor rename`/`verify`/`repl`
  are native in ailc-rs now** (core in `ailc-tools`, ported from Python
  `ailc/agent_tools.py` + `ailc/repl.py`): `explain <CODE> [--json]` covers
  E0001-E0603 plus W0001-W0004/W0403/W0601/W0602 (Python catalog lacked the
  W codes; E0501 corrected to the ailc-rs package-manifest meaning), with
  edit-distance suggestion on unknown codes. `index [dir] [--json]` emits
  compact symbol + call-graph JSON (signatures, spans, imports) plus the
  HIR module graph/fingerprint when an entry file resolves; human summary
  without `--json`. `context [dir] [--out FILE]` generates deterministic
  `AIL.agent.md` content (stable ordering, no timestamps; stdout by
  default). `query <symbol> [dir] [--json]` is CLI parity for the former
  MCP-only query (exact symbol, def/sig/callers/callees). `verify
  [file-or-dir] [--json]` is the fmt-check + lint + check gate with
  per-stage JSON. `repl` persists `let` bindings and fn/struct/enum/
  trait/const/use declarations, supports `:help`/`:reset`/`:quit`, and
  scripted stdin (prompt only on a terminal).
- **`refactor rename <file> <old> <new> [--dry-run] [--json]` is
  scope-aware** (token-based): strings/comments untouched, field/method
  positions (`.old`, `old:`) skipped, shadowed locals/params/for-vars/
  closure params skipped to the end of their brace block, f-string
  `{old}` interpolations renamed, collisions with existing top-level
  names refused, result re-parsed before writing. Single-file only;
  cross-file rename is not implemented. **`refactor extract` remains
  pending**: Python never shipped it (docstring only in
  `ailc/agent_tools.py`), so there is no semantics to port faithfully yet.
- **MCP gained `ail_explain`, `ail_index`, `ail_verify`, `ail_context`**
  (13 tools total) returning the same compact JSON/markdown; stdout
  hygiene unchanged. `ailc-mcp` now depends on `ailc-tools`
  (build.sh/build.ps1 updated in parity).
- **Known checker hole found via REPL**: the frontend rejects undefined
  functions but not undefined *variables* (`println(y)` checks ok, then
  fails in C compilation). The REPL guards this locally (clean E0202);
  a proper frontend fix is still pending and was out of this slice.
- Spec-mini CLI section now lists only real ailc-rs commands
  (2,590 chars, ~648 BPE-proxy tokens, under the 650 budget).
- **Still pending**: `@kernel` hard `E0002` (retiring, not porting);
  `examples/07_gpu_kernel` remains the only corpus file failing `check`.

## v2 Phase 2 slice 4 — undefined vars, frozen cases, native fuzz (2026-12-29)

- **Undefined variables are `E0202` now** (typeck, scope-correct):
  locals/params/for-vars/closure params+captures/match bindings, consts
  (incl. const initializers), fns-as-values, bare enum variants, and type
  names resolve; field/method names never false-positive. F-string
  interpolations and assign targets (incl. field/index objects) are
  checked too. Corpus sweep unchanged: 60/61 pass, only
  `examples/07_gpu_kernel` (`@kernel`) fails. Fixture
  `tests-rs/fixtures/scope_ok.ail` + assertions in `check_toolchain.sh`.
  Still accepted (recorded as xfails below): unknown type names and
  unknown method names.
- **Python B-group behavior frozen as data**: `tests-rs/cases/` holds 120
  cases (73 check / 46 run / 1 test) extracted from 12 Python test files
  (104 methods: 51 fully, 34 partial, 19 not extracted — itemized in
  `tests-rs/cases/README.md`), executed by Python-free
  `tests-rs/run_cases.sh`. Current result: 82 pass, 38 xfail, 0 fail,
  0 xpass. Xfails keep Python expectations and name real ailc-rs gaps:
  tensor shape checking (E0301), scalar borrow conflicts (E0402),
  spawn race/visibility and several not-rejected constructs, lexer
  diagnostic-code mismatches, codegen emitting invalid C for some
  tensor/generic/fn-typed programs, and short-circuit/while lowering
  bugs. XPASS fails the run so fixed gaps cannot stay hidden.
- **`ailc-rs fuzz-gen --seed N --count M` is native** (splitmix64,
  deterministic per seed, same fixed boundary cases + hostile classes +
  corpus-mutation modes as `tools/fuzz_ailc_rs.py`), emitting the existing
  `fuzz-batch` record protocol; CI fuzz step no longer needs Python
  (`fuzz-gen --seed 4180 --count 15000 | fuzz-batch`). Not ported: the
  Python driver's fix-on-mutated, MCP/LSP framing, and C11 `std::json`
  ASan stages — CI pipeline coverage rose (15,000 pipeline cases vs
  ~12,750), those three stages are dropped until a follow-up slice.

## v2 Phase 2 slice 5 — xfail burn-down (2026-12-29)

- **Frozen cases: 38 xfail -> 0 xfail, 1 retired-expectation.**
  `tests-rs/run_cases.sh` now reports 119 pass, 0 fail, 0 xfail,
  0 xpass, 1 retired-expectation out of 120. The retired case is
  `v32/p3_4_kernel_source_compiles`: Python's ROCm target compiled the
  `@kernel` source, but CUDA/ROCm are retired in v2 (not ported), so
  ailc-rs keeps the hard `E0002` honesty error by design. It is marked
  `retired=` (runner status RETIRED, counted separately; XPASS still
  fails the suite). No other expectation was weakened; the other 37
  xfails were fixed in the compiler and their markers removed.
- **Correctness/codegen fixes**: tensor binary ops and methods lower to
  runtime calls (previously silent `0`/invalid C); missing runtime
  builtins wired (`alloc_live_*`, `arena_*`, `channel_i64_*`,
  `safetensors_*`); `addr_of` discipline for ref/value args; RAII
  enum-payload ownership, user `drop` hook, Mutex/Channel owned drops,
  explicit-free clearing live flags (no double-free); fat closure
  handles `fn(P) -> R` (env pointer + fn pointer), named-fn trampolines,
  tuple types/literals/destructuring, generic struct inference +
  monomorphized generic methods, short-circuit `&&`/`||` RHS lowering
  with guarded drops, `vec_map`/`vec_filter`/`vec_fold` free forms,
  C-like enum explicit discriminants with auto-increment, empty struct
  literal `Empty {}`.
- **`spawn` runs on a real thread now** (task group; consecutive spawns
  concurrent, joined before the next non-spawn statement, at return,
  and at fn/helper end; spawn-in-loop joins per iteration). Known
  limitation: a spawn followed by a loop that consumes from its channel
  joins before the loop, which can deadlock that pattern. The W0601
  sequential-spawn warning is retired (explain catalog updated);
  `async`/`await` still warn W0602 and run synchronously.
- **Checker parity**: tensor shape checking `E0301` (annotation,
  elementwise broadcast, matmul inner/batch dims, symbolic dims);
  scalar borrow conflicts `E0402` incl. unused-borrow NLL (unused
  borrows never expire, Python parity) and closure capture while
  mut-borrowed; spawn data race `E0501` (assign outer var in spawn;
  Tape capture `E0501`, other non-Send capture stays `E0603`);
  unknown type/method `E0202`; cyclic value struct, duplicate/unknown
  struct-literal field, break/continue outside loop `E0201`;
  cross-module private fn `E0202`; `pub impl` `E0002`; lexer bad
  escape/exponent `E0001`; f-string single-brace JSON rejected with
  `{{ }}` repair hint; non-capturing closures may escape (fat handle),
  capturing closures still `E0603`.
- **Remaining xfails: none.** Remaining known gaps from earlier slices
  are unchanged (`@kernel` hard error by design, `async` not lowered,
  `refactor extract` pending, fuzz fix-on-mutated/MCP-LSP framing/ASan
  stages not ported, spawn-then-consumer-loop join limitation above).
- **Arena pointer wiring (post-slice-5 bugfix)**: `arena_alloc` had no
  codegen arm, so `examples/04_systems_program` passed `check` but failed
  C compilation (implicit `arena_alloc`, scalar `ptr.data[i]`/`ptr[i]`).
  Now typed `*mut i64` end to end (typeck `Ty::Ptr`, borrow, codegen
  `c_type`, index read/write) and lowered to
  `(int64_t*)ail_arena_alloc(...)`. Same missing-arm class fixed for
  `vec_f64_*` procedural aliases, `gguf_save_header`/`gguf_verify_magic`,
  and `http_serve` (named handler passed as raw `__ail_fn_<name>`), which
  unblocked examples 12, 21, and 03 (build). `tests-rs/check_toolchain.sh`
  now runs every runnable `examples/*/main.ail` with an explicit skip
  table (03 blocking server build-only, 07 `@kernel` retired, 08/10/11 no
  `main.ail`, 09 needs `helper.c` linking the Rust CLI cannot do yet), so
  check-pass-but-run-fail cannot regress silently.

## v2 Phase 2 slice 6 — Python deleted (Phase 2 complete, 2026-12-29)

- **Python is gone from the toolchain**: `ailc/` (13,071 lines), `bin/ail`,
  `tests/*.py`, `scripts/*.py`, `tools/fuzz_ailc_rs.py`, benchmark runners,
  and the Python plugin examples were deleted. Remaining `.py` files are
  only the 20 benchmark task subjects under
  `benchmarks/agent_efficiency/` (comparison data, not tooling). The repo
  builds, tests, and runs with no Python installed (gate verified with a
  Python-free PATH; see slice report). `numpy_eval`/`py_eval_f64` remain
  as *optional runtime interop* only: calling them shells out to a
  user-installed python3+NumPy and must never receive untrusted input;
  nothing in build/test/run needs them.
- **Last deletion blockers ported**: `build --shared` (`.so`/`.dylib`/
  `.dll`, `-fPIC`), `build --debug` (`-g -O0`), `build/run --link-c f.c`
  (repeatable; `examples/09_c_libc_interop` now runs in the toolchain
  suite), and `ailc-rs doc [file-or-dir] [-o out.md] [--title T] [--json]`
  (Markdown from `///` comments; the Python docgen HTML half retired,
  `docs/stdlib/index.html` deleted, `api.md` regenerated natively).
- **WASM retired, not ported** (decision): the Python emitter was a
  345-line scalar subset (no memory/strings/runtime), so a faithful port
  would ship a toy. Examples 07 (`@kernel`), 08 (Python/NumPy interop),
  and 10 (WASM) moved to `archive/retired-examples/` with a README;
  corpus sweep is now 57/57 `check` pass under
  `examples/ apps/ stdlib/ tools/ frameworks/`.
- **CI/release Python-free**: legacy `linux.yml`/`macos.yml`/`windows.yml`
  deleted; `ci.yml` runs build + honesty + toolchain + frozen cases +
  ASan apps + fuzz on Linux/macOS and build + native smoke + Winsock
  smoke on Windows, with no `setup-python` anywhere. `release.yml`
  builds per-OS `ailc-rs` archives (binary + `share/ail` runtime/stdlib/
  spec) with `SHA256SUMS` and creates a GitHub Release; no `|| true`
  masking. Windows/macOS CI steps are symmetric and simple but were
  **not executed here** (Linux-only sandbox) — first real run is the
  verification. Homebrew formula remains a template (placeholder
  sha256, v1.0.0 URL) until the v2 tag exists.
- **Makefile rewritten** around `ailc-rs` (build/test/verify/bench/doc);
  root `install.sh` delegates to `scripts/install.sh`, whose Python
  checksum branch was removed (`sha256sum`/`shasum` only);
  `scripts/install.ps1` was already Python-free. Dockerfile rewritten
  (rustc build stage, no Python/Node).
- **Docs honesty pass**: README/README.fa (v2.0.0-dev, Python-free,
  benchmark table labeled historical v1.0.0 measurement), ROADMAP,
  CHANGELOG v2 entry, CONTRIBUTING, SECURITY, STYLE_GUIDE,
  COMPATIBILITY, VERSIONING, INTEROP, book, tutorials, playground
  (WASM example relabeled as JS simulation), `AIL.agent.md` regenerated
  via `ailc-rs context`, historical banners on `docs/api/`,
  `docs/architecture/`, `migration/`, and pre-v2 `audit/` ledgers.
  `AIL_SPEC_MINI.md` lists `doc` + build flags, 2,581 chars (~645
  BPE-proxy tokens, under the 650 budget).
- **Known remaining gaps** (unchanged): `async`/`await` synchronous with
  `W0602`; `@kernel` hard `E0002` by design; `refactor extract` pending;
  fuzz fix-on-mutated/MCP-LSP framing/ASan stages not ported;
  spawn-then-consumer-loop join limitation; LSP completion/incremental
  sync and MCP HTTP are Phase 3; unknown CLI flags are still swallowed
  as positionals (e.g. `--target cuda` builds native) — Phase 3 fix.

## v2 Phase 3 Slice 1 — Collection Iteration

- **Shipped**: `for x in vec` (VecI64/VecF64/VecStr, item i64/f64/str),
  `for (k, v) in map` (MapI64, k:str v:i64, key snapshot + live value
  reads, hash order unspecified), `for ch in s` over `str`/`String`
  yielding one **Unicode scalar** per item as `str` (new runtime
  `ail_str_char_len`; invalid UTF-8 bytes yield 1-byte items, iteration
  always progresses). Iterating borrows: mutating/reassigning the
  iterated collection inside the loop is `E0402`; item bindings are
  immutable (`E0403` on assign) and typed (checked in both typeck and
  the parser lightweight pass). break/continue/nesting work; temporary
  collections (`for x in make()`) are materialized once and dropped
  after the loop.
- **Combinators** (for-head only, no iterator values yet):
  `.enumerate()` (index counts yielded items), `.zip(other)` (vec/vec,
  stops at shorter), `.take(n)` / `.skip(n)` (clamped at 0, chainable,
  also on strings/maps). Existing `.map/.filter/.fold` and
  sum/min/max unchanged. Deferred: first-class iterator values,
  `chunks/windows/step_by`, zip over strings/maps, `for x in &mut vec`
  yielding mutable items.
- **Dogfood**: `stdlib/collections.ail` loops migrated (incl. `zip` dot
  product, `skip(1)` min/max); `apps/kv_server` snapshot/reload and
  `apps/log_analyzer` line loop migrated; behavior identical.
- `AIL_SPEC_MINI.md` documents iteration at 2,589 chars (~647
  BPE-proxy tokens, under the 650 budget).

## v2 Phase 3 Slice 2 — Generic Collections

- **Shipped**: monomorphized `Vec<T>` and `HashMap<K, V>` (generated C11
  structs + ops per instantiation, no runtime changes). `Vec<T>` for
  scalars, `str`, `String`, user structs/enums (owned elements RAII-drop
  on clear/pop/set/index-assign/scope exit), nested `Vec<Vec<T>>`, and
  struct fields. Methods: `new/push/get/set/pop/len/is_empty/clear/
  clone/contains/sort`, for-in iteration (Copy items by value, owned
  items as `&T`), `.enumerate/.zip/.take/.skip`, `.map/.filter/.fold`
  (closure gets `T` for Copy, `&T` for owned; filter clones kept
  elements). `get(i)`/`v[i]` return `&T` and panic out of bounds;
  `pop()` returns `Option<T>`; `contains(&x)` also accepts `x`.
  `sort()` is scalar/`str`/`String` only (E0201 otherwise); `clone()`/
  `filter()` need `T: Clone` (`@derive(Clone)` or hand-written, E0205
  otherwise). `Vec<str>` elements are borrowed pointers, not owned.
- **HashMap**: `K` is `str` (keys strdup-owned by the map) or i64-family;
  `V` scalars/`String`/structs/enums/collections. Open addressing,
  linear probing, tombstones, rehash at 0.7 load (MapI64 parity).
  `insert`/`set` return bool is-new and drop replaced values;
  `get(k)`/`m[k]` return `Option<&V>`; `has`/`del` bool (`del` drops
  value + key); `keys()` is an owned snapshot (`Vec<String>` for str
  keys, `Vec<i64>` for i64 keys); `clone()` needs `V: Clone`; for
  `(k, v)` iteration snapshots keys, reads values live, hash order
  unspecified. Structural `==`/`!=` now works on collections, structs,
  enums, `Option`/`Result`, tuples (generated eq helpers; derive-Eq
  `Vec<T>`/`HashMap` fields included). Match bindings now own and drop
  payloads; unbound owned payloads drop in the arm.
- **Annotation required**: `Vec::new()`/`HashMap::new()` need an expected
  type (`let mut v: Vec<Pt> = Vec::new();`, field/return/argument type);
  inference from later `push` is not implemented. Unannotated `let` is
  E0201 at `check`; other unannotated positions error at codegen.
  Array literals infer `Vec<T>` for non-scalar elements.
- **Borrow/move**: push/set/insert move owned arguments (use-after-move
  E0401); mutating the iterated collection is E0402; same rules as
  VecI64/MapI64, which keep working unchanged.
- **Deferred/limits**: no `HashMap<String, V>` or struct keys; element
  types Tensor/Arena/Tape/MutexI64/ChannelI64/void/fn rejected (E0201);
  no `get_mut`/entry API; `get` references have no lifetime tracking
  beyond existing borrow rules; first-class iterators and escaping
  closures remain Phase 3 slices 3+. Map `keys()` snapshot + live value
  reads mean deleting during iteration is E0402-banned for ident roots
  (field-root mutation during iteration is a pre-existing limitation).
- **Dogfood**: `apps/log_analyzer` level counts migrated from `MapI64`
  to `HashMap<str, LevelStat>` (count + total_ms), output identical;
  fixture `tests-rs/fixtures/generics.ail` covers the symbol-table shape
  `HashMap<str, Vec<Token>>`, nested vecs, clone independence, rehash
  churn (100 inserts, delete evens), ASan/LSan/UBSan clean.
- `AIL_SPEC_MINI.md` documents generics at 2,568 chars (~642 BPE-proxy
  tokens, under the 650 budget).

## v2 Phase 3 Slice 3 — Escaping Closures

- `AIL_SPEC_MINI.md` documents closures at 2,596 chars (~649 BPE-proxy
  tokens, under the 650 budget).

- **Shipped**: heap-allocated escaping closures. A closure value is an
  owned fat handle `{fn, env, drop}` spelled `fn(P) -> R` in signatures,
  struct fields, `Vec<fn(P) -> R>`, `Option<fn(P) -> R>`, tuples, and
  return position. Named functions coerce to handles with `drop = NULL`.
  Handles are non-Copy, non-Clone (E0205), non-Send; moving a handle
  moves the env, and RAII drop frees the env plus owned captures
  exactly once (locals, params, fields, collection elements, match
  bindings).
- **Captures**: default capture modes only, no new syntax. Owned
  non-Copy captures (String, Vec<T>, structs, handles) MOVE into the
  heap env at creation; later outer use is E0401. Copy captures copy
  (snapshot). Capturing a borrowed value (`&T` param, `let r = &s`)
  is rejected E0603 (would dangle on escape); clone or move owned.
  Capturing while `&mut`-borrowed stays E0402.
- **FnMut**: captured vars alias env fields, so mutation persists
  across calls (counter pattern); reassigning an owned capture drops
  the old value. No `mut` needed on the handle binding.
- **FnOnce**: a closure whose body moves a captured owned value out
  (return/let/assign/call-arg/push/field position, syntactic scan) is
  once-only. A second statically-known direct call (or a call inside
  a loop) is E0401 at check. Aliased calls hit a runtime guard:
  consumed-capture flags in the env make the second call panic
  `FnOnce closure called twice` instead of double-freeing; env drop
  skips consumed captures. The syntactic scan can false-positive on
  branch-only moves (documented conservatism).
- **Escape positions**: return, struct field (called as `h.run(x)`),
  `Vec<fn(..)>` push/get/pop/match dispatch, argument to a
  `fn(P) -> R` parameter, nested closure capturing through an outer
  env. Combinators `map/filter/fold` accept closure literals (stack
  env, owned captures moved in and dropped after the loop), borrowed
  escaping handles (state persists, handle not consumed), and named
  fns. For-head iterators unchanged.
- **Limits**: no explicit capture-mode syntax (`move`/by-ref lists);
  no borrowed captures at all (even non-escaping); closure param/return
  inference still needs annotation or context in ambiguous positions;
  `str` captures are borrowed pointers (existing str semantics);
  recursive closure self-reference not supported; spawning a handle
  is E0603 (non-Send).
- **Dogfood**: fixture `tests-rs/fixtures/closures.ail` is a compiler
  pass-registry shape (`Vec<Pass>` of named FnMut closures dispatched
  in order, event-handler struct field, `Vec<fn(i64) -> i64>` table,
  returned counter/greeter capturing owned Strings, FnOnce payload,
  combinators with owned captures and a borrowed escaping handle),
  ASan/LSan/UBSan clean. Five frozen negative cases flipped to ok
  (escaping/mutating/owned captures now legal, sources unchanged).

## v2 Phase 3 Slice 4 — dyn Trait + Lifetimes-Lite

- `AIL_SPEC_MINI.md` documents dyn/lifetimes at 2577 chars (~644 BPE-proxy
  tokens, under the 650 budget).

- **dyn Trait shipped**: trait objects with vtables. `dyn Trait` is an
  owned handle `{data, vt}` usable in struct fields, `Vec<dyn Trait>`,
  fn params/returns, and `Option<dyn Trait>`. A concrete impl value
  coerces at expected-type positions (let annotation, field, push/
  insert, argument, return, `Some(..)`) by moving into a heap box;
  scope-exit/field/element/match-binding drop runs the concrete drop
  through the vtable then frees the box. Method dispatch goes through
  the vtable for `&self`, `&mut self` (mut binding required, E0403),
  and value `self` (consumes the box, E0401 on reuse). Handles are
  non-Copy, non-Clone (E0205), non-Send; `==` is box identity.
- **Object safety** (E0205 at check, in dyn position only): generic
  trait, generic methods, `Self`-returning methods, `Self` in
  non-receiver params, and receiver-less methods are rejected.
  Default trait methods are not dyn-dispatched yet: boxing a type
  whose impl omits a method is a codegen E0205, not silent.
- **Lifetimes-lite shipped**: explicit `'a` where inference cannot
  finish. Borrowed-view struct fields (`struct View<'a> { data:
  &'a VecI64 }`, used as `View<'a>`/`View { data: &v }`) and
  reference returns tied to an input (`fn pick<'a>(a: &'a i64, b:
  &'a i64) -> &'a i64`, `fn view_of<'a>(v: &'a VecI64) -> View<'a>`).
  Dangling returns are E0402: `&local`, a local bound to `&local`, an
  untied param, and struct-literal views of locals/by-value params.
  Mutating a value while a borrowed view of it is live is E0402.
  Lifetimes are erased in C; no variance, bounds, or elision beyond
  this subset, and `&v[i]` returns through runtime getters are not
  lvalues yet (return `&self.field`-style places or views instead).
- **Fixtures**: `tests-rs/fixtures/dyn_trait.ail` (heterogeneous
  `Vec<dyn Shape>` area sum, plugin registry `Vec<dyn Plugin>`
  ticked through vtables, struct-field plugin, `Option<dyn Shape>`,
  value-self `finish`) and `tests-rs/fixtures/lifetimes.ail`
  (borrowed view + tied return), asserted in
  `tests-rs/check_toolchain.sh` with object-safety and dangling
  negatives and ASan/LSan/UBSan on the dyn fixture.

## v2 Phase 3 Slice 5 — Effects/Capabilities + LSP/MCP Completion

- `AIL_SPEC_MINI.md` documents effects at 2568 chars (~642 BPE-proxy
  tokens, under the 650 budget).
- **Effects shipped**: `@fs @net @proc @env @unsafe` on fn/impl/trait
  methods declare capabilities; no annotation = pure. Calling a
  capability builtin (`fs_*`/`safetensors_*`/`gguf_*` = fs,
  `net_*`/`http_serve` = net, `proc_*`/`py_*`/`numpy_eval` = proc,
  `env_*`/`argv` = env, `arena_*` = unsafe) or an effectful fn/method
  requires the caller to declare a superset, checked transitively
  (E0701, fix hint names the missing annotation, `explain E0701`
  catalogued). Unannotated `extern "C"` fns are `@unsafe` by default;
  annotated externs declare their real capability. Closure and `spawn`
  bodies inherit the enclosing fn's declared set (checked at creation);
  f-string interpolations are scanned for capability calls. `main`,
  `@test`, `@prop`, `@bench` follow the same rule: the annotation is
  the entry grant, undeclared entry points are E0701. `print`/`println`
  and time reads are ambient (no capability in the set). Const
  initializers are pure. Method effects resolve by name union across
  impls/traits (conservative). Stdlib wrappers annotated; corpus +
  fixtures + frozen cases annotated mechanically (52 annotations:
  21 stdlib, 31 corpus/cases/benchmarks), sweep stays 57/57.
- **Effects through function values**: fn types carry effect rows,
  spelled like declarations (`@fs fn(T) -> R`; no row = pure handle).
  Row subtyping is inclusion (pure fits `@fs`, never the reverse) and
  is checked at every flow site — params, returns, struct fields,
  `Vec`/`HashMap`/`Option`/`Result`/tuple/enum-payload elements,
  generic instantiations, casts, assignments, consts — while calling
  a handle requires the caller to declare a superset of its row.
  Closure rows are inferred from the body; named fns, externs,
  capability builtins, and `Type::method` values carry their declared
  effects as their row. `dyn Trait` dispatch checks the trait/impl
  method annotation union, and impl param/return rows must fit the
  trait signature. Regression cases: `tests-rs/cases/effects/` (31).
- **Effect limits (honest)**: no effect variables — rows are concrete
  capability sets, so passing an effectful handle through a generic
  (`T`) or unknown slot is conservative (caller or generic callee must
  declare the effects; annotate an `@fs fn(..) -> ..` slot for
  pass-through). Method dispatch with an imprecise receiver type uses
  the by-name annotation union. Rows are compile-time only and must be
  erased before C lowering (`ailc_parser::strip_effect_rows`, applied
  centrally in `ailc-codegen`), so row-typed and rowless fn types
  share one C handle type and row-typed programs compile and run
  (regression: `effects/accept_fs_row_apply_run`).
- **Surfaced**: `index --json` per-symbol `eff` + effect-prefixed sig,
  `context` Capabilities section, `query` `eff`, MCP `ail_index`/
  `ail_context` (same data), LSP hover sigs, completion details
  (`builtin @fs`).
- **LSP shipped**: completion (keywords/types/decls/params/locals/
  builtins; methods+fields after `.`; attributes after `@`),
  incremental sync (`change: 2`, range edits applied in order),
  references (token-based, strings/comments excluded), rename (scope-
  aware `ailc_tools::rename_symbol`, same engine as CLI refactor),
  semantic tokens full (keyword/function/variable/type/string/number/
  comment legend). Positions are char-indexed (exact for ASCII;
  UTF-16 surrogate pairs beyond BMP are a known edge).
- **MCP HTTP shipped**: `ailc-rs mcp --http [port]` streamable HTTP,
  POST JSON-RPC -> JSON response, notifications 202, 1 MiB body cap,
  one request per connection. Binds 127.0.0.1 only, NO authentication:
  local-only by design, never expose the port. Stdio remains primary;
  tools/list still 13 tools.

## v2 Phase 3 Slice 6 — Registry/Git Deps + Agent Benchmark v2

- **Git deps shipped**: `{ git = "url", rev|tag = "..." }` via system
  `git` (bare clone into `~/.cache/ail/git/`, `AIL_CACHE_DIR` override),
  rev resolved to commit, tree exported with `git archive`. `ail.lock`
  records `source = "git+<url>#<commit> tree:<tree-sha>"` + content
  SHA-256; moved tags and tampered cache copies fail `--locked`.
  Fetch happens on first clone or unknown rev only.
- **Registry deps shipped (protocol, no hosted registry)**:
  `[registry] index = "..."` plus `{ registry = "name", version = "x" }`
  (shorthand `name = "x"` works). Static JSON index maps
  name+version to tarball URL/path + SHA-256; https via `curl` (clear
  error if missing), local dir/`file://` read directly. Tarball SHA-256
  verified before unpacking; absolute/`..`/link tar entries rejected;
  unpacked cache under `~/.cache/ail/registry/`. Lock source records
  index, name@version, and tarball SHA-256. No authentication, no
  central registry, no version-range solver (exact versions only).
- **`ailc-rs publish --dry-run`** validates the manifest and builds
  `target/<name>-<version>.tar.gz` + SHA-256 JSON locally. Without
  `--dry-run` it errors honestly: nothing to upload to yet.
- **Benchmark-found compiler bugs fixed**: trailing `if/else` in tail
  position now returns (was silently fallthrough-zero); `as` casts are
  real AST nodes with target typing (were discarded by the parser, so
  `51.25 as i64` printed as float); `json_count_objects` codegen arm
  added (was implicit-declaration C). Regression fixture
  `tests-rs/fixtures/tail_cast.ail`; registry suite
  `tests-rs/check_registry.sh` (local fake registry + `file://` git,
  tamper/sha/traversal negatives) wired into `check_toolchain.sh`.
  Stale `15_rle_checksum/expected.txt` corrected (all four languages
  produce 1832519941).
- **Agent benchmark v2** (`benchmarks/agent_v2/run.sh`, shell, no
  Python): 20 tasks, 20/20 correct in AIL/Rust/Python/C. Headline
  (chars/4 proxy, medians, Linux x86_64, 2026-12-29): source tokens
  AIL 1258 / Rust 1330 / Python 834 / C 1769; check latency AIL 5 ms /
  rustc 40 ms / py_compile 54 ms; diagnostic tokens AIL 25 / rustc
  JSON 587 / Python traceback 51; runtime AIL/Rust/C 4 ms, Python
  29 ms; binary AIL 112 KB / Rust 4.6 MB / C 16 KB. AIL loses on
  Python conciseness, C binary size, spec-injection cost (~642 proxy
  tokens once per session), and ecosystem size. Full caveats in
  `benchmarks/agent_v2/RESULTS.md`; README updated to v2 numbers.

## Checked integer arithmetic (2026-12-31)

- **Resolved**: integer `+`, `-`, `*`, `/`, `%`, compound assignment
  (`+=` etc.), and unary `-` in generated C are checked for
  `i64`/`isize`/`usize` (int64_t-backed), `i32`, `u64`, and `u32`.
  Overflow (including unsigned overflow, `INT_MIN / -1`, and
  `INT_MIN % -1`) and division/modulo by zero trap via `ail_panic`
  (`AIL PANIC: integer overflow: ...`, exit 1) instead of C undefined
  behavior or silent wrapping. Helpers are `static inline` in
  `runtime/include/ail_runtime.h` (compiler overflow builtins where
  available, portable C11 pre-checks otherwise). Literal integer
  `const` expressions fold with checked arithmetic at compile time and
  are rejected on overflow/division by zero; `-9223372036854775808`
  now emits `INT64_MIN` (previously failed C compilation); inclusive
  `for` loops ending at `INT64_MAX` terminate cleanly. Regression
  cases in `tests-rs/cases/checked_arith/` (17 cases).
- **Breaking change**: arithmetic that previously wrapped now traps.
  There is no `wrapping_*` escape hatch yet; hash/RNG-style recurrences
  must reduce inputs to stay in range (stdlib `hash_i64` updated
  accordingly; results unchanged for `|k| < 2147483647`).
- **Remaining gaps** (as of 2026-12-31): shifts (`<<`/`>>`) with
  oversized/negative counts are still raw C operators (UB);
  `i8`/`i16`/`u8`/`u16` are accepted by the type checker but have no
  distinct C representation or checked helpers; `usize` shares the
  signed int64_t representation, so it traps at `INT64_MAX` rather
  than `UINT64_MAX`; non-literal `const` expressions referencing
  other constants are not folded and remain unchecked C constant
  expressions.

## Checked shifts, wrapping arithmetic, narrow integers (2027-01-01)

- **Resolved**: `<<`/`>>` and compound `<<=`/`>>=` (new syntax) are
  checked for every integer type: counts outside `0 <= n < width`
  trap (`AIL PANIC: integer shift out of range: ...`, exit 1); the
  bit result is two's-complement (`1i64 << 63 == INT64_MIN`, signed
  `>>` arithmetic), computed in the unsigned domain with `memcpy`
  bit-copies, so generated C has no UB and no implementation-defined
  shift behavior. `wrapping_add`/`wrapping_sub`/`wrapping_mul`/
  `wrapping_shl`/`wrapping_shr` builtins are the explicit wrapping
  escape hatch (shift counts masked modulo the width); width comes
  from the operands or a typed integer expectation. `i8`/`i16`/`u8`/
  `u16` now have distinct C representations (`int8_t` etc.) with the
  full checked + wrapping helper set, narrow `~`/bitwise results,
  and range-checked typed literals (`let x: u8 = 300;` is a compile
  error; explicit `as` casts still truncate). Integer `const`
  expressions fold references to other integer consts, `wrapping_*`
  calls, and `as` casts with the same checked semantics (out-of-range
  const shift counts and const reference cycles are compile errors);
  unused consts no longer trip `-Werror=unused-const-variable`.
  Regression cases: `tests-rs/cases/checked_arith/` grows 17 → 46
  cases (the 18 red cases from the autonomous-week Day 1 slice plus
  10 new ones; all `xfail` markers removed).
- **Remaining numeric gaps**: `usize`/`isize` still share the signed
  int64_t representation (`usize` traps at `INT64_MAX`, not
  `UINT64_MAX`); integer literals above `i64::MAX` are rejected at
  parse time even in `u64` context; mixed-width arithmetic still
  promotes to the wider operand type (C-like) rather than being a
  type error; `@prop` parameters still cannot be narrow integers
  (runner generation is i64-based, rejected with a clear error).

## MCP bounded child processes (2027-01-01)

- **Resolved**: MCP child processes (C compiler/linker for
  `ail_build`/`ail_run`, executed program for `ail_run`) now run
  under a timeout, a per-stream output cap, and process-tree
  teardown. Compile+link share one deadline (`compile_timeout_ms` /
  `AIL_MCP_COMPILE_TIMEOUT_MS`, default 120 s); run timeout unchanged
  (`timeout_ms` / `AIL_MCP_RUN_TIMEOUT_MS`, default 30 s); output cap
  `max_output_bytes` / `AIL_MCP_MAX_OUTPUT_BYTES`, default 1 MiB per
  stream, excess drained/discarded with `stdout_truncated`/
  `stderr_truncated` + total byte counts in the result. On Unix the
  child leads its own process group (`process_group(0)` + `kill(-pid,
  SIGKILL)` via direct `kill(2)` declaration, zero dependencies), so
  grandchildren are killed on timeout and cannot hang the server by
  holding inherited pipes (500 ms grace, then group kill).
  Regression tests in `tests-rs/check_toolchain.sh` (grandchild
  marker, fake-compiler hang + grandchild, cap flag/bytes/bounded
  response, env cap, invalid-limit rejection).
- **Remaining gaps**: a grandchild that calls `setsid()` escapes the
  process group; on Windows only the direct child is killed (no
  job-object wrapper); the in-process frontend (check/codegen) has
  no timeout (bounded by recursion caps only); output beyond the cap
  is discarded, not spooled to a file; the CLI `run`/`build` compile
  path is still unbounded (interactive use, Ctrl-C).

## Additive stdlib: proc_exec, fs_try, rand, hex/base64 (2027-01-01)

- **Resolved**: `proc_exec(program, &args)` execs directly with a
  literal argv vector (POSIX `fork`/`execvp` with an exec-error pipe
  so "could not start" is -1, distinct from exit 127; signal death
  is 128+signo; Windows `CreateProcessA` with CommandLineToArgvW
  quoting, no cmd.exe), so shell metacharacters in arguments are
  never interpreted. `fs_try_read_to_string`/`fs_try_write_string`/
  `fs_try_remove`/`fs_try_list_dir` + `fs_last_error()` (thread-local
  0-or-OS-code, read immediately after) and `std::fs` `try_*` Result
  structs carrying path + code distinguish empty from missing;
  plain `fs_*` calls record the same outcome, and write now checks
  `fclose`. `rand_next`/`rand_below`/`rand_range`/`rand_f64`/
  `rand_bool` are deterministic SplitMix64 over explicit `&mut i64`
  state (mask-rejection, no modulo bias; not cryptographic).
  `hex_*`/`base64_*` encode/decode are strict (alphabet, length,
  padding placement, no whitespace) with `std::encoding`
  `try_decode_*` Result wrappers; decoded NUL bytes are exact in
  `String.len()`. The declared-but-unlowered procedural `vec_str_*`
  builtins now lower to runtime calls. Cases:
  `tests-rs/cases/stdlib_additive/` (8).
- **Remaining gaps**: `fs_last_error` is an errno-style channel —
  any intervening `fs_*` call on the thread overwrites it (the
  `std::fs` wrappers capture it immediately); Windows `proc_exec`/
  `fs_try_list_dir` paths are implemented but only compile-checked
  by CI, not case-tested there (cases run on Linux/macOS);
  `string_*`/`map_i64_*` procedural builtins still lack codegen
  arms (method forms work); base64 decode accepts non-canonical
  trailing pad bits; no `proc_exec` stdin/stdout capture or timeout
  yet — it inherits the parent's stdio.

## Integration branch + async decision packet (2027-01-01)

- **Integration**: `integration/week-2027-01` created from local `main`
  (`d8df748`) and merged, in order, `slice/ail-checked-shifts` (`2ef6466`)
  then `slice/ail-lsp-mcp-diag-bench` (`7e06d86`) with explicit merge
  commits; the slices were linear descendants of `main`, so there were
  **zero conflicts**. `feat/v2-python-free-selfhost` is an ancestor of
  `main` (nothing to merge). No other worktrees or stashes existed.
  Local only: nothing pushed, `main` untouched.
- **Verified on the integration branch** (Linux x86_64): build clean;
  honesty 15/15; toolchain 334 checks, `ALL TOOLCHAIN TESTS PASSED`;
  cases 204 pass / 0 fail / 0 xfail / 1 retired-expectation (205 total,
  before the async case below); LSP/MCP/diag frames 31/31.
- **Async decision packet**: `rfcs/0001-async-decision.md` (Draft, not
  accepted). Corpus evidence: the only `async fn` user in
  examples/apps/tools/stdlib/cases is `examples/03_async_web_server`,
  which never awaits (callback into sync `http_serve`). Spike with
  shipped primitives only (8 x 50 ms sleeps, sum 204): synchronous
  401 ms; manual thread-backed future (`spawn` + `channel_i64_*`,
  eager start, await = recv) 51 ms; current `async`/`.await` form
  401 ms after the fix below. Recommendation: **RFC-only now**;
  thread-backed limited `Future<T>` (est. 15-25M agent tokens) only
  behind the RFC gate criteria and Parsa's decision; cooperative
  executor rejected until a many-connection use case exists.
- **Bug found and fixed by the spike**: `.await` lowered to a C
  `await(...)` call, so any program actually using `.await` passed
  `check` (with `W0602` claiming synchronous evaluation) but failed C
  compilation. Codegen now lowers `.await` to its operand (true
  synchronous no-op, matching `W0602`); regression case
  `tests-rs/cases/async_honesty/await_runs_synchronously` (red before,
  green after). `async` is still **not** concurrency; `W0602` remains.
- **Remaining gaps**: no `Future<T>` type, no cancellation, no executor;
  `std::async` remains meta-only structs; spawn-then-consumer-loop join
  limitation unchanged; runtime thread-create failure still falls back
  to inline execution for `spawn` task groups (documented in RFC 0001
  as a must-fix before any future type ships).

## Registry solver + WASM spike merge, WASI layer (2027-01-01)

- **Integration**: `slice/ail-registry-wasm` (`c5ccc3f`, local registry
  semver solver + WASM compute spike) merged into
  `integration/week-2027-01` (`bdf7331`, zero conflicts). Verified on
  the merge: honesty 15/15; toolchain ALL PASSED; cases 205 pass /
  0 fail / 1 retired-expectation; registry ALL PASSED.
- **WASI layer** (`slice/ail-wasi-layer`, docs/wasi.md):
  `ailc-rs build --target wasm32-wasi` compiles the emitted C11
  freestanding (`clang --target=wasm32 -nostdlib`, no wasi-sdk/libc)
  against `runtime/wasi/`, implemented directly over
  wasi_snapshot_preview1 imports (fd_write, args/environ,
  clock_time_get, poll_oneoff sleep, proc_exit). Capability mapping
  is deny-by-default: @env supported, @proc reduced to proc_exit,
  @unsafe has no arena/extern, @fs/@net denied — all with E0603
  diagnostics at codegen time, including via stdlib imports.
  Supported subset: compute, strings, Vec/Map/String, closures/HOF,
  generics+sort, contracts, deterministic rand, hex/base64, bounded
  JSON, time. `tests-rs/check_wasi.sh` differential-tests native vs
  Node-WASI stdout/exit codes and the deny paths (22 checks).
- **Bug found and fixed**: `now_ms`/`now_ns` builtins had no codegen
  arm and emitted undeclared C calls on every target (broke
  `use std::bench`/`std::async` programs); now lower to
  `ail_now_ms`/`ail_now_ns`.
- **Remaining gaps** *(fs and CI items superseded by the @fs preopen
  section below)*: no fs (needs a preopen capability design), no
  net (preview1 has no sockets), no threads/spawn, no libm
  transcendentals, bump allocator (free is a no-op, memory reclaimed
  at exit), f64 `%.6f` integer part approximate beyond 1e15,
  `json_get_f64` may differ 1 ulp from libc strtod, only Node's WASI
  host verified (wasmtime/wasmer/browser unverified), no CI wasm job
  yet. `make test` now also runs registry + WASI suites (WASI skips
  cleanly without clang-wasm32/node).

## WASI @fs preopen (2027-01-01, slice/ail-wasi-fs-preopen)

- **@fs now supported on wasm32-wasi** over a host-granted preopen:
  relative paths resolve under the first preopened dir
  (`path_open`/`fd_read`/`fd_write`/`path_filestat_get`/
  `path_unlink_file`/`fd_readdir`); absolute paths, `..` components
  and backslashes are denied lexically before any host call, and
  symlink-follow is never requested on the final component. No
  preopen granted = graceful empty/false + `fs_last_error`
  (NOTCAPABLE), never a trap. `use std::fs` works on wasi.
  Runner: `AIL_WASI_PREOPEN=<dir>` in tools/wasi/run.mjs (sole
  preopen, guest /sandbox); tools/wasi/run-wasmtime.sh mirrors it
  and skips cleanly without wasmtime. CI wasm32-wasi job prepared
  in .github/workflows/ci.yml (local file only, not pushed).
- **Remaining**: wasmtime execution unverified locally (absent in
  dev VM); only first preopen visible; no mkdir/rename/append
  builtins on wasi (none exist natively either for mkdir/rename);
  intermediate-symlink resolution is host-sandbox-bound.

## Playground WASI + std::json builders (2027-01-01, slice/ail-playground-wasi-stdlib)

- **Playground WASI**: target selector runs the real
  `ailc-codegen` E0603 validation in-browser (`ail_check_wasi`;
  structured `WasiDiag` + `WASI_CAPABILITY_MAP` are now the single
  source shared with the CLI, whose text output is unchanged).
  Capability panel highlights declared effects; `@fs` allowed,
  `@net`/`proc_run`/`spawn`/`use std::net` denied examples included.
  Edited code is checked, not executed (no C compiler in browser —
  stated on the page). Only prebuilt example modules
  (`playground/wasi-examples/`, sources shipped, 5-13 KB) execute,
  via `playground/wasi-shim.mjs`, a preview1 host implementing
  exactly the AIL runtime's 14 imports with a host-granted in-memory
  preopen or none. Shim fs output matches Node's WASI host on the
  same module; `tests-rs/check_playground_wasi.sh` (in `make test`)
  drives checker+shim+modules headlessly. The playground hello
  example previously failed its own check (unresolved `std::io`
  import); fixed.
- **Stdlib depth**: `std::json` object/array builders + `quote` +
  `count_objects` (pure AIL, wasm32-wasi supported): escaping by
  construction, raw fragments validated before splicing, inf/nan
  rejected with nothing appended, `finish` idempotent, adds after
  finish refused. Case `stdlib_additive/json_builder`.
  `std::serde` `json_quote` identity stub fixed to really quote.
- **Docs honesty sweep**: README/QUICKSTART/ROADMAP no longer claim
  WASM simply "retired" (old backend retired; `wasm32-wasi` via C11
  is current); QUICKSTART gained a verified WASI section;
  stdlib/README no longer lists `fs` as denied on wasi;
  `runtime/wasi/ail_wasi.c` header no longer claims @fs is E0603;
  CHANGELOG gained an Unreleased section (local integration, not a
  release).
- **Remaining gaps**: playground imports still unresolved (denied
  std modules reported, supported ones noted unchecked); shim is
  not a general WASI host (no stdin data/symlinks, poll_oneoff is
  relative-clock sleep only, capped busy/Atomics wait); builder f64
  formatting is 6 significant digits, not bit-exact (documented;
  use add_raw for exact formatting); found while probing:
  `let s = f"{x}"; s.as_str()` silently yields `0`/empty instead of
  a diagnostic (f-string type is `str`, `.as_str()` on it is not
  rejected) — compiler fix not in this slice.

- **F-string hardening + collections depth (slice/ail-fstring-collections)**:
  adversarial probing found and fixed: `\{x\}` interpolating instead
  of literal braces (lexer unescaped `\{` into the template buffer),
  unclosed `{` and stray `}` silently accepted, nested f-strings
  rejected as "undefined variable f" by typeck's raw-text ident scan,
  struct/enum/Vec interpolation emitting uncompilable C instead of a
  diagnostic, `char` interpolating as its code point, `"}"` inside an
  interpolation string breaking codegen's quote-unaware scan, and the
  previously noted `f"{x}".as_str()` silent-0 (now identity; that
  remaining-gap note above is resolved). Typeck/borrow/tools now share
  `ailc_parser::fstring_interpolation_exprs`. Format specs
  (`{x:.2f}`) remain unsupported and are E0002. `std::collections`
  gained search/sort/binary-search/dedup/insert/remove_at/clone/join,
  MapI64 counter/merge helpers, full BitSet64 ops, and I64Stack/
  I64Queue; procedural `map_i64_*`/`vec_i64_clear`/`vec_i64_clone`
  free functions had no codegen arms (uncompilable C) and now lower.
  Cases: `tests-rs/cases/fstring_hardening/` (14),
  `stdlib_additive/collections_depth`.
  **`as_str` semantics, defined precisely (review A0, G0 closed)**:
  `.as_str()` is valid only on `String` and `str`. On `String` it
  is the usual borrow (`ail_string_as_str`); on `str` — string
  literals and f-string results — it is identity, returning the
  receiver unchanged (case `as_str_on_str`: `f"{x}".as_str()`
  prints the interpolated text, never `0`). On every other
  receiver it is a diagnostic, E0202 "unknown method as_str on
  …" — never identity and never silent-0 — pinned by cases
  `builtin_method_diag/as_str_on_int`, `as_str_on_bool`,
  `as_str_on_vec_i64`, and `as_str_on_map_i64`. The former
  silent-0 was codegen's unknown-method fallback. **Resolved (slice/ail-unknown-builtin-method)**:
  unknown methods on builtin receivers (`str`, `String`, `VecI64`,
  `VecF64`, `VecStr`, `MapI64`, `Tensor`, `Option`/`Result`, and
  scalars/handles with no builtin methods such as `i64`/`bool`) are
  now E0202 "unknown method … on …" at check, and wrong-arity calls
  to known builtin methods (including generic `Vec<T>`/`HashMap`
  and `dyn` dispatch) are E0203 "….… expects N args, got M";
  codegen re-checks both at lowering, and its former silent-`0`
  fallbacks are errors, so arguments are never silently dropped.
  Cases: `tests-rs/cases/builtin_method_diag/` (21). Adjacent
  silent-0s fixed in the same slice: `VecI64`/`VecF64.contains`
  emitted an undeclared C function (runtime helpers added, native
  + WASI headers), `.free()` on `String`/`VecI64`/`VecF64`/
  `VecStr`/`MapI64` was silent-0 (now really frees and consumes
  the receiver), `Option`/`Result` builtin methods
  (`is_some`/`unwrap`/`unwrap_or`/…) were rejected by typeck as
  unknown despite codegen support (now typed), and `VecStr`
  `sum`/`min`/`max`/`contains`/`map`/`filter`/`fold` — no runtime
  backing — are E0202 instead of undeclared-C/silent-0. Iterator
  adapters (`enumerate`/`skip`/`take`/`zip`) outside a for-each
  head are E0202 with an explicit message. Remaining, by design:
  `any`/type-parameter receivers cannot be checked statically at
  check time (codegen still errors E0202 if the concrete receiver
  has no such method); user `impl` methods on receivers with a
  builtin dispatch arm (`impl String { fn shout }`) are shadowed
  by that arm and now diagnosed E0202 rather than dispatched,
  while `impl i64` methods remain callable; user-defined method
  arity on struct/enum receivers is still not checked in typeck.
  Identity
  masks nothing else: undefined names inside an interpolation still
  error E0202 (case `as_str_undefined_interp`), capability calls
  inside an interpolation still require their effect annotation
  (E0701, case `as_str_effects_not_masked`), and `.as_str()` on a
  moved `String` still errors E0401.
