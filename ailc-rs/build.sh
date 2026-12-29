#!/bin/sh
set -eu
cd "$(dirname "$0")"
mkdir -p target
FLAGS="--edition 2021 -C opt-level=3 -C target-cpu=native -C codegen-units=1"
rustc $FLAGS --crate-type=lib --crate-name=ailc_lexer ailc-lexer/src/lib.rs -o target/libailc_lexer.rlib
rustc $FLAGS --crate-type=lib --crate-name=ailc_parser -L dependency=target --extern ailc_lexer=target/libailc_lexer.rlib ailc-parser/src/lib.rs -o target/libailc_parser.rlib
rustc $FLAGS --crate-type=lib --crate-name=ailc_hir -L dependency=target --extern ailc_lexer=target/libailc_lexer.rlib --extern ailc_parser=target/libailc_parser.rlib ailc-hir/src/lib.rs -o target/libailc_hir.rlib
rustc $FLAGS --crate-type=lib --crate-name=ailc_typeck -L dependency=target --extern ailc_parser=target/libailc_parser.rlib ailc-typeck/src/lib.rs -o target/libailc_typeck.rlib
rustc $FLAGS --crate-type=lib --crate-name=ailc_borrow -L dependency=target --extern ailc_lexer=target/libailc_lexer.rlib --extern ailc_parser=target/libailc_parser.rlib --extern ailc_typeck=target/libailc_typeck.rlib ailc-borrow/src/lib.rs -o target/libailc_borrow.rlib
rustc $FLAGS --crate-type=lib --crate-name=ailc_codegen -L dependency=target --extern ailc_lexer=target/libailc_lexer.rlib --extern ailc_parser=target/libailc_parser.rlib --extern ailc_hir=target/libailc_hir.rlib ailc-codegen/src/lib.rs -o target/libailc_codegen.rlib
rustc $FLAGS --crate-type=lib --crate-name=ailc_pkg -L dependency=target --extern ailc_hir=target/libailc_hir.rlib ailc-pkg/src/lib.rs -o target/libailc_pkg.rlib
rustc $FLAGS --crate-type=lib --crate-name=ailc_tools -L dependency=target --extern ailc_lexer=target/libailc_lexer.rlib --extern ailc_parser=target/libailc_parser.rlib ailc-tools/src/lib.rs -o target/libailc_tools.rlib
rustc $FLAGS --crate-type=lib --crate-name=ailc_mcp -L dependency=target --extern ailc_lexer=target/libailc_lexer.rlib --extern ailc_parser=target/libailc_parser.rlib --extern ailc_hir=target/libailc_hir.rlib --extern ailc_typeck=target/libailc_typeck.rlib --extern ailc_borrow=target/libailc_borrow.rlib --extern ailc_codegen=target/libailc_codegen.rlib --extern ailc_pkg=target/libailc_pkg.rlib --extern ailc_tools=target/libailc_tools.rlib ailc-mcp/src/lib.rs -o target/libailc_mcp.rlib
rustc $FLAGS --crate-type=lib --crate-name=ailc_lsp -L dependency=target --extern ailc_lexer=target/libailc_lexer.rlib --extern ailc_parser=target/libailc_parser.rlib --extern ailc_hir=target/libailc_hir.rlib --extern ailc_typeck=target/libailc_typeck.rlib --extern ailc_borrow=target/libailc_borrow.rlib --extern ailc_mcp=target/libailc_mcp.rlib --extern ailc_tools=target/libailc_tools.rlib ailc-lsp/src/lib.rs -o target/libailc_lsp.rlib
rustc $FLAGS -C strip=symbols --crate-type=bin -L dependency=target --extern ailc_lexer=target/libailc_lexer.rlib --extern ailc_parser=target/libailc_parser.rlib --extern ailc_hir=target/libailc_hir.rlib --extern ailc_typeck=target/libailc_typeck.rlib --extern ailc_borrow=target/libailc_borrow.rlib --extern ailc_codegen=target/libailc_codegen.rlib --extern ailc_pkg=target/libailc_pkg.rlib --extern ailc_mcp=target/libailc_mcp.rlib --extern ailc_lsp=target/libailc_lsp.rlib --extern ailc_tools=target/libailc_tools.rlib ailc-cli/src/main.rs -o target/ailc-rs
BYTES="$(wc -c < target/ailc-rs | tr -d ' ')"
echo "Built ailc-rs/target/ailc-rs (${BYTES} bytes)"
