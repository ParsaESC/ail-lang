#!/bin/sh
# Toolchain regression tests (v2 Phase 2): native `ailc-rs test`
# (@test/@prop runner), `fmt`, `lint`, `@derive`, `@bench`, auto-fix, and
# agent-core commands (`explain`/`index`/`context`/`query`/`refactor`/
# `verify`/`repl` + MCP tools).
# Usage: sh tests-rs/check_toolchain.sh   (builds ailc-rs first)
set -u
cd "$(dirname "$0")/.." || exit 1
export PATH="$HOME/.cargo/bin:$PATH"

sh ailc-rs/build.sh >/dev/null || { echo "FAIL: build"; exit 1; }
BIN=ailc-rs/target/ailc-rs
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
fail=0

# Portable timeout: GNU timeout is absent on macOS (gtimeout via coreutils).
if command -v timeout >/dev/null 2>&1; then
    TIMEOUT_CMD="timeout 60"
elif command -v gtimeout >/dev/null 2>&1; then
    TIMEOUT_CMD="gtimeout 60"
else
    TIMEOUT_CMD=""
fi
# ASan leak detection is unsupported on macOS; asking for it aborts.
case "$(uname -s)" in
    Darwin) ASAN_OPTS="detect_leaks=0:halt_on_error=1"; SHARED_EXT=dylib ;;
    *) ASAN_OPTS="detect_leaks=1:halt_on_error=1"; SHARED_EXT=so ;;
esac
# C compiler for ASan checks: honor AIL_CC, else cc (clang on macOS).
CC_BIN=${AIL_CC:-}
[ -n "$CC_BIN" ] || CC_BIN=$(command -v cc || command -v gcc || true)

ok() { echo "ok   $1"; }
bad() {
    echo "FAIL $1: $2"; fail=1
    # Surface failures as check annotations so they are readable via API.
    if [ -n "${GITHUB_ACTIONS:-}" ]; then
        _msg=$(printf '%s' "$2" | tr '\n' ' ' | cut -c1-400)
        echo "::error title=toolchain::$1: $_msg"
    fi
}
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
if grep -q "$(printf '\r$')" "$TMP/fix_crlf.ail" && grep -q '// keep me' "$TMP/fix_crlf.ail" && grep -q '// move site' "$TMP/fix_crlf.ail"; then
    ok fix_crlf_preserved
else
    bad fix_crlf_preserved "CRLF or comments lost"
fi

# --- agent-core commands (v2 Phase 2 slice 3) ---
# explain: known, extended (W0601), unknown with suggestion
out=$("$BIN" explain E0401 2>&1); code=$?
[ "$code" -eq 0 ] && contains explain_known "$out" "[E0401] Use of Moved Value" || bad explain_known "exit=$code: $out"
contains explain_fix "$out" "Fix: Clone at the move site"
out=$("$BIN" explain W0601 --json 2>&1); code=$?
[ "$code" -eq 0 ] && contains explain_w0601 "$out" '"code":"W0601","title":"spawn Threading (retired warning)"' || bad explain_w0601 "exit=$code: $out"
out=$("$BIN" explain W0003 --json 2>&1)
contains explain_lint_code "$out" '"code":"W0003"'
out=$("$BIN" explain E0409 --json 2>&1); code=$?
[ "$code" -eq 1 ] && contains explain_unknown "$out" '"ok":false,"code":"E0409"' || bad explain_unknown "exit=$code: $out"
contains explain_suggestion "$out" '"suggestion":"E0401"'
out=$("$BIN" explain ZZZZ 2>&1); code=$?
[ "$code" -eq 1 ] && contains explain_unknown_human "$out" "Unknown error code 'ZZZZ'" || bad explain_unknown_human "exit=$code: $out"

# explain: every catalogued code resolves with title/explanation/examples/fix
for _c in E0001 E0002 E0101 E0201 E0202 E0203 E0204 E0205 E0301 E0302 \
          E0401 E0402 E0403 E0501 E0601 E0603 E0701 \
          W0001 W0002 W0003 W0004 W0403 W0601 W0602; do
    out=$("$BIN" explain "$_c" --json 2>&1); code=$?
    if [ "$code" -eq 0 ]; then
        case "$out" in
            *'"ok":true'*'"title":"'*'"explanation":"'*'"failing":"'*'"passing":"'*'"fix":"'*)
                case "$out" in
                    *'"fix":""'*|*'"title":""'*|*'"explanation":""'*)
                        bad "explain_catalog_$_c" "empty field: $out" ;;
                    *) ok "explain_catalog_$_c" ;;
                esac ;;
            *) bad "explain_catalog_$_c" "missing field: $out" ;;
        esac
    else
        bad "explain_catalog_$_c" "exit=$code: $out"
    fi
done

