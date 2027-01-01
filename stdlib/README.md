# AIL Standard Library Classification (v4.0.0)

## Runtime-Backed Modules (`stdlib/*.ail`) — Executable on Linux / macOS / Windows
These modules wrap real C11 runtime primitives in `runtime/src/ail_runtime.c` and `runtime/src/ail_ai.c`:
- `core.ail` — numeric helpers (`min_i64`, `max_i64`, `clamp_i64`, `abs_i64`)
- `io.ail` — stdout/stderr printing & formatted metric helpers
- `fs.ail` — file reading/writing, `try_*` Result structs carrying path + OS error code, line/word counters
- `process.ail` — `exit`, shell `run` (trusted input only), shell-free argv `exec` / `exec_argv`
- `rand.ail` — deterministic seeded SplitMix64 (`next_i64`/`below`/`range_i64`/`next_f64`/`next_bool`); not cryptographic
- `encoding.ail` — hex/base64 encode + strict `try_decode_*` Result wrappers
- `math.ail` — `pi`, `sigmoid_f64`, `relu_f64`, `sq_f64`
- `alloc.ail` — arena & slab allocator helpers
- `collections.ail` — `VecI64` / `VecF64` helpers
- `sync.ail` — `MutexI64` & `ChannelI64` synchronization helpers
- `async.ail` — monotonic timing & structured task helpers
- `net.ail` — TCP / HTTP server runtime wrappers
- `tensor.ail` — 2D/3D tensor ops, matmul, transpose, FMA
- `autodiff.ail` — `AilTape` reverse-mode AD helpers (scalar forward-mode AD uses `@diff`)
- `nn.ail` — neural-network layer helpers
- `serde.ail` — string quoting / serialization helpers
- `test.ail` — assertion helpers
- `bench.ail` — microbenchmark timing helpers
- `interop.ail` — C / Python interop helpers

## OS-Specific Spec-Only Headers (`stdlib/windows/*.ail`) — NOT Executable on Linux
- `stdlib/windows/*` contains Win32 / COM / WinRT / DX12 / WinUI FFI declarations for Windows cross-compilation targets only. Do **not** import or call `stdlib/windows/*` on Linux/macOS hosts.
