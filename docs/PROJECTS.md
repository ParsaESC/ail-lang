# AIL Projects, `ail.toml` & Reproducible `ail.lock`

`ailc-rs` includes a built-in, zero-dependency project manager (`ailc-pkg`) supporting deterministic project scaffolding, strict `ail.toml` manifests, local path dependencies, and reproducible SHA-256 `ail.lock` verification.

## Scaffolding a Project (`ailc-rs init`)

```sh
# Executable CLI project (default)
ailc-rs init my_app --template cli

# Reusable library project
ailc-rs init my_lib --template lib
```

Generated layout:
- `ail.toml` — project manifest (`[package]`, `[dependencies]`, `[build]`)
- `src/main.ail` (CLI) or `src/lib.ail` (library)
- `tests/basic.ail` — starter test file
- `.gitignore` — ignores `/target/`, `*.o`, `*.out`, `*.exe`, `.ail_cache/`

`ailc-rs init` refuses to overwrite an existing non-empty directory (exit code `1`).

## Manifest Format (`ail.toml`)

```toml
[package]
name = "my_app"
version = "0.1.0"
edition = "2024"

[dependencies]
mathlib = { path = "../mathlib", version = "0.1.0" }

[build]
entry = "src/main.ail"
release = false
```

Malformed manifests (unknown sections, missing `package.name`, duplicate keys, invalid booleans, or missing dependency `path`) are rejected cleanly with a compact `E0501` JSON error and exit code `1`.

## Workspace-Aware CLI Commands

Inside any directory containing `ail.toml` (or passing the project directory directly), `ailc-rs` automatically resolves the entry point and all transitive dependency `-I` search paths:

```sh
ailc-rs check            # checks build.entry with all local path deps
ailc-rs build            # compiles build.entry via strict ISO C11
ailc-rs run              # builds and executes build.entry
ailc-rs lock             # writes deterministic sorted ail.lock
```

These same project roots also work directly in `ailc-rs mcp` (`ail_check`, `ail_build`, `ail_run` with `path: "/path/to/project"`).

## Reproducible Builds (`ail.lock` & `--locked`)

`ail.lock` records canonical transitive SHA-256 content hashes over every sorted `.ail` source file and `ail.toml` in the project and its local dependencies:

```sh
# Generate or refresh ail.lock
ailc-rs lock

# Enforce exact lockfile match in CI / production builds
ailc-rs check --locked
ailc-rs build --locked -o ./my_app
ailc-rs run --locked
```

If any dependency file or hash changes after locking, `--locked` fails loudly with exit code `1`.
