#!/bin/sh
# Cross-host WASI verification: identical .wasm modules under Node's
# WASI host, wasmtime (Python API, `pip install wasmtime`), and the
# browser playground shim headlessly (tests-rs/wasi_cross_host.py).
# Skips cleanly when node or a Python with the wasmtime package is
# unavailable; set AIL_WASMTIME_PYTHON to a specific interpreter
# (e.g. a venv python) to override discovery.
set -u
cd "$(dirname "$0")/.." || exit 1
export PATH="$HOME/.cargo/bin:$PATH"

if ! command -v node >/dev/null 2>&1; then
    echo "SKIP wasmtime-cross-host: node not available"
    exit 0
fi

PY=""
for cand in "${AIL_WASMTIME_PYTHON:-}" python3; do
    [ -n "$cand" ] || continue
    if command -v "$cand" >/dev/null 2>&1 \
        && "$cand" -c 'import wasmtime' >/dev/null 2>&1; then
        PY=$cand
        break
    fi
done
if [ -z "$PY" ]; then
    echo "SKIP wasmtime-cross-host: no Python with wasmtime package (pip install wasmtime)"
    exit 0
fi
export AIL_WASMTIME_PYTHON=$PY

# Built probes need ailc-rs; prebuilt examples run regardless.
if command -v clang >/dev/null 2>&1 \
    && clang --print-targets 2>/dev/null | grep -q wasm32; then
    sh ailc-rs/build.sh >/dev/null || { echo "FAIL: build"; exit 1; }
fi

# run-wasmtime.sh smoke through whichever wasmtime route exists.
SMOKE=$(AIL_WASI_PREOPEN= sh tools/wasi/run-wasmtime.sh \
    playground/wasi-examples/compute.wasm 2>/dev/null)
case "$SMOKE" in
    *fib20=6765*) echo "ok   run_wasmtime_sh_smoke" ;;
    *) echo "FAIL run_wasmtime_sh_smoke: $SMOKE"; exit 1 ;;
esac

exec "$PY" tests-rs/wasi_cross_host.py
