"""AIL v4.10.0 — End-to-End Differential Execution Suite for `ailc-rs` MIR + ISO C11 Backend.

Compiles and executes representative AIL programs via BOTH `ailc-rs build` AND Python `ailc build`,
asserting:
1. Identical stdout and exit codes across every differential test case.
2. Zero warnings under strict `gcc -std=c11 -Wall -Wextra -Werror` (verified on `ailc-rs emit-c` output).
3. Zero memory leaks and zero undefined behavior under ASan/LSan/UBSan.
4. Zero dead duplicate closure env structs/functions on nested/chained closures.
5. `@pre`/`@post` contract enforcement in debug mode and clean stripping under `--release`.
"""

import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
AILC_RS = ROOT / "ailc-rs" / "target" / "ailc-rs"
RUNTIME_INC = ROOT / "runtime" / "include"


def _run_py_ailc_build(src_path: Path, out_bin: Path, release: bool = False) -> subprocess.CompletedProcess:
    cmd = [sys.executable, "-m", "ailc.cli", "build", str(src_path), "-o", str(out_bin)]
    if release:
        cmd.append("--release")
    return subprocess.run(cmd, cwd=str(ROOT), capture_output=True, text=True)


def _run_rs_build(
    src_path: Path,
    out_bin: Path,
    release: bool = False,
    asan: bool = False,
) -> subprocess.CompletedProcess:
    cmd = [str(AILC_RS), "build", str(src_path), "-o", str(out_bin)]
    if release:
        cmd.append("--release")
    env = os.environ.copy()
    if asan:
        env["AIL_CC_FLAGS"] = "-fsanitize=address,undefined,leak -g"
    return subprocess.run(cmd, cwd=str(ROOT), env=env, capture_output=True, text=True)


def _exec_bin(bin_path: Path, args=None, asan: bool = False) -> subprocess.CompletedProcess:
    env = os.environ.copy()
    if asan:
        env["ASAN_OPTIONS"] = "detect_leaks=1"
        env["UBSAN_OPTIONS"] = "print_stacktrace=1:halt_on_error=1"
    return subprocess.run(
        [str(bin_path)] + list(args or []),
        cwd=str(ROOT),
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )


class TestV410AilcRsCodegen(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not AILC_RS.is_file():
            res = subprocess.run(["sh", str(ROOT / "ailc-rs" / "build.sh")], capture_output=True, text=True)
            if res.returncode != 0:
                raise RuntimeError(f"ailc-rs build.sh failed:\n{res.stderr}")

    def _assert_differential(self, src: str, run_args=None, check_asan: bool = True, check_strict_c11: bool = True):
        with tempfile.TemporaryDirectory() as td:
            td_p = Path(td)
            ail_file = td_p / "prog.ail"
            ail_file.write_text(src, encoding="utf-8")

            # 1. Verify strict ISO C11 syntax-only compile on `emit-c` output
            if check_strict_c11:
                c_file = td_p / "emitted.c"
                ec = subprocess.run(
                    [str(AILC_RS), "emit-c", str(ail_file), "-o", str(c_file)],
                    cwd=str(ROOT),
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(ec.returncode, 0, f"emit-c failed:\n{ec.stdout}\n{ec.stderr}")
                gcc = subprocess.run(
                    ["gcc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-fsyntax-only", "-I", str(RUNTIME_INC), str(c_file)],
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(gcc.returncode, 0, f"Strict C11 check failed:\n{gcc.stderr}")

            # 2. Build & run with Python ailc
            py_bin = td_p / "py_out"
            py_b = _run_py_ailc_build(ail_file, py_bin)
            self.assertEqual(py_b.returncode, 0, f"Python ailc build failed:\n{py_b.stdout}\n{py_b.stderr}")
            py_r = _exec_bin(py_bin, run_args)

            # 3. Build & run with Rust ailc-rs
            rs_bin = td_p / "rs_out"
            rs_b = _run_rs_build(ail_file, rs_bin, asan=check_asan)
            self.assertEqual(rs_b.returncode, 0, f"ailc-rs build failed:\n{rs_b.stdout}\n{rs_b.stderr}")
            rs_r = _exec_bin(rs_bin, run_args, asan=check_asan)

            self.assertEqual(rs_r.returncode, py_r.returncode, f"Exit code mismatch: rs={rs_r.returncode} py={py_r.returncode}\nrs stderr: {rs_r.stderr}")
            self.assertEqual(rs_r.stdout, py_r.stdout, f"Stdout mismatch:\n--- rs ---\n{rs_r.stdout}\n--- py ---\n{py_r.stdout}")
            return rs_r

    def test_01_scalars_recursion_loops_fstrings(self):
        src = """
fn fib(n: i64) -> i64 {
    if n <= 1 {
        return n;
    }
    return fib(n - 1) + fib(n - 2);
}

fn main() -> i64 {
    let mut acc: i64 = 0;
    for i in 1..=10 {
        if i == 5 {
            continue;
        }
        acc += i;
    }
    let mut k: i64 = 0;
    while k < 4 {
        k += 1;
    }
    let mut hits: i64 = 0;
    loop {
        hits += 1;
        if hits == 3 {
            break;
        }
    }
    let f10: i64 = fib(10);
    println(f"fib={f10} acc={acc} k={k} hits={hits}");
    return 0;
}
"""
        r = self._assert_differential(src)
        self.assertEqual(r.stdout.strip(), "fib=55 acc=50 k=4 hits=3")

    def test_02_stdlib_h_collision_names(self):
        src = """
fn bsearch(x: i64) -> i64 = x * 2;
fn atoi(x: i64) -> i64 = x + 1;
fn qsort(x: i64) -> i64 = x - 3;
fn exit(x: i64) -> i64 = x * 3;
fn div(a: i64, b: i64) -> i64 = a / b;
fn rand(seed: i64) -> i64 = (seed * 1103515245 + 12345) % 1000;

fn main() -> i64 {
    let v: i64 = bsearch(10) + atoi(4) + qsort(8) + exit(2) + div(20, 4) + rand(7);
    println(v);
    return 0;
}
"""
        r = self._assert_differential(src)
        self.assertEqual(r.stdout.strip(), str(20 + 5 + 5 + 6 + 5 + ((7 * 1103515245 + 12345) % 1000)))

    def test_03_structs_adts_match_option_result_try(self):
        src = """
enum ErrKind {
    Neg,
    Zero,
}

enum Shape {
    Circle(i64),
    Rect(i64, i64),
    Empty,
}

struct Boxed {
    tag: str,
    val: i64,
}

fn safe_div(a: i64, b: i64) -> Result<i64, ErrKind> {
    if b == 0 {
        return Result::Err(ErrKind::Zero);
    }
    if b < 0 {
        return Result::Err(ErrKind::Neg);
    }
    return Result::Ok(a / b);
}

fn pipeline(a: i64, b: i64) -> Result<i64, ErrKind> {
    let q: i64 = safe_div(a, b)?;
    return Result::Ok(q * 10);
}

fn area(s: Shape) -> i64 {
    return match s {
        Shape::Circle(r) => r * r * 3,
        Shape::Rect(w, h) => w * h,
        Shape::Empty => 0,
    };
}

fn main() -> i64 {
    let bx: Boxed = Boxed { tag: "ok", val: 42 };
    let o: Option<i64> = Option::Some(bx.val);
    let ov: i64 = match o {
        Option::Some(x) => x + 1,
        Option::None => 0,
    };
    let a1: i64 = area(Shape::Circle(4));
    let a2: i64 = area(Shape::Rect(5, 6));
    let a3: i64 = area(Shape::Empty);
    let r1: Result<i64, ErrKind> = pipeline(24, 4);
    let r2: Result<i64, ErrKind> = pipeline(24, 0);
    let v1: i64 = match r1 {
        Result::Ok(x) => x,
        Result::Err(_) => -1,
    };
    let v2: i64 = match r2 {
        Result::Ok(x) => x,
        Result::Err(e) => match e {
            ErrKind::Zero => -99,
            ErrKind::Neg => -2,
        },
    };
    println(f"{bx.tag}:{ov}:{a1}:{a2}:{a3}:{v1}:{v2}");
    return 0;
}
"""
        r = self._assert_differential(src)
        self.assertEqual(r.stdout.strip(), "ok:43:48:30:0:60:-99")

    def test_04_capturing_closures_hof_no_dead_duplicates(self):
        src = """
fn main() -> i64 {
    let v: VecI64 = [1, 2, 3, 4, 5, 6];
    let threshold: i64 = 2;
    let scale: i64 = 10;
    let total: i64 = v
        .filter(|x: i64| -> bool { x > threshold })
        .map(|x: i64| -> i64 { x * scale })
        .fold(0, |acc: i64, x: i64| -> i64 { acc + x });
    let offset: i64 = 7;
    let add_off = |z: i64| -> i64 { z + offset };
    println(f"total={total} off={add_off(total)}");
    return 0;
}
"""
        # Verify emit-c has exact closure count (4 closures, 0 dead duplicates)
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "cl.ail"
            p.write_text(src, encoding="utf-8")
            ec = subprocess.run([str(AILC_RS), "emit-c", str(p)], cwd=str(ROOT), capture_output=True, text=True)
            self.assertEqual(ec.returncode, 0, ec.stderr)
            envs = re.findall(r"__ail_env_\d+;", ec.stdout)
            fns = re.findall(r"static [^\n]+ __ail_closure_\d+\(", ec.stdout)
            self.assertEqual(len(envs), 4, f"Expected 4 env structs, got {len(envs)}")
            self.assertEqual(len(fns), 4, f"Expected 4 closure fns, got {len(fns)}")

        r = self._assert_differential(src)
        self.assertEqual(r.stdout.strip(), "total=180 off=187")

    def test_05_owned_raii_string_vecstr_map_asan_clean(self):
        src = """
struct Holder {
    m: MapI64,
    label: String,
}

fn make_holder() -> Holder {
    let mut m: MapI64 = map_i64_new();
    m.set("alpha", 11);
    m.set("beta", 22);
    let mut s: String = string_new("hdr:");
    s.push_str("ok");
    return Holder { m: m, label: s };
}

fn main() -> i64 {
    let h: Holder = make_holder();
    let mut big: String = string_new("");
    for i in 0..100 {
        big.push_str("0123456789abcdef");
    }
    let mut vs: VecStr = ["one", "two", "three"];
    vs.push("four");
    let av: i64 = h.m.get("alpha");
    println(f"{h.label.as_str()} alpha={av} len={big.len()} vs={vs.len()}");
    return 0;
}
"""
        r = self._assert_differential(src, check_asan=True)
        self.assertEqual(r.stdout.strip(), "hdr:ok alpha=11 len=1600 vs=4")

    def test_06_stdlib_fs_json_net_loopback(self):
        with tempfile.TemporaryDirectory() as td:
            tmp_file = str(Path(td) / "sample.json")
            src = f"""
fn main() -> i64 {{
    let payload: str = "{{\\"user\\":\\"ada\\",\\"score\\":99}}";
    let ok_w: bool = fs_write_string("{tmp_file}", payload);
    assert(ok_w, "write");
    let loaded: String = fs_read_to_string("{tmp_file}");
    let valid: bool = json_is_valid(loaded.as_str());
    let u: String = json_get_str(loaded.as_str(), "user");
    let sc: i64 = json_get_i64(loaded.as_str(), "score");
    let _rm: bool = fs_remove("{tmp_file}");

    // TCP loopback on ephemeral port 0
    let srv: i64 = net_tcp_listen("127.0.0.1", 0);
    assert(srv >= 0, "listen");
    let port: i64 = net_tcp_local_port(srv);
    assert(port > 0, "port");
    let cli: i64 = net_tcp_connect("127.0.0.1", port, 2000);
    assert(cli >= 0, "connect");
    let acc: i64 = net_tcp_accept(srv, 2000);
    assert(acc >= 0, "accept");
    let sent: i64 = net_tcp_send(cli, "PING");
    assert(sent == 4, "send");
    let got: String = net_tcp_recv(acc, 64, 2000);
    net_tcp_close(cli);
    net_tcp_close(acc);
    net_tcp_close(srv);

    println(f"valid={{valid}} user={{u.as_str()}} score={{sc}} net={{got.as_str()}}");
    return 0;
}}
"""
            r = self._assert_differential(src, check_asan=True)
            self.assertEqual(r.stdout.strip(), "valid=true user=ada score=99 net=PING")

    def test_07_contracts_debug_vs_release(self):
        src = """
@pre(x > 0)
@post(result > 0)
fn positive_double(x: i64) -> i64 {
    return x * 2;
}

fn main() -> i64 {
    println(positive_double(-5));
    return 0;
}
"""
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "contract.ail"
            p.write_text(src, encoding="utf-8")

            # Debug build must trap @pre failure with non-zero exit
            dbg_r = subprocess.run([str(AILC_RS), "run", str(p)], cwd=str(ROOT), capture_output=True, text=True)
            self.assertNotEqual(dbg_r.returncode, 0, "Debug build should fail @pre contract")
            self.assertIn("contract_failure", dbg_r.stderr + dbg_r.stdout)

            # Release build must strip @pre/@post and exit 0 with -10
            rel_r = subprocess.run([str(AILC_RS), "run", "--release", str(p)], cwd=str(ROOT), capture_output=True, text=True)
            self.assertEqual(rel_r.returncode, 0, f"Release build should strip @pre:\n{rel_r.stderr}")
            self.assertEqual(rel_r.stdout.strip(), "-10")

    def test_08_diff_forward_mode_ad(self):
        src = """
@diff
fn cubic(x: f64) -> f64 {
    return x * x * x + 2.0 * x;
}

@diff
fn bilinear(x: f64, y: f64) -> f64 {
    return x * x * y + sin(x) * cos(y);
}

fn main() -> i64 {
    let g: f64 = cubic_grad(3.0);
    assert_near(g, 29.0, 1e-9);
    let fd: f64 = grad_scalar(cubic, 3.0);
    assert_near(g, fd, 1e-4);
    let dx: f64 = bilinear_d0(0.5, 1.2);
    let dy: f64 = bilinear_d1(0.5, 1.2);
    assert_near(dx, 2.0 * 0.5 * 1.2 + cos(0.5) * cos(1.2), 1e-9);
    assert_near(dy, 0.5 * 0.5 - sin(0.5) * sin(1.2), 1e-9);
    println("ad_ok");
    return 0;
}
"""
        r = self._assert_differential(src, check_asan=True)
        self.assertEqual(r.stdout.strip(), "ad_ok")

    def test_09_flagship_ail_kv_self_test_differential_and_asan(self):
        kv_src = ROOT / "tools" / "ail_kv" / "main.ail"
        with tempfile.TemporaryDirectory() as td:
            td_p = Path(td)
            py_bin = td_p / "kv_py"
            rs_bin = td_p / "kv_rs"

            py_b = _run_py_ailc_build(kv_src, py_bin)
            self.assertEqual(py_b.returncode, 0, py_b.stderr)
            py_r = _exec_bin(py_bin, ["--self-test"])

            rs_b = _run_rs_build(kv_src, rs_bin, asan=True)
            self.assertEqual(rs_b.returncode, 0, rs_b.stderr)
            rs_r = _exec_bin(rs_bin, ["--self-test"], asan=True)

            self.assertEqual(rs_r.returncode, 0, rs_r.stderr)
            self.assertEqual(rs_r.returncode, py_r.returncode)
            self.assertEqual(rs_r.stdout, py_r.stdout)
            self.assertIn('"self_test":"ok"', rs_r.stdout)

    def test_10_cli_run_and_frontend_error_exit_code(self):
        bad_src = """
fn main() -> i64 {
    let v: VecI64 = vec_i64_new();
    let w: VecI64 = v;
    println(v.len());
    return 0;
}
"""
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "bad_move.ail"
            p.write_text(bad_src, encoding="utf-8")
            r = subprocess.run([str(AILC_RS), "build", str(p)], cwd=str(ROOT), capture_output=True, text=True)
            self.assertEqual(r.returncode, 1)
            self.assertIn("E0401", r.stdout)


if __name__ == "__main__":
    unittest.main()
