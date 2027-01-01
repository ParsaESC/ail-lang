# AIL Playground

Try AIL checks in the browser: open `index.html` from any static host
(GitHub Pages-ready) or locally with a static server:

```sh
python3 -m http.server -d playground 8000
# http://localhost:8000
```

This is the **real ailc frontend** — lexer, parser, symbol/arity, typeck,
borrow and effect checks from `ailc-rs/` — compiled to WebAssembly
(`wasm/`, zero external crates, ~549 KB). It is not a simulation.

## Target selector + WASI panel

- **Native target**: the frontend checks above, same codes/messages as
  `ailc-rs check`.
- **wasm32-wasi target**: the real deny-by-default E0603 capability
  validation from `ailc-codegen` (`ail_check_wasi` export), plus the
  effects → WASI capability mapping table with the effects your code
  declares highlighted. `@fs` is allowed (host-granted preopen),
  `@net`/`proc_run`/`spawn`/`use std::net` are denied with E0603.
- **Prebuilt examples**: `wasi-examples/{compute,env_args,fs_sandbox}.wasm`
  are real AIL programs (sources beside them) compiled offline with
  `ailc-rs build --target wasm32-wasi` and executed in the page
  through `wasi-shim.mjs`, a minimal preview1 host implementing
  exactly the imports the AIL WASI runtime uses. The @fs example sees
  only the in-memory preopen the page grants it (seeded `note.txt`),
  or fails gracefully when the grant is unticked.

Honest limits: single file only (imports are not resolved; a denied
std import is still reported as E0603, a supported one is noted as
unchecked here), edited code is **checked, not executed** — there is
no C compiler in the browser, so only the prebuilt examples run.
The shim is not a general WASI host (no stdin data, no symlinks;
preview1 has no sockets).

Rebuild after frontend/codegen changes:

```sh
sh playground/build.sh                 # ailc_playground.wasm
sh playground/build-wasi-examples.sh   # wasi-examples/*.wasm
```

Tests: `sh tests-rs/check_playground_wasi.sh` drives the shipped
checker wasm, shim and example modules headlessly under Node.
