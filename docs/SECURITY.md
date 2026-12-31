# AIL Security Model

This document is the threat model for AIL and its toolchain. The short
policy (supported versions, how to report) lives in the repository root
[`SECURITY.md`](../SECURITY.md). Claims here are limited to behavior that
is implemented and covered by tests; known gaps are stated as gaps.

## Assets and trust boundaries

| Surface | Untrusted input | What must not happen |
| --- | --- | --- |
| Compiler (`ailc-rs check/build/emit-c`) | `.ail` source, `ail.toml` | Panic, hang, stack overflow, arbitrary file write outside the project, C code injection into generated output |
| Generated C11 + runtime | Values computed by the AIL program | Buffer overflow, use-after-free, format-string execution, silent integer UB |
| Effects system | AIL source | `@fs/@net/@proc/@env` operations reachable from code that did not declare the effect (subject to the documented function-values gap below) |
| MCP server (stdio) | JSON-RPC frames from the connected agent | Panic/hang on malformed frames; tool arguments escaping the workspace or executing unintended commands |
| MCP server (HTTP) | Localhost HTTP requests | Binding beyond `127.0.0.1`; unbounded memory from oversized bodies |
| LSP server | Editor JSON-RPC frames | Panic/hang; stdout pollution breaking framing |
| Packages/deps | `ail.toml`, lockfile, registry/git sources | Path traversal outside the project root; unverified dependency content when `--locked` is used |

## Boundaries that are explicitly NOT provided

- **AIL is not a sandbox.** A compiled AIL program runs with the full
  privileges of the invoking user. Effects are a compile-time audit
  mechanism, not runtime isolation. Run untrusted AIL programs in a
  container/VM with resource limits (see root `SECURITY.md`).
- **`proc_run` invokes a shell** (`/bin/sh -c` / `cmd.exe`). Never pass
  unsanitized input to it.
- **MCP HTTP has no authentication** and binds `127.0.0.1` only, by
  design. Any local process can call it while it runs; do not expose it
  through a proxy or tunnel.
- **`std::net` has no TLS.** Put public services behind a hardened
  reverse proxy.
- **Effects through function values are not yet checked.** A named
  function passed as a handle, and closure handles, lose their effect
  row; a caller can therefore reach an effectful operation without
  declaring the effect. This is tracked in `GAPS.md` and is the main
  known soundness gap in the effects system. Direct calls, methods,
  and stdlib wrappers are checked.

- **Integer arithmetic is not yet checked.** Division/modulo by zero,
  `INT64_MIN / -1`, signed overflow, and oversized shifts compile to
  raw C operators and are undefined behavior in the generated code.
  Checked arithmetic is planned; until then, guard divisors and ranges
  in code that handles untrusted numbers.
- **MCP tools are not path-sandboxed.** A connected agent can ask
  `ail_check`/`ail_build`/`ail_fix`/`ail_run` to read, write, and
  execute paths anywhere the user can. That is the intended local-agent
  trust model; the HTTP transport therefore rejects non-loopback
  `Host`/`Origin` headers so websites cannot drive it, but any local
  process still can. `ail_run` also has no execution timeout yet.

## Hardening implemented

- Bounded recursion everywhere hostile nesting can occur
  (`MAX_PARSE_DEPTH`, `MAX_EXPR_DEPTH`, `MAX_FSTRING_DEPTH`,
  `MAX_JSON_DEPTH = 64`), rejecting with diagnostics instead of
  overflowing the stack.
- Integer literals range-checked at parse time; diagnostic echoes
  truncated.
- `ail.toml` validation: package-name charset, no NUL/absolute/`..`
  traversal in entry and dependency paths; `--locked` enforces
  SHA-256 lockfile verification.
- Runtime allocation-overflow guards (tensor/string/vec growth);
  runtime and examples exercised under ASan/UBSan.
- LSP `Content-Length` capped at 16 MiB; MCP HTTP body size capped
  (413 beyond the cap); JSON depth capped in both servers.
- Deterministic fuzzing (`ailc-rs fuzz-gen | ailc-rs fuzz-batch`) runs
  in the toolchain test suite; the full pipeline must never panic on
  generated hostile inputs.

## Verification

- `sh tests-rs/check_honesty.sh` and `sh tests-rs/check_toolchain.sh`
  must pass; the latter includes fuzz rounds and registry checks.
- Reproduce release integrity per [`VERIFY.md`](VERIFY.md).
- Report vulnerabilities privately per the root `SECURITY.md`.
