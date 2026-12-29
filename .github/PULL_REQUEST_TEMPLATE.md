## Summary

Describe what this pull request changes and why.

## Checklist

- [ ] `cd ailc-rs && cargo check --all-targets` passes cleanly
- [ ] `./ailc-rs/build.sh` (POSIX) or `pwsh -File ailc-rs/build.ps1` (Windows) builds cleanly
- [ ] Native suites pass (`make test`: honesty + toolchain + frozen cases, Python-free)
- [ ] `AIL_SPEC_MINI.md` stays strictly under `650` tokens
- [ ] No stray build artifacts (`target/`, `*.o`, `*.a`, `*.exe`, `*.rlib`, `__pycache__/`) are committed
- [ ] `GAPS.md` / docs updated if capabilities or known limitations changed