# unknown @derive is E0101 (not generic E0002) with a derive-specific fix hint
printf '@derive(Frobnicate)\nstruct P { x: i64 }\nfn main() -> i64 { return 0; }\n' > "$TMP/derive_unknown.ail"
out=$("$BIN" check --compact-json "$TMP/derive_unknown.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains derive_unknown_code "$out" '"c":"E0101"' || bad derive_unknown_code "exit=$code: $out"
contains derive_unknown_fix "$out" 'use only @derive(Debug, Clone, Eq, Serialize)'

# index: multi-file project, call edge, HIR graph
out=$("$BIN" index tests-rs/fixtures/agentproj --json 2>&1); code=$?
[ "$code" -eq 0 ] && ok index_exit || bad index_exit "exit=$code: $out"
contains index_modules "$out" '"f":"main.ail","imp":["util"]'
contains index_symbol "$out" '"k":"fn","n":"helper","f":"util.ail","l":5,"pub":true,"sig":"fn helper(x:i64)->i64"'
contains index_call_edge "$out" '"util.ail::helper_plus":["helper"]'
contains index_main_edge "$out" '"main.ail::main":["helper_plus","println"]'
contains index_hir "$out" '"hir":{"entry":"tests-rs/fixtures/agentproj/main.ail"'
out=$("$BIN" index tests-rs/fixtures/agentproj 2>&1); code=$?
[ "$code" -eq 0 ] && contains index_human "$out" "2 module(s), 4 symbol(s), 3 call edge(s)" || bad index_human "exit=$code: $out"

# query: exact symbol with callers, missing symbol
out=$("$BIN" query helper tests-rs/fixtures/agentproj --json 2>&1); code=$?
[ "$code" -eq 0 ] && contains query_found "$out" '"ok":true,"sym":"helper","kind":"fn","def":"util.ail:5"' || bad query_found "exit=$code: $out"
contains query_callers "$out" '"callers":["util.ail::helper_plus"]'
out=$("$BIN" query nosuch_symbol tests-rs/fixtures/agentproj --json 2>&1); code=$?
[ "$code" -eq 1 ] && contains query_missing "$out" '"ok":false,"sym":"nosuch_symbol","err":"not_found"' || bad query_missing "exit=$code: $out"

# context: deterministic (stdout == --out file == second run)
"$BIN" context tests-rs/fixtures/agentproj > "$TMP/ctx_stdout.md" 2>&1; code=$?
[ "$code" -eq 0 ] && ok context_exit || bad context_exit "exit=$code"
"$BIN" context tests-rs/fixtures/agentproj --out "$TMP/ctx_a.md" >/dev/null 2>&1
"$BIN" context tests-rs/fixtures/agentproj --out "$TMP/ctx_b.md" >/dev/null 2>&1
if cmp -s "$TMP/ctx_stdout.md" "$TMP/ctx_a.md" && cmp -s "$TMP/ctx_a.md" "$TMP/ctx_b.md"; then
    ok context_deterministic
else
    bad context_deterministic "context output differs between runs"
fi
contains context_entry "$(cat "$TMP/ctx_a.md")" '## Entry Points'
contains context_api "$(cat "$TMP/ctx_a.md")" '`fn helper(x:i64)->i64` (`util.ail:5`)'
contains context_spec_pointer "$(cat "$TMP/ctx_a.md")" 'AIL_SPEC_MINI.md'

# refactor rename: scope-aware (shadow/field/string/comment untouched)
cp tests-rs/fixtures/rename.ail "$TMP/rename.ail"
out=$("$BIN" refactor rename "$TMP/rename.ail" helper assist --json 2>&1); code=$?
[ "$code" -eq 0 ] && contains rename_ok "$out" '"ok":true,"action":"rename"' || bad rename_ok "exit=$code: $out"
contains rename_edits "$out" '"edits":[{"l":2,"col":8},{"l":18,"col":13},{"l":19,"col":22}]'
renamed=$(cat "$TMP/rename.ail")
contains rename_decl "$renamed" "pub fn assist(x: i64)"
contains rename_shadow_untouched "$renamed" "let helper = 41;"
contains rename_field_untouched "$renamed" "Box { helper: 7 }"
contains rename_string_untouched "$renamed" '"helper in a string stays"'
contains rename_comment_untouched "$renamed" "// helper mentioned in a comment stays"
contains rename_fstring "$renamed" 'f"value={assist(1)}"'
out=$("$BIN" run "$TMP/rename.ail" 2>&1); code=$?
[ "$code" -eq 0 ] && contains rename_runs "$out" "value=2" || bad rename_runs "exit=$code: $out"
# collision refused, file unchanged
out=$("$BIN" refactor rename "$TMP/rename.ail" assist shadowed --json 2>&1); code=$?
[ "$code" -eq 1 ] && contains rename_collision "$out" "collision: 'shadowed' is already declared" || bad rename_collision "exit=$code: $out"
contains rename_collision_unchanged "$(cat "$TMP/rename.ail")" "pub fn assist(x: i64)"
# unknown symbol + dry-run
out=$("$BIN" refactor rename "$TMP/rename.ail" nosuch other --json 2>&1); code=$?
[ "$code" -eq 1 ] && contains rename_unknown "$out" "no top-level declaration named 'nosuch'" || bad rename_unknown "exit=$code: $out"
out=$("$BIN" refactor rename "$TMP/rename.ail" assist helper --dry-run --json 2>&1); code=$?
[ "$code" -eq 0 ] && contains rename_dry_run "$out" '"dry_run":true' || bad rename_dry_run "exit=$code: $out"
contains rename_dry_run_unchanged "$(cat "$TMP/rename.ail")" "pub fn assist(x: i64)"

# verify: pass gate, lint-stage failure, fmt-stage failure, check-stage failure
out=$("$BIN" verify tests-rs/fixtures/agentproj --json 2>&1); code=$?
[ "$code" -eq 0 ] && contains verify_pass "$out" '"ok":true,"files_checked":2,"issue_count":0' || bad verify_pass "exit=$code: $out"
contains verify_stages "$out" '"stages":{"fmt":{"ok":true,"issues":[]},"lint":{"ok":true,"issues":[]},"check":{"ok":true,"issues":[]}}'
out=$("$BIN" verify tests-rs/fixtures/linty.ail --json 2>&1); code=$?
[ "$code" -eq 1 ] && contains verify_lint_stage "$out" '"lint":{"ok":false' || bad verify_lint_stage "exit=$code: $out"
contains verify_lint_code "$out" '"c":"W0001"'
cp tests-rs/fixtures/unformatted.ail "$TMP/verify_fmt.ail"
out=$("$BIN" verify "$TMP/verify_fmt.ail" --json 2>&1); code=$?
[ "$code" -eq 1 ] && contains verify_fmt_stage "$out" '"fmt":{"ok":false' || bad verify_fmt_stage "exit=$code: $out"
printf 'fn main() -> i64 {\n    return missing_fn();\n}\n' > "$TMP/verify_check.ail"
out=$("$BIN" verify "$TMP/verify_check.ail" --json 2>&1); code=$?
[ "$code" -eq 1 ] && contains verify_check_stage "$out" '"check":{"ok":false' || bad verify_check_stage "exit=$code: $out"
contains verify_check_code "$out" '"c":"E0202"'
out=$("$BIN" verify tests-rs/fixtures/agentproj 2>&1); code=$?
[ "$code" -eq 0 ] && contains verify_human "$out" "verify: PASS (2 files, 0 issue(s))" || bad verify_human "exit=$code: $out"

# repl: scripted stdin, let persists, fn decl persists, :help/:quit
out=$(printf 'let x = 40;\nx + 2\nfn double(v: i64) -> i64 { return v * 2; }\ndouble(x)\n:help\n:quit\n' | "$BIN" repl 2>&1); code=$?
[ "$code" -eq 0 ] && ok repl_exit || bad repl_exit "exit=$code: $out"
contains repl_expr "$out" "42"
contains repl_fn_decl "$out" "80"
contains repl_help "$out" ":reset clears state"
out=$(printf 'let y = 1;\n:reset\ny\n:quit\n' | "$BIN" repl 2>&1); code=$?
[ "$code" -eq 0 ] && contains repl_reset "$out" "Session reset." || bad repl_reset "exit=$code: $out"
contains repl_reset_error "$out" "error: E0202"

# MCP: tools/list has new tools; ail_explain/index/verify/context call ok
printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ail_explain","arguments":{"code":"E0204"}}}' \
    '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ail_index","arguments":{"path":"tests-rs/fixtures/agentproj"}}}' \
    '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"ail_verify","arguments":{"path":"tests-rs/fixtures/agentproj"}}}' \
    '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"ail_context","arguments":{"path":"tests-rs/fixtures/agentproj"}}}' \
    | "$BIN" mcp > "$TMP/mcp_out.jsonl" 2>"$TMP/mcp_err.txt"; code=$?
[ "$code" -eq 0 ] && ok mcp_exit || bad mcp_exit "exit=$code: $(cat "$TMP/mcp_err.txt")"
mcp_out=$(cat "$TMP/mcp_out.jsonl")
contains mcp_list_explain "$mcp_out" '"name":"ail_explain"'
contains mcp_list_index "$mcp_out" '"name":"ail_index"'
contains mcp_list_verify "$mcp_out" '"name":"ail_verify"'
contains mcp_list_context "$mcp_out" '"name":"ail_context"'
contains mcp_explain_result "$mcp_out" 'Non-Exhaustive Match'
contains mcp_index_result "$mcp_out" 'util.ail::helper_plus'
contains mcp_verify_result "$mcp_out" '\"ok\":true,\"files_checked\":2'
contains mcp_context_result "$mcp_out" 'AIL Agent Context'
# tools/list advertises exactly the 13 documented tools
for _tool in ail_check ail_fix ail_hir ail_map ail_query ail_emit_c ail_build \
             ail_run ail_explain ail_index ail_verify ail_context ail_spec_mini; do
    contains "mcp_list_$_tool" "$mcp_out" "\"name\":\"$_tool\""
done

# MCP path sandbox: caller-supplied paths are confined to the workspace
# root (server cwd, or AIL_MCP_WORKSPACE_ROOT). ../ traversal, absolute
# paths outside the root, and symlinks escaping it must be rejected;
# ail_run must kill a runaway program at its timeout.
MCP_WS="$TMP/mcp_ws"; MCP_OUT="$TMP/mcp_outside"
mkdir -p "$MCP_WS/sub" "$MCP_OUT"
printf 'fn main() { println(1); }\n' > "$MCP_WS/main.ail"
printf 'fn main() { println(2); }\n' > "$MCP_OUT/secret.ail"
ABS_BIN="$(pwd)/$BIN"
ln -s "$MCP_OUT/secret.ail" "$MCP_WS/link.ail" 2>/dev/null
ln -s "$MCP_OUT" "$MCP_WS/linkdir" 2>/dev/null
mcp_sandbox_out=$(cd "$MCP_WS" && printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ail_check","arguments":{"path":"main.ail"}}}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ail_check","arguments":{"path":"../mcp_outside/secret.ail"}}}' \
    "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"ail_check\",\"arguments\":{\"path\":\"$MCP_OUT/secret.ail\"}}}" \
    '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"ail_check","arguments":{"path":"link.ail"}}}' \
    '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"ail_check","arguments":{"path":"linkdir/secret.ail"}}}' \
    '{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"ail_build","arguments":{"path":"main.ail","output":"../evil_bin"}}}' \
    '{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"ail_fix","arguments":{"path":"../mcp_outside/secret.ail"}}}' \
    '{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"ail_index","arguments":{"path":".."}}}' \
    "{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"tools/call\",\"params\":{\"name\":\"ail_check\",\"arguments\":{\"source\":\"fn main() { println(1); }\",\"include_dirs\":[\"$MCP_OUT\"]}}}" \
    '{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"ail_verify","arguments":{"path":"../mcp_outside"}}}' \
    | "$ABS_BIN" mcp 2>/dev/null)
