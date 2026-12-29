# Frozen B-group behavior cases

Data-driven behavior cases extracted from the Python test suite (Phase 2
slice 4, Part B), executed against `ailc-rs` by `tests-rs/run_cases.sh`.
These freeze what the Python compiler/tests asserted — diagnostic codes,
run stdout, exit behavior — so the Python harness can be retired without
losing the behavior contract. Expectations were **not** weakened to make
cases pass: a case that fails under `ailc-rs` today keeps its Python
expectation and is marked `xfail` with the observed gap (see below).
When a gap is fixed, the case reports **XPASS** and the runner exits
nonzero until the `xfail=` line is removed.

Run them:

```sh
sh tests-rs/run_cases.sh            # builds ailc-rs first
sh tests-rs/run_cases.sh v43/       # optional substring filter
AIL_CASES_SKIP_BUILD=1 sh tests-rs/run_cases.sh   # reuse binary
AIL_CASES_JOBS=1 sh tests-rs/run_cases.sh         # sequential (default 4)
AIL_CASE_TIMEOUT=60 sh tests-rs/run_cases.sh      # per-case timeout (default 120s)
```

At extraction time (2026-12-29): **120 cases — 82 pass, 38 xfail,
0 fail, 0 xpass** (73 `check`, 46 `run`, 1 `test`).

After Phase 2 slice 5 (xfail burn-down, 2026-12-29): **120 cases —
119 pass, 0 xfail, 0 fail, 0 xpass, 1 retired-expectation**
(`v32/p3_4_kernel_source_compiles`, see below).

## Format

One directory per case: `cases/<group>/<case>/case.ail` + `expect.txt`.
Extra files in the case directory are fixtures: they are copied beside
`case.ail` (so `use helper_mod;` resolves) and into the run working
directory (which starts otherwise empty, so relative-path and
list-directory behavior is deterministic). `expect.txt` is `key=value`
lines (`#` comments allowed); unknown keys fail the case.

| key | meaning |
|---|---|
| `source=` | provenance: `tests/<file>::<test method>` |
| `mode=` | `check` (`ailc-rs check --compact-json`), `run` (`ailc-rs run`), or `test` (`ailc-rs test`) |
| `expect=` | `ok` (exit 0; for `check` also `"ok":true`) or `error` (exit nonzero; for `check` also `"ok":false`) |
| `code=` | diagnostic code that must appear in check output, e.g. `E0201` (check+error only) |
| `diag_line=` | a diagnostic must be reported on this line (check+error only) |
| `stdout_contains=` / `stdout_not_contains=` / `stderr_contains=` | literal substring assertions (repeatable) |
| `stdout_exact=` | exact stdout, trailing newline ignored; `\n` escapes a newline |
| `file=` | repo-relative AIL file to run instead of `case.ail` (no `case.ail` in the case dir) |
| `args=` | extra argv after the file, space-separated (no spaces inside a value) |
| `env=` | `KEY=value` environment for the run (repeatable, no spaces) |
| `xfail=` | expected-fail reason; case must currently fail, XPASS fails the suite |
| `retired=` | Python expectation contradicts a documented v2 decision; counted separately as retired-expectation, XPASS fails the suite |
| `note=` | extraction note: partial coverage or adaptation, when applicable |

## Coverage

