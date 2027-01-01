# Security Policy — AIL (`ail-lang`)

## Supported Versions

| Version | Supported |
| --- | --- |
| `2.0.x` (current release) | Yes |
| `< 2.0.0` | Upgrade to latest `2.0.x` |

## Reporting a Vulnerability

Please **do not** open public issues for undisclosed security vulnerabilities. Report suspected vulnerabilities privately to the maintainers with:

1. Affected component (`ailc-rs`, `ailc-pkg`, `ailc-mcp`, `ailc-lsp`, or `runtime/src/ail_runtime.c`).
2. Minimal reproducer (`.ail` source, `ail.toml`, JSON-RPC frame, or C harness).
3. Compiler version (`ailc-rs --version`) and OS/architecture.

We aim to acknowledge reports within 48 hours and provide a fix or mitigation guidance within 7 days for high-severity issues.

## Threat Model & Safety Boundaries

### 1. Compiler & Tooling Hardening
- **Bounded Recursion**: `ailc-rs` (Rust) enforces explicit depth caps (`MAX_PARSE_DEPTH = 128`, `MAX_EXPR_DEPTH = 128`, `MAX_FSTRING_DEPTH = 16`, `MAX_JSON_DEPTH = 64`), rejecting hostile nesting cleanly with `E0002` (exit code `1`) rather than overflowing the stack.
- **Integer Literals**: Out-of-range `i64` literals (`> 9223372036854775807` or `< -9223372036854775808` negated) are rejected at parse time (`E0002`) with truncated literal echoes (`<= 24` chars) to prevent diagnostic bloat.
- **Effects Through Function Values**: Fn types carry effect rows (`@fs fn(T) -> R`; no row = pure handle). The checker rejects (`E0701`) an effectful handle flowing into a slot whose row does not cover it — argument, return, struct field, container element, cast, assignment, generic instantiation — and calling a handle from a fn that did not declare its effects. Closure rows are inferred; named fns, externs, capability builtins, and method values carry their declared effects; `dyn Trait` dispatch and impl/trait row fit are checked. Effects remain a compile-time audit, not a sandbox; rows are erased before C lowering via `ailc_parser::strip_effect_rows` in `ailc-codegen`, so row-typed and rowless handles share one C type (see `docs/SECURITY.md`).
- **Package Path Safety (`ailc-pkg`)**: `ail.toml` rejects invalid `package.name` characters (must match `[A-Za-z0-9_-]`), rejects `build.entry` paths containing NULs, absolute paths, or `..` traversal outside the project root, and rejects dependency paths with NULs, absolute paths, or multi-level `../..` escapes. Use `ailc-rs build --locked` to enforce reproducible SHA-256 `ail.lock` verification.

### 2. C11 Runtime (`runtime/src/ail_runtime.c`)
- **Checked Integer Arithmetic**: Generated code routes integer `+`, `-`, `*`, `/`, `%`, `<<`, `>>`, compound assignment (including `<<=`/`>>=`), and unary `-` (`i8`/`i16`/`i32`/`i64`/`isize`/`usize`, `u8`/`u16`/`u32`/`u64`) through `ail_<ty>_<op>` helpers in `runtime/include/ail_runtime.h`. Overflow (including unsigned overflow and `INT_MIN / -1`), division/modulo by zero, and shift counts outside `0 <= n < width` trap with `AIL PANIC: integer overflow: ...` / `AIL PANIC: integer shift out of range: ...` and exit code `1`, never C undefined behavior or silent wrapping. The only wrapping arithmetic is the explicit `wrapping_add`/`wrapping_sub`/`wrapping_mul`/`wrapping_shl`/`wrapping_shr` builtins (shift counts masked modulo the width). Integer `const` expressions, including references to other integer consts, are folded with checked arithmetic at compile time and rejected on overflow/division by zero/out-of-range shift counts; typed integer literals that do not fit their type are compile errors. See `docs/SECURITY.md`.
- **Allocation Overflow Guards**: `ail_tensor_zeros` / `ail_tensor_fill` reject negative dimensions and `rows * cols` / `SIZE_MAX` multiplication overflows; `ail_string_reserve` / `ail_string_with_capacity` guard against signed `int64_t` doubling overflow; `ail_vec_i64_push`, `ail_vec_f64_push`, and `ail_vec_str_push` guard capacity doubling against `INT64_MAX` / `SIZE_MAX` wrap-around. All runtime tests and dogfood apps are verified under `gcc -std=c11 -Wall -Wextra -Werror -fsanitize=address,undefined` (`ASAN_OPTIONS=detect_leaks=1`).
- **`proc_run` Shell-Injection Warning**: `proc_run(cmd)` invokes the platform shell (`system()` / `/bin/sh -c` on POSIX, `cmd.exe` on Windows). **Never pass unsanitized or untrusted user input to `proc_run`**. Use `proc_exec(program, &args)` instead: it execs the program directly with a literal argv vector (no shell on POSIX or Windows), so argument metacharacters are never interpreted.
- **`std::json` Limits**: JSON parsing enforces `AIL_MAX_JSON_DEPTH = 64` and rejects malformed/unterminated inputs without leaking memory.
- **`std::net` Limits**: `std::net` provides raw TCP/HTTP primitives without built-in TLS termination. Bind local services to `127.0.0.1` by default and place public-facing services behind a hardened TLS reverse proxy (e.g., nginx, Caddy, Envoy) with connection and payload size limits.

### 3. Sandboxing Untrusted AIL Code
Compiling or executing untrusted AIL programs (including via `ailc-rs mcp` or `ailc-rs lsp`) should be isolated inside an unprivileged container or sandbox with:
- Non-root UID/GID and read-only root filesystem (writable `/tmp` only).
- `seccomp` / AppArmor profile and CPU/memory/PID `rlimit` caps.
- Disabled outbound networking unless explicitly required.
- `--locked` builds with pinned `ail.lock` SHA-256 hashes.
