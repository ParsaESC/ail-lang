# Retired examples (v2 Phase 2, Python deletion)

These examples depended on retired Python-compiler backends/interop and
are kept for reference only. They are not built, checked, or run by CI.

- `07_gpu_kernel` — `@kernel` CUDA/ROCm emission. The backends were
  emit-only and never executed on GPU hardware; retired, not ported.
  `ailc-rs check` on it fails with the hard `E0002` honesty error by design.
- `10_wasm_target` — WebAssembly numeric-subset backend. Retired in v2
  slice 6: the Python emitter covered only scalar functions (no memory,
  strings, or runtime calls), so porting it faithfully would ship a toy.
  A future WASM path should go through the C11 backend with a wasm32 cc
  target instead. `run_wasm.js` is kept as the historical harness.
- `08_python_numpy_interop` — Python/NumPy ctypes interop harness
  (`run_from_python.py` deleted with the Python compiler). The `.ail`
  sources remain as FFI reference; C ABI interop is documented in
  `docs/INTEROP.md`.
