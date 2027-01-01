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
| Effects system | AIL source | `@fs/@net/@proc/@env` operations reachable from code that did not declare the effect, including through function values (effect rows on fn types) |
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
  unsanitized input to it; `proc_exec(program, &args)` execs directly
  with a literal argv vector and no shell.
- **MCP HTTP has no authentication** and binds `127.0.0.1` only, by
  design. Any local process can call it while it runs; do not expose it
  through a proxy or tunnel.
- **`std::net` has no TLS.** Put public services behind a hardened
  reverse proxy.
- **Effects through function values are checked.** Fn types carry
  effect rows (`@fs fn(T) -> R`; no row = pure). A handle whose row is
  not a subset of its destination slot's row is rejected (`E0701`) at
  the flow site — argument, return, field, container element, cast,
  assignment — and calling a handle requires the caller to declare a
  superset of its row. Closure rows are inferred from the body; named
  fns, externs, capability builtins, and method values carry their
  declared effects. `dyn Trait` dispatch checks the trait/impl union
  and impl signatures must fit the trait's rows. Remaining limits are
  conservative, not unsound: no effect variables (generic/unknown
  slots require the caller or generic callee to declare the effects),
  and imprecise receivers use the by-name method union. Rows are a
  compile-time audit only; they are erased before C lowering
  (`ailc_parser::strip_effect_rows`, applied centrally in
  `ailc-codegen`), so a row-typed handle and the rowless handle are
  the same C type and row-typed programs compile and run.

- **`usize` is signed-backed.** `usize`/`isize` share the `int64_t`
  representation, so `usize` traps at `INT64_MAX` rather than
  `UINT64_MAX`, and integer literals above `i64::MAX` are rejected at
  parse time even in a `u64` context (build large `u64` values with
  arithmetic or `wrapping_*`). Explicit `as` casts truncate, as in
  Rust/C; they are the documented way to narrow a value.
- **MCP path confinement is not a sandbox for executed code.** Caller-
  supplied tool paths are confined to the workspace root (below), but
  a program run via `ail_run` — or built via `ail_build` and run later
  — executes with the user's full privileges and can itself read or
  write anywhere the user can. Confinement stops tool arguments from
  pointing outside the project; it does not isolate the program.
  The HTTP transport rejects non-loopback `Host`/`Origin` headers so
  websites cannot drive it, but any local process still can call it
  (within the same confinement). On Unix the `ail_run` timeout kills
  the program's whole process group, so grandchildren do not outlive
  it — unless a grandchild calls `setsid()` itself to escape the
  group. On Windows only the direct child is killed (no job-object
  wrapper yet), so grandchildren may outlive it there.

## Hardening implemented

- Bounded recursion everywhere hostile nesting can occur
  (`MAX_PARSE_DEPTH`, `MAX_EXPR_DEPTH`, `MAX_FSTRING_DEPTH`,
  `MAX_JSON_DEPTH = 64`), rejecting with diagnostics instead of
  overflowing the stack.
- Integer literals range-checked at parse time; diagnostic echoes
  truncated.
- Checked integer arithmetic in generated C: `+`, `-`, `*`, `/`, `%`,
  `<<`, `>>`, compound assignment (including `<<=`/`>>=`), and unary
  `-` on `i8`/`i16`/`i32`/`i64`/`isize`/`usize` (the last two
  int64_t-backed) and `u8`/`u16`/`u32`/`u64` lower to `ail_<ty>_<op>`
  helpers in `runtime/include/ail_runtime.h`. Overflow (including
  unsigned overflow and `INT_MIN / -1`, `INT_MIN % -1`), division/
  modulo by zero, and shift counts outside `0 <= n < width` trap with
  `AIL PANIC: integer overflow: ...` / `AIL PANIC: integer shift out
  of range: ...` on stderr and exit code 1 — never C undefined
  behavior or silent wrapping. Shifts check only the count: the bit
  result is two's-complement (`1i64 << 63 == INT64_MIN`, signed `>>`
  arithmetic), built in the unsigned domain so no implementation-
  defined behavior is involved. The explicit escape hatch is
  `wrapping_add`/`wrapping_sub`/`wrapping_mul`/`wrapping_shl`/
  `wrapping_shr` (wrap modulo 2^width; shift counts masked modulo
  the width). Integer `const` expressions — including references to
  other integer consts, `wrapping_*` calls, and `as` casts — are
  folded at compile time with the same checked semantics and
  rejected on overflow/division by zero/out-of-range shift counts;
  const reference cycles are a compile error. Typed integer literals
  that do not fit their type (`let x: u8 = 300;`) are compile errors,
  not truncations. Inclusive `for` loops ending at `INT64_MAX`
  terminate instead of overflowing the loop counter. Regression
  cases: `tests-rs/cases/checked_arith/` (46 cases).
