#!/bin/sh
# Honesty regression tests (v2 Phase 1, updated Phase 2): unknown
# attributes and @kernel must error (E0002, exit 1);
# @pre/@post/@diff/@test/@prop/@bench/@derive are implemented and must
# keep working; spawn runs on a real thread (no W0601 since slice 5),
# async must still warn loudly on stderr (W0602, sequential behavior).
# Usage: sh tests-rs/check_honesty.sh   (builds ailc-rs first)
set -u
cd "$(dirname "$0")/.." || exit 1
export PATH="$HOME/.cargo/bin:$PATH"

sh ailc-rs/build.sh >/dev/null || { echo "FAIL: build"; exit 1; }
BIN=ailc-rs/target/ailc-rs
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
fail=0

# expect_fail <name> <file> <substring> [code=E0002]
expect_fail() {
    _want=${4:-E0002}
    out=$("$BIN" check --compact-json "$2" 2>"$TMP/err"); code=$?
    if [ "$code" -ne 1 ]; then echo "FAIL $1: exit=$code want 1: $out"; fail=1; return; fi
    case "$out" in
        *'"c":"'"$_want"'"'*"$3"*) echo "ok   $1" ;;
        *) echo "FAIL $1: missing $_want/$3 in: $out"; fail=1 ;;
    esac
}
# expect_ok <name> <file> [stderr-substring]
expect_ok() {
    out=$("$BIN" check --compact-json "$2" 2>"$TMP/err"); code=$?
    if [ "$code" -ne 0 ]; then echo "FAIL $1: exit=$code want 0: $out $(cat "$TMP/err")"; fail=1; return; fi
    if [ -n "${3:-}" ] && ! grep -q "$3" "$TMP/err"; then
        echo "FAIL $1: stderr missing '$3': $(cat "$TMP/err")"; fail=1; return
    fi
    echo "ok   $1"
}

printf '@frobnicate\nfn main() -> i64 { return 0; }\n' > "$TMP/unknown.ail"
printf '@derive(Debug, Clone)\npub struct P { x: i64 }\nfn main() -> i64 { return 0; }\n' > "$TMP/derive.ail"
printf '@test\nfn t() -> i64 { return 1; }\nfn main() -> i64 { return 0; }\n' > "$TMP/test.ail"
printf '@prop(40)\nfn p(x: i64) -> bool { return x == x; }\nfn main() -> i64 { return 0; }\n' > "$TMP/prop.ail"
printf '@kernel\nfn k(x: f64) -> f64 { return x; }\nfn main() -> i64 { return 0; }\n' > "$TMP/kernel.ail"
printf '@bench\nfn b() -> i64 { return 1; }\nfn main() -> i64 { return 0; }\n' > "$TMP/bench.ail"
printf '@derive(Frobnicate)\npub struct P { x: i64 }\nfn main() -> i64 { return 0; }\n' > "$TMP/derive_unknown.ail"
printf '@derive(Debug)\nfn f() -> i64 { return 1; }\nfn main() -> i64 { return f(); }\n' > "$TMP/derive_on_fn.ail"
printf '@bench\nfn b(x: i64) -> i64 { return x; }\nfn main() -> i64 { return 0; }\n' > "$TMP/bench_args.ail"
printf 'struct P { x: i64 }\nimpl P { @pre(x > 0) fn get(&self) -> i64 { return self.x; } }\nfn main() -> i64 { return 0; }\n' > "$TMP/method_attr.ail"
printf '@pre(x > 0)\npub struct P { x: i64 }\nfn main() -> i64 { return 0; }\n' > "$TMP/pre_on_struct.ail"
printf '@pre\nfn f(x: i64) -> i64 { return x; }\nfn main() -> i64 { return f(1); }\n' > "$TMP/pre_no_parens.ail"
printf '@pre(x > 0)\n@post(result >= 0)\nfn f(x: i64) -> i64 { return x; }\n@diff\nfn g(x: f64) -> f64 { return x * x; }\nfn main() -> i64 { return f(1); }\n' > "$TMP/valid.ail"
printf 'fn main() -> i64 { spawn { println(1); } return 0; }\n' > "$TMP/spawn.ail"
printf 'async fn h() -> i64 { return 1; }\nfn main() -> i64 { return h().await; }\n' > "$TMP/async.ail"

expect_fail unknown_attr   "$TMP/unknown.ail"      'unknown attribute @frobnicate'
expect_ok   derive_attr    "$TMP/derive.ail"
expect_fail derive_unknown "$TMP/derive_unknown.ail" "unknown derive 'Frobnicate'" E0101
expect_fail derive_on_fn   "$TMP/derive_on_fn.ail"  '@derive is only valid on struct'
expect_fail bench_args     "$TMP/bench_args.ail"    '@bench function'
expect_ok   test_attr      "$TMP/test.ail"
expect_ok   prop_attr      "$TMP/prop.ail"
expect_fail kernel_attr    "$TMP/kernel.ail"       '@kernel is not yet supported'
expect_ok   bench_attr     "$TMP/bench.ail"
expect_fail method_attr    "$TMP/method_attr.ail"  'not yet supported on impl methods'
expect_fail pre_on_struct  "$TMP/pre_on_struct.ail" 'only valid on fn'
expect_fail pre_no_parens  "$TMP/pre_no_parens.ail" 'requires a parenthesized condition'
expect_ok   valid_attrs    "$TMP/valid.ail"
expect_ok   spawn_threaded "$TMP/spawn.ail"
expect_ok   async_warns    "$TMP/async.ail"        'warning W0602'

if [ "$fail" -ne 0 ]; then echo "HONESTY TESTS FAILED"; exit 1; fi
echo "ALL HONESTY TESTS PASSED"
