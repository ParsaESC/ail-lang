#!/bin/sh
# Run an AIL wasm32-wasi module under wasmtime.
#   AIL_WASI_PREOPEN=<host dir> sh tools/wasi/run-wasmtime.sh program.wasm [args...]
# Prefers the wasmtime CLI; falls back to the wasmtime Python package
# (`pip install wasmtime`, tools/wasi/run_wasmtime.py; interpreter from
# AIL_WASMTIME_PYTHON or python3). Skips cleanly (exit 0, SKIP line)
# when neither is installed, so CI can call it unconditionally.
# Preopen mapping matches run.mjs: the host dir is the sole preopen,
# guest path /sandbox; no AIL_WASI_PREOPEN = no filesystem access.
set -u
WASM=${1:-}
if [ -z "$WASM" ]; then echo "usage: run-wasmtime.sh <program.wasm> [args...]" >&2; exit 2; fi
shift
if command -v wasmtime >/dev/null 2>&1; then
    if [ -n "${AIL_WASI_PREOPEN:-}" ]; then
        exec wasmtime run --dir "$AIL_WASI_PREOPEN::/sandbox" "$WASM" "$@"
    else
        exec wasmtime run "$WASM" "$@"
    fi
fi
DIR=$(dirname "$0")
for cand in "${AIL_WASMTIME_PYTHON:-}" python3; do
    [ -n "$cand" ] || continue
    if command -v "$cand" >/dev/null 2>&1 \
        && "$cand" -c 'import wasmtime' >/dev/null 2>&1; then
        exec "$cand" "$DIR/run_wasmtime.py" "$WASM" "$@"
    fi
done
echo "SKIP wasmtime: neither CLI nor Python package installed"
exit 0
