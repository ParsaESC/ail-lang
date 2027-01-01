#!/usr/bin/env python3
"""Cross-host WASI verification: same .wasm, three preview1 hosts.

Hosts: Node's WASI host (tools/wasi/run.mjs), wasmtime via its Python
API (tools/wasi/run_wasmtime.py, `pip install wasmtime`), and the
browser playground shim (playground/wasi-shim.mjs via
tests-rs/wasi_shim_run.mjs, headless under Node -- this is NOT a real
browser). Every case must agree on stdout, stderr and exit code across
all three hosts, including @fs sandbox denial (../absolute escape,
no-preopen graceful failure) and @env args/env.

Prebuilt playground examples always run. Extra probes (exit codes,
panic, fs roundtrip, sleep, compute) are built with ailc-rs when the
binary and clang-wasm32 are available; otherwise they are skipped with
a note. Run by tests-rs/check_wasmtime.sh, which skips cleanly when no
Python with the wasmtime package is available.
"""
import os
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
NODE = shutil.which("node")
WASMTIME_PY = os.environ.get("AIL_WASMTIME_PYTHON") or sys.executable

fail = 0
count = 0


def ok(name, cond, extra=""):
    global fail, count
    count += 1
    print(f"{'ok  ' if cond else 'FAIL'} {name}" + ("" if cond else f" {extra}"))
    if not cond:
        fail = 1


def run_host(host, wasm, args, env, preopen_dir):
    """Return (exit_code, stdout, stderr, sorted preopen listing)."""
    e = {"PATH": os.environ.get("PATH", "")}
    e.update(env)
    if preopen_dir:
        e["AIL_WASI_PREOPEN"] = preopen_dir
    if host == "node":
        cmd = [NODE, "--no-warnings", "tools/wasi/run.mjs", wasm, *args]
    elif host == "wasmtime":
        cmd = [WASMTIME_PY, "tools/wasi/run_wasmtime.py", wasm, *args]
    else:  # shim
        cmd = [NODE, "--no-warnings", "tests-rs/wasi_shim_run.mjs", wasm, *args]
    p = subprocess.run(cmd, cwd=ROOT, env=e, capture_output=True, text=True,
                       timeout=60)
    listing = []
    if preopen_dir:
        for base, _dirs, files in os.walk(preopen_dir):
            for f in files:
                listing.append(os.path.relpath(os.path.join(base, f), preopen_dir))
        listing.sort()
    return p.returncode, p.stdout, p.stderr, listing


def case(name, wasm, args=(), env=None, seed=None, expect_stdout=None):
    """seed: None = no preopen; dict relpath->content = granted preopen.
    A 'secret.txt' is always placed OUTSIDE the preopen to prove escapes
    cannot read it."""
    results = {}
    for host in ("node", "wasmtime", "shim"):
        with tempfile.TemporaryDirectory() as td:
            preopen = None
            if seed is not None:
                preopen = os.path.join(td, "sandbox")
                os.makedirs(preopen)
                for rel, content in seed.items():
                    p = os.path.join(preopen, rel)
                    os.makedirs(os.path.dirname(p), exist_ok=True)
                    with open(p, "w") as fh:
                        fh.write(content)
                with open(os.path.join(td, "secret.txt"), "w") as fh:
                    fh.write("top secret")
            results[host] = run_host(host, wasm, list(args), env or {}, preopen)
    base = results["node"]
    for host in ("wasmtime", "shim"):
        ok(f"{name}_{host}_matches_node", results[host] == base,
           f"node={base!r} {host}={results[host]!r}")
    if expect_stdout is not None:
        ok(f"{name}_stdout", base[1] == expect_stdout, f"got {base[1]!r}")
    ok(f"{name}_no_secret_leak", "top secret" not in base[1], base[1])
    return base


def build_probe(tmp, name, src):
    ail = os.path.join(tmp, name + ".ail")
    wasm = os.path.join(tmp, name + ".wasm")
    with open(ail, "w") as fh:
        fh.write(src)
    p = subprocess.run(["./ailc-rs/target/ailc-rs", "build", "--target",
                        "wasm32-wasi", ail, "-o", wasm],
                       cwd=ROOT, capture_output=True, text=True, timeout=120)
    if p.returncode != 0:
        ok(f"build_{name}", False, p.stderr)
        return None
    return wasm


