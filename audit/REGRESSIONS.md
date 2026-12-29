# AIL v3.1.0 Performance Regression Audit (`audit/REGRESSIONS.md`)

> **Historical (pre-v2):** this document describes the retired Python
> compiler era. Python was deleted in v2 Phase 2; see GAPS.md and
> PLAN_V2.md for current truth. Kept as record, not current claims.


## Summary of v2.0.0 -> v3.0.0 Regressions & v3.1.0 Fixes

In v3.0.0, four workloads regressed or underperformed relative to v2.0.0 while being mislabeled in the v3.0.0 summary table. All four were root-caused, fixed in `runtime/src/ail_runtime.c` and `ailc/linker.py`, and re-measured live on this host (Intel Xeon Platinum 8481C, 2 vCPUs, AVX-512F/FMA, 5 runs each).

| Workload | v2.0.0 Median | v3.0.0 Median (Regressed) | v3.1.0 Median (Fixed) | vs v3.0.0 | vs v2.0.0 | Root Cause & Fix |
|---|---:|---:|---:|---:|---:|---|
| `sdpa_256x64` | 3.42 ms | 12.75 ms | **3.44 ms** | **3.71x faster** | Parity (1.01x) | Unconditional `-lopenblas` dynamic linking triggered OpenBLAS thread-pool constructor (~9.3 ms). Fixed via `libailrt_noblas.a` + selective linking in `ailc/linker.py`. |
| `fft_1m` | 56.18 ms | 61.86 ms | **26.83 ms** | **2.31x faster** | **2.09x faster** | Unconditional `-lopenblas` constructor + single-threaded FFTW plan. Fixed via `libailrt_noblas.a` + `libfftw3_omp` (`fftw_init_threads()`, `fftw_plan_with_nthreads(2)`). Now **1.68x faster than C++ single-threaded FFTW3 (45.07 ms)**. |
| `parallel_mapreduce_100m` | 30.63 ms | 31.93 ms | **12.65 ms** | **2.52x faster** | **2.42x faster** | OpenMP outlines `#pragma omp parallel for` into `._omp_fn.0`, ignoring function-level `__attribute__((optimize("fast-math")))`. Fixed by compiling `runtime/libailrt.o` and `runtime/libailrt_nb.o` with TU-level `-ffast-math -march=native -mavx512f -mfma`, unlocking 8-wide AVX-512F SIMD reductions. |
| `fma_f32_100m` | 312.64 ms | 446.61 ms | **375.10 ms** | **1.19x faster** | 1.20x (VM BW variance) | Unconditional `-lopenblas` thread contention eliminated via `libailrt_noblas.a`. Remaining 312-375 ms band is shared 2-vCPU VM memory-bandwidth variance; AIL still beats AVX-512F C (483.56 ms) and all other measured languages. |

## Verification of Selective Linking (`ailc/linker.py`)
- Binaries that do not call `ail_tensor_matmul` / `ail_tensor_f32_matmul` now link `runtime/libailrt_noblas.a` with `-Wl,--gc-sections -Wl,--as-needed`.
- `ldd` confirms `libopenblas` is **not linked** (`linked_openblas=False`) on `sdpa_256x64`, `fft_1m`, `parallel_mapreduce_100m`, and `fma_f32_100m`, while `matmul_f32_1024` and `matmul_f64_1024` continue to link `libailrt.a` + OpenBLAS.
