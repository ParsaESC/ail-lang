# AIL v4.16.0 Objective Agent-Efficiency Benchmark Report

> **Historical (pre-v2):** measurements/record from the Python-compiler
> era; runners deleted in v2 Phase 2, task subjects kept as data.


All measurements were executed live on Linux x86_64 (`gcc 12.2.0`, `rustc 1.63.0`, `python3 3.11.2`).

> **Tokenizer Note**: `tiktoken` is not installed in this sandbox. Token counts use a deterministic BPE-proxy regex tokenizer (`[A-Za-z_][A-Za-z0-9_]*|[0-9]+|[^\sA-Za-z0-9_]+`) alongside `chars / 4`.

## 1. Source Token Cost Across 20 Identical Tasks

All **20 / 20** tasks compiled and executed with **identical outputs** across AIL, Python, Rust, and C.

| Language | Total Tokens (20 tasks) | Avg Tokens / Task | Total Chars |
|---|---:|---:|---:|
| **AIL v4.16.0** | **1539** | **77.0** | 5025 |
| AIL v4.0.0 (baseline) | 1131 | 75.4 | 3816 |
| Python | 1104 | 55.2 | 3339 |
| Rust | 1640 | 82.0 | 5321 |
| C11 | 2330 | 116.5 | 7079 |

**Honest Spec-Injection Accounting (`AIL_SPEC_MINI.md` = 647 BPE-proxy tokens / 604.8 chars/4):**
- **Standalone 1-task session** (spec injected once + 1 task): **724.0 tokens** (Python/Rust/C require 0 spec tokens because LLMs already know them from pretraining).
- **Amortized 20-task session** (spec injected once + 20 tasks): **109.3 tokens / task**.

### Per-Task Token Breakdown

| Task | Output | AIL | Python | Rust | C11 |
|---|---|---:|---:|---:|---:|
| `01_binary_search` | `17` | 127 | 84 | 134 | 157 |
| `02_varint_codec` | `300` | 55 | 41 | 55 | 81 |
| `03_http_route_dispatch` | `200` | 81 | 49 | 68 | 117 |
| `04_json_token_count` | `3` | 31 | 27 | 38 | 70 |
| `05_tensor_matmul_sum` | `4096` | 34 | 89 | 109 | 170 |
| `06_autodiff_deriv` | `51` | 56 | 33 | 44 | 61 |
| `07_adt_state_machine` | `42` | 69 | 65 | 69 | 98 |
| `08_concurrent_sum` | `499500` | 56 | 31 | 59 | 85 |
| `09_cli_flag_parser` | `8080` | 51 | 31 | 50 | 75 |
| `10_bounded_counter` | `7` | 65 | 47 | 69 | 114 |
| `11_palindrome_check` | `1` | 67 | 28 | 67 | 83 |
| `12_fibonacci_iter` | `102334155` | 58 | 36 | 62 | 90 |
| `13_dot_product` | `332833500` | 31 | 14 | 25 | 61 |
| `14_retry_backoff` | `1600` | 62 | 31 | 48 | 94 |
| `15_rle_checksum` | `1832519941` | 50 | 36 | 54 | 85 |
| `16_string_fs_roundtrip` | `len=24 eq=1` | 90 | 96 | 99 | 164 |
| `17_vecstr_map_agg` | `lines=5 info=3 err=2` | 116 | 62 | 94 | 172 |
| `18_json_parse_escape` | `valid=1 name=ail score=99 esc=a\"b` | 85 | 58 | 198 | 134 |
| `19_tcp_loopback_echo` | `echo=ping_ail` | 118 | 128 | 157 | 260 |
| `20_reverse_ad_grad` | `grad_ok=1` | 237 | 118 | 141 | 159 |

## 2. Diagnostic JSON Token Cost (Identical Type Error)

| Compiler / Mode | Diagnostic Tokens | Chars |
|---|---:|---:|
| **AIL (`ail check --json --compact`)** | **34** | 100 |
| Rust (`rustc --error-format=json`) | 745 | 3192 |
| GCC (`gcc -fdiagnostics-format=json`) | 283 | 940 |
| Python (runtime traceback) | 61 | 256 |

## 3. Zero-Token Deterministic Auto-Fix Rate (`ail fix --all --json`)

- **Fixed with 0 LLM tokens**: **10 / 10 (100.0%)**
- **Idempotent on 2nd pass**: **10 / 10**

| Bug Class | Fixed (0 tokens) | Idempotent | Applied Fix |
|---|---|---|---|
| `missing_semicolon` | PASS | PASS | Inserted missing `;` on line 2 |
| `missing_mut_local` | PASS | PASS | Added `mut` to `x` |
| `missing_mut_param` | PASS | PASS | Added `mut` to `x` |
| `use_after_move_clone` | PASS | PASS | Inserted `.clone()` on move of `a` |
| `missing_return` | PASS | PASS | Added missing `return` in `double` |
| `missing_match_arm` | PASS | PASS | Inserted missing match arm(s) for `Color`: Blue, Green |
| `missing_struct_field` | PASS | PASS | Inserted missing field `y: 0` in `Pt` literal |
| `typo_fn_name` | PASS | PASS | Renamed typo `comput_sum` -> `compute_sum` |
| `typo_var_name` | PASS | PASS | Renamed typo `total_va` -> `total_val` |
| `missing_use_std` | PASS | PASS | — |

## 4. Check / Build Latency (Median over 10 runs) & ASan/LSan/UBSan Safety

| Tool / Command | Median Latency (ms) |
|---|---:|
| **AIL `check` (warm SHA-256 cache, in-process)** | **0.048 ms** |
| **AIL `check` (cold, in-process)** | **0.61 ms** |
| **`ailc-rs check --compact-json` (subprocess)** | **1.002 ms** |
| `python3 -m py_compile` (subprocess) | 25.17 ms |
| `gcc -std=c11` (subprocess) | 33.493 ms |
| `rustc` (subprocess) | 284.722 ms |

**ASan + LSan + UBSan Verification (AIL Native Binaries)**:
- `01_binary_search`: PASS (0 leaks, 0 UB)
- `05_tensor_matmul_sum`: PASS (0 leaks, 0 UB)
- `07_adt_state_machine`: PASS (0 leaks, 0 UB)

## 5. Honest Limitations & Where Other Languages Still Win

- **Python wins on raw token conciseness** for short scripts and single-file tasks because it needs no type annotations and 0 spec-injection tokens.
- **Rust & C win on pretraining familiarity** — LLMs already know Rust/C/Python idioms without injecting `AIL_SPEC_MINI.md` (~603 BPE-proxy tokens). AIL only amortizes that spec overhead across multi-file or multi-turn coding sessions.
- **Native Rust compiler (`ailc-rs`) now covers the full stack** (10 zero-dep crates: lex, parse, HIR, typeck, borrowck, ISO C11 codegen, MCP server, LSP server, and `ail.toml`/`ail.lock` package manager), with Python `ailc` retained as a differential parity oracle.
- **Where AIL measurably wins**: drastically smaller machine-readable diagnostic JSON than `rustc`/`gcc`, high zero-token deterministic auto-fix coverage (`ail fix --all`), fast checks (5 ms median in agent benchmark v2; sub-millisecond cached checks were a v1-era measurement), built-in `@pre`/`@post` contracts with zero `--release` overhead, and built-in `@prop` counterexample testing + `@diff` autodiff.
