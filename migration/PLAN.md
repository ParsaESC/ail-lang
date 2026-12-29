# AIL Python-to-Rust Compiler Migration Plan (`migration/PLAN.md`)

> **Historical (pre-v2):** this document describes the retired Python
> compiler era. Python was deleted in v2 Phase 2; see GAPS.md and
> PLAN_V2.md for current truth. Kept as record, not current claims.


## Overview
AIL v1.0–v3.0 used a Python compiler frontend (`ailc/`), which kept cold `ail check` latency around ~91 ms. In v3.1.0, we initiated the incremental migration to a native Rust compiler workspace (`ailc-rs/`), delivering compiled Stage 1 (`ailc-lexer`) and Stage 2 (`ailc-parser`) crates plus the `ailc-rs` CLI binary.

## Crate Architecture & Current Status

| Stage | Python Module | Rust Crate (`ailc-rs/`) | v3.1.0 Status | Verification |
|---|---|---|---|---|
| 1. Lexer | `ailc/lexer.py` | `ailc-rs/ailc-lexer` | **COMPLETE** | 59/59 corpus files 100% token-kind match |
| 2. Parser | `ailc/parser.py` | `ailc-rs/ailc-parser` | **COMPLETE (top-level AST)** | 59/59 corpus files 100% uses/structs/fns match |
| CLI Driver | `ailc/cli.py` | `ailc-rs/ailc-cli` | **COMPLETE (`lex`/`parse`/`bench`)** | Built with `rustc 1.63.0 -C opt-level=3 -C target-cpu=native` |
| 3. Macro Expansion | `ailc/macros.py` | `ailc-macros` (planned) | Planned (v3.2) | Differential test against `ailc/macros.py` |
| 4. HIR & Shape Checker | `ailc/hir.py` | `ailc-hir` (planned) | Planned (v3.2) | Port static `Tensor<dtype, [dims]>` verifier |
| 5. MIR & Ownership/Borrow | `ailc/mir.py` | `ailc-mir` (planned) | Planned (v3.3) | Port E0401-E0405 borrow & data-race checker |
| 6-8. LIR / LLVM / Linker | `ailc/{lir,codegen,linker}.py` | `ailc-codegen` (planned) | Planned (v3.4) | Direct LLVM C API / inkwell + MinGW/MSVC linker |

## Measured v3.1.0 Migration Results (Live on Host)
- **Differential Equivalence**: **59/59 (100.0%)** of all `.ail` files across `stdlib/`, `stdlib/windows/`, `frameworks/`, and `examples/` produce identical token streams and identical top-level symbol tables (`uses`, `structs`, `functions`) between Python `ailc` and Rust `ailc-rs`.
- **Lex + Parse Throughput (4,501 LOC, 43,506 tokens)**:
  - Python `ailc` median: **145.780 ms**
  - Rust `ailc-rs` median: **2.056 ms**
  - **Measured Speedup**: **70.9x faster**
- **Build Command** (works with standalone `rustc` when `cargo` is unavailable):
  ```sh
  sh ailc-rs/build.sh
  ./ailc-rs/target/ailc-rs parse examples/13_windows_winui_app/main.ail
  ```
