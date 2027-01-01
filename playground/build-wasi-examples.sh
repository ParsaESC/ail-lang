#!/bin/sh
# Rebuild the prebuilt WASI example modules shipped with the playground.
# These are real AIL programs compiled offline to wasm32-wasi command
# modules; the page runs them through wasi-shim.mjs. Edited playground
# code is checked only, never executed (no C compiler in the browser).
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
sh ailc-rs/build.sh >/dev/null
for name in compute fs_sandbox env_args; do
    ./ailc-rs/target/ailc-rs build --target wasm32-wasi \
        "playground/wasi-examples/$name.ail" \
        -o "playground/wasi-examples/$name.wasm"
    ls -lh "playground/wasi-examples/$name.wasm"
done
