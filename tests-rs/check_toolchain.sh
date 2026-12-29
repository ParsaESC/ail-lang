#!/bin/sh
# Toolchain regression tests (v2 Phase 2 slice 1): native `ailc-rs test`
# (@test/@prop runner), `ailc-rs fmt`, and `ailc-rs lint`.
# Usage: sh tests-rs/check_toolchain.sh   (builds ailc-rs first)
set -u
cd "$(dirname "$0")/.." || exit 1
export PATH="$HOME/.cargo/bin:$PATH"

sh ailc-rs/build.sh >/dev/null || { echo "FAIL: build"; exit 1; }
BIN=ailc-rs/target/ailc-rs
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
fail=0

ok() { echo "ok   $1"; }
bad() { echo "FAIL $1: $2"; fail=1; }
# contains <name> <haystack> <needle>
contains() {
    case "$2" in
        *"$3"*) ok "$1" ;;
        *) bad "$1" "missing '$3' in: $2" ;;
    esac
}

# --- ailc-rs test: passing fixture ---
out=$("$BIN" test tests-rs/fixtures/passing.ail 2>&1); code=$?
[ "$code" -eq 0 ] && ok test_passing_exit || bad test_passing_exit "exit=$code: $out"
contains test_passing_summary "$out" "test result: ok. 3 passed; 0 failed"

out=$("$BIN" test tests-rs/fixtures/passing.ail --json 2>&1); code=$?
[ "$code" -eq 0 ] && ok test_passing_json_exit || bad test_passing_json_exit "exit=$code: $out"
contains test_passing_json_ok "$out" '"ok":true,"passed":3,"failed":0'
contains test_passing_json_seed "$out" '"seed":20261220'
contains test_passing_json_prop "$out" '"name":"prop_add_commutes","kind":"prop","iters":50,"ok":true'

# --- ailc-rs test: failing fixture (isolation + prop counterexample) ---
out=$("$BIN" test tests-rs/fixtures/failing.ail --json 2>&1); code=$?
[ "$code" -eq 1 ] && ok test_failing_exit || bad test_failing_exit "exit=$code: $out"
contains test_failing_counts "$out" '"ok":false,"passed":1,"failed":2'
contains test_failing_isolation "$out" '"name":"test_still_runs_after_failure","kind":"test","ok":true'
contains test_failing_prop_counterexample "$out" '"prop_failure":{"fn":"prop_always_positive","seed":20261220,"iter":0,"args":[0]}'
contains test_failing_repro "$out" '"repro_cmd":"ailc-rs test tests-rs/fixtures/failing.ail --repro 20261220"'

out=$("$BIN" test tests-rs/fixtures/failing.ail --repro 7 2>&1); code=$?
[ "$code" -eq 1 ] && ok test_repro_exit || bad test_repro_exit "exit=$code: $out"
contains test_repro_seed "$out" "seed 7, repro: ailc-rs test tests-rs/fixtures/failing.ail --repro 7"

# --- ailc-rs test: directory discovery + real dogfood file ---
out=$("$BIN" test tests-rs/fixtures --json 2>&1); code=$?
[ "$code" -eq 1 ] && ok test_dir_exit || bad test_dir_exit "exit=$code: $out"
contains test_dir_counts "$out" '"passed":4,"failed":2'

out=$("$BIN" test tools/ail_kv/main.ail 2>&1); code=$?
[ "$code" -eq 0 ] && ok test_ail_kv_exit || bad test_ail_kv_exit "exit=$code: $out"
contains test_ail_kv_summary "$out" "test result: ok. 4 passed; 0 failed"

out=$("$BIN" test examples/01_hello_world/main.ail 2>&1); code=$?
[ "$code" -eq 0 ] && ok test_none_exit || bad test_none_exit "exit=$code: $out"
contains test_none_msg "$out" "No @test functions found."

