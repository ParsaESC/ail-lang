# AIL v3.3.0 — Fixed Bugs & Verification Ledger

> **Historical (pre-v2):** this document describes the retired Python
> compiler era. Python was deleted in v2 Phase 2; see GAPS.md and
> PLAN_V2.md for current truth. Kept as record, not current claims.


This ledger tracks bugs fixed across v3.2.0, v3.2.1, and v3.3.0, all covered by automated regression tests (`114 / 114` passing).

## v3.3.0 — Architecture & Soundness Upgrades (Verified in `tests/test_v33_ws1..5_*.py`)
1. **Deterministic RAII / Drop & Double-Free Prevention (`ailc/codegen/c_backend.py`, `runtime/src/ail_runtime.c`)**: Eliminated heap leaks across scopes, loops (`break`/`continue`), early returns, reassignments, struct fields, tagged enum payloads, and droppable temporaries. Fixed `ail_ad_var` to clone `val` so tape-owned tensors do not double-free under RAII. Verified 0 leaks / 0 double-frees / 0 UB under `gcc -fsanitize=address,undefined` (`detect_leaks=1`).
2. **NLL Unused-Borrow Soundness (`ailc/mir.py`)**: Added `used_borrows` tracking so NLL expires borrows after their last real use while still rejecting unused conflicting borrows (`let r1 = &mut x; let r2 = &mut x;` -> `E0402`).
3. **`spawn` Loop-Variable Capture & Dynamic `AilTaskGroup` (`ailc/codegen/c_backend.py`, `runtime/src/ail_runtime.c`)**: Replaced the fixed 64-slot `pthread_t[64]` array with dynamic heap-backed `AilTaskGroup` (tested with 200+ concurrent spawns) and fixed `ForStmt` loop-variable capture inside `spawn` blocks.
4. **Safetensors `strstr` Parser Replaced (`runtime/src/ail_ai.c`)**: Replaced fragile `strstr`/`sscanf` header parsing with a real bounded recursive-descent JSON parser handling arbitrary key order, escaped strings, `__metadata__`, `F64`/`F32` dtypes, 1D–4D shapes, `ail_safetensors_load_named`, and strict `data_offsets`/file-size bounds validation.
5. **LLVM Backend Aggregates, Enums & Opaque Pointers (`ailc/codegen/llvm_backend.py`)**: Upgraded LLVM IR emission with `%struct.*`, `%enum.*`, `match`, closures, `@.str.*` globals, and selectable LLVM 15+ opaque pointers (`ptr`) alongside LLVM 14 native `opt`/`llc` verification and execution.
6. **`ailc-rs` Body Skipping Removed (`ailc-rs/ailc-parser/src/lib.rs`)**: Replaced `skip_balanced` body skipping with a real recursive-descent statement & expression AST parser verified in differential parity with Python `ailc`.

## v3.2.1 — C-Backend Edge-Case Fixes (Verified in `tests/test_v321_fixes.py`)
1. **`WhileStmt` condition `pre` statements**: Hoisted `pre` statements inside `while (1) { <pre>; if (!(cond)) break; ... }` so droppable temporaries in loop conditions re-evaluate every iteration.
2. **Short-circuit `&&` / `||` with RHS `pre` statements**: Emitted conditional RHS evaluation so RHS side effects/temporaries are never executed when LHS short-circuits.
3. **`SpawnStmt` immutable struct capture & non-Copy rejection**: Cleanly captures immutable value structs and rejects non-Copy heap captures with `E0603`.

## v3.2.0 — Critical Audit Hardening (Verified in `tests/test_v32_fixes.py`)
- **P0**: Exact `tensor_fma` vs `tensor_fma_relu`; C11-exact signed 64-bit constant folding; purity-guarded algebraic simplification; strict ISO C11 (`-std=c11 -Wall -Wextra`, no GNU `({...})`), `ArrayLitExpr`, topological struct sort & cycle error; verifier-clean LLVM control flow.
- **P1**: Unknown type/method/field/operator/return-path checks in HIR; field/index mutability, loop-carried move, and lexical borrow checks in MIR.
- **P2**: Strict lexer validation + char/radix/bitwise ops; `enum`, `const`, empty struct literals, `pub impl` rejection; canonical import dedup & `pub` visibility.
- **P3**: Portable linker flags & cache fingerprinting; GGUF v3 `general.architecture` KV entry; Win32 `CRITICAL_SECTION` & UUIDv5 `.wxs`; explicit `E0603` in GPU/WASM backends.


