# AIL Quickstart

From a fresh clone to a running native binary, then the agent/editor
hooks. Every command and output below was run against v2.0.1 on Linux
x86_64 (`rustc 1.101.0`, `gcc 13.3.0`); timings and fingerprints in the
JSON will differ on your machine. To check the project's published
numbers instead, see [VERIFY.md](VERIFY.md).

## Prerequisites

- `rustc` — only to build the compiler itself. `ailc-rs` is
  zero-dependency Rust built with plain `rustc`; no `cargo`, no crates.
- A C compiler (`gcc`, `cc`, or `clang`; override with `AIL_CC`) —
  AIL compiles through strict ISO C11, so `build`/`run` shell out to it.
- No Python anywhere in the toolchain.

## 1. Install

From source (Linux/macOS), into `~/.local/bin` by default:

```sh
git clone https://github.com/ParsaESC/ail-lang.git
cd ail-lang
./scripts/install.sh --from-source
export PATH="$HOME/.local/bin:$PATH"
ailc-rs --version        # ailc-rs 2.0.1
```

Useful variants:

```sh
./scripts/install.sh --from-source --prefix /tmp/ail-prefix
# installs /tmp/ail-prefix/bin/ailc-rs and /tmp/ail-prefix/share/ail/
# (runtime, stdlib, AIL_SPEC_MINI.md); the script prints the exact
# PATH / AIL_RUNTIME_DIR export for that prefix.

./install.sh             # repo-root shortcut, same as --from-source
```

On Windows PowerShell: `pwsh -File scripts/install.ps1 -FromSource`
(not exercised in the Linux verification run behind this page).

