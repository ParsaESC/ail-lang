#!/bin/sh
# WASI layer tests: `ailc-rs build --target wasm32-wasi` emits a WASI
# command module (freestanding runtime over wasi_snapshot_preview1, no
# libc) and runs it under Node's WASI host. Supported-subset programs
# are differential-tested against the native build (same stdout, same
# exit code); unsupported capabilities must fail at compile time with
# E0603 diagnostics, never as silent stubs or link errors.
# Skips cleanly when clang (wasm32 target) or node is unavailable.
set -u
cd "$(dirname "$0")/.." || exit 1
export PATH="$HOME/.cargo/bin:$PATH"

if ! command -v clang >/dev/null 2>&1 || ! clang --print-targets 2>/dev/null | grep -q wasm32; then
    echo "SKIP wasi: clang with wasm32 target not available"
    exit 0
fi
if ! command -v node >/dev/null 2>&1; then
    echo "SKIP wasi: node (WASI host) not available"
    exit 0
fi

sh ailc-rs/build.sh >/dev/null || { echo "FAIL: build"; exit 1; }
BIN=./ailc-rs/target/ailc-rs
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
FAIL=0
ok() { echo "ok   $1"; }
bad() {
    echo "FAIL $1"; FAIL=1
    if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error title=wasi::$1"; fi
}

# --- supported subset: differential vs native -------------------------
cat > "$TMP/hello.ail" <<'EOF'
fn fib(n: i64) -> i64 {
    if n < 2 { return n; }
    return fib(n - 1) + fib(n - 2);
}
fn main() -> i64 {
    println(f"fib20={fib(20)}");
    let mut v = vec_i64_new();
    vec_i64_push(&mut v, 10);
    vec_i64_push(&mut v, 32);
    println(f"vec={vec_i64_get(&v, 0) + vec_i64_get(&v, 1)} len={vec_i64_len(&v)}");
    let mut s = 42;
    let r1 = rand_next(&mut s);
    let r2 = rand_below(&mut s, 100);
    println(f"rand={r1} below={r2}");
    let h = hex_encode("hello");
    println(f"hex={h.as_str()}");
    let doc = "{\"count\": 3, \"name\": \"ail\"}";
    println(f"json={json_get_i64(doc, \"count\")} name={json_get_str(doc, \"name\").as_str()}");
    println(f"sqrt={sqrt(16.0)} clamp={clamp(99, 0, 10)} wrap={wrapping_add(9223372036854775807, 1)}");
    println(f"str={str_concat(\"ab\", \"cd\")} len={str_len(\"hello\")} hash={str_hash(\"ail\")}");
    let t0 = time_monotonic_ms();
    assert(t0 >= 0, "monotonic non-negative");
    assert(time_unix_ms() > 1700000000000, "unix_ms plausible");
    println("hello_ok");
    return 0;
}
EOF
HELLO_NATIVE=$("$BIN" run "$TMP/hello.ail" 2>/dev/null); NATIVE_RC=$?
if "$BIN" build --target wasm32-wasi "$TMP/hello.ail" -o "$TMP/hello.wasm" 2>"$TMP/build.err"; then
    ok build_wasm32_wasi
else
    bad build_wasm32_wasi; cat "$TMP/build.err"
fi
[ -f "$TMP/hello.wasm" ] && ok wasm_file_created || bad wasm_file_created
WASM_OUT=$(node --no-warnings tools/wasi/run.mjs "$TMP/hello.wasm" 2>/dev/null); WASM_RC=$?
[ "$WASM_OUT" = "$HELLO_NATIVE" ] && [ "$WASM_RC" = "$NATIVE_RC" ] \
    && ok differential_hello || { bad differential_hello; echo "native(rc=$NATIVE_RC): $HELLO_NATIVE"; echo "wasm(rc=$WASM_RC): $WASM_OUT"; }

