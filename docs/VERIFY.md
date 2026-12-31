# Verifying AIL's Claims Yourself

AIL makes numeric claims (25-token diagnostics, 5 ms checks, 20/20
benchmark tasks). This page is how to reproduce each one from a clone,
what the numbers do and do not mean, and how to verify a release
archive. Nothing here requires trusting the README.

All commands assume a clone of the repo and `rustc` on `PATH`
(the compiler is zero-dependency Rust built with plain `rustc`).
Benchmarks and test suites also need `gcc`/`cc`/`clang`; the
benchmark additionally uses `python3` for the Python subjects.

## Build the compiler

```sh
export PATH="$HOME/.cargo/bin:$PATH"   # if rustc came from rustup
sh ailc-rs/build.sh
./ailc-rs/target/ailc-rs --version     # ailc-rs 2.0.1
./ailc-rs/target/ailc-rs check --compact-json examples/01_hello_world/main.ail
```

Expected: `Built ailc-rs/target/ailc-rs (… bytes)` (~3 MB stripped),
then a one-line `{"ok":true,…}` check result. This is the same smoke
test the release workflow runs (`.github/workflows/release.yml`).

## Agent benchmark v2

The headline numbers come from 20 identical tasks
(`benchmarks/agent_efficiency/`) implemented in AIL, Rust, Python, and
C11, 5 runs per timing, medians reported. Recorded results, method,
and caveats: [benchmarks/agent_v2/RESULTS.md](../benchmarks/agent_v2/RESULTS.md),
raw numbers in `benchmarks/agent_v2/results.json`.

Reproduce without overwriting the recorded results:

```sh
BENCH_OUT=/tmp/ail-bench sh benchmarks/agent_v2/run.sh
cat /tmp/ail-bench/results.json
```

(`BENCH_OUT` redirects the output; without it the script rewrites
`benchmarks/agent_v2/RESULTS.md` and `results.json` in place.
`BENCH_RUNS=N` changes runs per timing. The script needs a prebuilt
`ailc-rs/target/ailc-rs` and exits with a reminder if it is missing.)

### What to expect

Recorded 2026-12-29 on Linux x86_64 (`gcc 13.3.0`, `rustc 1.101.0`,
Python 3.12.3), and re-run 2026-12-31 on the same class of machine:

| Metric | Recorded (RESULTS.md) | Re-run 2026-12-31 |
| --- | ---: | ---: |
| Correct outputs (AIL/Rust/Python/C) | 20/20 each | 20/20 each |
| Diagnostic tokens, seeded type error (AIL) | **25** | **25** |
| Diagnostic tokens (rustc JSON / Python traceback) | 587 / 51 | 587 / 51 |
| Check latency, median (AIL) | **5 ms** | 3 ms |
| Check latency (rustc `--emit=metadata` / `py_compile`) | 40 / 54 ms | 37 / 53 ms |
| Source tokens, 20 tasks (AIL/Rust/Python/C) | 1258/1330/834/1769 | identical |
| Spec injection (`AIL_SPEC_MINI.md`) | ~642 | 646 |
| Runtime, median (AIL) | 4 ms | 3 ms |
| Binary size, median (AIL) | 112,232 B | 112,136 B |

How to read this honestly:

- **25 tokens is exact and deterministic** — it is the byte length of
  the compact-JSON diagnostic divided by 4 (see below), so it
  reproduces bit-for-bit. The seeded error is
  `fn __bench_err() -> i64 = "x";` appended to each subject.
