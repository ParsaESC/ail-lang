#!/bin/sh
# Registry/git dependency tests: local file:// git repo + local fake
# registry index directory. No network.
set -u
cd "$(dirname "$0")/.." || exit 1
AILC=./ailc-rs/target/ailc-rs
[ -x "$AILC" ] || { echo "FAIL ailc-rs not built"; exit 1; }
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
export AIL_CACHE_DIR="$TMP/cache"
export GIT_AUTHOR_NAME=ail-test GIT_AUTHOR_EMAIL=ail@test GIT_COMMITTER_NAME=ail-test GIT_COMMITTER_EMAIL=ail@test
FAIL=0
# sha256sum is GNU; macOS ships shasum.
sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}
ok() { echo "ok   $1"; }
bad() {
    echo "FAIL $1"; FAIL=1
    if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error title=registry::$1"; fi
}

# --- a library package, published dry-run, served from a fake registry ---
mkdir -p "$TMP/mathlib/src"
cat > "$TMP/mathlib/ail.toml" <<'EOF'
[package]
name = "mathlib"
version = "0.2.0"
edition = "2024"

[dependencies]

[build]
entry = "src/mathlib.ail"
release = false
EOF
cat > "$TMP/mathlib/src/mathlib.ail" <<'EOF'
pub fn mathlib_answer() -> i64 = 42;
EOF
OUT=$("$AILC" publish --dry-run "$TMP/mathlib") || bad publish_dry_run_exit
echo "$OUT" | grep -q '"ok":true' && ok publish_dry_run || bad publish_dry_run
SHA=$(echo "$OUT" | sed -n 's/.*"sha256":"\([0-9a-f]*\)".*/\1/p')
[ -n "$SHA" ] && [ -f "$TMP/mathlib/target/mathlib-0.2.0.tar.gz" ] && ok publish_tarball || bad publish_tarball
"$AILC" publish "$TMP/mathlib" >/dev/null 2>&1 && bad publish_without_dry_run_rejected || ok publish_without_dry_run_rejected

mkdir -p "$TMP/registry"
cp "$TMP/mathlib/target/mathlib-0.2.0.tar.gz" "$TMP/registry/"
cat > "$TMP/registry/index.json" <<EOF
{"packages":{"mathlib":{"versions":{"0.2.0":{"tarball":"mathlib-0.2.0.tar.gz","sha256":"$SHA"}}}}}
EOF

# --- a git dependency library ---
mkdir -p "$TMP/gitlib/src"
cat > "$TMP/gitlib/ail.toml" <<'EOF'
[package]
name = "gitlib"
version = "0.1.0"
edition = "2024"

[dependencies]

[build]
entry = "src/gitlib.ail"
release = false
EOF
cat > "$TMP/gitlib/src/gitlib.ail" <<'EOF'
pub fn gitlib_bonus() -> i64 = 8;
EOF
git -C "$TMP/gitlib" init -q
git -C "$TMP/gitlib" add -A
git -C "$TMP/gitlib" commit -qm init
git -C "$TMP/gitlib" tag v0.1.0

# --- app depending on both ---
mkdir -p "$TMP/app/src"
cat > "$TMP/app/ail.toml" <<EOF
[package]
name = "app"
version = "0.1.0"
edition = "2024"

[registry]
index = "$TMP/registry"

[dependencies]
mathlib = { registry = "mathlib", version = "0.2.0" }
gitlib = { git = "file://$TMP/gitlib", tag = "v0.1.0" }

[build]
entry = "src/main.ail"
release = false
EOF
cat > "$TMP/app/src/main.ail" <<'EOF'
use mathlib;
use gitlib;
fn main() { println(f"sum={mathlib_answer() + gitlib_bonus()}"); }
EOF
"$AILC" lock "$TMP/app" >/dev/null && ok lock_remote_deps || bad lock_remote_deps
grep -q 'source = "registry+' "$TMP/app/ail.lock" && ok lock_registry_source || bad lock_registry_source
grep -q 'source = "git+file://' "$TMP/app/ail.lock" && ok lock_git_source || bad lock_git_source
OUT=$("$AILC" run --locked "$TMP/app" 2>&1)
[ "$OUT" = "sum=50" ] && ok run_locked_remote || { bad run_locked_remote; echo "$OUT"; }

