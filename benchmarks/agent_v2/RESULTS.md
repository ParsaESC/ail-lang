# Agent Benchmark v2 — Results

Measured 2026-12-29 on Linux 7.0.0-58-generic x86_64; gcc (Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0; rustc 1.101.0 (4fe83d837 2026-12-22); Python 3.12.3.
20 identical tasks from `benchmarks/agent_efficiency/`, 5 runs per
timing, medians reported. Token counts are a chars/4 proxy, not a real
tokenizer. Reproduce: `sh benchmarks/agent_v2/run.sh`.

| Metric | AIL | Rust | Python | C11 |
|---|---:|---:|---:|---:|
| Correct outputs | 20/20 | 20/20 | 20/20 | 20/20 |
| Source tokens (proxy, total) | 1258 | 1330 | 834 | 1769 |
| Check latency ms (median) | 5.0 | 40.0 | 54.0 | — |
| Diagnostic tokens (proxy, median) | 25.0 | 587.0 | 51.0 | — |
| Runtime ms (median) | 4.0 | 4.0 | 29.0 | 4.0 |
| Binary bytes (median) | 112232.0 | 4607432.0 | — | 15968.0 |

Notes, honestly:

- AIL spec injection costs ~642 proxy tokens once per session
  (`AIL_SPEC_MINI.md`); Rust/Python/C cost 0 because models know them
  from pretraining. AIL source-token advantage only amortizes over
  multi-task sessions.
- Check latency: AIL `check --compact-json` vs `rustc --emit=metadata`
  vs `python3 -m py_compile` (syntax only, no type checking).
- Diagnostic cost: seeded type error appended to each subject. Python
  has no static type error, so its number is a runtime traceback for a
  seeded `int("x")` — not the same failure class.
- Fix loop (seeded missing semicolon): AIL `fix --all` reaches green
  in one command: 1 (1=yes). rustc JSON contains a machine
  suggestion: 0 (1=yes); applying it is the agent's job.
- Runtime includes process startup; tasks are tiny, so startup dominates.
- Where AIL loses: Python source is shorter, C binaries are smaller,
  and AIL needs its spec in context. Numbers above say so plainly.

## Per-task correctness (1 = expected output)
| Task | AIL | Rust | Python | C |
|---|---:|---:|---:|---:|
| 01_binary_search | 1 | 1 | 1 | 1 |
| 02_varint_codec | 1 | 1 | 1 | 1 |
| 03_http_route_dispatch | 1 | 1 | 1 | 1 |
| 04_json_token_count | 1 | 1 | 1 | 1 |
| 05_tensor_matmul_sum | 1 | 1 | 1 | 1 |
| 06_autodiff_deriv | 1 | 1 | 1 | 1 |
| 07_adt_state_machine | 1 | 1 | 1 | 1 |
| 08_concurrent_sum | 1 | 1 | 1 | 1 |
| 09_cli_flag_parser | 1 | 1 | 1 | 1 |
| 10_bounded_counter | 1 | 1 | 1 | 1 |
| 11_palindrome_check | 1 | 1 | 1 | 1 |
| 12_fibonacci_iter | 1 | 1 | 1 | 1 |
| 13_dot_product | 1 | 1 | 1 | 1 |
| 14_retry_backoff | 1 | 1 | 1 | 1 |
| 15_rle_checksum | 1 | 1 | 1 | 1 |
| 16_string_fs_roundtrip | 1 | 1 | 1 | 1 |
| 17_vecstr_map_agg | 1 | 1 | 1 | 1 |
| 18_json_parse_escape | 1 | 1 | 1 | 1 |
| 19_tcp_loopback_echo | 1 | 1 | 1 | 1 |
| 20_reverse_ad_grad | 1 | 1 | 1 | 1 |
