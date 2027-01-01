# WASI layer (`--target wasm32-wasi`)

Status: **implemented and verified locally** (2027-01-01) — a WASI
command-module target, not yet a release/CI-supported backend.

```sh
ailc-rs build --target wasm32-wasi program.ail -o program.wasm
node --no-warnings tools/wasi/run.mjs program.wasm [args...]
```

`ailc-rs emit-c --target wasm32-wasi` emits the same C11 after
validating the program against the supported subset.

## How it works

The emitted ISO C11 is compiled freestanding —
`clang --target=wasm32 -nostdlib` — against `runtime/wasi/`:
a subset `ail_runtime.h` plus freestanding `<stdio.h>`/`<stdlib.h>`/
`<string.h>`/`<math.h>` declarations, implemented in
`runtime/wasi/ail_wasi.c` directly over `wasi_snapshot_preview1`
imports. No libc and no wasi-sdk are required; the only build
dependency beyond `ailc-rs` is a clang with the wasm32 target
(`AIL_CLANG` overrides the binary name). The module exports `_start`
and `memory` (a standard WASI command module) and runs under any
preview1 host; verification here used Node 24's WASI host (`tools/wasi/run.mjs`:
no preopen by default; `AIL_WASI_PREOPEN=<dir>` grants that dir as
the sole preopen). `tools/wasi/run-wasmtime.sh` does the same under
wasmtime and skips cleanly when wasmtime is absent; CI prep for a
wasm32-wasi job (clang + Node suite + wasmtime smoke) is in
`.github/workflows/ci.yml`.

Pure-compute runtime sections (Vec/Map/String, deterministic rand,
hex/base64, bounded JSON, `str_*`) are adapted from the native
runtime with identical semantics. Allocation is a bump allocator
over linear memory (`memory.grow` on demand); `free` is a no-op and
memory is reclaimed at process exit.

## Capability / effects mapping (deny-by-default)

AIL effects map to WASI authority as follows. Anything not listed is
rejected at compile time with an **E0603** diagnostic naming the
fn/builtin and line — never emitted as a stub, never a link error.

| AIL effect | WASI mapping | Status |
|---|---|---|
| *(pure)* | no imports beyond memory | supported |
| `@env` | `args_sizes_get`/`args_get`, `environ_sizes_get`/`environ_get` | supported (`argc`/`argv`/`env_args`/`env_get`/`env_has`) |
| `@proc` | `proc_exit` only | reduced: `proc_exit` supported; `proc_run`/`proc_exec`/`py_*` denied (E0603) |
| `@unsafe` | — | reduced: no arena/slab (`arena_*` denied, E0603); `extern "C"` denied |
| `@fs` | host-granted preopen (`path_open` under first preopened dir) | supported: relative paths only; absolute/`..` denied lexically, no symlink-follow on final component; no preopen = graceful empty/false + `fs_last_error` |
| `@net` | preview1 has no sockets | **denied** (E0603), including via `use std::net` |

stdout/stderr (`fd_write`), clocks (`clock_time_get`; `time_sleep_ms`
via `poll_oneoff`) and exit codes (`main` return value or
`proc_exit`) are always available, matching native semantics:
`AIL PANIC: …` on stderr with exit 1, assertion messages identical,
bounds violations print the native diagnostic then trap (native
`abort()`/SIGABRT equivalent).

Validation covers every fn in the merged program, including imported
stdlib modules: importing `std::fs`/`std::net` is denied even if the
imported fns are never called, because codegen emits every merged fn.

## Supported subset

- Language: structs/enums/match, generics (`Vec<T>`, `HashMap<K,V>`,
  incl. `.sort()`), closures + `vec_map`/`filter`/`fold`, traits,
  contracts (`@pre`/`@post`), checked integer arithmetic (all widths),
  `wrapping_*`, f-strings. `async`/`.await` keep native synchronous
  semantics (W0602). `spawn` threads, `@kernel` launches, `@diff`
  autodiff and `extern "C"` are E0603.
