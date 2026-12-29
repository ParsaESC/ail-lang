# Contributing to AIL

Thank you for contributing to AIL! The toolchain is a single native Rust
compiler, `ailc-rs` (zero external crates, built with plain `rustc`).
There is no Python in the toolchain since v2 Phase 2.

## Prerequisites
- `rustc` (any recent stable; no cargo needed)
- A C11 compiler (`gcc` or `cc`; override with `AIL_CC`)

## Running the Test Suites
```bash
sh ailc-rs/build.sh
sh tests-rs/check_honesty.sh
sh tests-rs/check_toolchain.sh
sh tests-rs/run_cases.sh
# or simply: make test
```

## Extension Workflows
1. **Add a Standard Library Module**: Create `stdlib/<name>.ail` with
   `///` doc comments, verify with `ailc-rs check`/`ailc-rs doc stdlib`,
   and add behavior cases under `tests-rs/cases/` (see its README).
2. **Add a compiler feature**: implement it in the relevant `ailc-rs`
   crate, add fixtures/assertions to `tests-rs/check_toolchain.sh` or
   `check_honesty.sh`, keep `AIL_SPEC_MINI.md` under 650 tokens, and
   record honest limits in `GAPS.md`.
3. **Propose a Language Change**: Copy `rfcs/0000-template.md` to
   `rfcs/NNNN-my-proposal.md`.

The Python plugin API (`CompilerPass`/`CodegenBackend`/`DeriveMacro`)
was retired with the Python compiler in v2; there is no plugin surface
today.

## Code Quality Gates
Before opening a pull request, ensure:
```bash
./ailc-rs/target/ailc-rs fmt --check stdlib
./ailc-rs/target/ailc-rs lint stdlib
make test
```
