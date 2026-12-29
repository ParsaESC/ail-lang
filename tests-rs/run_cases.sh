#!/bin/sh
# Frozen B-group behavior cases (v2 Phase 2 slice 4): data-driven cases
# extracted from the Python test suite, executed against ailc-rs.
# Each case is tests-rs/cases/<group>/<case>/case.ail + expect.txt
# (format spec: tests-rs/cases/README.md). No Python dependency.
#
# Usage: sh tests-rs/run_cases.sh [filter-substring]
#   Builds ailc-rs first (like check_toolchain.sh); set
#   AIL_CASES_SKIP_BUILD=1 to reuse the existing binary.
#   AIL_CASES_JOBS=N   parallel cases (default 4; 1 = sequential)
#   AIL_CASE_TIMEOUT=S per-case timeout seconds (default 120)
# Exit: 0 iff no FAIL and no XPASS. XFAILs are reported, not fatal;
# an XFAIL case that starts passing is XPASS and fails the run so the
# manifest gets updated instead of silently absorbing the fix.
set -u
cd "$(dirname "$0")/.." || exit 1
ROOT=$PWD
export PATH="$HOME/.cargo/bin:$PATH"

if [ "${AIL_CASES_SKIP_BUILD:-0}" != "1" ]; then
    sh ailc-rs/build.sh >/dev/null || { echo "FAIL: build"; exit 1; }
fi
BIN=$ROOT/ailc-rs/target/ailc-rs
[ -x "$BIN" ] || { echo "FAIL: $BIN missing (build first)"; exit 1; }

FILTER=${1:-}
JOBS=${AIL_CASES_JOBS:-4}
TIMEOUT=${AIL_CASE_TIMEOUT:-120}
case "$JOBS" in ''|*[!0-9]*|0) JOBS=1 ;; esac
if command -v timeout >/dev/null 2>&1; then
    TIMEOUT_CMD="timeout $TIMEOUT"
else
    TIMEOUT_CMD=""
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$TMP/results"

# contains <file> <literal-needle>
contains() { grep -Fq -- "$2" "$1" 2>/dev/null; }

# run_one <case-dir> <result-file>
# Result file: first line "STATUS<TAB>case-id", rest = detail lines.
run_one() {
    casedir=$1
    result=$2
    caseid=${casedir#tests-rs/cases/}
    expect_file=$casedir/expect.txt

    mode="" expect="" code="" file_ref="" args="" xfail="" retired="" diag_line=""
    env_list="" exact="" have_exact=0 manifest_err=""
    # repeatable expectations, one per line, in scratch files
    scratch=$(mktemp -d "$TMP/case.XXXXXX")
    : > "$scratch/contains"; : > "$scratch/not_contains"; : > "$scratch/stderr_contains"
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in ''|'#'*) continue ;; esac
        key=${line%%=*}
        val=${line#*=}
        case "$key" in
            source|note) ;;
            mode) mode=$val ;;
            expect) expect=$val ;;
            code) code=$val ;;
            file) file_ref=$val ;;
            args) args=$val ;;
            env) env_list="$env_list $val" ;;
            xfail) xfail=$val ;;
            retired) retired=$val ;;
            diag_line) diag_line=$val ;;
            stdout_contains) printf '%s\n' "$val" >> "$scratch/contains" ;;
            stdout_not_contains) printf '%s\n' "$val" >> "$scratch/not_contains" ;;
            stderr_contains) printf '%s\n' "$val" >> "$scratch/stderr_contains" ;;
            stdout_exact) exact=$val; have_exact=1 ;;
            *) manifest_err="unknown expect.txt key '$key'" ;;
        esac
    done < "$expect_file"

    detail=""
    fail_reason=""
    add_reason() { fail_reason="${fail_reason:+$fail_reason; }$1"; }
    if [ -n "$manifest_err" ]; then
        fail_reason=$manifest_err
    elif [ -z "$mode" ] || [ -z "$expect" ]; then
        fail_reason="expect.txt missing mode/expect"
    fi

    if [ -z "$fail_reason" ]; then
        mkdir -p "$scratch/src" "$scratch/run"
        for f in "$casedir"/*; do
            [ -f "$f" ] || continue
            case "$f" in */expect.txt) continue ;; esac
            cp "$f" "$scratch/src/"
            # fixtures (anything but the program itself) also land in the
            # run cwd, so relative-path cases see them; the run cwd starts
            # otherwise empty (fs list-dir counts depend on that)
            case "$f" in */case.ail) ;; *) cp "$f" "$scratch/run/" ;; esac
        done
        if [ -n "$file_ref" ]; then
            target=$ROOT/$file_ref
        else
            target=$scratch/src/case.ail
        fi
        out=$scratch/stdout; err=$scratch/stderr
        # shellcheck disable=SC2086 # TIMEOUT_CMD/env_list/args split by design
        ( cd "$scratch/run" && set -f && env $env_list $TIMEOUT_CMD "$BIN" \
            $( [ "$mode" = check ] && echo "check --compact-json" || echo "$mode" ) \
            "$target" $args ) > "$out" 2> "$err"
        rc=$?

        case "$mode:$expect" in
            check:ok)
                [ "$rc" -eq 0 ] || add_reason "check exit=$rc want 0"
                contains "$out" '"ok":true' || add_reason "check stdout missing \"ok\":true"
                ;;
            check:error)
                [ "$rc" -ne 0 ] || add_reason "check exit=0 want nonzero"
                contains "$out" '"ok":false' || add_reason "check stdout missing \"ok\":false"
                if [ -n "$code" ] && ! contains "$out" "\"c\":\"$code\""; then
                    add_reason "diagnostic code $code not in check output"
                fi
                if [ -n "$diag_line" ] && ! contains "$out" "\"l\":$diag_line,"; then
                    add_reason "no diagnostic on line $diag_line"
                fi
                ;;
            run:ok|test:ok)
                [ "$rc" -eq 0 ] || add_reason "$mode exit=$rc want 0"
                ;;
            run:error)
                [ "$rc" -ne 0 ] || add_reason "run exit=0 want nonzero"
                ;;
            *)
                add_reason "unsupported mode/expect '$mode/$expect'"
                ;;
        esac
        if [ "$rc" -eq 124 ] && [ -n "$TIMEOUT_CMD" ]; then
            fail_reason="timed out after ${TIMEOUT}s"
        fi

        if [ -z "$fail_reason" ]; then
            while IFS= read -r needle; do
                [ -n "$needle" ] || continue
                contains "$out" "$needle" || { fail_reason="stdout missing: $needle"; break; }
            done < "$scratch/contains"
        fi
        if [ -z "$fail_reason" ]; then
            while IFS= read -r needle; do
                [ -n "$needle" ] || continue
                if contains "$out" "$needle"; then
                    fail_reason="stdout must not contain: $needle"; break
                fi
            done < "$scratch/not_contains"
        fi
        if [ -z "$fail_reason" ]; then
            while IFS= read -r needle; do
                [ -n "$needle" ] || continue
                contains "$err" "$needle" || { fail_reason="stderr missing: $needle"; break; }
            done < "$scratch/stderr_contains"
        fi
        if [ -z "$fail_reason" ] && [ "$have_exact" -eq 1 ]; then
            want=$(printf '%b' "$exact")
            got=$(cat "$out")
            [ "$got" = "$want" ] || fail_reason="stdout exact mismatch: want [$want] got [$got]"
        fi
        detail="exit=$rc stdout: $(head -c 300 "$out" | tr '\n' ' ') stderr: $(head -c 200 "$err" | tr '\n' ' ')"
    fi

    if [ -z "$fail_reason" ]; then
        if [ -n "$xfail" ] || [ -n "$retired" ]; then status=XPASS; else status=PASS; fi
    else
        if [ -n "$retired" ]; then status=RETIRED;
        elif [ -n "$xfail" ]; then status=XFAIL; else status=FAIL; fi
    fi
    {
        printf '%s\t%s\n' "$status" "$caseid"
        [ -n "$fail_reason" ] && printf '  %s\n' "$fail_reason"
        [ -n "$xfail" ] && printf '  xfail: %s\n' "$xfail"
        [ -n "$retired" ] && printf '  retired-expectation: %s\n' "$retired"
        [ "$status" != PASS ] && [ -n "$detail" ] && printf '  %s\n' "$detail"
    } > "$result"
    rm -rf "$scratch"
}