Prefer a prebuilt release archive? Download it plus `SHA256SUMS` from
the GitHub release and verify before extracting — the procedure is in
[VERIFY.md](VERIFY.md#release-archive-checksums).

Just want the compiler in-tree, no install? `sh ailc-rs/build.sh`
produces `ailc-rs/target/ailc-rs` (~3 MB stripped); run it by path.
Building takes about a minute on a typical machine.

`ailc-rs --help` lists all subcommands; `ailc-rs <command> --help`
prints that command's usage.

## 2. Hello, project

```sh
ailc-rs init hello_ail --template cli
cd hello_ail
ailc-rs lock .
ailc-rs check --compact-json src/main.ail
ailc-rs build --locked -o ./hello
./hello
ailc-rs run
```

What you should see (JSON fields `fp`/`ms` vary):

```text
{"ok":true,"name":"hello_ail","template":"cli","dir":"hello_ail","files":["ail.toml","src/main.ail","tests/basic.ail",".gitignore"]}
{"ok":true,"packages":1,"lockfile":"./ail.lock"}
{"ok":true,"tok":26,"fn":2,"st":0,"mod":1,"fp":"6d55c920e5bb4afe","ms":0.3911}
Hello from hello_ail! count=42
Hello from hello_ail! count=42
```

Notes:

- `init` scaffolds `ail.toml`, `src/main.ail`, `tests/basic.ail`, and
  `.gitignore`, and refuses a non-empty directory. `--template lib`
  scaffolds a library instead. The generated `src/main.ail` is:

  ```ail
  fn greet(n: i64) -> i64 = n + 1;

  fn main() {
      println(f"Hello from hello_ail! count={greet(41)}");
  }
  ```

- `lock` writes a deterministic, SHA-256-pinned `ail.lock`;
  `--locked` on `check`/`build`/`run` fails loudly if sources drift
  from it. See [PROJECTS.md](PROJECTS.md) for `ail.toml`, path/git/
  registry dependencies, and lockfile semantics.
- `build` without `-o` writes the binary next to the entry source
  (`src/main` for the scaffold) and prints nothing on success — pass
  `-o` if you want it somewhere obvious.
- Inside a project directory, `ailc-rs check`, `build`, and `run`
  with no path resolve `build.entry` from `ail.toml`.
- A single file works too, no project needed:
  `ailc-rs run path/to/file.ail`.

## 3. Diagnostics: compact, coded, fixable

Break something on purpose:

```sh
cat > bad.ail <<'EOF'
fn bad() -> i64 = "x";
fn main() { println(bad()); }
EOF
ailc-rs check --compact-json bad.ail; echo "exit:$?"
```

```text
{"ok":false,"e":[{"c":"E0201","l":1,"col":19,"m":"return expected i64, got str","fix":"fix return"}]}
exit:1
```

One line of JSON: code, line, column, message, fix hint. That
compactness is the point — on the seeded type error in the agent
benchmark the median diagnostic is 25 proxy tokens (chars/4), vs 587
for `rustc --error-format=json` on the equivalent Rust. Reproduce it
yourself via [VERIFY.md](VERIFY.md#agent-benchmark-v2).

Some diagnostics are auto-fixable. A use-after-move, for example:

```sh
cat > move.ail <<'EOF'
fn main() -> i64 {
    let a = string_new("x");
    let b = a;
    println(a.as_str());
    println(b.as_str());
    return 0;
}
EOF
ailc-rs check --compact-json move.ail   # E0401 use of moved value a (String), exit 1
ailc-rs fix move.ail --all --json
ailc-rs check --compact-json move.ail   # ok:true, exit 0
```

`fix` rewrites `let b = a;` to `let b = a.clone();` and reports
`{"code":"E0401","action":"Inserted \`.clone()\` on move of \`a\`"}`.
It is idempotent: a second `fix --all` reports `"changed":false`.
For a human explanation of any code: `ailc-rs explain E0401`.

## 4. Agents (MCP) and editors (LSP)

```sh
ailc-rs mcp    # stdio MCP server for AI coding agents
ailc-rs lsp    # stdio LSP 3.17 server for editors
```

Both speak over stdio and print nothing until a client talks to them —
that silence is correct, not a hang (`ailc-rs mcp --help` prints usage
instead of starting the server). `mcp --http [port]` serves streamable
HTTP on `127.0.0.1` only.

- MCP client configuration (Claude Code, Cursor, Windsurf, VS Code)
  and the tool list (16 tools: `ail_check`, `ail_fix`, `ail_hir`,
  `ail_map`, `ail_query`, `ail_emit_c`, `ail_build`, `ail_run`,
  `ail_explain`, `ail_index`, `ail_verify`, `ail_context`,
  `ail_spec_mini`, `ail_test`, `ail_fmt`, `ail_lint`):
  [MCP_SETUP.md](MCP_SETUP.md).
- VS Code: a packaged extension lives in `extensions/vscode-ail/`
  (`ail-lang-2.0.1.vsix`); other editors can point any LSP client at
  `ailc-rs lsp` for diagnostics (errors and warnings), hover,
  completion, go-to-definition, scope-aware references and document
  highlight (shadowing respected; `includeDeclaration` honored),
  rename with prepare support, document and workspace symbols,
  signature help, document and range formatting (the range expands
  to whole lines and reuses the canonical formatter, so selected
  lines match full formatting exactly; an already-formatted or
  reversed range is a no-op, out-of-bounds positions clamp, and a
  partial range in a CRLF file keeps CRLF endings instead of leaving
  mixed endings — whole-document formatting normalizes to LF),
  semantic tokens, folding and selection
  ranges, inlay hints (conservative inferred `let` types and
  parameter names at call sites of local functions), code lenses
  ("Run file" above `fn main`, "Run tests in file" above
  `@test`/`@prop` fns — the CLI has no per-test filter, so every
  test in the file runs; the VS Code extension registers the
  `ail.runFile`/`ail.runTests` commands behind them, other clients
  must map those ids to `ailc-rs run|test <file>` themselves), and
  code actions. Positions are UTF-16, correct after Persian/Arabic text
  and emoji. References are single-document; generic parameter
  names and same-named fields/methods on different types are grouped
  lexically rather than by type identity.
- Grounding an LLM in the language costs one spec injection:
  [AIL_SPEC_MINI.md](../AIL_SPEC_MINI.md) (< 650 proxy tokens), also
  served by the `ail_spec_mini` MCP tool.

## 5. WASI target (`--target wasm32-wasi`)

The same emitted C11 also builds as a WASI command module — no
wasi-sdk, no libc; the only extra build dependency is a `clang` with
the wasm32 target:

```sh
cat > hello_wasi.ail <<'EOF'
@fs fn main() -> i64 {
    let body = fs_read_to_string("note.txt");
    println(body.as_str());
    return 0;
}
EOF
ailc-rs build --target wasm32-wasi hello_wasi.ail -o hello_wasi.wasm
node --no-warnings tools/wasi/run.mjs hello_wasi.wasm
# (prints empty: no preopen granted, @fs fails gracefully)
mkdir -p sandbox && echo "from the sandbox" > sandbox/note.txt
AIL_WASI_PREOPEN=sandbox node --no-warnings tools/wasi/run.mjs hello_wasi.wasm
# from the sandbox
```

Effects are the capability grant, deny-by-default: `@env` maps to
args/environ imports, `@fs` to the host-granted preopen only
(relative paths; absolute/`..` denied), `@proc` is reduced to
`proc_exit`, and `@net` (preview1 has no sockets), `spawn`,
`extern "C"`, tensor/arena types and libm transcendentals are
compile-time `E0603` diagnostics — never stubs. The playground's
target selector runs that same E0603 check in your browser and can
execute prebuilt example modules; edited code there is checked, not
executed. Full mapping, supported subset and divergences:
[wasi.md](wasi.md). Which stdlib modules work on this target:
[../stdlib/README.md](../stdlib/README.md).

## 6. Honest limits (read before betting on it)

- **Young ecosystem.** Path, git, and static-index registry
  dependencies work with SHA-256-pinned `ail.lock`, but no central
  registry is hosted yet, so the third-party library shelf is nearly
  empty. Rust/Python win this by a mile.
- **`async`/`await` run synchronously** and say so with a `W0602`
  warning. `spawn` does run on real threads.
- **Effects are checked transitively, including through function
  values** — fn types carry effect rows (`@fs fn(T) -> R`; no row =
  pure handle), and an effectful handle cannot flow into a pure slot
  or be called from a fn that did not declare the effect (`E0701`).
  There are no effect variables: passing a handle through a generic
  slot requires declaring its effects.
- **`@kernel` is a hard error by design** (`E0002`), not a GPU
  backend. LLVM/CUDA/ROCm and the old WASM backend were retired in
  v2; the backend is ISO C11, and the current WASM path is
  `--target wasm32-wasi` through that C11 (section 5) — a
  supported-subset command-module target, not yet a
  release/CI-supported backend, with no net/threads/libm.
- **The spec-injection tax is real.** Models know Python/Rust/C from
  pretraining for 0 tokens; AIL needs `AIL_SPEC_MINI.md` in context,
  which only amortizes over multi-file or multi-turn sessions. On
  one-off scripts Python is also simply shorter (834 vs 1,258 proxy
  source tokens across the 20 benchmark tasks), and bare C binaries
  are smaller (16 KB vs 112 KB median) because AIL links its runtime.
- The full ledger of verified-vs-known-gap is [GAPS.md](../GAPS.md);
  the benchmark caveats are in
  [benchmarks/agent_v2/RESULTS.md](../benchmarks/agent_v2/RESULTS.md).

## Where next

- [AIL_SPEC_MINI.md](../AIL_SPEC_MINI.md) — the whole language on one
  page, written for LLMs and skim-reading humans.
- [PROJECTS.md](PROJECTS.md) — manifests, dependencies, lockfiles.
- [MCP_SETUP.md](MCP_SETUP.md) — agent client wiring.
- [INTEROP.md](INTEROP.md) — `extern "C"` and Python `ctypes`.
- [VERIFY.md](VERIFY.md) — reproduce the benchmark, checksums, and
  test suites yourself.
- [wasi.md](wasi.md) — the `wasm32-wasi` target and capability mapping.
- `examples/` in the repo root — runnable programs from hello-world
  to autodiff.