# --- @test/@prop signature validation ---
printf '@test\nfn t(x: i64) { assert(x == x); }\nfn main() -> i64 { return 0; }\n' > "$TMP/bad_test.ail"
out=$("$BIN" check --compact-json "$TMP/bad_test.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains bad_test_sig "$out" "must take no arguments" || bad bad_test_sig "exit=$code: $out"
printf '@prop(10)\nfn p(x: i64) -> i64 { return x; }\nfn main() -> i64 { return 0; }\n' > "$TMP/bad_prop.ail"
out=$("$BIN" check --compact-json "$TMP/bad_prop.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains bad_prop_sig "$out" "must return bool" || bad bad_prop_sig "exit=$code: $out"
printf '@prop(abc)\nfn p(x: i64) -> bool { return true; }\nfn main() -> i64 { return 0; }\n' > "$TMP/bad_prop_arg.ail"
out=$("$BIN" check --compact-json "$TMP/bad_prop_arg.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains bad_prop_arg "$out" "expects an integer iteration count" || bad bad_prop_arg "exit=$code: $out"

# --- ailc-rs fmt ---
cp tests-rs/fixtures/unformatted.ail "$TMP/fmt.ail"
"$BIN" fmt "$TMP/fmt.ail" --check >/dev/null 2>&1; code=$?
[ "$code" -eq 1 ] && ok fmt_check_dirty || bad fmt_check_dirty "exit=$code want 1"
"$BIN" fmt "$TMP/fmt.ail" >/dev/null 2>&1; code=$?
[ "$code" -eq 0 ] && ok fmt_in_place || bad fmt_in_place "exit=$code"
"$BIN" fmt "$TMP/fmt.ail" --check >/dev/null 2>&1; code=$?
[ "$code" -eq 0 ] && ok fmt_check_clean || bad fmt_check_clean "exit=$code want 0"
out=$("$BIN" run "$TMP/fmt.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains fmt_semantics "$out" "one { not a brace }" || bad fmt_semantics "exit=$code: $out"

# fmt idempotence sweep over the repo corpus (stdin mode, no writes)
sweep_fail=0
for f in $(find examples apps stdlib tools frameworks -name '*.ail' | sort); do
    "$BIN" fmt - < "$f" > "$TMP/once.ail" 2>/dev/null || { echo "FAIL fmt_sweep: fmt failed on $f"; sweep_fail=1; continue; }
    "$BIN" fmt - < "$TMP/once.ail" > "$TMP/twice.ail" 2>/dev/null
    cmp -s "$TMP/once.ail" "$TMP/twice.ail" || { echo "FAIL fmt_sweep: not idempotent on $f"; sweep_fail=1; }
done
[ "$sweep_fail" -eq 0 ] && ok fmt_idempotent_sweep || fail=1

# formatted hello-world still checks and runs identically
"$BIN" fmt - < examples/01_hello_world/main.ail > "$TMP/hello.ail"
out=$("$BIN" run "$TMP/hello.ail" 2>&1); code=$?
[ "$code" -eq 0 ] && contains fmt_hello_run "$out" "Hello, AIL!" || bad fmt_hello_run "exit=$code: $out"

# --- ailc-rs lint ---
out=$("$BIN" lint tests-rs/fixtures/linty.ail 2>&1); code=$?
[ "$code" -eq 0 ] && ok lint_exit_zero || bad lint_exit_zero "exit=$code: $out"
contains lint_w0001 "$out" "warning W0001: Function 'BadFunction' should use snake_case"
contains lint_w0002 "$out" "warning W0002: Struct 'bad_name' should use PascalCase"
contains lint_w0003 "$out" "warning W0003: Variable 'never_mutated' is declared \`mut\` but never mutated"
contains lint_w0004 "$out" "warning W0004: Unused variable 'unused_value' in function 'BadFunction'"
out=$("$BIN" lint tests-rs/fixtures/linty.ail --json 2>&1)
contains lint_json "$out" '"ok":false,"warnings":[{"c":"W0002"'
"$BIN" lint tests-rs/fixtures/linty.ail --deny-warnings >/dev/null 2>&1; code=$?
[ "$code" -eq 1 ] && ok lint_deny_warnings || bad lint_deny_warnings "exit=$code want 1"
out=$("$BIN" lint tests-rs/fixtures/passing.ail 2>&1); code=$?
[ "$code" -eq 0 ] && contains lint_clean "$out" "0 warnings" || bad lint_clean "exit=$code: $out"

# --- @derive (v2 Phase 2 slice 2) ---
out=$("$BIN" run tests-rs/fixtures/derive.ail 2>&1); code=$?
[ "$code" -eq 0 ] && ok derive_run_exit || bad derive_run_exit "exit=$code: $out"
contains derive_debug "$out" "Profile { name: ada, scores: [len=2], age: 36 }"
contains derive_schema "$out" '{"struct":"Profile","fields":"name,scores,age"}'
out=$("$BIN" run examples/05_generic_library/main.ail 2>&1); code=$?
[ "$code" -eq 0 ] && ok derive_example_exit || bad derive_example_exit "exit=$code: $out"
contains derive_example_debug "$out" "Vec2 { x: 3.000000, y: 4.000000 }"
contains derive_example_schema "$out" '{"struct":"Vec2","fields":"x,y"}'
contains derive_example_dot "$out" "25.000000"

# --- ailc-rs bench (@bench runner + --check timing) ---
out=$("$BIN" bench tests-rs/fixtures/bench.ail 2000 2>&1); code=$?
[ "$code" -eq 0 ] && ok bench_exit || bad bench_exit "exit=$code: $out"
contains bench_sum_line "$out" "bench bench_sum:"
contains bench_ns_per_iter "$out" "ns/iter (2000 iters, 200 warmup)"
out=$("$BIN" bench tests-rs/fixtures/bench.ail 2000 --json 2>&1); code=$?
[ "$code" -eq 0 ] && ok bench_json_exit || bad bench_json_exit "exit=$code: $out"
contains bench_json_ok "$out" '"ok":true,"benches":[{"file":"tests-rs/fixtures/bench.ail","name":"bench_sum","iters":2000,"warmup":200,"ns_per_iter":'
contains bench_json_second "$out" '"name":"bench_string","iters":2000,"warmup":200'
out=$("$BIN" bench examples/01_hello_world/main.ail 2>&1); code=$?
[ "$code" -eq 0 ] && contains bench_none "$out" "No @bench functions found." || bad bench_none "exit=$code: $out"
out=$("$BIN" bench --check examples/01_hello_world/main.ail 5 2>&1); code=$?
[ "$code" -eq 0 ] && ok bench_check_exit || bad bench_check_exit "exit=$code: $out"
contains bench_check_json "$out" '"mode":"check","iters":5'
contains bench_check_median "$out" '"median_ms":'

# --- widened auto-fix classes: broken -> fix -> check ok -> idempotent ---
for fx in fix_move fix_return fix_match fix_field fix_typo fix_field_typo fix_import; do
    cp "tests-rs/fixtures/$fx.ail" "$TMP/$fx.ail"
    "$BIN" check --compact-json "$TMP/$fx.ail" >/dev/null 2>&1; code=$?
    [ "$code" -eq 1 ] && ok "${fx}_broken" || bad "${fx}_broken" "check exit=$code want 1"
    out=$("$BIN" fix "$TMP/$fx.ail" --all --json 2>&1); code=$?
    [ "$code" -eq 0 ] && contains "${fx}_fix_ok" "$out" '"ok":true' || bad "${fx}_fix_ok" "exit=$code: $out"
    contains "${fx}_fix_changed" "$out" '"changed":true'
    "$BIN" check --compact-json "$TMP/$fx.ail" >/dev/null 2>&1; code=$?
    [ "$code" -eq 0 ] && ok "${fx}_check_fixed" || bad "${fx}_check_fixed" "check exit=$code want 0"
    out=$("$BIN" fix "$TMP/$fx.ail" --all --json 2>&1); code=$?
    [ "$code" -eq 0 ] && contains "${fx}_idempotent" "$out" '"fixes_applied":[],"changed":false' || bad "${fx}_idempotent" "exit=$code: $out"
done
# fix classes report their action names
cp tests-rs/fixtures/fix_move.ail "$TMP/fix_move2.ail"
out=$("$BIN" fix "$TMP/fix_move2.ail" --all --json 2>&1)
contains fix_move_action "$out" 'Inserted `.clone()` on move of `a`'
cp tests-rs/fixtures/fix_import.ail "$TMP/fix_import2.ail"
out=$("$BIN" fix "$TMP/fix_import2.ail" --all --json 2>&1)
contains fix_import_action "$out" 'Added missing import `use std::math;`'
# CRLF + comments preserved by widened fixes
printf '// keep me\r\nfn main() -> i64 {\r\n    let a = string_new("x"); // move site\r\n    let b = a;\r\n    println(a.as_str());\r\n    println(b.as_str());\r\n    return 0;\r\n}\r\n' > "$TMP/fix_crlf.ail"
out=$("$BIN" fix "$TMP/fix_crlf.ail" --all --json 2>&1); code=$?
[ "$code" -eq 0 ] && contains fix_crlf_ok "$out" '"ok":true' || bad fix_crlf_ok "exit=$code: $out"
if grep -qU "$(printf '\r')" "$TMP/fix_crlf.ail" && grep -q '// keep me' "$TMP/fix_crlf.ail" && grep -q '// move site' "$TMP/fix_crlf.ail"; then
    ok fix_crlf_preserved
else
    bad fix_crlf_preserved "CRLF or comments lost"
fi

if [ "$fail" -ne 0 ]; then echo "TOOLCHAIN TESTS FAILED"; exit 1; fi
echo "ALL TOOLCHAIN TESTS PASSED"
