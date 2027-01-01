# AIL Native MCP Server Setup (`ailc-rs mcp`)

`ailc-rs mcp` runs a zero-dependency, newline-delimited JSON-RPC 2.0 Model Context Protocol (MCP) server over stdio. It exposes the full native Rust AIL compiler directly to AI coding agents: compact JSON diagnostics (each with a `fix` hint; run `ail_explain` for the long form), idempotent auto-fix, symbol mapping/indexing, C11 emission, native compilation, execution, a pre-commit verify gate, project-context generation, and the `< 650`-token `AIL_SPEC_MINI.md` spec. It advertises **16 tools** (listed below; `tools/list` is the source of truth).

## Prerequisites

Build the native binary once (zero external crates, zero `cargo` required):

```sh
./ailc-rs/build.sh
```

Replace `/ABS/PATH/TO/ail-lang/ailc-rs/target/ailc-rs` below with your absolute path (or `ailc-rs` if installed on `PATH`). The server finds the repo `runtime/` and `AIL_SPEC_MINI.md` by walking up from the input file / working directory, so keep the binary inside (or below) a checkout, or run it from one.

## Claude Code (`~/.claude.json` or `.mcp.json`)

```json
{
  "mcpServers": {
    "ailc": {
      "command": "/ABS/PATH/TO/ail-lang/ailc-rs/target/ailc-rs",
      "args": ["mcp"]
    }
  }
}
```

Or via CLI:

```sh
claude mcp add ailc -- /ABS/PATH/TO/ail-lang/ailc-rs/target/ailc-rs mcp
```

## Cursor (`.cursor/mcp.json`)

```json
{
  "mcpServers": {
    "ailc": {
      "command": "/ABS/PATH/TO/ail-lang/ailc-rs/target/ailc-rs",
      "args": ["mcp"]
    }
  }
}
```

## Generic stdio MCP client

Any MCP client that launches a stdio server takes the same shape — a command plus `["mcp"]` args, no environment variables required:

```json
{
  "mcpServers": {
    "ailc": {
      "command": "/ABS/PATH/TO/ail-lang/ailc-rs/target/ailc-rs",
      "args": ["mcp"],
      "env": {}
    }
  }
}
```

Sanity-check it by hand (one JSON-RPC message per line):

```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  | /ABS/PATH/TO/ail-lang/ailc-rs/target/ailc-rs mcp
```

## Windsurf (`~/.codeium/windsurf/mcp_config.json`)

```json
{
  "mcpServers": {
    "ailc": {
      "command": "/ABS/PATH/TO/ail-lang/ailc-rs/target/ailc-rs",
      "args": ["mcp"]
    }
  }
}
```

## VS Code / Antigravity (`.vscode/mcp.json`)

```json
{
  "servers": {
    "ailc": {
      "type": "stdio",
      "command": "/ABS/PATH/TO/ail-lang/ailc-rs/target/ailc-rs",
      "args": ["mcp"]
    }
  }
}
```

## Streamable HTTP transport (localhost only, no auth)

```sh
ailc-rs mcp --http        # default port 8765
ailc-rs mcp --http 9000   # explicit port
```

This serves MCP streamable HTTP at `http://127.0.0.1:8765/mcp`: POST one JSON-RPC message, get the JSON-RPC response as `application/json` (notifications get `202` with no body; 1 MiB body cap, one request per connection). Clients that accept a URL can point at it, e.g.:

```sh
claude mcp add --transport http ailc http://127.0.0.1:8765/mcp
```

```json
{
  "mcpServers": {
    "ailc": { "url": "http://127.0.0.1:8765/mcp" }
  }
}
```

> **Security, honestly:** the HTTP transport binds `127.0.0.1` only and has **no authentication at all** — anyone or anything that can reach that loopback port can call every tool, including `ail_fix` (rewrites files in place), `ail_fmt` with `write:true`, `ail_build` (writes a binary), and `ail_run` (compiles and executes code as your user). It is local-only by design: never port-forward it, reverse-proxy it, tunnel it, or bind it through a container/host network namespace you don't fully trust. Prefer stdio (above) unless your client cannot launch a subprocess. The stdio transport has the same tool powers, but only for the client process that launched it.

## Workspace root confinement, timeouts, and output caps

Every caller-supplied path — `path`, `include_dirs`/`search_paths`, and `ail_build`'s `output`/`output_path` — is confined to a **workspace root**: the directory named by the `AIL_MCP_WORKSPACE_ROOT` environment variable when set, otherwise the server process's current working directory. Launch the server from your project directory (most MCP clients do), or set the variable explicitly in the client's `env` block:

```json
{
  "mcpServers": {
    "ailc": {
      "command": "/ABS/PATH/TO/ail-lang/ailc-rs/target/ailc-rs",
      "args": ["mcp"],
      "env": { "AIL_MCP_WORKSPACE_ROOT": "/ABS/PATH/TO/your/project" }
    }
  }
}
```

Relative paths resolve against the root; absolute paths are accepted only when they land inside it. `../` traversal, absolute paths outside the root, and symlinks whose target leaves the root (including a symlinked `.ail` file inside a scanned directory) are rejected with a JSON-RPC `-32602` error (`path '…' escapes MCP workspace root '…'`) before anything is read or written. This applies to both transports. Inline `source` temp files, the toolchain `runtime/`/stdlib, and dependency paths declared by your project's own `ail.toml` are not caller-supplied and are exempt. Note confinement governs tool arguments, not executed programs: code run via `ail_run` still runs as your user with full privileges.

`ail_run` kills the executed program's whole process tree after a timeout: the `timeout_ms` argument if given, else `AIL_MCP_RUN_TIMEOUT_MS`, else **30 seconds** (accepted range 1–600000 ms; invalid values are rejected, not clamped). On Unix the program runs in its own process group and the group is SIGKILLed, so grandchildren it spawns do not outlive the call (a grandchild that calls `setsid()` itself escapes; on Windows only the direct child is killed). On expiry the result is `{"ok":false,"timeout":true,"timeout_ms":…,"exit_code":null,"error":"ail_run timed out after … ms; process tree killed","stdout":…,"stderr":…,"stdout_truncated":…,"stderr_truncated":…,"stdout_bytes":…,"stderr_bytes":…}` with the partial output captured so far, and the server keeps serving.

Compilation is bounded separately: `ail_build` and `ail_run` kill the C compiler/linker (process tree, one shared deadline for both stages) after `compile_timeout_ms`, else `AIL_MCP_COMPILE_TIMEOUT_MS`, else **120 seconds** (1–600000 ms). The in-process frontend check/codegen is not covered by that deadline.

Captured output is capped per stream: `max_output_bytes`, else `AIL_MCP_MAX_OUTPUT_BYTES`, else **1 MiB** (1024–67108864). Excess output is drained and discarded (the program keeps running until it exits or times out); `ail_run` results always carry `stdout_truncated`/`stderr_truncated` flags and total `stdout_bytes`/`stderr_bytes` counts, and compiler diagnostics in `ail_build`/`ail_run` errors are capped the same way with a truncation note.

## Available Tools (16)

Conventions that apply across tools:

- `path` vs `source`: tools taking both accept a file `path` **or** inline `source` text (written to a temp `.ail` file). If both are given, `path` wins. `path` may also be a project directory containing `ail.toml`, or the `ail.toml` itself — the project's entry file is used. All `path` values are confined to the workspace root (see above).
- `include_dirs` / `search_paths`: both are `string[]` import search directories and are merged (aliases for the same list); workspace search paths from `ail.toml` are added automatically. Caller-supplied entries must be inside the workspace root.
- Results are MCP text content; most tools return compact JSON text, diagnostics as `{"ok":false,"e":[{"c","l","col","m","fix"}, …]}` with `isError: true` (or the stable [diagnostics JSON v1](DIAGNOSTICS_JSON.md) envelope where noted). `ail_emit_c` returns C source text, `ail_context`/`ail_spec_mini` return markdown text, and `ail_map` returns a compact text line unless `compact:false`.

