# AIL v4.15.0 Dogfooding Friction Log (`audit/V415_FRICTION.md`)

> **Historical (pre-v2):** this document describes the retired Python
> compiler era. Python was deleted in v2 Phase 2; see GAPS.md and
> PLAN_V2.md for current truth. Kept as record, not current claims.


Recorded honestly while building and stress-testing the 3 pure-AIL applications (`apps/kv_server`, `apps/log_analyzer`, `apps/mlp_trainer`) via `ailc-rs init`, `ail.toml`, `ail.lock`, and `ailc-rs build --locked` under strict `gcc -std=c11 -Wall -Wextra -Werror` and ASan/LSan/UBSan.

## Friction Points Found & Fixed

### 1. Missing `str_split_lines(s: str) -> VecStr` Builtin
- **Symptom**: Both `apps/kv_server` (reloading `.snap` snapshot files) and `apps/log_analyzer` (parsing `.jsonl` log batches) had to duplicate a 15-line manual `while i <= n` byte-scanning loop using `str_byte_at(raw, i) == 10` and `str_slice(raw, start, i)` just to split a file's contents into lines.
- **Root Cause**: The runtime had `ail_str_slice` and `ail_str_byte_at` but no owned `VecStr` line-splitting helper.
- **Fix**: Added zero-leak `ail_str_split_lines(const char* s) -> AilVecStr` (handling both `\n` and `\r\n`) to `runtime/include/ail_runtime.h` and `runtime/src/ail_runtime.c`, registered `str_split_lines` across `ailc-rs` (`ailc-parser`, `ailc-typeck`, `ailc-codegen`) and Python `ailc` (`ailc/hir.py`, `ailc/codegen/c_backend.py`), and refactored both `apps/kv_server` and `apps/log_analyzer` to use `str_split_lines(content.as_str())`. Verified 0 leaks under ASan/LSan/UBSan.

### 2. Tensor Constructor/Accessor Discoverability in `AIL_SPEC_MINI.md`
- **Symptom**: First compile of `apps/mlp_trainer` hit `E0202` (`undefined fn tensor_zeros_2d`, `tensor_get2d`, `tensor_set2d`) because `AIL_SPEC_MINI.md` listed `ad_matmul ad_add ...` without listing the exact tensor builtin names (`tensor_zeros`, `tensor_get`, `tensor_set`, `tensor_clone`).
- **Root Cause**: Spec compression omitted the 4 core tensor helper names.
- **Fix**: Updated `apps/mlp_trainer` to `tensor_zeros`/`tensor_get`/`tensor_set`/`tensor_clone` and added those names to `AIL_SPEC_MINI.md` while keeping the spec strictly under `< 650` BPE-proxy tokens.

## Verified Strengths (Zero Friction Hit)
- **RAII Ownership & Reassignment (`ailc-codegen`)**: Reassigning owned `Tensor` values inside the 40-step SGD loop (`cur_w1 = ad_value(tape, vw1);`) automatically emitted `if (__ail_live_cur_w1) { ail_tensor_free(&cur_w1); ... }` before overwrite, producing **0 leaks** under `ASAN_OPTIONS=detect_leaks=1`.
- **Loopback Ephemeral TCP (`std::net`)**: `net_tcp_listen("127.0.0.1", 0)` + `net_tcp_local_port(srv)` worked cleanly on the first run with zero port collisions and zero warnings under `-std=c11 -Wall -Wextra -Werror`.
- **Workspace Lockfiles (`ailc-pkg`)**: `ailc-rs init`, `ailc-rs lock`, and `ailc-rs build --locked` worked across all 3 apps with sub-millisecond frontend checks (`0.44–0.84 ms`).

## Remaining Ergonomic Notes (Non-Blocking)
- **Looping over `VecStr` / `VecI64`**: Currently uses indexed `for i in 0..v.len() { let item = v.get(i); ... }`; direct `for item in v` iterator syntax would further reduce boilerplate in future 1.x releases.
- **JSON object builder**: `json_escape` + `f"..."` works cleanly for flat JSON responses, though nested dynamic JSON serialization still requires manual `String` concatenation.