Source scope: the 12 B-group files below, 104 test methods. A method is
**full** when all its behavior assertions are frozen as cases,
**partial** when its AIL behavior is frozen but some assertion class is
not (recorded in the case's `note=`), and **none** when nothing was
extracted (listed under Not extracted). 85 of 104 methods contribute at
least one case; multi-assertion methods contribute several (120 total).

| group | source file | methods | full | partial | none | cases |
|---|---|---:|---:|---:|---:|---:|
| safety | tests/test_safety_and_conformance.py | 11 | 11 | 0 | 0 | 11 |
| v32 | tests/test_v32_fixes.py | 20 | 14 | 4 | 2 | 23 |
| v42 | tests/test_v42_hardening.py | 13 | 2 | 7 | 4 | 17 |
| v43 | tests/test_v43_hardening.py | 11 | 2 | 6 | 3 | 18 |
| v431 | tests/test_v431_hardening.py | 8 | 2 | 3 | 3 | 12 |
| v44 | tests/test_v44_stdlib.py | 8 | 1 | 6 | 1 | 10 |
| v33_ws1 | tests/test_v33_ws1_raii.py | 7 | 6 | 1 | 0 | 7 |
| v33_ws2 | tests/test_v33_ws2_language.py | 8 | 5 | 3 | 0 | 8 |
| v331 | tests/test_v331_fixes.py | 5 | 5 | 0 | 0 | 5 |
| v321 | tests/test_v321_fixes.py | 3 | 1 | 2 | 0 | 4 |
| v33_ws4 | tests/test_v33_ws4_ai_concurrency.py | 4 | 2 | 2 | 0 | 5 |
| v31 | tests/test_v31_depth_and_migration.py | 6 | 0 | 0 | 6 | 0 |
| **total** | | **104** | **51** | **34** | **19** | **120** |

Partial-coverage assertion classes (behavior frozen, these not):
generated-C substring/symbol checks, strict-ISO-C11 `gcc` compilation of
generated C, ASan/LSan/UBSan runs, compact-JSON token budgets,
whole-corpus `ailc-rs check` sweeps that accompanied a snippet case,
LLVM/ROCm/WASM target-specific compilation (frozen as `check` ok where
the Python test asserted the source compiles), one diagnostic column
assert (line kept), one stdout `startswith` (frozen as contains), and
JSON parsing of the ail_kv self-test summary (banner + exit 0 kept).

Adaptations (faithful, noted per case): AIL sources are the exact
strings from the Python tests, except — the v44 fs case uses relative
paths in the runner's fresh empty cwd instead of absolute temp paths
(list-dir count preserved); the safetensors case ships fixture files
built byte-for-byte as the test builds them and references them by
relative name; the 1285-byte long-string key and the 100-live-Strings
source are generated exactly as the tests generate them; the BOM case
ships a real UTF-8 BOM; the module-visibility cases ship `helper_mod.ail`
beside `case.ail`; ail_kv cases use `file=tools/ail_kv/main.ail` instead
of copying the tool; the env/process/time case gets its argv/env from
the manifest. The two v32 lexer cases keep the exact fragments the
Python test passed to `tokenize()`.

## XFAIL list (0) + retired-expectation (1)

Slice 5 burned down all 38 extraction-time xfails: 37 fixed in the
compiler (markers removed, cases now pass) and 1 reclassified as a
retired expectation. No expectation was weakened.

- `v32/p3_4_kernel_source_compiles` — **retired-expectation**: Python's
  ROCm target compiled this `@kernel` source, but CUDA/ROCm backends
  are retired in v2 (PLAN_V2 Phase 2), not ported. ailc-rs keeps the
  hard `E0002` honesty error for `@kernel` by design, so this case
  intentionally does not meet its Python expectation and is counted
  separately (`retired=` in expect.txt, RETIRED in runner output).

## Not extracted (19 methods)

- `tests/test_v32_fixes.py::test_p3_2_gguf_v3_binary_layout_and_safetensors_safety` — C runtime harness (gcc + GGUF/SafeTensors binary layout), no AIL source behavior.
- `tests/test_v32_fixes.py::test_p3_3_windows_critical_section_and_deterministic_upgrade_code` — Windows shim text + packaging internals.
- `tests/test_v42_hardening.py::test_kv_http_server_asan_lsan_ubsan_and_zero_warnings` — sanitizer/C-warning check; ail_kv behavior covered by the two kv cases.
- `tests/test_v42_hardening.py::test_friction_log_exists` — documentation file existence/content.
- `tests/test_v42_hardening.py::test_ws2_closures_and_chained_hof_asan_lsan_zero_leaks` — same source as `v42/capturing_closures_and_hof`, ASan-only difference.
- `tests/test_v42_hardening.py::test_ws4_version_spec_mini_and_benchmark_artifacts` — version string, spec token budget, benchmark JSON artifact.
- `tests/test_v43_hardening.py::test_ws1_6_gaps_md_honesty_cleanup` — GAPS.md content.
- `tests/test_v43_hardening.py::test_ws3_ailc_rs_stage4_parity_all_sources` — whole-corpus check sweep, not a single-source behavior case.
- `tests/test_v43_hardening.py::test_ws4_version_430_and_spec_mini_budget` — version/spec budget.
- `tests/test_v431_hardening.py::test_ws1_2_vec_str_push_null_guard_asan` — C runtime NULL-guard harness under ASan.
- `tests/test_v431_hardening.py::test_ws1_3_gaps_documents_vec_str_pop_ring_buffer_cap` — GAPS.md content.
- `tests/test_v431_hardening.py::test_ws3_version_and_spec_budget` — version/spec budget.
- `tests/test_v44_stdlib.py::test_ws4_version_and_spec_budget` — version/spec budget.
- `tests/test_v31_depth_and_migration.py` (all 6 methods) — whole-corpus sweeps (stdlib check, frameworks run, ailc-rs differential parity), Windows PE32+ cross-compilation, audit-doc existence, and benchmark-artifact JSON; none is a single-source behavior case.
