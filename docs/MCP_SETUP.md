# AIL Native MCP Server Setup (`ailc-rs mcp`)

`ailc-rs mcp` runs a zero-dependency, newline-delimited JSON-RPC 2.0 Model Context Protocol (MCP) server over stdio. It exposes the full native Rust AIL compiler directly to AI coding agents with compact JSON diagnostics (`<= 50` tokens per diagnostic), idempotent auto-fix, symbol mapping, C11 emission, native compilation, execution, and the `< 650`-token `AIL_SPEC_MINI.md` spec.

## Prerequisites

Build the native binary once (zero external crates, zero `cargo` required):

```sh
./ailc-rs/build.sh
```

Replace `/ABS/PATH/TO/ail-lang/ailc-rs/target/ailc-rs` below with your absolute path (or `ailc-rs` if installed on `PATH`).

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

## Available Tools

| Tool | Required Args | Optional Args | Purpose |
| :--- | :--- | :--- | :--- |
| `ail_check` | `source` or `path` | `search_paths` | Full HIR + typeck + borrow check with compact JSON diagnostics |
| `ail_fix` | `source` or `path` | `search_paths` | Idempotent native auto-fix (`mut`, `.clone()`, `E0102`, etc.) |
| `ail_hir` | `source` or `path` | `search_paths` | Canonical HIR JSON + deterministic SHA-256 fingerprint |
| `ail_map` | `source` or `path` | `search_paths` | Compact symbol map (functions, structs, enums, traits, methods) |
| `ail_query` | `source` or `path`, `symbol` | `search_paths` | Targeted lookup for a single symbol signature & location |
| `ail_emit_c` | `source` or `path` | `release`, `search_paths` | Emit strict ISO C11 (`-std=c11 -Wall -Wextra -Werror`) |
| `ail_build` | `source` or `path`, `output_path` | `release`, `search_paths` | Compile to native binary via C11 backend + runtime |
| `ail_run` | `source` or `path` | `args`, `release`, `search_paths` | Compile to temp binary, execute, return `{ok, exit_code, stdout, stderr}` |
| `ail_spec_mini` | *(none)* | *(none)* | Return `AIL_SPEC_MINI.md` (`< 650` tokens) for instant LLM grounding |