# --- version constraint resolves against local index (solver) ---
mkdir -p "$TMP/app2/src"
sed 's/version = "0.2.0"/version = ">=0.1.0, <0.3.0"/' "$TMP/app/ail.toml" > "$TMP/app2/ail.toml"
cp "$TMP/app/src/main.ail" "$TMP/app2/src/main.ail"
"$AILC" lock "$TMP/app2" >/dev/null && ok lock_constraint_resolves || bad lock_constraint_resolves
OUT=$("$AILC" run --locked "$TMP/app2" 2>&1)
[ "$OUT" = "sum=50" ] && ok run_constraint_resolved || { bad run_constraint_resolved; echo "$OUT"; }
sed 's/version = ">=0.1.0, <0.3.0"/version = "^9.0.0"/' "$TMP/app2/ail.toml" > "$TMP/app2/ail.toml.bad"
mv "$TMP/app2/ail.toml.bad" "$TMP/app2/ail.toml"
"$AILC" lock "$TMP/app2" >/dev/null 2>&1 && bad unsatisfiable_constraint_rejected || ok unsatisfiable_constraint_rejected

# --- tamper: modify cached registry dep, --locked must fail ---
CACHED=$(find "$AIL_CACHE_DIR/registry" -name mathlib.ail | head -1)
echo 'pub fn mathlib_answer() -> i64 = 1;' > "$CACHED"
"$AILC" check --locked "$TMP/app" >/dev/null 2>&1 && bad tamper_cache_detected || ok tamper_cache_detected
# restore by clearing cache; locked rebuild refetches and verifies
rm -rf "$AIL_CACHE_DIR"
OUT=$("$AILC" run --locked "$TMP/app" 2>&1)
[ "$OUT" = "sum=50" ] && ok locked_refetch_verifies || { bad locked_refetch_verifies; echo "$OUT"; }

# --- tamper: corrupt tarball in registry, sha mismatch must hard-fail ---
printf 'x' >> "$TMP/registry/mathlib-0.2.0.tar.gz"
rm -rf "$AIL_CACHE_DIR"
"$AILC" lock "$TMP/app" >/dev/null 2>&1 && bad tarball_sha_mismatch_rejected || ok tarball_sha_mismatch_rejected

# --- traversal tarball rejected even with matching sha in index ---
mkdir -p "$TMP/evil"
printf 'pub fn evil() -> i64 = 0;\n' > "$TMP/evil/evil.ail"
tar -czf "$TMP/registry/evil-0.1.0.tar.gz" -C "$TMP/evil" --transform 's,^evil,../evil,' evil.ail 2>/dev/null \
  || tar -czf "$TMP/registry/evil-0.1.0.tar.gz" -C "$TMP/evil" -s ',^evil,../evil,' evil.ail
ESHA=$(sha256_of "$TMP/registry/evil-0.1.0.tar.gz")
cat > "$TMP/registry/index.json" <<EOF
{"packages":{"evil":{"versions":{"0.1.0":{"tarball":"evil-0.1.0.tar.gz","sha256":"$ESHA"}}}}}
EOF
mkdir -p "$TMP/app2/src"
cat > "$TMP/app2/ail.toml" <<EOF
[package]
name = "app2"
version = "0.1.0"
edition = "2024"

[registry]
index = "$TMP/registry"

[dependencies]
evil = { registry = "evil", version = "0.1.0" }

[build]
entry = "src/main.ail"
release = false
EOF
printf 'fn main() { println("x"); }\n' > "$TMP/app2/src/main.ail"
if tar -tzf "$TMP/registry/evil-0.1.0.tar.gz" | grep -q '^\.\./'; then
  "$AILC" lock "$TMP/app2" >/dev/null 2>&1 && bad traversal_tarball_rejected || ok traversal_tarball_rejected
else
  echo "ok   traversal_tarball_rejected (skipped: tar refused to create ../ entry)"
fi

