#!/bin/sh
# Run an AIL wasm32-wasi module under wasmtime (CI prep; local-only).
#   AIL_WASI_PREOPEN=<host dir> sh tools/wasi/run-wasmtime.sh program.wasm [args...]
# Skips cleanly (exit 0, SKIP line) when wasmtime is not installed, so
# CI can call it unconditionally. Preopen mapping matches run.mjs:
# the host dir is the sole preopen, guest path /sandbox.
set -u
WASM=${1:-}
if [ -z "$WASM" ]; then echo "usage: run-wasmtime.sh <program.wasm> [args...]" >&2; exit 2; fi
shift
if ! command -v wasmtime >/dev/null 2>&1; then
    echo "SKIP wasmtime: not installed"
    exit 0
fi
if [ -n "${AIL_WASI_PREOPEN:-}" ]; then
    exec wasmtime run --dir "$AIL_WASI_PREOPEN::/sandbox" "$WASM" "$@"
else
    exec wasmtime run "$WASM" "$@"
fi
