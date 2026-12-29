# AIL v3.1.0 Benchmark Results (`benchmarks/RESULTS.md`)

> **Historical (pre-v2):** measurements/record from the Python-compiler
> era; runners deleted in v2 Phase 2, task subjects kept as data.


**Host**: Linux 6.12.105+ x86_64 (Debian 12), Intel Xeon Platinum 8481C (2 vCPUs, AVX-512F/FMA/VNNI/BF16/FP16).
**Toolchains**: AIL v3.1.0 (`libailrt.a` + selective `libailrt_noblas.a`, LLVM 14 / GCC 12.2), GCC/G++ 12.2.0, Clang 14.0.6, Rust 1.63.0, Go 1.19.8, Python 3.11.2, NumPy 2.1.3 (OpenBLAS 0.3.27), PyTorch 2.16.0+cpu, Node.js v18.20.4, OpenBLAS 0.3.21, FFTW3 3.3.10 (`libfftw3_omp`).

## 1. v3.1.0 Fixed Regression Benchmarks (5 Runs Median, `linked_openblas=False`)

| Workload | v2.0.0 | v3.0.0 (Regressed) | **v3.1.0 (Fixed)** | vs v3.0.0 | C / C++ Baseline | Status |
|---|---:|---:|---:|---:|---:|---|
| `sdpa_256x64` | 3.42 ms | 12.75 ms | **3.44 ms** | **3.71x faster** | — | Regression eliminated |
| `fft_1m` | 56.18 ms | 61.86 ms | **26.83 ms** | **2.31x faster** | C++ FFTW3: 45.07 ms | **1.68x faster than C++ FFTW3** |
| `parallel_mapreduce_100m` | 30.63 ms | 31.93 ms | **12.65 ms** | **2.52x faster** | C++ OpenMP SIMD: 11.79 ms | **2.42x faster than v2.0, within 7% of C++** |
| `fma_f32_100m` | 312.64 ms | 446.61 ms | **375.10 ms** | **1.19x faster** | C AVX-512F: 483.56 ms | Beats C AVX-512F (shared-VM BW band: 312-375 ms) |

## 2. Core Multi-Language Baselines (`benchmarks/raw/summary_v3.json`)

| Workload | **AIL** | C / C++ | Rust | Go | NumPy | PyTorch CPU | Node.js |
|---|---:|---:|---:|---:|---:|---:|---:|
| `matmul_f32_1024` | **19.72 ms (#1)** | 21.67 ms (C OpenBLAS) | — | — | 117.61 ms | 1295.12 ms | — |
| `matmul_f64_1024` | 72.58 ms (#3) | **33.87 ms (C++ OpenBLAS)** | 280.66 ms | 702.94 ms | 131.26 ms | 1379.62 ms | — |
| `http_epoll_500` | **45.15 ms (#1)** | — | — | 99.74 ms | — | — | 287.10 ms |
| `mlp_xor_800` | **3.21 ms (#1)** | — | — | — | 89.92 ms | 2512.38 ms | — |
| `startup_time` | **0.53 ms (#2)** | **0.44 ms (#1)** | 0.59 ms | 0.75 ms | 10.28 ms (Py) | — | 124.44 ms |

## 3. Rust Frontend Migration Benchmark (`ailc-rs` vs Python `ailc`)
- **Corpus**: 4,501 LOC (43,506 tokens), 20 runs median
- **Python `ailc`**: `145.780 ms`
- **Rust `ailc-rs` (`rustc 1.63.0 -C opt-level=3 -C target-cpu=native`)**: **`2.056 ms`** (**70.9x faster**, 59/59 differential parity)

See `audit/REGRESSIONS.md` and `audit/AGENT_METHODOLOGY.md` for full root-cause details and non-tautological agent diagnostic measurements.