| Tool | Required Args | Optional Args | Purpose |
| :--- | :--- | :--- | :--- |
| `ail_check` | `path` or `source` | `include_dirs`, `search_paths`, `diagnostics` (`compact`\|`v1`) | Type, symbol, and borrow check; on success returns `{ok, tok, fn, st, mod, fp, ms}` counts + fingerprint prefix, else compact JSON diagnostics with fix hints. With `diagnostics:"v1"`, returns the [diagnostics JSON v1](DIAGNOSTICS_JSON.md) envelope instead (warnings such as W0602 included with `ok:true`) |
| `ail_fix` | `path` or `source` | `include_dirs`, `search_paths` | Apply idempotent deterministic auto-fixes (e.g. missing `mut`, `.clone()` for moved values, redundant-`mut` removal) and re-check. **With `path`, the file is rewritten in place**; with `source`, the fixed text is returned. Returns `{ok, file, fixes_applied, changed, source, remaining_diagnostics}` |
| `ail_hir` | `path` or `source` | `include_dirs`, `search_paths` | Resolve transitive imports and emit canonical HIR JSON + deterministic SHA-256 fingerprint |
| `ail_map` | `path` or `source` | `compact` (bool, default `true`) | Symbol map of one file (no import resolution): structs, enums, traits, consts, function signatures. Compact = one text line; `compact:false` = JSON name lists |
| `ail_query` | `symbol` | `path`, `source` | Case-insensitive substring search over function/struct/enum declarations (max 25 matches, with signature/file/line for functions). Without `path`/`source`, scans the repo's `stdlib/`, `tools/`, and `examples/` |
| `ail_emit_c` | `path` or `source` | `release` (bool), `include_dirs`, `search_paths` | Emit strict ISO C11 (`-std=c11 -Wall -Wextra -Werror` clean) as text; diagnostics instead if checking fails |
| `ail_build` | `path` or `source` | `output` / `output_path`, `release`, `compile_timeout_ms` (1–600000, default 120000 or `AIL_MCP_COMPILE_TIMEOUT_MS`), `max_output_bytes` (1024–67108864, default 1048576 or `AIL_MCP_MAX_OUTPUT_BYTES`), `include_dirs`, `search_paths` | Compile to a native binary via the C11 backend + runtime. Output must be inside the workspace root; it defaults to the input path without extension (`.exe` on Windows), or `<workspace root>/ail_out` for inline `source`. Returns `{ok, binary, output_path, bytes, ms}` |
| `ail_run` | `path` or `source` | `args` (`string[]` program argv), `timeout_ms` (1–600000, default 30000 or `AIL_MCP_RUN_TIMEOUT_MS`), `compile_timeout_ms` (1–600000, default 120000 or `AIL_MCP_COMPILE_TIMEOUT_MS`), `max_output_bytes` (1024–67108864, default 1048576 or `AIL_MCP_MAX_OUTPUT_BYTES`), `release`, `include_dirs`, `search_paths` | Compile to a temp binary, execute it (stdin null), delete it; returns `{ok, timeout, exit_code, stdout, stderr, stdout_truncated, stderr_truncated, stdout_bytes, stderr_bytes}` (`isError` when exit code ≠ 0 or on timeout, when `timeout:true` and `exit_code:null`) |
| `ail_explain` | `code` | — | Explain a diagnostic code (e.g. `E0401`, `W0003`): title, explanation, failing/passing examples, fix guidance as JSON. Unknown codes return `isError` with a closest-code `suggestion` and the `available_codes` list |
| `ail_index` | — | `path` (file or directory, default `.`) | Compact project index as JSON: modules, symbols with signatures and declared effects, and call-graph edges. Skips `target/`, `.ail_cache/`, `__pycache__/` |
| `ail_verify` | — | `path` (file or directory, default `.`), `include_dirs`, `search_paths` | Agent pre-commit gate per file: fmt check (report-only, never rewrites) + lint + type/borrow check. Returns `{ok, files_checked, issue_count, stages:{fmt,lint,check}, issues}` |
| `ail_context` | — | `path` (file or directory, default `.`) | Generate deterministic `AIL.agent.md`-style project context (module graph, entry points, public API, conventions) and return it as markdown text — it does not write the file |
| `ail_test` | `path` or `source` | `seed`, `timeout_ms` (1–600000, default 120000), `max_output_bytes` | Run `@test`/`@prop` cases via the native test runner (delegates to the same binary's `test --json`, so results cannot drift from the CLI). Returns the CLI test JSON `{ok, passed, failed, seed, repro_cmd, tests}`; `seed` reproduces a `@prop` run. Process tree killed on timeout |
| `ail_fmt` | `path` or `source` | `check` (bool), `write` (bool) | Canonical formatter. With `source`, returns `{ok, changed, formatted}`; with `path`, returns `{ok, changed, written, file}` and rewrites **only** with `write:true`. `check:true` never writes and `ok:false` when formatting would change the input (`check`+`write` together is rejected) |
| `ail_lint` | `path` (file or directory) or `source` | — | Static lint warnings W0001–W0004 as [diagnostics JSON v1](DIAGNOSTICS_JSON.md) (`{schema, version, ok, diagnostics:[{code, severity, message, span, fix_hint, example}]}`); `ok:false`/`isError` when any warning is present |
| `ail_spec_mini` | — | — | Return `AIL_SPEC_MINI.md` (`< 650` tokens) for instant LLM grounding; falls back to an embedded copy if the repo file isn't found |

Typical agent loop: `ail_spec_mini` once → write code → `ail_check` → on a diagnostic, `ail_explain` the code and/or `ail_fix` → `ail_run` to test → `ail_verify` (or `ail_test` + `ail_lint` + `ail_fmt` check) before committing. Use `ail_map`/`ail_query`/`ail_index` instead of reading whole files when you only need signatures.
