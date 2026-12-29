# AIL v4.2.0 — Real-World Dogfooding Friction Log (`tools/ail_kv/main.ail`)

> **Historical (pre-v2):** this document describes the retired Python
> compiler era. Python was deleted in v2 Phase 2; see GAPS.md and
> PLAN_V2.md for current truth. Kept as record, not current claims.


This log honestly records every compiler, stdlib, runtime, and diagnostic friction point encountered while building `tools/ail_kv/main.ail` purely in AIL using `AIL_SPEC_MINI.md`.

## Friction Points Hit & Fixed in WS1

1. **Missing Core String Slicing, Search & Integer Parsing Builtins (High Friction — FIXED)**
   - **What happened**: Parsing CLI flags (`--port=8080`, `--host=127.0.0.1`) and wire/HTTP commands (`SET user:42 9001`, `GET /kv/user:42`, `POST /kv/visits/7`) was impossible cleanly with only `str_len`, `str_eq`, and `str_concat`.
   - **Fix**: Added zero-leak C11 runtime + HIR + C-backend builtins: `str_starts_with`, `str_find`, `str_slice` (backed by the 32-slot thread-local ring buffer `ail_fmt_next_slot()`), `str_byte_at`, `str_is_i64`, `str_parse_i64`, and `str_hash` (FNV-1a 64-bit). Verified 0 leaks under ASan/LSan/UBSan.

2. **Missing `VecI64::clear()` / `VecF64::clear()` Method (Medium Friction — FIXED)**
   - **What happened**: Implementing `CLEAR` on an in-memory KV store backed by parallel `VecI64` buffers required a repetitive `while v.len() > 0 { v.pop(); }` loop.
   - **Fix**: Added `ail_vec_i64_clear` / `ail_vec_f64_clear` in runtime, `vec_i64_clear` / `vec_f64_clear` builtins, and `.clear()` method support on `VecI64` and `VecF64`.

3. **Unhelpful `f"..."` Error on JSON-Like Single Braces (Medium Friction — FIXED)**
   - **What happened**: Writing `f"{\"ok\":true,\"value\":{v}}"` emitted `Unexpected token ':' in f-string interpolation` without telling the author/agent that JSON braces must be doubled (`{{` / `}}`).
   - **Fix**: Added an explicit repair hint in `ailc/parser.py` (`Use '{{' and '}}' for literal braces inside f-strings`).

4. **Silent Invalid `mode` in `CompilerPipeline.compile_source` (Medium Friction — FIXED)**
   - **What happened**: Passing `mode="build"` instead of `mode="exe"` silently skipped emitting `int main()`, failing downstream at link time with a cryptic `undefined reference to 'main'`.
   - **Fix**: Normalized `mode == "build"` -> `"exe"` and added explicit `E0603` validation for unknown compile modes in `ailc/pipeline.py`.

5. **Spurious `-Wunused-variable` Warnings on `match` Arm Payload Bindings (Low Friction — FIXED)**
   - **What happened**: Arms like `Result::Err(e) => false` emitted `int64_t e = ...;` without `(void)e;`, producing noisy `-Wunused-variable` warnings under `gcc -Wall -Wextra`.
   - **Fix**: Emitted `(void)<binding>;` for destructured `match` arm bindings in `ailc/codegen/c_backend.py`; `tools/ail_kv/main.ail` now compiles with **0 warnings** under `-Wall -Wextra`.

## Remaining Honest Friction (Not Fixed in WS1)

1. **No Owned `VecStr` / Heap-Owned `String` Type Yet — RESOLVED IN v4.3.0 WS2**: `str_slice` and `f"..."` return `const char*` backed by a 32-slot thread-local ring buffer (`ail_fmt_ring[32][4096]`). This is zero-leak for transient request/response formatting, but long-lived string keys in `KvStore` are stored by 64-bit FNV-1a hash (`VecI64`) rather than storing owned heap `String` keys directly (so hash collisions are theoretically possible, though negligible for small tables).
2. **No Built-in `HashMap<K, V>` Collection Yet — RESOLVED FOR `MapI64` (`str -> i64`) IN v4.3.0 WS2**: `KvStore` uses linear scan over parallel `VecI64` slots (`O(N)` lookup). Fine for moderate stores, but a stdlib `HashMap` or `MapI64` would reduce boilerplate further.
3. **No Built-in Non-Blocking TCP Socket Stdlib Module Used Here**: `--self-test` verifies the full CLI, wire/HTTP parser, CRUD engine, and JSON responder offline without binding a privileged port.

4. **Prebuilt `ailc-rs` Frontend Lags v4.0/v4.1 Syntax (`f"..."` & `fn = expr`) — RESOLVED IN WS3**: Restored `rustc 1.63.0`, added `FSTRING` + `fn = expr;` + struct shorthand + `Expr::Launch` + Stage 3 symbol/arity static checking (`E0201`/`E0202`/`E0203`), and verified `ailc-rs check --compact-json` passes on `tools/ail_kv/main.ail` and all 34/34 AIL sources (`0.289 ms` in-process median).
