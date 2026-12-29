# Extending AIL

The Python plugin API (`CompilerPass`/`CodegenBackend`/`DeriveMacro`)
was retired with the Python compiler in v2 Phase 2. There is no plugin
surface today; extension happens in the Rust compiler, the stdlib, or
AIL packages.

## 1. Adding a Standard Library Module
1. Create `stdlib/<module>.ail` with `pub fn` items and `///` doc
   comments (see `extensions/example_stdlib/stats.ail`).
2. Import with `use <module>;` and verify:
   `ailc-rs check` on a consumer, `ailc-rs doc stdlib` for API docs.
3. Add behavior cases under `tests-rs/cases/` (see its README).

## 2. Adding a Compiler Feature
Implement it in the relevant `ailc-rs` crate (lexer/parser/hir/typeck/
borrow/codegen/tools), add fixtures to `tests-rs/check_toolchain.sh` or
`check_honesty.sh`, keep `AIL_SPEC_MINI.md` under 650 tokens, and record
honest limits in `GAPS.md`. Unknown attributes and unimplemented
constructs must error loudly, never silently pass.

## 3. Consuming a Local Package
```bash
ailc-rs init consumer_app --template cli
# declare a local path dependency in consumer_app/ail.toml:
#   [dependencies]
#   mathkit = { path = "../extensions/example_package/mathkit" }
cd consumer_app
ailc-rs lock .
ailc-rs build --locked
```
Remote registry publishing is Phase 3 work (see PLAN_V2.md); today
dependencies are local paths pinned by SHA-256 in `ail.lock`.