# --- supported subset 2: closures/HOF, Map/String methods, match -----
cat > "$TMP/probe2.ail" <<'EOF'
struct Point { x: i64, y: i64 }
enum Shape { Circle(i64), Square(i64) }
fn area(s: Shape) -> i64 {
    match s {
        Shape::Circle(r) => { return 3 * r * r; }
        Shape::Square(a) => { return a * a; }
    }
}
fn main() -> i64 {
    let p = Point { x: 3, y: 4 };
    println(f"point={p.x + p.y} area={area(Shape::Circle(2)) + area(Shape::Square(5))}");
    let mut xs = vec_i64_new();
    for i in 1..7 { xs.push(i); }
    let total: i64 = xs.filter(|x| x > 2).map(|x| x * 10).fold(0, |acc, x| acc + x);
    println(f"hof={total} sum={xs.sum()} max={xs.max()}");
    let mut m = map_i64_new();
    m.set("a", 1);
    m.set("b", 2);
    println(f"map={m.get(\"a\") + m.get(\"b\")} has={m.has(\"a\")} len={m.len()}");
    let mut s = hex_decode("6869");
    s.push_str(" there");
    println(f"string={s.as_str()} len={s.len()} empty={s.is_empty()}");
    let parts = str_split_lines("one\ntwo\nthree");
    println(f"lines={parts.len()} first={parts.get(0)}");
    let b = base64_encode("ail");
    println(f"b64={b.as_str()} back={base64_decode(b.as_str()).as_str()}");
    let f = 3.14159265;
    println(f);
    println(1.5);
    println(true);
    return 0;
}
EOF
P2_NATIVE=$("$BIN" run "$TMP/probe2.ail" 2>/dev/null); P2_RC=$?
"$BIN" build --target wasm32-wasi "$TMP/probe2.ail" -o "$TMP/probe2.wasm" 2>"$TMP/build.err" \
    || { bad build_probe2; cat "$TMP/build.err"; }
P2_WASM=$(node --no-warnings tools/wasi/run.mjs "$TMP/probe2.wasm" 2>/dev/null); P2_WRC=$?
[ "$P2_WASM" = "$P2_NATIVE" ] && [ "$P2_WRC" = "$P2_RC" ] \
    && ok differential_probe2 || { bad differential_probe2; echo "native(rc=$P2_RC): $P2_NATIVE"; echo "wasm(rc=$P2_WRC): $P2_WASM"; }

# --- supported subset 3: f64 formatting, JSON, sleep, memory growth --
cat > "$TMP/probe3.ail" <<'EOF'
fn main() -> i64 {
    println(0.000012345678);
    println(123456789.123456789);
    println(-0.5);
    let a = 1234567.0;
    let b = 0.000012345;
    let c = 100000.0;
    let d = 999999.5;
    println(f"g={a} {b} {c} {d}");
    let doc = "{\"temp\": 36.5, \"active\": true, \"name\": \"x\\\"y\"}";
    println(f"json f={json_get_f64(doc, \"temp\")} b={json_get_bool(doc, \"active\")} valid={json_is_valid(doc)} esc={json_escape(\"a\\\"b\").as_str()}");
    println(f"b64bad={base64_is_valid(\"!!!\")} hexbad={hex_is_valid(\"zz\")} dec={base64_decode(\"!!!\").len()}");
    println(f"slice={str_slice(\"abcdef\", 1, 4)} find={str_find(\"hello\", \"ll\")} parse={str_parse_i64(\"-42\")} is={str_is_i64(\"12a\")}");
    let mut big = vec_i64_new();
    for i in 0..200000 { vec_i64_push(&mut big, i); }
    let mut sum = 0;
    for i in 0..200000 { sum = sum + vec_i64_get(&big, i) % 7; }
    println(f"big len={vec_i64_len(&big)} sum={sum}");
    let t0 = time_monotonic_ms();
    time_sleep_ms(30);
    let t1 = time_monotonic_ms();
    assert(t1 - t0 >= 20, "sleep elapsed");
    assert(now_ns() > 0, "now_ns positive");
    assert(now_ms() > 0.0, "now_ms positive");
    println("probe3_ok");
    return 0;
}
EOF
PROBE3_NATIVE=$("$BIN" run "$TMP/probe3.ail" 2>/dev/null); PROBE3_RC=$?
"$BIN" build --target wasm32-wasi "$TMP/probe3.ail" -o "$TMP/probe3.wasm" 2>"$TMP/build.err" \
    || { bad build_probe3; cat "$TMP/build.err"; }
PROBE3_WASM=$(node --no-warnings tools/wasi/run.mjs "$TMP/probe3.wasm" 2>/dev/null); PROBE3_WRC=$?
[ "$PROBE3_WASM" = "$PROBE3_NATIVE" ] && [ "$PROBE3_WRC" = "$PROBE3_RC" ] \
    && ok differential_probe3 || { bad differential_probe3; echo "native(rc=$PROBE3_RC): $PROBE3_NATIVE"; echo "wasm(rc=$PROBE3_WRC): $PROBE3_WASM"; }

