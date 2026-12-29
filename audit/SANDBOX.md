# AIL v3.1.0 Honest Sandbox Disclosure (`audit/SANDBOX.md`)

> **Historical (pre-v2):** this document describes the retired Python
> compiler era. Python was deleted in v2 Phase 2; see GAPS.md and
> PLAN_V2.md for current truth. Kept as record, not current claims.


## Host Environment
- **OS**: Linux 6.12.105+ x86_64 (Debian 12, glibc 2.36)
- **CPU**: Intel Xeon Platinum 8481C (2 vCPUs, AVX-512F/FMA/VNNI/BF16/FP16)
- **Installed Toolchains**: `gcc 12.2.0`, `g++ 12.2.0`, `clang 14.0.6`, `llc`/`opt` (LLVM 14.0.6), `rustc 1.63.0` (no `cargo`), `go 1.19.8`, `x86_64-w64-mingw32-gcc 12-win32`, `python3 3.11.2`, `numpy 2.1.3` (OpenBLAS 0.3.27), `torch 2.16.0+cpu`, `node v18.20.4`, `libopenblas-dev 0.3.21`, `libfftw3-dev 3.3.10`.

## Verified Live on This Host
- Native Linux x86-64 compilation (`--target=native` C backend and `--target=llvm` LLVM 14 `opt -O3` -> `llc`) and execution of all 24 stdlib modules, all 13 frameworks, all 21 examples, and the full `unittest` suite.
- Windows PE32+ x86-64 cross-compilation (`--target=x86_64-pc-windows-gnu` via `x86_64-w64-mingw32-gcc`) producing genuine 19-section `PE32+ executable (console) x86-64, for MS Windows` binaries for `examples/13..16` and `frameworks/ail_winui`, verified with `file`.
- WebAssembly (`.wasm`) binary emission and execution via Node.js V8 (`node v18.20.4`).
- Native Rust compiler frontend (`ailc-rs/target/ailc-rs`) compiled with `rustc 1.63.0 -C opt-level=3 -C target-cpu=native` and differential-tested against Python `ailc` across all 59 `.ail` files.
- Reproducible multi-language performance and non-tautological agent diagnostic benchmarks against installed compilers/runtimes.

## Cannot Be Verified in This Sandbox (Requires Target-Platform CI Runners)
- **Native Windows Runtime Execution**: No Windows OS, MSVC `cl.exe`, WinUI 3 runtime, DirectX 12 GPU driver, or Windows SCM/WDK kernel environment is present. Windows binaries are **cross-compiled and PE32+-validated**, not executed on Windows.
- **macOS / iOS / Android**: No Apple Xcode/Metal SDK, Android NDK, or mobile emulators are installed.
- **Physical GPU Execution (CUDA / ROCm / Vulkan)**: No NVIDIA/AMD GPU hardware (`nvcc`/`hipcc`) is attached; CUDA/ROCm backends emit verified kernel source/PTX-ready code only.
- **Headless Browser DOM Verification**: Chromium `--dump-dom` hangs in this container due to missing DBus/zygote permissions; WASM execution is verified in Node.js V8 instead.
- **Unavailable Comparison Languages**: `zig`, `julia`, `swiftc`, `javac`, `dotnet`, `mojo`, `jax`, `bun`, `tsc`, and `cargo` are not installed on this host.
- **Live LLM API Agent Evals**: No LLM API key is configured; token costs and live LLM repair rates are marked `UNVERIFIED`.
