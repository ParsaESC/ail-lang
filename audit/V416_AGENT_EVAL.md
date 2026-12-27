# AIL v4.16.0 Agent-Efficiency & Dual-Compiler Evaluation (`audit/V416_AGENT_EVAL.md`)

All metrics below were measured live on Linux x86_64 (`gcc 12.2.0`, `rustc 1.63.0`, `python3 3.11.2`, `ailc-rs` 10-crate stripped binary) across **20 identical tasks** (`benchmarks/AGENT_EFFICIENCY.json`, 20/20 identical outputs across AIL, Python, Rust, and C11).

## Summary Scorecard (20 Tasks)

| Metric | AIL v4.16.0 | Python 3.11 | Rust 1.63 | C11 (`gcc -O2`) |
|---|---:|---:|---:|---:|
| Total Source Tokens (20 tasks, BPE-proxy) | **1,539** (77.0/task) | **1,104** (55.2/task) | 1,640 (82.0/task) | 2,330 (116.5/task) |
| Spec-Injection Overhead (`AIL_SPEC_MINI.md`) | 603 tokens | 0 tokens | 0 tokens | 0 tokens |
| Diagnostic JSON Tokens (type error) | **54** | 61 (traceback) | 745 (`13.8x`) | 283 (`5.2x`) |
| Zero-Token Auto-Fix Rate (10 bug classes) | **10/10 (100%)** | N/A | N/A | N/A |
| Check / Compile Latency (median) | **0.991 ms** (`ailc-rs`) / **0.092 ms** (MCP) | ~18 ms (`py_compile`) | 279.459 ms | 27.951 ms |
| Execution Runtime (20-task median) | **0.80 ms** | 10.32 ms | 1.15 ms | **0.72 ms** |
| Native Binary Size (20-task median) | 98,952 B | interpreted | 11,602,592 B | **15,960 B** |

## Where AIL Measurably Wins
1. **Diagnostic Token Economy (`13.8x` vs `rustc`, `5.2x` vs `gcc`)**: Compact JSON diagnostics (`54` tokens vs `745` in `rustc` and `283` in `gcc`) plus `10/10` idempotent zero-token auto-fixes (`ailc-rs fix`) dramatically shrink agent repair loops.
2. **Sub-Millisecond Native Feedback Loop**: `ailc-rs check` runs in **0.991 ms** cold-start (`282x` faster than `rustc`, `28x` faster than `gcc`), and persistent `ailc-rs mcp` `ail_check` runs in **0.092 ms** on inline source (`1.265 ms` on `tools/ail_kv/main.ail`).
3. **Concise Safe Systems Code**: Across 20 real tasks (including owned `String` + `std::fs`, `VecStr` + `MapI64`, `std::json`, loopback `std::net` TCP, and reverse-mode tensor AD), AIL beats Rust on raw source tokens (**1,539 vs 1,640**) and beats C11 by **33.9%** (**1,539 vs 2,330**) while compiling to **0.80 ms** native binaries (`12.9x` faster than Python) with zero leaks/UB under ASan/LSan/UBSan.
4. **Built-in Agent Tooling**: Native stdio MCP server (`ailc-rs mcp`), stdio LSP server (`ailc-rs lsp`), and deterministic `ail.toml`/`ail.lock` package manager ship inside a single **1.85 MB** zero-dependency binary.

## Where Python, Rust & C11 Still Win (Honest Assessment)
1. **Pretraining Familiarity & Spec Overhead**: LLMs know Python, Rust, and C11 with `0` spec tokens. AIL requires injecting `AIL_SPEC_MINI.md` (~603 tokens), so on a single throwaway script Python/Rust still have lower total prompt cost; AIL amortizes its spec cost over multi-file or multi-turn sessions (by task 20, amortized overhead is ~30 tokens/task).
2. **Raw Source Conciseness (Python)**: Dynamically typed Python (**1,104 tokens**) remains ~28% shorter than statically typed AIL (**1,539 tokens**) for small scripts and quick prototypes.
3. **Minimal Binary Size & Raw C Overhead (C11)**: Bare C11 binaries (**15.9 KB**, **0.72 ms**) are smaller than AIL binaries (**98.9 KB**, **0.80 ms**) because AIL links its RAII/JSON/TCP/AD runtime.
4. **Ecosystem Maturity (Rust & Python)**: Rust (`crates.io`) and Python (`PyPI`) have vast third-party ecosystems; AIL currently supports local path dependencies (`ail.toml` + `ail.lock`) rather than a public package registry.