# --- supported subset 4: generic Vec/HashMap + sort (qsort) ---------
cat > "$TMP/probe4.ail" <<'EOF'
fn main() -> i64 {
    let mut xs: Vec<i64> = Vec::new();
    xs.push(5);
    xs.push(1);
    xs.push(4);
    xs.push(1);
    xs.push(3);
    xs.sort();
    println(f"sorted={*xs.get(0)},{*xs.get(1)},{*xs.get(2)},{*xs.get(3)},{*xs.get(4)}");
    let mut m: HashMap<str, i64> = HashMap::new();
    m.set("x", 10);
    m.set("y", 20);
    let mut total = 0;
    match m.get("x") {
        Some(v) => { total = total + v; }
        None => { }
    }
    match m.get("y") {
        Some(v) => { total = total + v; }
        None => { }
    }
    println(f"hashmap={total}");
    return 0;
}
EOF
PROBE4_NATIVE=$("$BIN" run "$TMP/probe4.ail" 2>/dev/null); PROBE4_RC=$?
"$BIN" build --target wasm32-wasi "$TMP/probe4.ail" -o "$TMP/probe4.wasm" 2>"$TMP/build.err" \
    || { bad build_probe4; cat "$TMP/build.err"; }
PROBE4_WASM=$(node --no-warnings tools/wasi/run.mjs "$TMP/probe4.wasm" 2>/dev/null); PROBE4_WRC=$?
[ "$PROBE4_WASM" = "$PROBE4_NATIVE" ] && [ "$PROBE4_WRC" = "$PROBE4_RC" ] \
    && ok differential_probe4 || { bad differential_probe4; echo "native(rc=$PROBE4_RC): $PROBE4_NATIVE"; echo "wasm(rc=$PROBE4_WRC): $PROBE4_WASM"; }

# --- args + env (@env capability via WASI args/environ) ---------------
cat > "$TMP/args_env.ail" <<'EOF'
@env fn main() -> i64 {
    let args = env_args();
    println(f"argc={argc()} argv1={argv(1)} args_len={args.len()}");
    println(f"env={env_get(\"AIL_WASI_TEST_KEY\").as_str()} has={env_has(\"AIL_WASI_TEST_KEY\")} missing={env_has(\"AIL_WASI_MISSING_XYZ\")}");
    return 0;
}
EOF
NATIVE_OUT=$(AIL_WASI_TEST_KEY=wasi_value "$BIN" run "$TMP/args_env.ail" -- hello 2>/dev/null); NATIVE_RC=$?
"$BIN" build --target wasm32-wasi "$TMP/args_env.ail" -o "$TMP/args_env.wasm" 2>"$TMP/build.err" \
    || { bad build_args_env; cat "$TMP/build.err"; }
WASM_OUT=$(AIL_WASI_TEST_KEY=wasi_value node --no-warnings tools/wasi/run.mjs "$TMP/args_env.wasm" hello 2>/dev/null); WASM_RC=$?
# argv[0] differs (binary path vs wasm path) but is not printed; the rest must match.
[ "$WASM_OUT" = "$NATIVE_OUT" ] && [ "$WASM_RC" = "$NATIVE_RC" ] \
    && ok differential_args_env || { bad differential_args_env; echo "native(rc=$NATIVE_RC): $NATIVE_OUT"; echo "wasm(rc=$WASM_RC): $WASM_OUT"; }

# --- exit codes: main return + proc_exit ------------------------------
printf 'fn main() -> i64 { println("bye"); return 7; }\n' > "$TMP/exit7.ail"
"$BIN" build --target wasm32-wasi "$TMP/exit7.ail" -o "$TMP/exit7.wasm" 2>/dev/null
node --no-warnings tools/wasi/run.mjs "$TMP/exit7.wasm" >/dev/null 2>&1; RC=$?
[ "$RC" = 7 ] && ok exit_code_main_return || bad exit_code_main_return

printf '@proc fn main() -> i64 { println("stop"); proc_exit(3); return 0; }\n' > "$TMP/exit3.ail"
"$BIN" build --target wasm32-wasi "$TMP/exit3.ail" -o "$TMP/exit3.wasm" 2>"$TMP/build.err" \
    || { bad build_proc_exit; cat "$TMP/build.err"; }
node --no-warnings tools/wasi/run.mjs "$TMP/exit3.wasm" >/dev/null 2>&1; RC=$?
[ "$RC" = 3 ] && ok exit_code_proc_exit || bad exit_code_proc_exit