# Collect cases (sorted for deterministic output)
CASES=""
for d in tests-rs/cases/*/*; do
    [ -f "$d/expect.txt" ] || continue
    case "$d" in *"$FILTER"*) ;; *) continue ;; esac
    CASES="$CASES $d"
done
if [ -z "$CASES" ]; then
    echo "FAIL: no cases matched filter '$FILTER'"
    exit 1
fi

# Run in batches of $JOBS
n=0
for d in $CASES; do
    n=$((n + 1))
    id=$(printf '%s' "$d" | tr '/' '_')
    if [ "$JOBS" -eq 1 ]; then
        run_one "$d" "$TMP/results/$id"
    else
        run_one "$d" "$TMP/results/$id" &
        if [ $((n % JOBS)) -eq 0 ]; then wait; fi
    fi
done
wait

pass=0; fail=0; xfailn=0; xpass=0; retiredn=0; total=0
for d in $CASES; do
    id=$(printf '%s' "$d" | tr '/' '_')
    total=$((total + 1))
    if [ ! -f "$TMP/results/$id" ]; then
        echo "FAIL ${d#tests-rs/cases/} (runner produced no result)"
        fail=$((fail + 1))
        continue
    fi
    status=$(head -n 1 "$TMP/results/$id" | cut -f 1)
    case "$status" in
        PASS) pass=$((pass + 1)) ;;
        FAIL) fail=$((fail + 1)) ;;
        XFAIL) xfailn=$((xfailn + 1)) ;;
        XPASS) xpass=$((xpass + 1)) ;;
        RETIRED) retiredn=$((retiredn + 1)) ;;
    esac
    # PASS lines are one-liners; everything else prints its detail too
    if [ "$status" = PASS ]; then
        head -n 1 "$TMP/results/$id" | tr '\t' ' '
    else
        tr '\t' ' ' < "$TMP/results/$id"
    fi
done

echo "cases: $total total, $pass pass, $fail fail, $xfailn xfail, $xpass xpass, $retiredn retired-expectation"
if [ "$fail" -ne 0 ] || [ "$xpass" -ne 0 ]; then
    echo "CASES FAILED"
    exit 1
fi
echo "ALL CASES PASSED (xfail=$xfailn, retired-expectation=$retiredn)"
