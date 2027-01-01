#!/bin/sh
# Playground WASI honesty tests: the browser playground must (a) check
# edited code against the real wasm32-wasi capability rules (E0603 via
# the same ailc-codegen validation as the CLI, exported as
# ail_check_wasi), and (b) only ever *execute* prebuilt example modules
# compiled offline with `ailc-rs build --target wasm32-wasi`, run
# through the in-repo preview1 host shim (playground/wasi-shim.mjs) --
# never fake execution of edited code. This suite drives that exact
# shim + those exact .wasm files under Node, plus the checker wasm.
# Skips cleanly when node is unavailable.
set -u
cd "$(dirname "$0")/.." || exit 1

if ! command -v node >/dev/null 2>&1; then
    echo "SKIP playground-wasi: node not available"
    exit 0
fi

FAIL=0
ok() { echo "ok   $1"; }
bad() {
    echo "FAIL $1"; FAIL=1
    if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error title=playground-wasi::$1"; fi
}

# Static honesty labels: edited code is checked, not executed; the
# prebuilt examples are labelled as prebuilt. No "run your code" claim.
for needle in 'wasm32-wasi' 'E0603' 'prebuilt' 'not executed' 'capability'; do
    if grep -qi "$needle" playground/index.html; then
        ok "index_label_$needle"
    else
        bad "index_label_$needle"
    fi
done
for f in playground/wasi-shim.mjs \
         playground/wasi-examples/compute.ail playground/wasi-examples/compute.wasm \
         playground/wasi-examples/fs_sandbox.ail playground/wasi-examples/fs_sandbox.wasm \
         playground/wasi-examples/env_args.ail playground/wasi-examples/env_args.wasm; do
    [ -f "$f" ] && ok "exists_$f" || bad "exists_$f"
done

if node --no-warnings tests-rs/playground_wasi.mjs; then
    ok playground_wasi_node
else
    bad playground_wasi_node
fi

if [ "$FAIL" -ne 0 ]; then echo "PLAYGROUND WASI TESTS FAILED"; exit 1; fi
echo "ALL PLAYGROUND WASI TESTS PASSED"
