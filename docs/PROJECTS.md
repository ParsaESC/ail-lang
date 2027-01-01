# AIL Projects, `ail.toml` & Reproducible `ail.lock`

`ailc-rs` includes a built-in, zero-dependency project manager (`ailc-pkg`) supporting deterministic project scaffolding, strict `ail.toml` manifests, path/git/registry dependencies, and reproducible SHA-256 `ail.lock` verification.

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

Malformed manifests (unknown sections, missing `package.name`, duplicate keys, invalid booleans, or a dependency without exactly one of `path`/`git`/`registry`) are rejected cleanly with a compact `E0501` JSON error and exit code `1`.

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

## Git Dependencies

```toml
[dependencies]
gitlib = { git = "https://github.com/example/gitlib.git", tag = "v0.1.0" }
other  = { git = "file:///path/to/repo", rev = "main" }
```

Exactly one of `rev` or `tag` is required. The system `git` clones the
repository bare into the cache (`~/.cache/ail/git/`, override with
`AIL_CACHE_DIR`), resolves the rev/tag to a commit, and exports that tree
with `git archive` (no `.git` in the cached copy). `ail.lock` records
`source = "git+<url>#<commit> tree:<tree-sha>"` plus the canonical content
SHA-256, so a moved tag or a tampered cache copy fails `--locked`.
Fetching happens on first clone or when the rev is unknown locally.

## Registry Dependencies (static index protocol)

There is no hosted central registry and no authentication. A registry is
a static JSON index plus tarballs, served over https or from a local
directory:

```toml
[registry]
index = "https://example.com/ail/index.json"

[dependencies]
mathlib = { registry = "mathlib", version = "0.2.0" }
# shorthand: mathlib = "0.2.0"
# per-dep index override: mathlib = { registry = "mathlib", version = "0.2.0", index = "..." }
# or registry = "<index-url-or-path>" with the package name from the key
```

Index format:

```json
{"packages": {"mathlib": {"versions": {"0.2.0": {
  "tarball": "mathlib-0.2.0.tar.gz",
  "sha256": "<hex sha256 of the tarball bytes>"
}}}}}
```

`tarball` may be absolute or relative to the index location. The client
downloads via `curl` for http(s) (clear error if curl is missing), reads
local paths/`file://` directly, verifies the tarball SHA-256 **before**
unpacking (mismatch is a hard failure), rejects tarballs containing
absolute paths, `..` traversal, or link entries, and caches the unpacked
package under `~/.cache/ail/registry/`. A single top-level
`name-version/` directory inside the tarball is flattened. `ail.lock`
records `source = "registry+<index>#<name>@<version> sha256:<tarball-sha>"`
plus the content hash; `--locked` refuses any drift, including a
tampered cache copy.

## Publishing (dry-run only)

```sh
ailc-rs publish --dry-run [project-dir]
```

Validates `ail.toml`, packs the package files (`ail.toml`, `.ail` sources,
`README.md` if present) into `target/<name>-<version>.tar.gz` under a
`<name>-<version>/` prefix, and prints JSON with the tarball path, file
list, and SHA-256 — exactly the values a registry index entry needs.
Without `--dry-run` it errors: no upload server exists yet.

## Dependency Tree & Audit (`ailc-rs pkg`)

```sh
ailc-rs pkg tree [--json] [project-dir]   # resolved graph, (*) = already shown
ailc-rs pkg audit [--json] [project-dir]  # fails-closed lockfile audit
```

`pkg tree` prints the resolved transitive graph (text, or nested JSON
with `name`/`version`/`constraint`/`source`/`children`). Exactly one
version per package name is locked: if two requirers resolve the same
name to different versions or sources (a diamond conflict), `lock`,
`tree`, and `audit` fail with compact `E0502` naming both requirers and
their constraints instead of silently keeping one side. An explicit
`version` constraint is checked against the resolved package for every
source kind (path, git, registry); an omitted version is not a
constraint.

`pkg audit` never writes `ail.lock`. It exits `1` with `E0503` findings
when the lockfile is missing or unparseable, when the locked graph has
drifted from what resolves now (including a tampered dependency file),
or when a registry/git lock entry lacks its `sha256:`/`tree:` pin;
`E0502` findings report conflicts inside the lockfile itself. A clean
audit prints `{"ok":true,"findings":[]}` with `--json`.
