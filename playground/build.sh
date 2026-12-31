#!/bin/sh
# Rebuild ailc_playground.wasm from the real ailc frontend crates.
set -eu
cd "$(dirname "$0")/wasm"
rustup target add wasm32-unknown-unknown >/dev/null 2>&1 || true
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/ailc_playground.wasm ../ailc_playground.wasm
ls -lh ../ailc_playground.wasm
