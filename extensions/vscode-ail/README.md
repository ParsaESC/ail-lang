# AIL VS Code / Cursor Extension (`extensions/vscode-ail`)

Lightweight editor extension providing AIL syntax highlighting (`.ail` TextMate grammar), bracket/comment configuration, and native LSP 3.17 integration via `ailc-rs lsp` over stdio.

## Features
- **Live Diagnostics**: Real-time HIR + typeck + ownership/borrow diagnostics (`E0001`–`E0603`).
- **Go to Definition**: Jump to local and imported `fn`, `struct`, `enum`, `trait`, and `const` definitions.
- **Hover**: View formatted AIL signatures and inferred/declared parameter or `let` types.
- **Quick-Fix Code Actions**: Deterministic one-click fixes powered by `ailc-borrow` (e.g., missing `mut`, syntax repairs).
- **Document Symbols**: Full file outline (`Ctrl+Shift+O` / `Cmd+Shift+O`).

## Setup
1. Build the native compiler binary once (zero external crates):
   ```sh
   ./ailc-rs/build.sh
   ```
2. Point `ail.server.path` in VS Code / Cursor settings to `/ABS/PATH/TO/ail-lang/ailc-rs/target/ailc-rs` (or place `ailc-rs` on `PATH`).
3. Install `vscode-languageclient` locally if packaging as a `.vsix` (no `node_modules/` are bundled in the source repository).