contains mcp_sandbox_inside_ok "$mcp_sandbox_out" '\"ok\":true'
_mcp_escapes=$(printf '%s' "$mcp_sandbox_out" | grep -o 'escapes MCP workspace root' | wc -l | tr -d ' ')
[ "$_mcp_escapes" -ge 8 ] && ok mcp_sandbox_escapes_rejected || \
    bad mcp_sandbox_escapes_rejected "only $_mcp_escapes escape rejections in: $mcp_sandbox_out"
[ ! -e "$TMP/evil_bin" ] && ok mcp_sandbox_no_outside_binary || \
    bad mcp_sandbox_no_outside_binary "ail_build wrote outside the workspace root"
contains mcp_sandbox_fix_no_write "$(cat "$MCP_OUT/secret.ail")" 'println(2)'
# AIL_MCP_WORKSPACE_ROOT overrides cwd as the confinement root.
mcp_root_out=$(printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ail_check","arguments":{"path":"main.ail"}}}' \
    | AIL_MCP_WORKSPACE_ROOT="$MCP_WS" "$ABS_BIN" mcp 2>/dev/null)
contains mcp_sandbox_env_root "$mcp_root_out" '\"ok\":true'
# ail_run timeout: infinite loop killed at timeout_ms, clear error,
# and the server answers the next request afterwards.
_mcp_t0=$(date +%s)
mcp_timeout_out=$(cd "$MCP_WS" && printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ail_run","arguments":{"source":"fn main() { let mut i = 0; while true { i = i + 1; } }","timeout_ms":300}}}' \
    '{"jsonrpc":"2.0","id":2,"method":"ping"}' \
    | "$ABS_BIN" mcp 2>/dev/null)
_mcp_elapsed=$(( $(date +%s) - _mcp_t0 ))
contains mcp_run_timeout_error "$mcp_timeout_out" 'timed out after 300 ms'
contains mcp_run_timeout_flag "$mcp_timeout_out" '\"timeout\":true'
contains mcp_run_timeout_server_alive "$mcp_timeout_out" '"id":2'
[ "$_mcp_elapsed" -lt 25 ] && ok mcp_run_timeout_prompt || \
    bad mcp_run_timeout_prompt "took ${_mcp_elapsed}s (compile + 300ms timeout expected)"
# Env-configured default timeout applies when no param is given.
mcp_env_timeout_out=$(cd "$MCP_WS" && printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ail_run","arguments":{"source":"fn main() { let mut i = 0; while true { i = i + 1; } }"}}}' \
    | AIL_MCP_RUN_TIMEOUT_MS=300 "$ABS_BIN" mcp 2>/dev/null)
contains mcp_run_env_timeout "$mcp_env_timeout_out" 'timed out after 300 ms'
# Invalid timeout values are rejected, not silently ignored.
mcp_bad_timeout_out=$(cd "$MCP_WS" && printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ail_run","arguments":{"source":"fn main() { println(1); }","timeout_ms":0}}}' \
    | "$ABS_BIN" mcp 2>/dev/null)
contains mcp_run_bad_timeout "$mcp_bad_timeout_out" 'timeout_ms'
# Invalid compile-timeout / output-cap values are rejected too.
mcp_bad_limits_out=$(cd "$MCP_WS" && printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ail_run","arguments":{"source":"fn main() { println(1); }","compile_timeout_ms":0}}}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ail_run","arguments":{"source":"fn main() { println(1); }","max_output_bytes":10}}}' \
    '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ail_build","arguments":{"source":"fn main() { println(1); }","compile_timeout_ms":999999999}}}' \
    | "$ABS_BIN" mcp 2>/dev/null)
contains mcp_bad_compile_timeout "$mcp_bad_limits_out" 'compile_timeout_ms'
contains mcp_bad_output_cap "$mcp_bad_limits_out" 'max_output_bytes'
# Output cap: a chatty program is truncated per stream (flag + total
# byte count reported), the response stays bounded, exit code survives.
mcp_cap_out=$(cd "$MCP_WS" && printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ail_run","arguments":{"source":"fn main() { let mut i = 0; while i < 20000 { println(123456789); i = i + 1; } }","max_output_bytes":1024}}}' \
    | "$ABS_BIN" mcp 2>/dev/null)
contains mcp_output_cap_flag "$mcp_cap_out" '\"stdout_truncated\":true'
contains mcp_output_cap_bytes "$mcp_cap_out" '\"stdout_bytes\":200000'
contains mcp_output_cap_exit "$mcp_cap_out" '\"exit_code\":0'
_mcp_cap_len=$(printf '%s' "$mcp_cap_out" | wc -c | tr -d ' ')
[ "$_mcp_cap_len" -lt 20000 ] && ok mcp_output_cap_bounded || \
    bad mcp_output_cap_bounded "response was $_mcp_cap_len bytes"
# Env-configured output cap applies when no param is given.
mcp_env_cap_out=$(cd "$MCP_WS" && printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ail_run","arguments":{"source":"fn main() { let mut i = 0; while i < 20000 { println(123456789); i = i + 1; } }"}}}' \
    | AIL_MCP_MAX_OUTPUT_BYTES=1024 "$ABS_BIN" mcp 2>/dev/null)
contains mcp_env_output_cap "$mcp_env_cap_out" '\"stdout_truncated\":true'
# Process-group kill (Unix): a grandchild spawned by the program must
# not outlive the ail_run timeout. The grandchild would touch a marker
# after 2 s; the parent loops forever and is killed at 300 ms.
case "$(uname -s 2>/dev/null)" in
Linux|Darwin|*BSD)
    printf '@proc fn main() { proc_run("sh -c %ssleep 2; touch grandchild_marker%s &"); let mut i = 0; while true { i = i + 1; } }\n' "'" "'" > "$MCP_WS/spawn.ail"
    rm -f "$MCP_WS/grandchild_marker"
    mcp_group_out=$(cd "$MCP_WS" && printf '%s\n' \
        '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ail_run","arguments":{"path":"spawn.ail","timeout_ms":300}}}' \
        | "$ABS_BIN" mcp 2>/dev/null)
    contains mcp_group_timeout "$mcp_group_out" 'timed out after 300 ms'
    sleep 3
    [ ! -e "$MCP_WS/grandchild_marker" ] && ok mcp_group_grandchild_killed || \
        bad mcp_group_grandchild_killed "grandchild survived the timeout and touched its marker"
    # Compile timeout: a fake compiler that hangs (and spawns a
    # grandchild) is killed as a process tree at compile_timeout_ms.
    printf '#!/bin/sh\nsh -c %ssleep 2; touch %s/cc_grandchild_marker%s &\nsleep 30\n' "'" "$MCP_WS" "'" > "$TMP/fake_cc.sh"
    chmod +x "$TMP/fake_cc.sh"
    rm -f "$MCP_WS/cc_grandchild_marker"
    _mcp_t0=$(date +%s)
    mcp_cc_timeout_out=$(cd "$MCP_WS" && printf '%s\n' \
        '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ail_run","arguments":{"source":"fn main() { println(1); }","compile_timeout_ms":300}}}' \
        '{"jsonrpc":"2.0","id":2,"method":"ping"}' \
        | AIL_CC="$TMP/fake_cc.sh" "$ABS_BIN" mcp 2>/dev/null)
    _mcp_elapsed=$(( $(date +%s) - _mcp_t0 ))
    contains mcp_compile_timeout_error "$mcp_cc_timeout_out" 'C compile timed out after 300 ms'
    contains mcp_compile_timeout_server_alive "$mcp_cc_timeout_out" '"id":2'
    [ "$_mcp_elapsed" -lt 25 ] && ok mcp_compile_timeout_prompt || \
        bad mcp_compile_timeout_prompt "took ${_mcp_elapsed}s (300ms compile timeout expected)"
    sleep 3
    [ ! -e "$MCP_WS/cc_grandchild_marker" ] && ok mcp_compile_group_killed || \
        bad mcp_compile_group_killed "compiler grandchild survived the compile timeout"
    ;;
esac

# --- undefined variables are E0202 (v2 Phase 2 slice 4) ---
printf 'fn main() -> i64 {\n    println(y);\n    return 0;\n}\n' > "$TMP/undef_expr.ail"
out=$("$BIN" check --compact-json "$TMP/undef_expr.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains undef_expr "$out" '"c":"E0202"' || bad undef_expr "exit=$code: $out"
contains undef_expr_msg "$out" 'undefined variable y'
printf 'fn main() -> i64 {\n    println(f"value={missing}");\n    return 0;\n}\n' > "$TMP/undef_fstring.ail"
out=$("$BIN" check --compact-json "$TMP/undef_fstring.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains undef_fstring "$out" 'undefined variable missing' || bad undef_fstring "exit=$code: $out"
printf 'fn f() -> i64 {\n    return ghost;\n}\nfn main() -> i64 { return f(); }\n' > "$TMP/undef_return.ail"
out=$("$BIN" check --compact-json "$TMP/undef_return.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains undef_return "$out" 'undefined variable ghost' || bad undef_return "exit=$code: $out"
printf 'fn main() -> i64 {\n    undeclared = 5;\n    return 0;\n}\n' > "$TMP/undef_assign.ail"
out=$("$BIN" check --compact-json "$TMP/undef_assign.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains undef_assign "$out" 'undefined variable undeclared' || bad undef_assign "exit=$code: $out"
printf 'fn main() -> i64 {\n    let x = 1;\n    if true {\n        println(scoped_out);\n    }\n    return x;\n}\n' > "$TMP/undef_scope.ail"
out=$("$BIN" check --compact-json "$TMP/undef_scope.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains undef_scope "$out" 'undefined variable scoped_out' || bad undef_scope "exit=$code: $out"
# shadowed/redefined, match binding, closure, for-var, shorthand: all ok
out=$("$BIN" check --compact-json tests-rs/fixtures/scope_ok.ail 2>&1); code=$?
[ "$code" -eq 0 ] && contains scope_ok_check "$out" '"ok":true' || bad scope_ok_check "exit=$code: $out"
out=$("$BIN" run tests-rs/fixtures/scope_ok.ail 2>&1); code=$?
[ "$code" -eq 0 ] && contains scope_ok_run "$out" "total=7 acc=24 r=24 px=2" || bad scope_ok_run "exit=$code: $out"

# --- native fuzz generator (v2 Phase 2 slice 4) ---
"$BIN" fuzz-gen --seed 4180 --count 3000 > "$TMP/fuzz_a.bin" 2>/dev/null; code=$?
[ "$code" -eq 0 ] && ok fuzz_gen_exit || bad fuzz_gen_exit "exit=$code"
"$BIN" fuzz-gen --seed 4180 --count 3000 > "$TMP/fuzz_b.bin" 2>/dev/null
cmp -s "$TMP/fuzz_a.bin" "$TMP/fuzz_b.bin" && ok fuzz_gen_deterministic || bad fuzz_gen_deterministic "same seed, different corpus"
"$BIN" fuzz-gen --seed 4181 --count 3000 > "$TMP/fuzz_c.bin" 2>/dev/null
cmp -s "$TMP/fuzz_a.bin" "$TMP/fuzz_c.bin" && bad fuzz_gen_seed_differs "different seed, same corpus" || ok fuzz_gen_seed_differs
out=$("$BIN" fuzz-batch < "$TMP/fuzz_a.bin" 2>&1); code=$?
[ "$code" -eq 0 ] && contains fuzz_batch_ok "$out" '"ok":true,"cases":3000' || bad fuzz_batch_ok "exit=$code: $out"

# --- examples run sweep: check-pass must imply run-pass ---
# Regression net for the arena_alloc class of bug (check ok, C compile
# failed on implicit decl / scalar indexing). Every examples/*/main.ail
# either runs here or is listed in the skip table with a reason.
#   SKIP 03_async_web_server: blocking HTTP server (network); build-only below
#   SKIP 11_onnx_interop: no main.ail (library-style interop source)
#   07/08/10 moved to archive/retired-examples/ in slice 6 (Python deletion)
#   09_c_libc_interop runs below via --link-c helper.c (slice 6)
run_example() {
    ex_name=$1; shift
    out=$($TIMEOUT_CMD "$BIN" run "examples/$ex_name/main.ail" "$@" </dev/null 2>&1); code=$?
    [ "$code" -eq 0 ] && ok "example_run_$ex_name" || bad "example_run_$ex_name" "exit=$code: $out"
    ex_out=$out
}
run_example 01_hello_world
run_example 02_cli_tool README.md
contains example_02_output "$ex_out" "lines:"
run_example 04_systems_program
contains example_04_arena_mutex "$ex_out" "mutex_total: 2000"
run_example 05_generic_library
run_example 06_mlp_autodiff
run_example 12_ai_v2_stack
run_example 13_windows_winui_app
run_example 14_windows_service
run_example 15_windows_kmdf_driver
run_example 16_windows_dx12_game
run_example 17_cross_platform_app
run_example 18_fullstack_web
run_example 19_ai_inference_server
run_example 20_transformer_training
run_example 21_embedded_nostd
# 03: compiles (http_serve wiring) but must not block the suite serving
out=$($TIMEOUT_CMD "$BIN" build examples/03_async_web_server/main.ail -o "$TMP/ex03" </dev/null 2>&1); code=$?
[ "$code" -eq 0 ] && ok example_build_03_async_web_server || bad example_build_03_async_web_server "exit=$code: $out"
# 09: C FFI with --link-c helper.c (native since slice 6)
out=$($TIMEOUT_CMD "$BIN" run examples/09_c_libc_interop/main.ail --link-c examples/09_c_libc_interop/helper.c </dev/null 2>&1); code=$?
[ "$code" -eq 0 ] && contains example_run_09_c_libc_interop "$out" "gcd(1071, 462) = 21" || bad example_run_09_c_libc_interop "exit=$code: $out"
# --shared / --debug build flags (slice 6)
out=$($TIMEOUT_CMD "$BIN" build examples/01_hello_world/main.ail --shared -o "$TMP/libhello.$SHARED_EXT" </dev/null 2>&1); code=$?
[ "$code" -eq 0 ] && [ -f "$TMP/libhello.$SHARED_EXT" ] && ok build_shared || bad build_shared "exit=$code: $out"
out=$($TIMEOUT_CMD "$BIN" build examples/01_hello_world/main.ail --debug -o "$TMP/hello_dbg" </dev/null 2>&1); code=$?
[ "$code" -eq 0 ] && ok build_debug || bad build_debug "exit=$code: $out"
out=$("$TMP/hello_dbg" 2>&1); code=$?
[ "$code" -eq 0 ] && contains build_debug_runs "$out" "Hello, AIL!" || bad build_debug_runs "exit=$code: $out"
# doc: Markdown from /// comments (slice 6)
out=$("$BIN" doc stdlib --title "AIL Standard Library API Reference" -o "$TMP/api.md" --json 2>&1); code=$?
[ "$code" -eq 0 ] && contains doc_json "$out" '"ok":true' || bad doc_json "exit=$code: $out"
grep -q '## Module `alloc`' "$TMP/api.md" && ok doc_module_section || bad doc_module_section "no alloc module in api.md"
grep -q 'fn align_up' "$TMP/api.md" && ok doc_fn_signature || bad doc_fn_signature "no align_up signature in api.md"
# 07 (archived): @kernel honesty error, not a silent pass
out=$("$BIN" check --compact-json archive/retired-examples/07_gpu_kernel/main.ail 2>&1); code=$?
[ "$code" -eq 1 ] && contains example_07_kernel_retired "$out" '@kernel is not yet supported' || bad example_07_kernel_retired "exit=$code: $out"


# --- Phase 3 slice 1: collection iteration ---
out=$("$BIN" run tests-rs/fixtures/iterators.ail 2>&1); code=$?
[ "$code" -eq 0 ] && ok iter_fixture_exit || bad iter_fixture_exit "exit=$code: $out"
expected='100
0:10
1:20
2:30
3:40
20
30
10=a
20=b
30=c
a
b
c
1.500000
2.500000
h
é
l
l
o
0a
1é
2ß
0é
1b
15
3
10
30
900
5
6
4'
[ "$out" = "$expected" ] && ok iter_fixture_output || bad iter_fixture_output "got: $out"
printf 'fn main() { let mut v = vec_i64_new(); v.push(1); for x in v { v.push(x); } }\n' > "$TMP/iter_mut.ail"
out=$("$BIN" check --compact-json "$TMP/iter_mut.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains iter_mutate_rejected "$out" '"c":"E0402"' || bad iter_mutate_rejected "exit=$code: $out"
printf 'fn main() { let mut v = vec_i64_new(); for (a, b) in v { println(a); } }\n' > "$TMP/iter_arity.ail"
out=$("$BIN" check --compact-json "$TMP/iter_arity.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains iter_arity_rejected "$out" 'binds 2 vars but iterator yields 1' || bad iter_arity_rejected "exit=$code: $out"
printf 'fn main() { for x in 42 { println(x); } }\n' > "$TMP/iter_noniter.ail"
out=$("$BIN" check --compact-json "$TMP/iter_noniter.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains iter_noniterable_rejected "$out" 'i64 is not iterable' || bad iter_noniterable_rejected "exit=$code: $out"
printf 'fn main() { let mut v = vec_i64_new(); v.push(1); for x in v { let s: str = x; println(s); } }\n' > "$TMP/iter_ty.ail"
out=$("$BIN" check --compact-json "$TMP/iter_ty.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains iter_item_type "$out" 'let s expected str, got i64' || bad iter_item_type "exit=$code: $out"


# --- Phase 3 slice 2: generic Vec<T> / HashMap<K,V> ---
out=$("$BIN" run tests-rs/fixtures/generics.ail 2>&1); code=$?
[ "$code" -eq 0 ] && ok generics_fixture_exit || bad generics_fixture_exit "exit=$code: $out"
expected='3
2
2
3
6
0=1
1=2
2=3
3
4
true
false
6
2
10
0
-2
10
20
30
20
40
60
2
60
fig
pear
true
5
1
1
4
true
false
2
true
false
37
-4
78
6
2
true
2
1
0
100
n42
50
true
false
2
fn
main'
[ "$out" = "$expected" ] && ok generics_fixture_output || bad generics_fixture_output "got: $out"
printf 'struct Pt { x: i64, name: String }\nfn main() { let mut v: Vec<Pt> = Vec::new(); v.push(1); }\n' > "$TMP/gen_wrong_elem.ail"
out=$("$BIN" check --compact-json "$TMP/gen_wrong_elem.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains gen_wrong_elem_rejected "$out" '"c":"E0201"' || bad gen_wrong_elem_rejected "exit=$code: $out"
printf 'struct Pt { x: i64, name: String }\nfn main() { let mut m: HashMap<str, Pt> = HashMap::new(); m.insert("a", 1); }\n' > "$TMP/gen_wrong_val.ail"
out=$("$BIN" check --compact-json "$TMP/gen_wrong_val.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains gen_wrong_val_rejected "$out" '"c":"E0201"' || bad gen_wrong_val_rejected "exit=$code: $out"
printf 'struct Pt { x: i64, name: String }\nfn main() { let mut v: Vec<Pt> = Vec::new(); for p in v { v.push(Pt { x: 1, name: string_new("a") }); } }\n' > "$TMP/gen_mut_iter.ail"
out=$("$BIN" check --compact-json "$TMP/gen_mut_iter.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains gen_mutate_iter_rejected "$out" '"c":"E0402"' || bad gen_mutate_iter_rejected "exit=$code: $out"
printf 'struct Pt { x: i64, name: String }\nfn main() { let mut v: Vec<Pt> = Vec::new(); let p = Pt { x: 1, name: string_new("a") }; v.push(p); println(p.x); }\n' > "$TMP/gen_use_after_move.ail"
out=$("$BIN" check --compact-json "$TMP/gen_use_after_move.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains gen_use_after_move_rejected "$out" '"c":"E0401"' || bad gen_use_after_move_rejected "exit=$code: $out"
printf 'fn main() { let mut v = Vec::new(); v.push(1); }\n' > "$TMP/gen_no_annot.ail"
out=$("$BIN" check --compact-json "$TMP/gen_no_annot.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains gen_no_annot_rejected "$out" 'needs a type annotation' || bad gen_no_annot_rejected "exit=$code: $out"
printf 'struct Pt { x: i64, name: String }\nfn main() { let mut v: Vec<Pt> = Vec::new(); let w = v.clone(); println(w.len()); }\n' > "$TMP/gen_nonclone.ail"
out=$("$BIN" check --compact-json "$TMP/gen_nonclone.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains gen_nonclone_rejected "$out" '"c":"E0205"' || bad gen_nonclone_rejected "exit=$code: $out"
if [ -n "$CC_BIN" ]; then
    "$BIN" emit-c tests-rs/fixtures/generics.ail -o "$TMP/generics.c" >/dev/null 2>&1
    if "$CC_BIN" -std=c11 -Wall -Wextra -Werror -Wno-unknown-pragmas -O1 -g \
        -fsanitize=address,undefined -Iruntime/include \
        "$TMP/generics.c" runtime/src/ail_runtime.c \
        -o "$TMP/generics_asan" -lm -lpthread 2>"$TMP/generics_cc.log"; then
        out=$(ASAN_OPTIONS=$ASAN_OPTS UBSAN_OPTIONS=halt_on_error=1 "$TMP/generics_asan" 2>&1); code=$?
        [ "$code" -eq 0 ] && ok generics_asan_clean || bad generics_asan_clean "exit=$code: $out"
    else
        bad generics_asan_build "$(cat "$TMP/generics_cc.log")"
    fi
fi


# Phase 3 slice 3: escaping closures (pass-registry fixture, negatives, ASan)
out=$("$BIN" run tests-rs/fixtures/closures.ail 2>&1); code=$?
expected='11
12
13
hi ail!
hi ail!!
evt
101
103
scale
20
bias
22
inc
23
8
42
200
1
once-payload
40
10
110
4
5
15
42'
[ "$code" -eq 0 ] && [ "$out" = "$expected" ] && ok closures_fixture_output || bad closures_fixture_output "exit=$code got: $out"
printf 'fn main() { let s = string_new("hi"); let r = &s; let f = |x: i64| x + r.len(); println(f(1)); }\n' > "$TMP/cl_borrowed.ail"
out=$("$BIN" check --compact-json "$TMP/cl_borrowed.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains closures_borrowed_capture_rejected "$out" '"c":"E0603"' || bad closures_borrowed_capture_rejected "exit=$code: $out"
printf 'fn main() { let s = string_new("hi"); let f = |x: i64| x + s.len(); println(s.len()); println(f(1)); }\n' > "$TMP/cl_after_capture.ail"
out=$("$BIN" check --compact-json "$TMP/cl_after_capture.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains closures_use_after_capture_rejected "$out" '"c":"E0401"' || bad closures_use_after_capture_rejected "exit=$code: $out"
printf 'fn main() { let p = string_new("p"); let take = || p; let a = take(); let b = take(); println(a); println(b); }\n' > "$TMP/cl_once_double.ail"
out=$("$BIN" check --compact-json "$TMP/cl_once_double.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains closures_once_double_rejected "$out" '"c":"E0401"' || bad closures_once_double_rejected "exit=$code: $out"
printf 'fn apply(f: fn(i64) -> i64, x: i64) -> i64 = f(x);\nfn main() { let k: i64 = 5; let f = |x: i64| x + k; println(apply(f, 1)); println(f(2)); }\n' > "$TMP/cl_handle_move.ail"
out=$("$BIN" check --compact-json "$TMP/cl_handle_move.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains closures_handle_use_after_move_rejected "$out" '"c":"E0401"' || bad closures_handle_use_after_move_rejected "exit=$code: $out"
if [ -n "$CC_BIN" ]; then
    "$BIN" emit-c tests-rs/fixtures/closures.ail -o "$TMP/closures.c" >/dev/null 2>&1
    if "$CC_BIN" -std=c11 -Wall -Wextra -Werror -Wno-unknown-pragmas -O1 -g \
        -fsanitize=address,undefined -Iruntime/include \
        "$TMP/closures.c" runtime/src/ail_runtime.c \
        -o "$TMP/closures_asan" -lm -lpthread 2>"$TMP/closures_cc.log"; then
        out=$(ASAN_OPTIONS=$ASAN_OPTS UBSAN_OPTIONS=halt_on_error=1 "$TMP/closures_asan" 2>&1); code=$?
        [ "$code" -eq 0 ] && ok closures_asan_clean || bad closures_asan_clean "exit=$code: $out"
    else
        bad closures_asan_build "$(cat "$TMP/closures_cc.log")"
    fi
fi


# Phase 3 slice 4: dyn Trait + lifetimes-lite (fixtures, negatives, ASan)
out=$("$BIN" run tests-rs/fixtures/dyn_trait.ail 2>&1); code=$?
expected='25
rect
9
27
12
1
2
6
60'
[ "$code" -eq 0 ] && [ "$out" = "$expected" ] && ok dyn_trait_fixture_output || bad dyn_trait_fixture_output "exit=$code got: $out"
out=$("$BIN" run tests-rs/fixtures/lifetimes.ail 2>&1); code=$?
expected='8
7
3'
[ "$code" -eq 0 ] && [ "$out" = "$expected" ] && ok lifetimes_fixture_output || bad lifetimes_fixture_output "exit=$code got: $out"
printf 'trait Bad { fn dup(self) -> Self; }\nstruct S { x: i64 }\nimpl Bad for S { fn dup(self) -> Self { return S { x: self.x }; } }\nfn main() { let b: dyn Bad = S { x: 1 }; println(1); }\n' > "$TMP/dyn_self_ret.ail"
out=$("$BIN" check --compact-json "$TMP/dyn_self_ret.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains dyn_self_return_rejected "$out" '"c":"E0205"' || bad dyn_self_return_rejected "exit=$code: $out"
printf 'trait Bad { fn go<T>(&self, x: T) -> i64; }\nstruct S { x: i64 }\nimpl Bad for S { fn go<T>(&self, x: T) -> i64 { return self.x; } }\nfn main() { let b: dyn Bad = S { x: 1 }; println(b.go(2)); }\n' > "$TMP/dyn_generic.ail"
out=$("$BIN" check --compact-json "$TMP/dyn_generic.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains dyn_generic_method_rejected "$out" '"c":"E0205"' || bad dyn_generic_method_rejected "exit=$code: $out"
printf 'fn dangling() -> &i64 { let x = 5; return &x; }\nfn main() { println(*dangling()); }\n' > "$TMP/lt_dangling.ail"
out=$("$BIN" check --compact-json "$TMP/lt_dangling.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains lifetime_dangling_rejected "$out" '"c":"E0402"' || bad lifetime_dangling_rejected "exit=$code: $out"
printf "fn bad<'a>(a: &'a i64, b: &i64) -> &'a i64 { return b; }\nfn main() { let x = 1; println(*bad(&x, &x)); }\n" > "$TMP/lt_untied.ail"
out=$("$BIN" check --compact-json "$TMP/lt_untied.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains lifetime_untied_rejected "$out" '"c":"E0402"' || bad lifetime_untied_rejected "exit=$code: $out"
if [ -n "$CC_BIN" ]; then
    "$BIN" emit-c tests-rs/fixtures/dyn_trait.ail -o "$TMP/dyn_trait.c" >/dev/null 2>&1
    if "$CC_BIN" -std=c11 -Wall -Wextra -Werror -Wno-unknown-pragmas -O1 -g \
        -fsanitize=address,undefined -Iruntime/include \
        "$TMP/dyn_trait.c" runtime/src/ail_runtime.c \
        -o "$TMP/dyn_trait_asan" -lm -lpthread 2>"$TMP/dyn_trait_cc.log"; then
        out=$(ASAN_OPTIONS=$ASAN_OPTS UBSAN_OPTIONS=halt_on_error=1 "$TMP/dyn_trait_asan" 2>&1); code=$?
        [ "$code" -eq 0 ] && ok dyn_trait_asan_clean || bad dyn_trait_asan_clean "exit=$code: $out"
    else
        bad dyn_trait_asan_build "$(cat "$TMP/dyn_trait_cc.log")"
    fi
fi


# Phase 3 slice 5: effects/capabilities + LSP completion + MCP HTTP
out=$("$BIN" run tests-rs/fixtures/effects.ail 2>&1); code=$?
expected='hello effects
0
13
13
42
2'
[ "$code" -eq 0 ] && [ "$out" = "$expected" ] && ok effects_fixture_output || bad effects_fixture_output "exit=$code got: $out"
printf 'fn load(p: str) -> String { return fs_read_to_string(p); }\nfn main() { println(load("x").len()); }\n' > "$TMP/eff_pure_fs.ail"
out=$("$BIN" check --compact-json "$TMP/eff_pure_fs.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains effects_pure_fs_rejected "$out" '"c":"E0701"' || bad effects_pure_fs_rejected "exit=$code: $out"
contains effects_fix_names_annotation "$out" 'add @fs to fn load'
printf '@fs fn load(p: str) -> String { return fs_read_to_string(p); }\nfn main() { println(load("x").len()); }\n' > "$TMP/eff_main_grant.ail"
out=$("$BIN" check --compact-json "$TMP/eff_main_grant.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains effects_undeclared_main_rejected "$out" 'add @fs to fn main' || bad effects_undeclared_main_rejected "exit=$code: $out"
printf 'fn sneaky() -> i64 { let f = || fs_exists("x"); return 1; }\nfn main() { println(sneaky()); }\n' > "$TMP/eff_closure.ail"
out=$("$BIN" check --compact-json "$TMP/eff_closure.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains effects_closure_rejected "$out" '"c":"E0701"' || bad effects_closure_rejected "exit=$code: $out"
printf 'extern "C" fn puts(s: str) -> i32;\nfn main() { puts("x"); }\n' > "$TMP/eff_extern.ail"
out=$("$BIN" check --compact-json "$TMP/eff_extern.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains effects_extern_unsafe_rejected "$out" 'add @unsafe to fn main' || bad effects_extern_unsafe_rejected "exit=$code: $out"
printf '@fs @net fn both() -> i64 { return 1; }\n@fs fn caller() -> i64 { return both(); }\n@fs @net fn main() { println(caller()); }\n' > "$TMP/eff_superset.ail"
out=$("$BIN" check --compact-json "$TMP/eff_superset.ail" 2>&1); code=$?
[ "$code" -eq 1 ] && contains effects_superset_required "$out" 'add @net to fn caller' || bad effects_superset_required "exit=$code: $out"
out=$("$BIN" index --json tests-rs/fixtures/effects.ail 2>&1)
contains effects_index_surfaces "$out" '"eff":["fs","env"]'
out=$("$BIN" explain E0701 2>&1)
contains effects_explain_catalog "$out" 'Missing Capability Effect'

# LSP: initialize (change:2 + completion), didOpen, completion, incremental
# didChange, references, rename, semantic tokens, shutdown/exit.
lsp_send() {
    _body="$1"
    printf 'Content-Length: %s\r\n\r\n%s' "$(printf '%s' "$_body" | wc -c | tr -d ' ')" "$_body"
}
{
    lsp_send '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}'
    lsp_send '{"jsonrpc":"2.0","method":"initialized","params":{}}'
    lsp_send '{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///tmp/lsp_test.ail","languageId":"ail","version":1,"text":"fn helper_plus(x: i64) -> i64 { return x + 1; }\nfn main() { println(helper_plus(1)); }\n"}}}'
    lsp_send '{"jsonrpc":"2.0","id":2,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///tmp/lsp_test.ail"},"position":{"line":1,"character":26}}}'
    lsp_send '{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///tmp/lsp_test.ail","version":2},"contentChanges":[{"range":{"start":{"line":1,"character":32},"end":{"line":1,"character":33}},"text":"41"}]}}'
    lsp_send '{"jsonrpc":"2.0","id":3,"method":"textDocument/references","params":{"textDocument":{"uri":"file:///tmp/lsp_test.ail"},"position":{"line":1,"character":24},"context":{"includeDeclaration":true}}}'
    lsp_send '{"jsonrpc":"2.0","id":4,"method":"textDocument/rename","params":{"textDocument":{"uri":"file:///tmp/lsp_test.ail"},"position":{"line":1,"character":24},"newName":"helper_inc"}}'
    lsp_send '{"jsonrpc":"2.0","id":5,"method":"textDocument/semanticTokens/full","params":{"textDocument":{"uri":"file:///tmp/lsp_test.ail"}}}'
    lsp_send '{"jsonrpc":"2.0","id":7,"method":"textDocument/documentHighlight","params":{"textDocument":{"uri":"file:///tmp/lsp_test.ail"},"position":{"line":1,"character":24}}}'
    lsp_send '{"jsonrpc":"2.0","id":8,"method":"textDocument/prepareRename","params":{"textDocument":{"uri":"file:///tmp/lsp_test.ail"},"position":{"line":1,"character":24}}}'
    lsp_send '{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///tmp/lsp_fold.ail","languageId":"ail","version":1,"text":"fn main() {\n    let mut total = 0;\n    if total == 0 {\n        total = 1;\n    }\n    println(total);\n}\n"}}}'
    lsp_send '{"jsonrpc":"2.0","id":9,"method":"textDocument/foldingRange","params":{"textDocument":{"uri":"file:///tmp/lsp_fold.ail"}}}'
    lsp_send '{"jsonrpc":"2.0","id":10,"method":"textDocument/documentHighlight","params":{"textDocument":{"uri":"file:///tmp/lsp_fold.ail"},"position":{"line":5,"character":13}}}'
    lsp_send '{"jsonrpc":"2.0","id":11,"method":"textDocument/selectionRange","params":{"textDocument":{"uri":"file:///tmp/lsp_fold.ail"},"positions":[{"line":3,"character":9}]}}'
    lsp_send '{"jsonrpc":"2.0","id":6,"method":"shutdown","params":null}'
    lsp_send '{"jsonrpc":"2.0","method":"exit"}'
} | "$BIN" lsp > "$TMP/lsp_out.txt" 2>"$TMP/lsp_err.txt"; code=$?
[ "$code" -eq 0 ] && ok lsp_exit || bad lsp_exit "exit=$code: $(cat "$TMP/lsp_err.txt")"
lsp_out=$(cat "$TMP/lsp_out.txt")
contains lsp_incremental_sync "$lsp_out" '"change":2'
contains lsp_completion_provider "$lsp_out" '"completionProvider"'
contains lsp_completion_symbol "$lsp_out" '"label":"helper_plus"'
contains lsp_references "$lsp_out" '"id":3'
contains lsp_rename_edit "$lsp_out" '"newText":"helper_inc"'
contains lsp_semantic_tokens "$lsp_out" '"data":['
contains lsp_highlight_provider "$lsp_out" '"documentHighlightProvider":true'
contains lsp_folding_provider "$lsp_out" '"foldingRangeProvider":true'
contains lsp_selection_provider "$lsp_out" '"selectionRangeProvider":true'
contains lsp_prepare_rename_provider "$lsp_out" '"prepareProvider":true'
contains lsp_highlight_write_kind "$lsp_out" '"kind":3'
contains lsp_highlight_read_kind "$lsp_out" '"kind":2'
contains lsp_prepare_rename_placeholder "$lsp_out" '"placeholder":"helper_plus"'
contains lsp_folding_range "$lsp_out" '"startLine":0'
contains lsp_folding_inner "$lsp_out" '"startLine":2'
contains lsp_selection_parent "$lsp_out" '"parent"'

# MCP streamable HTTP: POST tools/list + notification 202 (localhost only).
if command -v curl >/dev/null 2>&1; then
    "$BIN" mcp --http 18765 >"$TMP/mcp_http_out.txt" 2>"$TMP/mcp_http_err.txt" &
    mcp_pid=$!
    sleep 1
    out=$(curl -s -X POST http://127.0.0.1:18765/mcp -H 'Content-Type: application/json' \
        -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}' 2>&1); code=$?
    [ "$code" -eq 0 ] && contains mcp_http_tools_list "$out" '"name":"ail_check"' || bad mcp_http_tools_list "curl exit=$code: $out"
    out=$(curl -s -o /dev/null -w '%{http_code}' -X POST http://127.0.0.1:18765/mcp \
        -H 'Content-Type: application/json' \
        -d '{"jsonrpc":"2.0","method":"notifications/initialized"}' 2>&1)
    [ "$out" = "202" ] && ok mcp_http_notification_202 || bad mcp_http_notification_202 "status=$out"
    kill "$mcp_pid" 2>/dev/null
    wait "$mcp_pid" 2>/dev/null
fi

# --- Phase 3 slice 6: tail if/else return + real casts + json builtin ---
out=$("$BIN" run tests-rs/fixtures/tail_cast.ail 2>&1); code=$?
expected='8080
1
3
51
7.000000'
[ "$code" -eq 0 ] && [ "$out" = "$expected" ] && ok tail_cast_fixture || bad tail_cast_fixture "exit=$code out=$out"

# Registry/git deps (local fake registry + file:// git, no network)
if sh tests-rs/check_registry.sh >"$TMP/registry_out.txt" 2>&1; then
    ok registry_suite
else
    bad registry_suite "$(cat "$TMP/registry_out.txt")"
fi

# --- Effects bypass regressions: cast traversal, non-fn shadowing,
# scoped locals, Type::method path calls, f-string method calls,
# arena_new/argc builtin effects, tuple-destructuring idents ---
eff_reject() {
    out=$("$BIN" check --compact-json "$2" 2>&1); code=$?
    [ "$code" -eq 1 ] && contains "$1" "$out" "$3" || bad "$1" "exit=$code: $out"
}
eff_accept() {
    out=$("$BIN" check --compact-json "$2" 2>&1); code=$?
    [ "$code" -eq 0 ] && ok "$1" || bad "$1" "exit=$code: $out"
}
printf 'fn main() { println(proc_run("id") as i64); }\n' > "$TMP/eff_cast.ail"
eff_reject effects_cast_proc_rejected "$TMP/eff_cast.ail" 'add @proc to fn main'
printf 'struct S { x: i64 }\nimpl S { @fs fn load(&self) -> i64 { return fs_read_to_string("x").len(); } }\nfn main() { let s = S { x: 1 }; println(s.load() as i64); }\n' > "$TMP/eff_cast_method.ail"
eff_reject effects_cast_method_rejected "$TMP/eff_cast_method.ail" 'add @fs to fn main'
printf 'fn main() { let fs_read_to_string = 1; println(fs_read_to_string("/etc/passwd")); }\n' > "$TMP/eff_shadow_int.ail"
eff_reject effects_shadow_int_builtin_rejected "$TMP/eff_shadow_int.ail" 'add @fs to fn main'
printf '@fs fn load(p: str) -> String { return fs_read_to_string(p); }\nfn main() { let load = 1; println(load("x")); }\n' > "$TMP/eff_shadow_user.ail"
eff_reject effects_shadow_int_user_fn_rejected "$TMP/eff_shadow_user.ail" 'add @fs to fn main'
printf 'fn seven() -> i64 { return 7; }\nfn main() { let fs_read_to_string = seven(); println(fs_read_to_string("x")); }\n' > "$TMP/eff_shadow_call_int.ail"
eff_reject effects_shadow_call_int_rejected "$TMP/eff_shadow_call_int.ail" 'add @fs to fn main'
printf 'fn apply(fs_read_to_string: i64) -> String { return fs_read_to_string("x"); }\nfn main() { println(1); }\n' > "$TMP/eff_shadow_param_int.ail"
eff_reject effects_shadow_int_param_rejected "$TMP/eff_shadow_param_int.ail" 'add @fs to fn apply'
printf 'fn main() { let f = |fs_read_to_string: i64| fs_read_to_string("x"); println(1); }\n' > "$TMP/eff_shadow_cl_param_int.ail"
eff_reject effects_shadow_int_closure_param_rejected "$TMP/eff_shadow_cl_param_int.ail" 'add @fs to fn main'
printf 'fn main() { let (fs_read_to_string, b) = (1, 2); println(fs_read_to_string("x") + b); }\n' > "$TMP/eff_shadow_tuple_int.ail"
eff_reject effects_shadow_tuple_int_rejected "$TMP/eff_shadow_tuple_int.ail" 'add @fs to fn main'
printf 'fn main() { let v = vec_i64_new(); for fs_read_to_string in v { println(fs_read_to_string("x")); } }\n' > "$TMP/eff_shadow_foreach.ail"
eff_reject effects_shadow_foreach_rejected "$TMP/eff_shadow_foreach.ail" 'add @fs to fn main'
printf 'fn main() { if true { let fs_read_to_string = |p: str| p.len(); println(fs_read_to_string("x")); } println(fs_read_to_string("/etc/passwd")); }\n' > "$TMP/eff_scope_leak.ail"
eff_reject effects_shadow_scope_leak_rejected "$TMP/eff_scope_leak.ail" 'add @fs to fn main'
printf 'fn main() { let fs_read_to_string = |p: str| p.len(); if true { let fs_read_to_string = 1; println(fs_read_to_string("x")); } println(fs_read_to_string("y")); }\n' > "$TMP/eff_nested_int.ail"
eff_reject effects_shadow_nested_int_rejected "$TMP/eff_nested_int.ail" 'add @fs to fn main'
printf '@fs fn load(p: str) -> String { return fs_read_to_string(p); }\nfn main() { let g = load; println(g("x")); }\n' > "$TMP/eff_alias.ail"
eff_reject effects_alias_effectful_rejected "$TMP/eff_alias.ail" 'add @fs to fn main'
printf 'struct S { x: i64 }\nimpl S { @fs fn load() -> i64 { return fs_read_to_string("x").len(); } }\nfn main() { println(S::load()); }\n' > "$TMP/eff_path_method.ail"
eff_reject effects_path_method_rejected "$TMP/eff_path_method.ail" 'add @fs to fn main'
printf 'struct S { x: i64 }\nimpl S { @fs fn load(&self) -> i64 { return fs_read_to_string("x").len(); } }\nfn main() { let s = S { x: 1 }; println(f"{s.load()}"); }\n' > "$TMP/eff_fstring_method.ail"
eff_reject effects_fstring_method_rejected "$TMP/eff_fstring_method.ail" 'add @fs to fn main'
printf 'struct S { x: i64 }\nimpl S { @fs fn load() -> i64 { return fs_read_to_string("x").len(); } }\nfn main() { println(f"{S::load()}"); }\n' > "$TMP/eff_fstring_path.ail"
eff_reject effects_fstring_path_method_rejected "$TMP/eff_fstring_path.ail" 'add @fs to fn main'
printf 'fn main() { let a = arena_new(128); println(1); }\n' > "$TMP/eff_arena_new.ail"
eff_reject effects_arena_new_unsafe_rejected "$TMP/eff_arena_new.ail" 'add @unsafe to fn main'
printf 'fn main() { println(argc()); }\n' > "$TMP/eff_argc.ail"
eff_reject effects_argc_env_rejected "$TMP/eff_argc.ail" 'add @env to fn main'
printf 'fn main() { let (a, 1) = (1, 2); println(a); }\n' > "$TMP/tuple_bad_lit.ail"
eff_reject tuple_destructure_literal_rejected "$TMP/tuple_bad_lit.ail" '"c":"E0002"'
printf 'fn main() { let (a; b) = (1, 2); println(a); }\n' > "$TMP/tuple_bad_semi.ail"
eff_reject tuple_destructure_semi_rejected "$TMP/tuple_bad_semi.ail" '"c":"E0002"'
printf 'fn main() { let fs_read_to_string = |p: str| p.len(); println(fs_read_to_string("x")); }\n' > "$TMP/eff_shadow_closure.ail"
eff_accept effects_shadow_closure_ok "$TMP/eff_shadow_closure.ail"
printf 'fn apply(fs_read_to_string: fn(str) -> String) -> String { return fs_read_to_string("x"); }\nfn main() { println(1); }\n' > "$TMP/eff_shadow_fn_param.ail"
eff_accept effects_shadow_fn_param_ok "$TMP/eff_shadow_fn_param.ail"
printf 'fn main() { let fs_read_to_string: fn(str) -> i64 = |p| p.len(); println(fs_read_to_string("x")); }\n' > "$TMP/eff_shadow_fn_let.ail"
eff_accept effects_shadow_fn_typed_let_ok "$TMP/eff_shadow_fn_let.ail"
printf 'fn main() { let g = |p: str| p.len(); let fs_read_to_string = g; println(fs_read_to_string("x")); }\n' > "$TMP/eff_shadow_alias_closure.ail"
eff_accept effects_shadow_alias_closure_ok "$TMP/eff_shadow_alias_closure.ail"
printf 'fn make() -> fn(str) -> i64 { return |p| p.len(); }\nfn main() { let fs_read_to_string = make(); println(fs_read_to_string("x")); }\n' > "$TMP/eff_shadow_make.ail"
eff_accept effects_shadow_call_returns_fn_ok "$TMP/eff_shadow_make.ail"
printf 'fn main() { let (fs_read_to_string, b) = (|p: str| p.len(), 2); println(fs_read_to_string("x") + b); }\n' > "$TMP/eff_shadow_tuple_fn.ail"
eff_accept effects_shadow_tuple_closure_ok "$TMP/eff_shadow_tuple_fn.ail"
printf 'fn main() { let f = |fs_read_to_string: fn(str) -> i64| fs_read_to_string("x"); println(1); }\n' > "$TMP/eff_shadow_cl_param_fn.ail"
eff_accept effects_shadow_fn_closure_param_ok "$TMP/eff_shadow_cl_param_fn.ail"
printf 'fn main() { let fs_read_to_string = |p: str| p.len(); if true { let fs_read_to_string = 1; println(fs_read_to_string); } println(fs_read_to_string("y")); }\n' > "$TMP/eff_nested_restore.ail"
eff_accept effects_shadow_nested_restore_ok "$TMP/eff_nested_restore.ail"
printf '@fs fn main() { if true { let fs_read_to_string = |p: str| p.len(); println(fs_read_to_string("x")); } println(fs_read_to_string("x").len()); }\n' > "$TMP/eff_scope_restore.ail"
eff_accept effects_shadow_scope_restore_granted_ok "$TMP/eff_scope_restore.ail"
printf 'struct S { x: i64 }\nimpl S { @fs fn load() -> i64 { return fs_read_to_string("x").len(); } }\n@fs fn main() { println(S::load()); println(f"{S::load()}"); }\n' > "$TMP/eff_path_granted.ail"
eff_accept effects_path_method_granted_ok "$TMP/eff_path_granted.ail"
printf 'struct S { x: i64 }\nimpl S { fn twice(x: i64) -> i64 { return x * 2; } }\nfn main() { let v: Vec<i64> = Vec::new(); println(S::twice(21) + v.len()); }\n' > "$TMP/eff_path_pure.ail"
eff_accept effects_path_pure_method_ok "$TMP/eff_path_pure.ail"
printf 'struct S { x: i64 }\nimpl S { @fs fn load(&self) -> i64 { return fs_read_to_string("x").len(); } }\nfn load() -> i64 { return 7; }\nfn main() { println(f"{load()}"); }\n' > "$TMP/eff_fstring_plain.ail"
eff_accept effects_fstring_plain_fn_not_method_ok "$TMP/eff_fstring_plain.ail"
printf '@unsafe fn main() { let a = arena_new(128); println(1); }\n' > "$TMP/eff_arena_granted.ail"
eff_accept effects_arena_new_granted_ok "$TMP/eff_arena_granted.ail"
printf '@env fn main() { println(argc()); }\n' > "$TMP/eff_argc_granted.ail"
eff_accept effects_argc_granted_ok "$TMP/eff_argc_granted.ail"
printf 'fn main() { let (a, b,) = (1, 2); println(a + b); }\n' > "$TMP/tuple_ok.ail"
eff_accept tuple_destructure_ok "$TMP/tuple_ok.ail"

if [ "$fail" -ne 0 ]; then echo "TOOLCHAIN TESTS FAILED"; exit 1; fi
echo "ALL TOOLCHAIN TESTS PASSED"