# --- panic: checked overflow, AIL PANIC on stderr, exit 1 -------------
cat > "$TMP/panic.ail" <<'EOF'
fn main() -> i64 {
    let x = 9223372036854775807;
    println(x + 1);
    return 0;
}
EOF
"$BIN" build --target wasm32-wasi "$TMP/panic.ail" -o "$TMP/panic.wasm" 2>/dev/null
ERR=$(node --no-warnings tools/wasi/run.mjs "$TMP/panic.wasm" 2>&1 >/dev/null); RC=$?
[ "$RC" = 1 ] && echo "$ERR" | grep -q "AIL PANIC" \
    && ok panic_overflow || { bad panic_overflow; echo "rc=$RC err=$ERR"; }

# --- @fs over host-granted preopen (deny-by-default capability) -------
# No preopen granted -> fs ops fail gracefully (empty/false + error code),
# never trap. With AIL_WASI_PREOPEN=<dir> the runner grants that dir as
# the sole preopen; relative paths resolve under it, absolute paths and
# ".." escapes are denied by the runtime before any host call.
cat > "$TMP/fsprobe.ail" <<'EOF'
@fs fn main() -> i64 {
    let w = fs_try_write_string("note.txt", "hello wasi fs");
    println(f"write={w} err={fs_last_error()}");
    let s = fs_try_read_to_string("note.txt");
    println(f"read={s.as_str()} err={fs_last_error()}");
    println(f"exists={fs_exists(\"note.txt\")} missing={fs_exists(\"nope.txt\")}");
    let names = fs_try_list_dir(".");
    println(f"list_len={vec_str_len(&names)} err={fs_last_error()}");
    let esc = fs_try_read_to_string("../secret.txt");
    println(f"escape_len={esc.len()} escape_err={fs_last_error()}");
    let abs = fs_try_read_to_string("/etc/passwd");
    println(f"abs_len={abs.len()} abs_err={fs_last_error()}");
    println(f"remove={fs_try_remove(\"note.txt\")} gone={fs_exists(\"note.txt\")}");
    return 0;
}
EOF
if "$BIN" build --target wasm32-wasi "$TMP/fsprobe.ail" -o "$TMP/fsprobe.wasm" 2>"$TMP/build.err"; then
    ok build_wasi_fs
else
    bad build_wasi_fs; cat "$TMP/build.err"
fi
mkdir -p "$TMP/sandbox/sub"
printf 'top secret' > "$TMP/secret.txt"
printf 'nested data' > "$TMP/sandbox/sub/inner.txt"
FS_OUT=$(AIL_WASI_PREOPEN="$TMP/sandbox" node --no-warnings tools/wasi/run.mjs "$TMP/fsprobe.wasm" 2>/dev/null); FS_RC=$?
echo "$FS_OUT" | grep -q "write=true err=0" && echo "$FS_OUT" | grep -q "read=hello wasi fs err=0" \
    && echo "$FS_OUT" | grep -q "exists=true missing=false" \
    && echo "$FS_OUT" | grep -q "escape_len=0" && ! echo "$FS_OUT" | grep -q "escape_err=0" \
    && echo "$FS_OUT" | grep -q "abs_len=0" && ! echo "$FS_OUT" | grep -q "abs_err=0" \
    && echo "$FS_OUT" | grep -q "remove=true gone=false" && [ "$FS_RC" = 0 ] \
    && ok wasi_fs_preopen_roundtrip || { bad wasi_fs_preopen_roundtrip; echo "rc=$FS_RC out=$FS_OUT"; }
[ ! -f "$TMP/sandbox/note.txt" ] && ok wasi_fs_remove_on_host || bad wasi_fs_remove_on_host
# nested relative path under preopen
printf '@fs fn main() -> i64 { let s = fs_read_to_string("sub/inner.txt"); println(s.as_str()); return 0; }\n' > "$TMP/fsnested.ail"
"$BIN" build --target wasm32-wasi "$TMP/fsnested.ail" -o "$TMP/fsnested.wasm" 2>/dev/null
NESTED=$(AIL_WASI_PREOPEN="$TMP/sandbox" node --no-warnings tools/wasi/run.mjs "$TMP/fsnested.wasm" 2>/dev/null)
[ "$NESTED" = "nested data" ] && ok wasi_fs_nested_path || { bad wasi_fs_nested_path; echo "$NESTED"; }
# no preopen: graceful failure, no trap, exit 0
NOPRE=$(node --no-warnings tools/wasi/run.mjs "$TMP/fsprobe.wasm" 2>/dev/null); NOPRE_RC=$?
echo "$NOPRE" | grep -q "write=false" && [ "$NOPRE_RC" = 0 ] \
    && ok wasi_fs_no_preopen_graceful || { bad wasi_fs_no_preopen_graceful; echo "rc=$NOPRE_RC out=$NOPRE"; }