- `ail.toml` validation: package-name charset, no NUL/absolute/`..`
  traversal in entry and dependency paths; `--locked` enforces
  SHA-256 lockfile verification.
- Runtime allocation-overflow guards (tensor/string/vec growth);
  runtime and examples exercised under ASan/UBSan.
- LSP `Content-Length` capped at 16 MiB; MCP HTTP body size capped
  (413 beyond the cap); JSON depth capped in both servers.
- MCP path sandbox: every caller-supplied path (`path`,
  `include_dirs`/`search_paths`, `ail_build` `output`) is confined to
  the workspace root — `AIL_MCP_WORKSPACE_ROOT` if set, else the
  server's working directory. `../` traversal, absolute paths outside
  the root, and symlinks resolving outside it (including a symlinked
  `.ail` file found while scanning a directory, and a broken symlink
  used as a build output) are rejected with a JSON-RPC `-32602` error
  before any read or write. Resolution canonicalizes the longest
  existing ancestor, so not-yet-existing outputs are checked through
  their parent chain. Toolchain-derived paths are exempt because they
  are not caller-supplied: inline-`source` temp files, the repo
  `runtime/`/stdlib, and dependency search paths declared by the
  project's own `ail.toml`. The check is check-then-use; a local actor
  racing to swap a component for a symlink in between is out of scope.
- Bounded MCP child processes: every child the server spawns (the C
  compiler/linker and the `ail_run` program) runs under a timeout and
  a per-stream output cap, in its own Unix process group. Run timeout:
  `timeout_ms` argument, else `AIL_MCP_RUN_TIMEOUT_MS`, else 30 s.
  Compile+link timeout (one shared deadline for both stages):
  `compile_timeout_ms`, else `AIL_MCP_COMPILE_TIMEOUT_MS`, else
  120 s. Both accept 1 ms–600 s. Output cap: `max_output_bytes`,
  else `AIL_MCP_MAX_OUTPUT_BYTES`, else 1 MiB per stream
  (1 KiB–64 MiB); excess output is drained and discarded, and
  `ail_run` results report `stdout_truncated`/`stderr_truncated`
  plus total `stdout_bytes`/`stderr_bytes`. Out-of-range limit values
  are rejected, not clamped. On run expiry the whole process group
  is SIGKILLed and reaped and the result carries `timeout:true` with
  the partial (capped) stdout/stderr; a grandchild still holding the
  output pipes 500 ms after the child exits is group-killed too, so
  inherited pipes cannot hang the server. Child stdin is null so it
  cannot consume JSON-RPC frames. Limits: a grandchild that calls
  `setsid()` escapes the group; on Windows only the direct child is
  killed; the in-process frontend (check/codegen) is not covered by
  the compile timeout (it is bounded by recursion caps).
- Deterministic fuzzing (`ailc-rs fuzz-gen | ailc-rs fuzz-batch`) runs
  in the toolchain test suite; the full pipeline must never panic on
  generated hostile inputs.

## Verification

- `sh tests-rs/check_honesty.sh` and `sh tests-rs/check_toolchain.sh`
  must pass; the latter includes fuzz rounds and registry checks.
- Reproduce release integrity per [`VERIFY.md`](VERIFY.md).
- Report vulnerabilities privately per the root `SECURITY.md`.
