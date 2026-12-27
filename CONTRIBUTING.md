# Contributing to AIL

Thank you for contributing to AIL! Every compiler stage and extension point is designed so external developers can add features without modifying core internals.

## Prerequisites
- Python 3.11+
- GCC 11+ (C11 compiler & `ar`)
- Node.js 18+ (for WebAssembly backend verification)
- Optional: `numpy`, `onnxruntime` (for Python/ONNX interop tests)

## Running the Test Suite
```bash
make build-runtime
python3 -m unittest discover -s tests -v
```

## Extension Workflows
See `docs/tutorials/extending_ail.md` for full step-by-step guides and runnable templates in `extensions/`:
1. **Add a MIR Optimization Pass**: Subclass `ailc.api.CompilerPass` and register with `PassRegistry` (example: `extensions/example_pass/strength_reduce.py`).
2. **Add a Codegen Backend**: Subclass `ailc.api.CodegenBackend` and register with `BackendRegistry` (example: `extensions/example_backend/js_backend.py`).
3. **Add a Derive Macro**: Subclass `ailc.api.DeriveMacro` and register with `MacroRegistry` (example: `extensions/example_macro/field_count_macro.py`).
4. **Add a Standard Library Module**: Create `stdlib/<name>.ail` with `///` doc comments and add tests in `tests/`.
5. **Propose a Language Change**: Copy `rfcs/0000-template.md` to `rfcs/NNNN-my-proposal.md`.

## Code Quality Gates
Before opening a pull request, ensure:
```bash
./bin/ail fmt --check stdlib examples
./bin/ail lint stdlib examples
python3 -m unittest discover -s tests -v
```