- Builtins: `print`/`println`/`assert*`/`panic`; `abs`/`min`/`max`/
  `clamp`/`sqrt`/`fabs` (wasm instructions; transcendental libm —
  `sin`/`cos`/`exp`/`log`/`pow`/`tanh` — is E0603, there is no libm);
  `str_*` + `count_lines`/`count_words`; `string_*`; `vec_i64_*`/
  `vec_f64_*`/`vec_str_*`; `map_i64_*`; `argc`/`argv`/`env_*` (except
  `env_cwd`); `proc_exit`; `now_ms`/`now_ns`/`time_*`; `rand_*`
  (deterministic SplitMix64, same stream as native); `hex_*`/
  `base64_*`; `json_*`. Everything else in the builtin table
  (tensor/AD/tape, channels/mutexes, arena, fs/net/proc spawning,
  `alloc_count*`, `peak_rss_kb`, …) is E0603.
- Types `Tensor`/`TensorF32`/`Tape`/`Arena`/`MutexI64`/`ChannelI64`
  in signatures/fields are E0603.

## Known divergences from native

- `free` is a no-op (bump allocator); long-running modules that
  allocate in a loop grow memory until exit. `alloc_count`/
  `alloc_live_count` are denied rather than faked.
- f64 formatting reproduces printf `%.6g`/`%.6f` for the normal
  range (differential-tested); for |v| ≥ 1e15 the `%.6f` integer
  part may lose low digits beyond f64 integer precision, where
  native printf prints the exact decimal expansion.
- `json_get_f64`/`str_parse_i64` use hand-written parsers (no libc
  `strtod`/`strtoll`): i64 parsing is exact; f64 parsing may differ
  by 1 ulp from libc on hard cases.
- No stdin builtin exists in AIL; `fd_read` serves @fs file reads.
  No network, threads, signals, or environment mutation. @fs sees
  only the first preopen; `env_cwd` remains denied.
- A program with no `main` fails at link time (undefined `main`),
  as on native.

## Verification

`tests-rs/check_wasi.sh` (skips cleanly without clang-wasm32/node):
differential tests build the same programs natively and for
wasm32-wasi and compare stdout + exit code under Node WASI —
compute/fib, Vec/Map/String methods, closures/HOF, generic
Vec/HashMap + sort, f64 formatting edges, JSON/hex/base64, rand
stream, args+env, sleep timing, 200k-element allocation (memory
growth), exit codes, panic path — @fs preopen roundtrip (write/read/exists/list/remove, nested path,
`..`/absolute escape denied, no-preopen graceful, `use std::fs`),
plus E0603 deny tests for net/proc_run/spawn/extern/tensor/libm/arena, `emit-c --target`
validation, unknown-target rejection, and native-build regression.

Unverified: wasmtime execution locally (not installed in the dev VM;
CI job prepared, run-wasmtime.sh skips cleanly), size/perf vs native.
Browser execution is covered for the prebuilt playground examples
through the in-repo shim (below), not for arbitrary modules under a
general browser WASI host. Symlink-escape defence is lexical + no
final-component symlink-follow + host capability sandbox; a host
that resolves intermediate symlinks outside the preopen would still
be bound by its own sandbox, not by AIL.

## Playground

The [playground](../playground/) exposes this layer honestly:

- Its target selector runs the exact E0603 validation above
  (`ailc_codegen::check_wasi_supported_diags`, compiled to wasm as
  `ail_check_wasi`) on edited code and renders the capability table
  with declared effects highlighted. Edited code is checked, **not
  executed** — there is no C compiler in the browser.
- Three prebuilt example modules (`playground/wasi-examples/`,
  sources shipped, compiled offline with `--target wasm32-wasi`:
  pure compute + `std::json` builder, `@env` args/env, `@fs`
  sandbox) do execute in the page, through `playground/wasi-shim.mjs`,
  a minimal preview1 host implementing exactly this runtime's
  imports. The @fs example gets an in-memory preopen seeded by the
  page, or none — the same module then fails gracefully.
  `tests-rs/check_playground_wasi.sh` drives the shipped checker,
  shim and modules headlessly; the shim's fs output matches Node's
  WASI host on the same module.
