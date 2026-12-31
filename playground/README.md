# AIL Playground

Try AIL checks in the browser: open `index.html` from any static host
(GitHub Pages-ready) or locally with a static server:

```sh
python3 -m http.server -d playground 8000
# http://localhost:8000
```

This is the **real ailc frontend** — lexer, parser, symbol/arity, typeck,
borrow and effect checks from `ailc-rs/` — compiled to WebAssembly
(`wasm/`, zero external crates, ~423 KB). It is not a simulation.

Honest limits: single file only (no imports/filesystem), checks only
(no execution, no codegen), diagnostics are the same codes/messages as
`ailc-rs check`.

Rebuild the WASM after frontend changes:

```sh
sh playground/build.sh
```