# --- security regressions: version traversal, ext:: git, symlink cycle ---
# A registry version is joined into the cache path (name-version-sha);
# "../../../pwned" must be rejected, not escape the registry cache.
OUT=$("$AILC" publish --dry-run "$TMP/mathlib") || bad republish_mathlib_exit
SHA=$(echo "$OUT" | sed -n 's/.*"sha256":"\([0-9a-f]*\)".*/\1/p')
mkdir -p "$TMP/registry2"
cp "$TMP/mathlib/target/mathlib-0.2.0.tar.gz" "$TMP/registry2/"
cat > "$TMP/registry2/index.json" <<EOF
{"packages":{"mathlib":{"versions":{"../../../pwned":{"tarball":"mathlib-0.2.0.tar.gz","sha256":"$SHA"}}}}}
EOF
mkdir -p "$TMP/app3/src"
cat > "$TMP/app3/ail.toml" <<EOF
[package]
name = "app3"
version = "0.1.0"
edition = "2024"

[registry]
index = "$TMP/registry2"

[dependencies]
mathlib = { registry = "mathlib", version = "../../../pwned" }

[build]
entry = "src/main.ail"
release = false
EOF
printf 'fn main() { println("x"); }\n' > "$TMP/app3/src/main.ail"
"$AILC" lock "$TMP/app3" >/dev/null 2>&1 && bad version_traversal_rejected || ok version_traversal_rejected
if find "$TMP" -name '*pwned*' | grep -q .; then bad version_traversal_no_escape; else ok version_traversal_no_escape; fi
# Package version with traversal must not reach the publish tarball path.
mkdir -p "$TMP/badver/src"
cat > "$TMP/badver/ail.toml" <<'EOF'
[package]
name = "badver"
version = "../../evil"
edition = "2024"

[dependencies]

[build]
entry = "src/badver.ail"
release = false
EOF
printf 'pub fn badver() -> i64 = 0;\n' > "$TMP/badver/src/badver.ail"
"$AILC" publish --dry-run "$TMP/badver" >/dev/null 2>&1 && bad package_version_traversal_rejected || ok package_version_traversal_rejected

# git ext:: transport executes a command; it must be rejected outright.
mkdir -p "$TMP/app4/src"
cat > "$TMP/app4/ail.toml" <<EOF
[package]
name = "app4"
version = "0.1.0"
edition = "2024"

[dependencies]
x = { git = "ext::touch $TMP/ext_pwned", rev = "main" }

[build]
entry = "src/main.ail"
release = false
EOF
printf 'fn main() { println("x"); }\n' > "$TMP/app4/src/main.ail"
"$AILC" lock "$TMP/app4" >/dev/null 2>&1 && bad git_ext_rejected || ok git_ext_rejected
[ -e "$TMP/ext_pwned" ] && bad git_ext_not_executed || ok git_ext_not_executed

# Symlink cycle / symlinked dir must not be walked: lock hashes exactly
# ail.toml + src/main.ail (files = 2), not the looped tree.
mkdir -p "$TMP/app5/src"
cat > "$TMP/app5/ail.toml" <<'EOF'
[package]
name = "app5"
version = "0.1.0"
edition = "2024"

[dependencies]

[build]
entry = "src/main.ail"
release = false
EOF
printf 'fn main() { println("x"); }\n' > "$TMP/app5/src/main.ail"
if ln -s "$TMP/app5" "$TMP/app5/loop" 2>/dev/null && ln -s "$TMP/mathlib" "$TMP/app5/linked" 2>/dev/null; then
  "$AILC" lock "$TMP/app5" >/dev/null 2>&1 && ok symlink_cycle_lock || bad symlink_cycle_lock
  grep -q '^files = 2$' "$TMP/app5/ail.lock" && ok symlink_dirs_not_walked || bad symlink_dirs_not_walked
else
  echo "ok   symlink_cycle_lock (skipped: cannot create symlinks)"
  echo "ok   symlink_dirs_not_walked (skipped: cannot create symlinks)"
fi

