#!/bin/sh
# Agent benchmark v2: honest, reproducible, no cherry-picking.
# Subjects: the 20 tasks in ../agent_efficiency (AIL/Rust/Python/C).
# Metrics are labeled proxies where they are proxies (chars/4 tokens).
# Writes results.json + RESULTS.md next to this script (or $BENCH_OUT).
set -u
cd "$(dirname "$0")/../.." || exit 1
ROOT=$(pwd)
AILC=$ROOT/ailc-rs/target/ailc-rs
[ -x "$AILC" ] || { echo "build ailc-rs first: sh ailc-rs/build.sh"; exit 1; }
OUT=${BENCH_OUT:-$ROOT/benchmarks/agent_v2}
mkdir -p "$OUT"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
RUNS=${BENCH_RUNS:-5}
export PYTHONDONTWRITEBYTECODE=1

# date +%N is GNU-only (BSD/macOS prints literal N); fall back to seconds.
now_ms() {
  _ns=$(date +%s%N 2>/dev/null)
  case "$_ns" in
    *[!0-9]*|'') echo $(( $(date +%s) * 1000 )) ;;
    *) echo $(( _ns / 1000000 )) ;;
  esac
}
median() { sort -n | awk '{a[NR]=$1} END{if(NR==0)print 0; else if(NR%2)print a[(NR+1)/2]; else printf "%.1f",(a[NR/2]+a[NR/2+1])/2}'; }
timed_median_ms() { # $@ = command; prints median wall ms over $RUNS runs
  i=0; : > "$TMP/times"
  while [ $i -lt "$RUNS" ]; do
    s=$(now_ms); "$@" >/dev/null 2>&1; e=$(now_ms)
    echo $((e - s)) >> "$TMP/times"; i=$((i + 1))
  done
  median < "$TMP/times"
}
chars() { wc -c < "$1" | tr -d ' '; }

AIL_TOK=0; RS_TOK=0; PY_TOK=0; C_TOK=0
: > "$TMP/check_ail"; : > "$TMP/check_rs"; : > "$TMP/check_py"
: > "$TMP/diag_ail"; : > "$TMP/diag_rs"; : > "$TMP/diag_py"
: > "$TMP/run_ail"; : > "$TMP/run_rs"; : > "$TMP/run_py"; : > "$TMP/run_c"
: > "$TMP/size_ail"; : > "$TMP/size_rs"; : > "$TMP/size_c"
PASS_AIL=0; PASS_RS=0; PASS_PY=0; PASS_C=0; TASKS=0
ROWS=""