## v4.0.0 Known Issues & Fixed Bugs
- **Fixed**: `ail map --compact` previously printed raw Python `RefType(span=Span(...))` reprs; now formats concise `&T` / `&mut T` / `Tensor<T,[D]>` signatures.
- **Fixed**: `ail fix --all` regexes for `E0201` missing return, `E0204` missing match arm, and `E0201` missing required struct field aligned with exact HIR diagnostic strings (10/10 auto-fix pass rate).
- **Fixed**: `@prop` per-function PRNG salt now uses deterministic `zlib.crc32` instead of randomized Python `hash()`.
- **Known**: C11 backend does not yet prefix-mangle user function names against `<stdlib.h>` (e.g., `bsearch`); tracked for v4.1.

## v4.1.0 — P0 Bug Fixes & Hardening (Verified in `tests/test_v41_hardening.py`, 144 total tests)
1. **Fixed (`ailc/pipeline.py`)**: `check_source` incremental cache now tracks transitive imported file `(mtime_ns, size, sha256)` fingerprints and keys on `search_paths`, `LANGUAGE_VERSION`, and `release` — eliminating stale cache hits after editing imported modules.
2. **Fixed (`ailc/parser.py`)**: `_parse_fstring` now handles nested escaped quotes (`f"msg={\"hi\"}"`) and braces inside string literals (`f"brace={\"a}b\"}"`) and rejects empty `{}`, unclosed `{`, and stray `}` with `E0002`.
3. **Fixed (`ailc/codegen/c_backend.py`)**: Non-`extern "C"` user functions are prefix-mangled as `__ail_fn_<name>`, eliminating C11 `<stdlib.h>` symbol collisions (`bsearch`, `atoi`, `qsort`, `exit`, `div`, `rand`).
4. **Fixed (`ailc/agent_tools.py`, `ailc/cli.py`, `ailc/api.py`)**: `fix_source` preserves inline comments and Windows `\r\n` line endings idempotently; `cmd_test` appends `.exe` on Windows; `Diagnostic.to_compact_dict()` adds concise `fix` hints within `<= 50` tokens per error.

## v4.2.0 — Dogfooding Fixes, Closure Safety, Reverse AD & `ailc-rs` Stage 3 (Verified in `tests/test_v42_hardening.py`)
1. **Fixed (`ailc/hir.py`, `ailc/mir.py`, `ailc/codegen/c_backend.py`)**: Repaired misplaced `call_exp_args` block and `ClosureExpr` safety check, added HOF/Vec builtins to `borrowing_builtins` to eliminate argument leaks, preserved raw `AilScalarFn` function pointers for `grad_scalar`/`jvp_scalar`/`hessian_scalar`, and emitted `static inline` trampolines so generated C11 compiles cleanly under strict `gcc -std=c11 -Wall -Wextra -Werror`.
2. **Fixed (`ailc/codegen/c_backend.py`, `ailc/parser.py`, `ailc/pipeline.py`)**: Eliminated `-Wunused-variable` warnings on `match` arm payload bindings, added `{{ }}` repair hint for JSON-like single braces inside `f"..."`, and validated unknown `compile_source` modes with `E0603` (normalizing `"build"` -> `"exe"`).
3. **Fixed (`runtime/src/ail_runtime.c`, `ailc/codegen/c_backend.py`)**: Auto-dereferenced `&Tensor` arguments in `ad_var` (`*(arg1)`) to eliminate temporary `tensor_clone` leaks, added `ail_ad_sub`/`ail_ad_mul`/`ail_ad_sum` backward passes, and added `tgt->requires_grad` propagation in `AIL_OP_MSE`.
4. **Fixed (`ailc-rs/`)**: Added v4.x `f"..."`, `fn = expr;`, uppercase struct shorthand, and separate `Expr::Launch` AST node (fixing false-positive arity mismatch on `launch kernel<<<grid, block>>>(...)`), plus Stage 3 symbol/arity diagnostics (`E0201`/`E0202`/`E0203`) under 50 BPE-proxy tokens/error.