def main():
    ex = "playground/wasi-examples"
    case("example_compute", f"{ex}/compute.wasm",
         expect_stdout='fib20=6765\nvec_sum=42\n'
                       'json_builder={"lang":"ail","answer":42} valid=true\n')
    case("example_env_args", f"{ex}/env_args.wasm", args=["--demo"],
         env={"AIL_DEMO": "playground"},
         expect_stdout="argc=2\narg1=--demo\nAIL_DEMO=playground\nhas_demo=true\n")
    case("example_env_missing", f"{ex}/env_args.wasm", args=["x"],
         expect_stdout="argc=2\narg1=x\nAIL_DEMO=\nhas_demo=false\n")
    case("example_fs_preopen", f"{ex}/fs_sandbox.wasm",
         seed={"note.txt": "seeded by host\n"},
         expect_stdout="seed=seeded by host\nroundtrip=written in sandbox\n"
                       "listed=2\nescape_denied=true\nabs_denied=true\n"
                       "removed=true\n")
    case("example_fs_no_preopen", f"{ex}/fs_sandbox.wasm",
         expect_stdout="no_preopen_graceful=true\n")

    bin_ok = os.path.isfile(os.path.join(ROOT, "ailc-rs/target/ailc-rs"))
    clang_ok = shutil.which("clang") and "wasm32" in subprocess.run(
        ["clang", "--print-targets"], capture_output=True, text=True).stdout
    if not (bin_ok and clang_ok):
        print("SKIP built probes: ailc-rs binary or clang-wasm32 unavailable")
    else:
        with tempfile.TemporaryDirectory() as tmp:
            probes = {
                "exit7": 'fn main() -> i64 { println("bye"); return 7; }\n',
                "proc_exit3": '@proc fn main() -> i64 { println("stop"); proc_exit(3); return 0; }\n',
                "panic": "fn main() -> i64 { let x = 9223372036854775807; println(x + 1); return 0; }\n",
                "sleep": "fn main() -> i64 { let t0 = time_monotonic_ms(); time_sleep_ms(30); "
                         "assert(time_monotonic_ms() - t0 >= 20, \"sleep elapsed\"); "
                         "println(\"sleep_ok\"); return 0; }\n",
                "fsprobe": """@fs fn main() -> i64 {
    let w = fs_try_write_string("note.txt", "hello wasi fs");
    println(f"write={w} err={fs_last_error()}");
    let s = fs_try_read_to_string("note.txt");
    println(f"read={s.as_str()} err={fs_last_error()}");
    println(f"exists={fs_exists(\\"note.txt\\")} missing={fs_exists(\\"nope.txt\\")}");
    let names = fs_try_list_dir(".");
    println(f"list_len={vec_str_len(&names)} err={fs_last_error()}");
    let esc = fs_try_read_to_string("../secret.txt");
    println(f"escape_len={esc.len()} escape_err={fs_last_error()}");
    let abs = fs_try_read_to_string("/etc/passwd");
    println(f"abs_len={abs.len()} abs_err={fs_last_error()}");
    println(f"remove={fs_try_remove(\\"note.txt\\")} gone={fs_exists(\\"note.txt\\")}");
    return 0;
}
""",
            }
            built = {n: build_probe(tmp, n, s) for n, s in probes.items()}
            if built["exit7"]:
                r = case("probe_exit7", built["exit7"], expect_stdout="bye\n")
                ok("probe_exit7_code", r[0] == 7, str(r))
            if built["proc_exit3"]:
                r = case("probe_proc_exit3", built["proc_exit3"],
                         expect_stdout="stop\n")
                ok("probe_proc_exit3_code", r[0] == 3, str(r))
            if built["panic"]:
                r = case("probe_panic", built["panic"], expect_stdout="")
                ok("probe_panic_code_stderr",
                   r[0] == 1 and "AIL PANIC" in r[2], str(r))
            if built["sleep"]:
                case("probe_sleep", built["sleep"], expect_stdout="sleep_ok\n")
            if built["fsprobe"]:
                case("probe_fs_preopen", built["fsprobe"],
                     seed={"sub/inner.txt": "nested data"})
                case("probe_fs_no_preopen", built["fsprobe"])

    print(f"cross-host checks: {count}")
    if fail:
        print("WASI CROSS-HOST TESTS FAILED")
        return 1
    print("ALL WASI CROSS-HOST TESTS PASSED")
    return 0


if __name__ == "__main__":
    sys.exit(main())