for d in benchmarks/agent_efficiency/*/; do
  name=$(basename "$d"); TASKS=$((TASKS + 1))
  exp=$(cat "$d/expected.txt")
  AIL_TOK=$((AIL_TOK + $(chars "$d/main.ail")))
  RS_TOK=$((RS_TOK + $(chars "$d/main.rs")))
  PY_TOK=$((PY_TOK + $(chars "$d/main.py")))
  C_TOK=$((C_TOK + $(chars "$d/main.c")))

  # check latency (median of RUNS, per task)
  timed_median_ms "$AILC" check --compact-json "$d/main.ail" >> "$TMP/check_ail"
  timed_median_ms rustc --edition=2021 --emit=metadata -o "$TMP/m.rmeta" "$d/main.rs" >> "$TMP/check_rs"
  timed_median_ms python3 -m py_compile "$d/main.py" >> "$TMP/check_py"

  # diagnostic cost: seeded type error appended to each subject
  cp "$d/main.ail" "$TMP/err.ail"; printf '\nfn __bench_err() -> i64 = "x";\n' >> "$TMP/err.ail"
  "$AILC" check --compact-json "$TMP/err.ail" > "$TMP/err.out" 2>&1
  echo $(( $(chars "$TMP/err.out") / 4 )) >> "$TMP/diag_ail"
  cp "$d/main.rs" "$TMP/err.rs"; printf '\nfn __bench_err() -> i64 { "x" }\n' >> "$TMP/err.rs"
  rustc --edition=2021 --error-format=json --emit=metadata -o "$TMP/m.rmeta" "$TMP/err.rs" > "$TMP/err.out" 2>&1
  echo $(( $(chars "$TMP/err.out") / 4 )) >> "$TMP/diag_rs"
  cp "$d/main.py" "$TMP/err.py"; printf '\n__bench_err = int("x")\n' >> "$TMP/err.py"
  python3 "$TMP/err.py" > "$TMP/err.out" 2>&1
  echo $(( $(chars "$TMP/err.out") / 4 )) >> "$TMP/diag_py"

  # build + correctness + runtime + size
  ok_ail=0; ok_rs=0; ok_py=0; ok_c=0
  if "$AILC" build --release "$d/main.ail" -o "$TMP/ail_bin" >/dev/null 2>&1; then
    [ "$("$TMP/ail_bin" 2>/dev/null)" = "$exp" ] && ok_ail=1
    timed_median_ms "$TMP/ail_bin" >> "$TMP/run_ail"
    chars "$TMP/ail_bin" >> "$TMP/size_ail"
  fi
  if rustc --edition=2021 -O -o "$TMP/rs_bin" "$d/main.rs" >/dev/null 2>&1; then
    [ "$("$TMP/rs_bin" 2>/dev/null)" = "$exp" ] && ok_rs=1
    timed_median_ms "$TMP/rs_bin" >> "$TMP/run_rs"
    chars "$TMP/rs_bin" >> "$TMP/size_rs"
  fi
  [ "$(python3 "$d/main.py" 2>/dev/null)" = "$exp" ] && ok_py=1
  timed_median_ms python3 "$d/main.py" >> "$TMP/run_py"
  if gcc -O2 -std=c11 -o "$TMP/c_bin" "$d/main.c" -lm >/dev/null 2>&1; then
    [ "$("$TMP/c_bin" 2>/dev/null)" = "$exp" ] && ok_c=1
    timed_median_ms "$TMP/c_bin" >> "$TMP/run_c"
    chars "$TMP/c_bin" >> "$TMP/size_c"
  fi
  PASS_AIL=$((PASS_AIL + ok_ail)); PASS_RS=$((PASS_RS + ok_rs))
  PASS_PY=$((PASS_PY + ok_py)); PASS_C=$((PASS_C + ok_c))
  ROWS="$ROWS
| $name | $ok_ail | $ok_rs | $ok_py | $ok_c |"
  echo "task $name ail=$ok_ail rs=$ok_rs py=$ok_py c=$ok_c"
done

# fix-loop: seeded missing-semicolon; AIL auto-fix vs rustc suggestion
printf 'fn main() { let x = 41 println(x + 1); }\n' > "$TMP/fix.ail"
"$AILC" fix "$TMP/fix.ail" --all --json > "$TMP/fix.out" 2>&1
if "$AILC" check --compact-json "$TMP/fix.ail" >/dev/null 2>&1; then AIL_FIX=1; else AIL_FIX=0; fi
printf 'fn main() { let x = 41 println!("{}", x + 1); }\n' > "$TMP/fix.rs"
rustc --edition=2021 --error-format=json --emit=metadata -o "$TMP/m.rmeta" "$TMP/fix.rs" > "$TMP/fix_rs.out" 2>&1
if grep -q '"suggestion"' "$TMP/fix_rs.out"; then RS_SUGGEST=1; else RS_SUGGEST=0; fi

AIL_TOK=$((AIL_TOK / 4)); RS_TOK=$((RS_TOK / 4)); PY_TOK=$((PY_TOK / 4)); C_TOK=$((C_TOK / 4))
SPEC_TOK=$(( $(chars AIL_SPEC_MINI.md) / 4 ))
CHECK_AIL=$(median < "$TMP/check_ail"); CHECK_RS=$(median < "$TMP/check_rs"); CHECK_PY=$(median < "$TMP/check_py")
DIAG_AIL=$(median < "$TMP/diag_ail"); DIAG_RS=$(median < "$TMP/diag_rs"); DIAG_PY=$(median < "$TMP/diag_py")
RUN_AIL=$(median < "$TMP/run_ail"); RUN_RS=$(median < "$TMP/run_rs"); RUN_PY=$(median < "$TMP/run_py"); RUN_C=$(median < "$TMP/run_c")
SIZE_AIL=$(median < "$TMP/size_ail"); SIZE_RS=$(median < "$TMP/size_rs"); SIZE_C=$(median < "$TMP/size_c")
ENV_OS=$(uname -srm); ENV_GCC=$(gcc --version | head -1); ENV_RUSTC=$(rustc --version); ENV_PY=$(python3 --version 2>&1)
ENV_DATE=$(date -u +%Y-%m-%d)

cat > "$OUT/results.json" <<EOF
{
  "benchmark": "agent_v2",
  "date_utc": "$ENV_DATE",
  "environment": {"os": "$ENV_OS", "gcc": "$ENV_GCC", "rustc": "$ENV_RUSTC", "python": "$ENV_PY"},
  "tasks": $TASKS,
  "runs_per_measurement": $RUNS,
  "token_proxy": "chars/4",
  "source_tokens_total": {"ail": $AIL_TOK, "rust": $RS_TOK, "python": $PY_TOK, "c": $C_TOK},
  "spec_mini_tokens_proxy": $SPEC_TOK,
  "correct_outputs": {"ail": $PASS_AIL, "rust": $PASS_RS, "python": $PASS_PY, "c": $PASS_C},
  "check_latency_ms_median": {"ail": $CHECK_AIL, "rust_emit_metadata": $CHECK_RS, "python_py_compile": $CHECK_PY},
  "diagnostic_tokens_proxy_median": {"ail_compact_json": $DIAG_AIL, "rust_json": $DIAG_RS, "python_traceback": $DIAG_PY},
  "fix_loop_missing_semicolon": {"ail_fix_all_turns_to_green": $AIL_FIX, "rustc_json_has_suggestion": $RS_SUGGEST},
  "runtime_ms_median": {"ail": $RUN_AIL, "rust": $RUN_RS, "python": $RUN_PY, "c": $RUN_C},
  "binary_bytes_median": {"ail": $SIZE_AIL, "rust": $SIZE_RS, "c": $SIZE_C}
}
EOF

cat > "$OUT/RESULTS.md" <<EOF
# Agent Benchmark v2 — Results

Measured $ENV_DATE on $ENV_OS; $ENV_GCC; $ENV_RUSTC; $ENV_PY.
$TASKS identical tasks from \`benchmarks/agent_efficiency/\`, $RUNS runs per
timing, medians reported. Token counts are a chars/4 proxy, not a real
tokenizer. Reproduce: \`sh benchmarks/agent_v2/run.sh\`.

| Metric | AIL | Rust | Python | C11 |
|---|---:|---:|---:|---:|
| Correct outputs | $PASS_AIL/$TASKS | $PASS_RS/$TASKS | $PASS_PY/$TASKS | $PASS_C/$TASKS |
| Source tokens (proxy, total) | $AIL_TOK | $RS_TOK | $PY_TOK | $C_TOK |
| Check latency ms (median) | $CHECK_AIL | $CHECK_RS | $CHECK_PY | — |
| Diagnostic tokens (proxy, median) | $DIAG_AIL | $DIAG_RS | $DIAG_PY | — |
| Runtime ms (median) | $RUN_AIL | $RUN_RS | $RUN_PY | $RUN_C |
| Binary bytes (median) | $SIZE_AIL | $SIZE_RS | — | $SIZE_C |

Notes, honestly:

- AIL spec injection costs ~$SPEC_TOK proxy tokens once per session
  (\`AIL_SPEC_MINI.md\`); Rust/Python/C cost 0 because models know them
  from pretraining. AIL source-token advantage only amortizes over
  multi-task sessions.
- Check latency: AIL \`check --compact-json\` vs \`rustc --emit=metadata\`
  vs \`python3 -m py_compile\` (syntax only, no type checking).
- Diagnostic cost: seeded type error appended to each subject. Python
  has no static type error, so its number is a runtime traceback for a
  seeded \`int("x")\` — not the same failure class.
- Fix loop (seeded missing semicolon): AIL \`fix --all\` reaches green
  in one command: $AIL_FIX (1=yes). rustc JSON contains a machine
  suggestion: $RS_SUGGEST (1=yes); applying it is the agent's job.
- Runtime includes process startup; tasks are tiny, so startup dominates.
- Where AIL loses: Python source is shorter, C binaries are smaller,
  and AIL needs its spec in context. Numbers above say so plainly.

## Per-task correctness (1 = expected output)
| Task | AIL | Rust | Python | C |
|---|---:|---:|---:|---:|$ROWS
EOF
echo "wrote $OUT/results.json and $OUT/RESULTS.md"
cat "$OUT/results.json"