# std::fs import now allowed on wasi (capability comes from host preopen)
printf 'use std::fs;\n@fs fn main() -> i64 { let s = read_to_string("sub/inner.txt"); println(s.as_str()); return 0; }\n' > "$TMP/fsstd.ail"
if "$BIN" build --target wasm32-wasi "$TMP/fsstd.ail" -o "$TMP/fsstd.wasm" 2>"$TMP/build.err"; then
    STD_OUT=$(AIL_WASI_PREOPEN="$TMP/sandbox" node --no-warnings tools/wasi/run.mjs "$TMP/fsstd.wasm" 2>/dev/null)
    [ "$STD_OUT" = "nested data" ] && ok wasi_std_fs_import || { bad wasi_std_fs_import; echo "$STD_OUT"; }
else
    bad wasi_std_fs_import; cat "$TMP/build.err"
fi

# --- deny-by-default: unsupported capability = E0603, no .wasm --------
deny() {
    # $1 name, $2 source, $3 substring expected in diagnostic
    printf '%s\n' "$2" > "$TMP/deny.ail"
    rm -f "$TMP/deny.wasm"
    OUT=$("$BIN" build --target wasm32-wasi "$TMP/deny.ail" -o "$TMP/deny.wasm" 2>&1); RC=$?
    if [ "$RC" != 0 ] && [ ! -f "$TMP/deny.wasm" ] \
        && echo "$OUT" | grep -q "E0603" && echo "$OUT" | grep -q "$3"; then
        ok "deny_$1"
    else
        bad "deny_$1"; echo "rc=$RC out=$OUT"
    fi
}
deny net '@net fn main() -> i64 { let fd = net_tcp_connect("127.0.0.1", 80, 1000); return fd; }' "net"
deny proc_run '@proc fn main() -> i64 { return proc_run("true"); }' "proc_run"
deny spawn 'fn main() -> i64 { spawn { println("x"); } return 0; }' "spawn"
deny extern 'extern "C" fn puts(s: str) -> i32;
@unsafe fn main() -> i64 { puts("ok"); return 0; }' "extern"
deny tensor 'fn main() -> i64 { let t = tensor_zeros(2, 2); println(tensor_sum(t)); return 0; }' "tensor"
deny libm 'fn main() -> i64 { println(sin(1.0)); return 0; }' "sin"
deny arena '@unsafe fn main() -> i64 { let a = arena_new(1024); return 0; }' "arena"

# emit-c --target validates too (diagnostic before any C is written)
printf '@net fn main() -> i64 { let fd = net_tcp_connect("127.0.0.1", 80, 1000); return fd; }\n' > "$TMP/deny.ail"
OUT=$("$BIN" emit-c --target wasm32-wasi "$TMP/deny.ail" 2>&1); RC=$?
[ "$RC" != 0 ] && echo "$OUT" | grep -q "E0603" && ok emit_c_target_validates || { bad emit_c_target_validates; echo "$OUT"; }
OUT=$("$BIN" emit-c --target wasm32-wasi "$TMP/hello.ail" 2>&1); RC=$?
[ "$RC" = 0 ] && echo "$OUT" | grep -q "ail_println_str" && ok emit_c_target_ok || bad emit_c_target_ok

# unknown target is an error naming the supported set
OUT=$("$BIN" build --target wasm64 "$TMP/hello.ail" -o "$TMP/x.wasm" 2>&1); RC=$?
[ "$RC" != 0 ] && echo "$OUT" | grep -q "wasm32-wasi" && ok unknown_target_rejected || { bad unknown_target_rejected; echo "$OUT"; }

# native build unaffected
"$BIN" build "$TMP/hello.ail" -o "$TMP/hello_native" 2>/dev/null \
    && [ "$("$TMP/hello_native")" = "$HELLO_NATIVE" ] && ok native_build_unaffected || bad native_build_unaffected

[ "$FAIL" = 0 ] && echo "ALL WASI TESTS PASSED" || echo "WASI TESTS FAILED"
exit "$FAIL"
