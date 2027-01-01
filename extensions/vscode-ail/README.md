# AIL Language Support for VS Code / Cursor

Syntax highlighting and language-server support for [AIL](https://github.com/ParsaESC/ail-lang)
(`.ail`) files: a TextMate grammar, bracket/comment configuration, and LSP 3.17
integration with the native `ailc-rs lsp` server over stdio.

## ⚠️ The compiler is a separate install

**This extension does not bundle the AIL compiler.** Syntax highlighting works
on its own, but every language-server feature (diagnostics, hover, go to
definition, quick fixes, document symbols) needs the `ailc-rs` binary installed
separately:

```sh
# Linux / macOS — build ailc-rs from source (rustc only, zero external crates)
git clone https://github.com/ParsaESC/ail-lang.git
cd ail-lang
./scripts/install.sh --from-source
```

On Windows PowerShell: `pwsh -File scripts/install.ps1 -FromSource`.
(Or build just the binary with `./ailc-rs/build.sh`, producing
`ailc-rs/target/ailc-rs`.)

Then either put `ailc-rs` on your `PATH` (the default), or point the extension
at it in settings:

```jsonc
// settings.json
"ail.server.path": "/absolute/path/to/ailc-rs"
```

If the binary is missing, the extension shows a warning naming the command it
tried to run, and highlighting keeps working.

## Features

- **Syntax highlighting** for `.ail` files (keywords, types, `@pre`/`@post`/`@prop`
  and other attributes, interpolated `f"..."` strings, comments) — no binary needed.
- **Live diagnostics** from `ailc-rs lsp`: HIR, type checking, and
  ownership/borrow errors (`E0001`–`E0603`).
- **Go to definition** for local and imported `fn`, `struct`, `enum`, `trait`,
  and `const` definitions.
- **Hover** with formatted AIL signatures and declared/inferred types.
- **Quick-fix code actions** (e.g. missing `mut`, syntax repairs).
- **Document symbols** — full file outline (`Ctrl+Shift+O` / `Cmd+Shift+O`).
- **Scope-aware references & highlight** — shadowing is respected, so
  same-named locals in other scopes/functions are not conflated.
- **Formatting** — document and selection (range) formatting via the
  canonical `ailc-rs fmt` engine; a selection expands to whole lines.
- **Inlay hints** — inferred types on unannotated `let` bindings
  (only where certain from the initializer) and parameter names at
  call sites of local functions.
- **Code lenses + run/test commands** — "Run file" above `fn main`
  and "Run tests in file" above `@test`/`@prop` functions, backed by
  the `AIL: Run File` / `AIL: Run Tests in File` commands. They run
  `ailc-rs run|test <file>` (same binary as `ail.server.path`) in a
  reused integrated terminal, saving the file first if it is dirty.
  `ailc-rs test` runs every test in the file; there is no per-test
  filter. Selection formatting in a CRLF file keeps CRLF endings.

## Settings

| Setting | Default | Description |
| --- | --- | --- |
| `ail.server.path` | `ailc-rs` | Path to the native `ailc-rs` binary, invoked as `<path> lsp`. |
| `ail.server.args` | `["lsp"]` | Arguments passed to `ailc-rs` when starting the stdio language server. |

## Development

```sh
cd extensions/vscode-ail
npm install        # bundles vscode-languageclient for packaging
npm test           # launch-logic smoke test (no VS Code required)
npm run package    # builds ail-lang-<version>.vsix via @vscode/vsce
```

## License

MIT OR Apache-2.0. AIL itself: <https://github.com/ParsaESC/ail-lang>
