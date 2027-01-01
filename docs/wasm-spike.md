# WASM spike (verified compute subset)

Status: **spike, verified locally** — not a supported backend yet.

## What works (verified 2027-01-01)
`tools/wasm-spike/build.sh` runs the full chain:
AIL source -> `ailc-rs emit-c` (ISO C11) -> `clang --target=wasm32
-nostdlib` with a minimal freestanding runtime shim
(`tools/wasm-spike/include/ail_runtime.h`) -> `example.wasm` (477 bytes)
-> exported functions executed under Node (`tools/wasm-spike/test.mjs`):
`fib(20)=6765`, `add(2,3)=5`, and checked i64 overflow traps instead of
wrapping — same semantics as native AIL PANIC.

## Scope / unverified
- Compute subset only: i64 arithmetic, recursion, control flow.
- No host I/O: `println` is a no-op in the shim; strings/Vec/HashMap,
  file/network effects, threads, and the full runtime are NOT ported.
- No WASI, no browser packaging, no size/perf benchmark vs native yet.

## Next steps to a real backend
1. WASI host layer for stdout/args/fs behind the existing effect system.
2. Port runtime allocation (arena) + string/Vec types to wasm32.
3. `ailc-rs build --target wasm32` CLI flag + CI job running the spike test.
4. Browser playground execution (today the playground only type-checks).
