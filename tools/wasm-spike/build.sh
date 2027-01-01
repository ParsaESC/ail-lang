#!/bin/sh
# WASM spike: AIL -> C11 (ailc-rs emit-c) -> wasm32 (clang, freestanding)
# -> run exported functions under Node. Compute subset only; see
# docs/wasm-spike.md for honest scope.
set -eu
cd "$(dirname "$0")/../.."
AILC=./ailc-rs/target/ailc-rs
OUT=tools/wasm-spike/out
mkdir -p "$OUT"
"$AILC" emit-c tools/wasm-spike/example.ail -o "$OUT/example.c"
clang --target=wasm32 -O2 -nostdlib -I tools/wasm-spike/include \
  -Wl,--no-entry -Wl,--export=__ail_fn_fib -Wl,--export=__ail_fn_add \
  -o "$OUT/example.wasm" "$OUT/example.c" tools/wasm-spike/runtime.c
node tools/wasm-spike/test.mjs "$OUT/example.wasm"