# --- pkg tree / audit / diamond conflict (registry depth) ---
mkpkg() { # dir name version deps-block
  mkdir -p "$1/src"
  cat > "$1/ail.toml" <<EOF
[package]
name = "$2"
version = "$3"
edition = "2024"

[dependencies]
$4
[build]
entry = "src/$2.ail"
release = false
EOF
  printf 'pub fn %s_fn() -> i64 = 1;\n' "$2" > "$1/src/$2.ail"
}
mkpkg "$TMP/tree/c" c 1.5.0 ""
mkpkg "$TMP/tree/a" a 1.0.0 'c = { path = "../c", version = "1.5.0" }'
mkpkg "$TMP/tree/b" b 2.0.0 ""
mkpkg "$TMP/tree/app" app 0.1.0 'a = { path = "../a", version = "1.0.0" }
b = { path = "../b", version = "2.0.0" }'
printf 'fn main() { println("x"); }\n' > "$TMP/tree/app/src/app.ail"
OUT=$("$AILC" pkg tree "$TMP/tree/app" 2>&1) && echo "$OUT" | grep -q 'a 1.0.0' \
  && echo "$OUT" | grep -q 'c 1.5.0' && ok pkg_tree_text || { bad pkg_tree_text; echo "$OUT"; }
OUT=$("$AILC" pkg tree --json "$TMP/tree/app" 2>&1) && echo "$OUT" | grep -q '"ok":true' \
  && echo "$OUT" | grep -q '"name":"c"' && echo "$OUT" | grep -q '"constraint":"1.5.0"' \
  && ok pkg_tree_json || { bad pkg_tree_json; echo "$OUT"; }
# audit fails closed without a lockfile, passes clean after lock
"$AILC" pkg audit --json "$TMP/tree/app" >/dev/null 2>&1 && bad pkg_audit_no_lock_fails || ok pkg_audit_no_lock_fails
"$AILC" lock "$TMP/tree/app" >/dev/null && ok pkg_tree_lock || bad pkg_tree_lock
OUT=$("$AILC" pkg audit --json "$TMP/tree/app" 2>&1) && echo "$OUT" | grep -q '"ok":true' \
  && ok pkg_audit_clean || { bad pkg_audit_clean; echo "$OUT"; }
# tampered transitive dep after locking: audit must fail and name it
printf 'pub fn c_fn() -> i64 = 99;\n' > "$TMP/tree/c/src/c.ail"
OUT=$("$AILC" pkg audit --json "$TMP/tree/app" 2>&1) && bad pkg_audit_tamper_fails \
  || { echo "$OUT" | grep -q '"package":"c"' && ok pkg_audit_tamper_fails || { bad pkg_audit_tamper_fails; echo "$OUT"; }; }
# diamond: a wants x 1.0.0, b wants x 2.0.0 -> conflict, never silent overwrite
mkpkg "$TMP/dia/x1" x 1.0.0 ""
mkpkg "$TMP/dia/x2" x 2.0.0 ""
mkpkg "$TMP/dia/a" a 1.0.0 'x = { path = "../x1", version = "1.0.0" }'
mkpkg "$TMP/dia/b" b 1.0.0 'x = { path = "../x2", version = "2.0.0" }'
mkpkg "$TMP/dia/app" app 0.1.0 'a = { path = "../a", version = "1.0.0" }
b = { path = "../b", version = "1.0.0" }'
printf 'fn main() { println("x"); }\n' > "$TMP/dia/app/src/app.ail"
OUT=$("$AILC" lock "$TMP/dia/app" 2>&1) && bad diamond_conflict_rejected \
  || { echo "$OUT" | grep -q '"c":"E0502"' && echo "$OUT" | grep -q "x" \
       && echo "$OUT" | grep -q 'a@1.0.0' && echo "$OUT" | grep -q 'b@1.0.0' \
       && ok diamond_conflict_rejected || { bad diamond_conflict_rejected; echo "$OUT"; }; }
"$AILC" pkg tree "$TMP/dia/app" >/dev/null 2>&1 && bad diamond_tree_rejected || ok diamond_tree_rejected
"$AILC" pkg bogus "$TMP/tree/app" >/dev/null 2>&1 && bad pkg_unknown_subcommand || ok pkg_unknown_subcommand

[ "$FAIL" = 0 ] && echo "ALL REGISTRY TESTS PASSED" || echo "REGISTRY TESTS FAILED"
exit "$FAIL"