- **5 ms is a median wall-clock on one machine, not a guarantee.**
  The re-run measured 3 ms; a loaded or slower machine will measure
  more. The durable claim is the order of magnitude and the gap to
  `rustc --emit=metadata` (~40 ms) and `python3 -m py_compile`
  (~54 ms, syntax only — no type checking, so it is not the same
  work AIL's `check` does).
- **Token counts are a chars/4 proxy**, not a real tokenizer. They
  are comparable across the four languages under the same proxy, but
  no specific model's tokenizer will produce exactly these numbers.
- **Python's 51 is not the same failure class**: Python has no static
  type error, so its number is a runtime traceback for a seeded
  `int("x")`.
- **The spec tax is included in the ledger**: AIL needs
  `AIL_SPEC_MINI.md` (~646 proxy tokens at current size; the recorded
  642 predates a small spec edit) injected once per session, while
  Rust/Python/C cost 0 because models know them from pretraining.
  AIL's per-diagnostic advantage amortizes over multi-turn sessions;
  for a one-off script it may not pay off.
- **Where AIL loses is in the same table**: Python source is shorter
  (834 vs 1,258), C binaries are smaller (16 KB vs 112 KB median —
  AIL links its RAII/JSON/TCP/AD runtime), and runtime is a tie at
  startup-dominated ~3–4 ms.
- The fix-loop row (seeded missing semicolon, `fix --all` reaches
  green in one command) is weak evidence on its own: AIL's grammar
  tolerates the missing semicolon, so `check` is green even before
  `fix` runs. Stronger auto-fix evidence is the fixture set in the
  toolchain suite below (`fix_move`, `fix_return`, `fix_match`,
  `fix_field`, `fix_typo`, `fix_field_typo`, `fix_import` — each
  broken → `fix --all` → check green → idempotent).

Spot-check the diagnostic claim by hand, no benchmark needed:

```sh
printf 'fn bad() -> i64 = "x";\nfn main() { println(bad()); }\n' > /tmp/bad.ail
./ailc-rs/target/ailc-rs check --compact-json /tmp/bad.ail
# {"ok":false,"e":[{"c":"E0201","l":1,"col":19,"m":"return expected i64, got str","fix":"fix return"}]}
```

## Test suites

Three suites, all plain `sh`, no Python. Each rebuilds `ailc-rs`
first (except `run_cases.sh` with `AIL_CASES_SKIP_BUILD=1`), so a
green run also proves the compiler builds from source. CI runs all
three on Linux, Windows, and macOS (`.github/workflows/ci.yml`);
`make test` runs them locally in order.

```sh
sh tests-rs/check_honesty.sh     # honesty regressions
sh tests-rs/check_toolchain.sh   # toolchain regressions
sh tests-rs/run_cases.sh         # frozen behavior cases
```

- **`tests-rs/check_honesty.sh`** — the "no silent lies" suite:
  unknown attributes and `@kernel` must hard-error (`E0002`, exit 1);
  implemented attributes (`@pre`/`@post`/`@diff`/`@test`/`@prop`/
  `@bench`/`@derive`) must keep working; `spawn` must run on a real
  thread; `async` must warn loudly (`W0602`) because it still runs
  synchronously. Ends with `ALL HONESTY TESTS PASSED`
  (15 checks at v2.0.1).
- **`tests-rs/check_toolchain.sh`** — native `test` runner
  (`@test`/`@prop`, seeded repro), `fmt`, `lint`, `@derive`, `@bench`,
  the auto-fix fixture classes above, agent-core commands
  (`explain`/`index`/`context`/`query`/`refactor`/`verify`/`repl`),
  MCP/LSP protocol checks, ASan/LSan/UBSan runs of generated C, and
  the registry/git-dependency suite (`tests-rs/check_registry.sh`,
  local `file://` repos, no network). Ends with
  `ALL TOOLCHAIN TESTS PASSED` (237 checks at v2.0.1; takes a few
  minutes, mostly the rebuild and sanitizer compiles).
- **`tests-rs/run_cases.sh`** — 120 frozen behavior cases under
  `tests-rs/cases/<group>/<case>/` (`case.ail` + `expect.txt`, format
  in `tests-rs/cases/README.md`). Exit 0 iff no FAIL and no XPASS —
  an expected-failure case that starts passing fails the run so the
  manifest gets updated instead of silently absorbing the fix.
  Useful knobs: `sh tests-rs/run_cases.sh <filter-substring>`,
  `AIL_CASES_JOBS=N` (default 4), `AIL_CASE_TIMEOUT=S` (default 120).
  At v2.0.1: `120 total, 119 pass, 0 fail, 0 xfail, 0 xpass,
  1 retired-expectation`.

Counts above are from a 2026-12-31 Linux x86_64 run of exactly these
commands against v2.0.1; they will grow as suites gain checks. A
count mismatch alone is not a failure — the `ALL … PASSED` line and
exit code 0 are the verdict.

There is also a per-program verifier, unrelated to the suites:
`ailc-rs verify <file|dir>` (e.g. `make verify`, which checks
`examples/01_hello_world/main.ail` and prints
`verify: PASS (1 files, 0 issue(s))`).

## Release archive checksums

Each tagged release (`v*`) is built by `.github/workflows/release.yml`
on Linux/macOS/Windows runners and published with one archive per
platform plus a `SHA256SUMS` covering all of them:

```text
ail-v2.0.1-linux-x86_64.tar.gz
ail-v2.0.1-macos-aarch64.tar.gz
ail-v2.0.1-windows-x86_64.tar.gz
SHA256SUMS
```

Download your platform's archive **and** `SHA256SUMS` into the same
directory, then verify before extracting:

```sh
# With the GitHub CLI (authenticated):
gh release download v2.0.1 --repo ParsaESC/ail-lang \
  --pattern 'ail-v2.0.1-linux-x86_64.tar.gz' --pattern 'SHA256SUMS'

# Or download both files from the release page in a browser.
sha256sum -c SHA256SUMS --ignore-missing
# ail-v2.0.1-linux-x86_64.tar.gz: OK
```

On macOS use `shasum -a 256 -c SHA256SUMS` (no `--ignore-missing`;
download all archives or check the one line by hand). The installer
can do the same check as part of a from-source install:

```sh
./scripts/install.sh --verify-sha256 /path/to/SHA256SUMS --from-source
```

It verifies every file listed in `SHA256SUMS` in that directory
first and aborts on any mismatch, before building or installing
anything. (So keep only the archives you actually downloaded next to
the `SHA256SUMS`, or the missing ones will fail the check — that is
the installer being strict, not a bad download.)

What this proves and does not prove: a matching checksum shows the
archive you downloaded is byte-identical to the one the release
workflow produced and hashed. `SHA256SUMS` itself is not signed, so
this is integrity against corruption and partial/tampered downloads
relative to the release page — not a signature chain back to the
maintainer. If that distinction matters to you, build from source
(above) and compare behavior, or audit `release.yml` and the tag.

## If something does not reproduce

- Check you are on the tag you think you are:
  `git describe --tags` and `./ailc-rs/target/ailc-rs --version`.
- Benchmark timings move with machine load; re-run with
  `BENCH_RUNS=15` before concluding anything from a few ms.
- A suite failure prints the failing check name and the compiler
  output that caused it; that output, plus `rustc --version` and your
  OS, is exactly what a useful bug report needs.
