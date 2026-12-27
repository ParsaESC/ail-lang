"""AIL v4.11.0 — Phase 2 Completion: Reverse-Mode AD, Windows .exe & Full 1,000+ Differential Parity Harness.

Covers:
1. Reverse-mode AD (`AilTape` + all `ad_*` builtins) with central finite-difference gradient check
   (`max_err < 1e-5`) and 0 leaks / 0 UB under ASan/LSan/UBSan.
2. Windows `.exe` suffix handling in `ailc-rs/ailc-cli/src/main.rs` (`build` and `run`).
3. Repository-wide `check` parity across ALL `.ail` files in `examples/`, `tools/`, `frameworks/`, `stdlib/`,
   plus end-to-end `build`/`run` execution parity on runnable examples and `tools/ail_kv/main.ail --self-test`.
4. Seeded generator running 1,050 randomized valid & negative AIL programs comparing Python `ailc` vs
   Rust `ailc-rs` (diagnostic class / exit code / stdout parity).
5. Binary size (`< 5 MB`) and median cold-start `check` latency (`< 5 ms`) gates.
"""

from concurrent.futures import ThreadPoolExecutor
import json
import os
import random
import statistics
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from ailc.api import CompileError, LANGUAGE_VERSION
from ailc.pipeline import CompilerPipeline

AILC_RS = ROOT / "ailc-rs" / "target" / "ailc-rs"
RUNTIME_INC = ROOT / "runtime" / "include"


def _rs_check_file(path: Path):
    r = subprocess.run(
        [str(AILC_RS), "check", "--compact-json", str(path)],
        cwd=str(ROOT),
        capture_output=True,
        text=True,
    )
    codes = set()
    try:
        data = json.loads(r.stdout.strip().splitlines()[-1])
        for e in data.get("e", []):
            c = e.get("c")
            if c:
                codes.add(c)
    except Exception:
        pass
    return r.returncode == 0, codes, r.stdout.strip()


def _py_check_source(src: str):
    try:
        CompilerPipeline().compile_source(src, filename="<fuzz>.ail", target="native")
        return True, set()
    except CompileError as exc:
        return False, {d.code for d in exc.diagnostics}


def _gen_randomized_programs(seed: int = 41100, count: int = 1050):
    rng = random.Random(seed)
    cases = []
    for i in range(count):
        bucket = i % 10
        if bucket == 0:
            # Valid arithmetic + loops
            a, b, n = rng.randint(1, 30), rng.randint(1, 20), rng.randint(2, 12)
            src = (
                f"fn main() -> i64 {{\n"
                f"    let mut acc: i64 = {a};\n"
                f"    for k in 0..{n} {{ acc += k * {b}; }}\n"
                f"    println(acc);\n"
                f"    return 0;\n"
                f"}}\n"
            )
            cases.append(("valid_arith_loop", True, None, src))
        elif bucket == 1:
            # Valid struct + ADT + exhaustive match + Option/Result
            x, y = rng.randint(1, 50), rng.randint(1, 50)
            src = (
                f"struct Pt {{ x: i64, y: i64 }}\n"
                f"enum Op {{ Add(i64), Zero }}\n"
                f"fn eval(o: Op, p: Pt) -> i64 {{\n"
                f"    return match o {{\n"
                f"        Op::Add(k) => p.x + p.y + k,\n"
                f"        Op::Zero => 0,\n"
                f"    }};\n"
                f"}}\n"
                f"fn main() -> i64 {{\n"
                f"    let p: Pt = Pt {{ x: {x}, y: {y} }};\n"
                f"    let v: i64 = eval(Op::Add({rng.randint(1, 9)}), p);\n"
                f"    println(v);\n"
                f"    return 0;\n"
                f"}}\n"
            )
            cases.append(("valid_adt_match", True, None, src))
        elif bucket == 2:
            # Valid capturing closure + HOF filter/map/fold
            th = rng.randint(1, 4)
            sc = rng.randint(2, 7)
            src = (
                f"fn main() -> i64 {{\n"
                f"    let v: VecI64 = [1, 2, 3, 4, 5, 6];\n"
                f"    let th: i64 = {th};\n"
                f"    let sc: i64 = {sc};\n"
                f"    let s: i64 = v.filter(|x: i64| -> bool {{ x > th }})"
                f".map(|x: i64| -> i64 {{ x * sc }})"
                f".fold(0, |a: i64, b: i64| -> i64 {{ a + b }});\n"
                f"    println(s);\n"
                f"    return 0;\n"
                f"}}\n"
            )
            cases.append(("valid_closure_hof", True, None, src))
        elif bucket == 3:
            # Valid owned String / VecStr / MapI64 + f-string
            val = rng.randint(10, 999)
            tag = f"k{i}"
            src = (
                f"fn main() -> i64 {{\n"
                f"    let mut s: String = string_new(\"hi_\");\n"
                f"    s.push_str(\"{tag}\");\n"
                f"    let mut m: MapI64 = map_i64_new();\n"
                f"    m.set(\"{tag}\", {val});\n"
                f"    let mut vs: VecStr = [\"a\", \"b\"];\n"
                f"    vs.push(\"{tag}\");\n"
                f"    let mv: i64 = m.get(\"{tag}\");\n"
                f"    println(f\"{{s.as_str()}}:{{mv}}:{{vs.len()}}\");\n"
                f"    return 0;\n"
                f"}}\n"
            )
            cases.append(("valid_owned_collections", True, None, src))
        elif bucket == 4:
            # Valid @pre / @post contract
            x = rng.randint(1, 50)
            src = (
                f"@pre(n > 0)\n"
                f"@post(result >= n)\n"
                f"fn bump(n: i64) -> i64 {{ return n + {rng.randint(1, 10)}; }}\n"
                f"fn main() -> i64 {{ println(bump({x})); return 0; }}\n"
            )
            cases.append(("valid_contract", True, None, src))
        elif bucket == 5:
            # Negative E0401: use-after-move (including inside f-string!)
            if i % 2 == 0:
                src = (
                    "fn main() -> i64 {\n"
                    "    let v: VecI64 = vec_i64_new();\n"
                    "    let _w: VecI64 = v;\n"
                    "    println(f\"{v.len()}\");\n"
                    "    return 0;\n"
                    "}\n"
                )
            else:
                src = (
                    "fn main() -> i64 {\n"
                    "    let s: String = string_new(\"abc\");\n"
                    "    let _t: String = s;\n"
                    "    println(s.len());\n"
                    "    return 0;\n"
                    "}\n"
                )
            cases.append(("neg_E0401_move", False, "E0401", src))
        elif bucket == 6:
            # Negative E0402: double mutable borrow
            src = (
                "fn main() -> i64 {\n"
                f"    let mut x: i64 = {rng.randint(1, 9)};\n"
                "    let r1: &mut i64 = &mut x;\n"
                "    let r2: &mut i64 = &mut x;\n"
                "    let _u1: &mut i64 = r1;\n"
                "    let _u2: &mut i64 = r2;\n"
                "    return 0;\n"
                "}\n"
            )
            cases.append(("neg_E0402_borrow", False, "E0402", src))
        elif bucket == 7:
            # Negative E0403: mutate immutable variable
            src = (
                "fn main() -> i64 {\n"
                f"    let x: i64 = {rng.randint(1, 9)};\n"
                "    x = x + 1;\n"
                "    return x;\n"
                "}\n"
            )
            cases.append(("neg_E0403_immut", False, "E0403", src))
        elif bucket == 8:
            # Negative E0603: non-Copy owned collection captured by closure
            src = (
                "fn main() -> i64 {\n"
                "    let m: MapI64 = map_i64_new();\n"
                "    let v: VecI64 = [1, 2, 3];\n"
                "    let _r: VecI64 = v.map(|x: i64| -> i64 { x + m.len() });\n"
                "    return 0;\n"
                "}\n"
            )
            cases.append(("neg_E0603_capture", False, "E0603", src))
        else:
            # Negative E0202 / E0203 / E0204
            sub = (i // 10) % 3
            if sub == 0:
                src = f"fn main() -> i64 {{ return missing_fn_{i}(1); }}\n"
                cases.append(("neg_E0202_undef", False, "E0202", src))
            elif sub == 1:
                src = "fn add2(a: i64, b: i64) -> i64 = a + b;\nfn main() -> i64 { return add2(1); }\n"
                cases.append(("neg_E0203_arity", False, "E0203", src))
            else:
                src = (
                    "enum Color { Red, Green, Blue }\n"
                    "fn code(c: Color) -> i64 {\n"
                    "    return match c { Color::Red => 1, Color::Green => 2 };\n"
                    "}\n"
                    "fn main() -> i64 { return code(Color::Red); }\n"
                )
                cases.append(("neg_E0204_match", False, "E0204", src))
    return cases


class TestV411AilcRsParity(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not AILC_RS.is_file():
            res = subprocess.run(["sh", str(ROOT / "ailc-rs" / "build.sh")], capture_output=True, text=True)
            if res.returncode != 0:
                raise RuntimeError(f"ailc-rs build.sh failed:\n{res.stderr}")

    def test_01_reverse_mode_ad_finite_diff_and_asan_clean(self):
        """WS1.1: All reverse-mode AD builtins + central finite-difference check (max_err < 1e-5) + 0 leaks ASan."""
        src = """
fn eval_loss(w00: f64, w01: f64, w10: f64, w11: f64) -> f64 {
    let t: Tape = ad_tape_new();
    let mut x: Tensor = tensor_zeros(1, 2);
    tensor_set(x, 0, 0, 0.7);
    tensor_set(x, 0, 1, -0.4);
    let mut w: Tensor = tensor_zeros(2, 2);
    tensor_set(w, 0, 0, w00);
    tensor_set(w, 0, 1, w01);
    tensor_set(w, 1, 0, w10);
    tensor_set(w, 1, 1, w11);
    let mut b: Tensor = tensor_zeros(1, 2);
    tensor_set(b, 0, 0, 0.15);
    tensor_set(b, 0, 1, -0.25);
    let mut s: Tensor = tensor_zeros(1, 2);
    tensor_set(s, 0, 0, 1.3);
    tensor_set(s, 0, 1, 0.8);
    let mut tgt: Tensor = tensor_zeros(1, 2);
    tensor_set(tgt, 0, 0, 0.5);
    tensor_set(tgt, 0, 1, 0.2);

    let nx: i64 = ad_var(t, x, false);
    let nw: i64 = ad_var(t, w, true);
    let nb: i64 = ad_var(t, b, false);
    let ns: i64 = ad_var(t, s, false);
    let nt: i64 = ad_var(t, tgt, false);

    let mm: i64 = ad_matmul(t, nx, nw);
    let added: i64 = ad_add(t, mm, nb);
    let act: i64 = ad_tanh(t, added);
    let scaled: i64 = ad_mul(t, act, ns);
    let rel: i64 = ad_relu(t, scaled);
    let diff: i64 = ad_sub(t, rel, nt);
    let l1: i64 = ad_mse(t, diff, nt);
    let l2: i64 = ad_sum(t, diff);
    let loss: i64 = ad_add(t, l1, l2);
    let v: f64 = ad_scalar(t, loss);
    ad_tape_free(t);
    return v;
}

fn main() -> i64 {
    let w00: f64 = 0.6;
    let w01: f64 = -0.3;
    let w10: f64 = -0.5;
    let w11: f64 = 0.9;

    let t: Tape = ad_tape_new();
    let mut x: Tensor = tensor_zeros(1, 2);
    tensor_set(x, 0, 0, 0.7);
    tensor_set(x, 0, 1, -0.4);
    let mut w: Tensor = tensor_zeros(2, 2);
    tensor_set(w, 0, 0, w00);
    tensor_set(w, 0, 1, w01);
    tensor_set(w, 1, 0, w10);
    tensor_set(w, 1, 1, w11);
    let mut b: Tensor = tensor_zeros(1, 2);
    tensor_set(b, 0, 0, 0.15);
    tensor_set(b, 0, 1, -0.25);
    let mut s: Tensor = tensor_zeros(1, 2);
    tensor_set(s, 0, 0, 1.3);
    tensor_set(s, 0, 1, 0.8);
    let mut tgt: Tensor = tensor_zeros(1, 2);
    tensor_set(tgt, 0, 0, 0.5);
    tensor_set(tgt, 0, 1, 0.2);

    let nx: i64 = ad_var(t, x, false);
    let nw: i64 = ad_var(t, w, true);
    let nb: i64 = ad_var(t, b, false);
    let ns: i64 = ad_var(t, s, false);
    let nt: i64 = ad_var(t, tgt, false);

    let mm: i64 = ad_matmul(t, nx, nw);
    let added: i64 = ad_add(t, mm, nb);
    let act: i64 = ad_tanh(t, added);
    let scaled: i64 = ad_mul(t, act, ns);
    let rel: i64 = ad_relu(t, scaled);
    let diff: i64 = ad_sub(t, rel, nt);
    let l1: i64 = ad_mse(t, diff, nt);
    let l2: i64 = ad_sum(t, diff);
    let loss: i64 = ad_add(t, l1, l2);

    ad_zero_grad(t);
    ad_backward(t, loss);
    let g: Tensor = ad_grad(t, nw);

    let eps: f64 = 1e-6;
    let fd00: f64 = (eval_loss(w00 + eps, w01, w10, w11) - eval_loss(w00 - eps, w01, w10, w11)) / (2.0 * eps);
    let fd01: f64 = (eval_loss(w00, w01 + eps, w10, w11) - eval_loss(w00, w01 - eps, w10, w11)) / (2.0 * eps);
    let fd10: f64 = (eval_loss(w00, w01, w10 + eps, w11) - eval_loss(w00, w01, w10 - eps, w11)) / (2.0 * eps);
    let fd11: f64 = (eval_loss(w00, w01, w10, w11 + eps) - eval_loss(w00, w01, w10, w11 - eps)) / (2.0 * eps);

    assert_near(tensor_get(g, 0, 0), fd00, 1e-5);
    assert_near(tensor_get(g, 0, 1), fd01, 1e-5);
    assert_near(tensor_get(g, 1, 0), fd10, 1e-5);
    assert_near(tensor_get(g, 1, 1), fd11, 1e-5);

    ad_sgd_step(t, nw, 0.05);
    ad_tape_free(t);
    println("reverse_ad_fd_ok");
    return 0;
}
"""
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "rev_ad.ail"
            p.write_text(src, encoding="utf-8")
            out_bin = Path(td) / "rev_ad_bin"
            env = os.environ.copy()
            env["AIL_CC_FLAGS"] = "-fsanitize=address,undefined,leak -g"
            b = subprocess.run(
                [str(AILC_RS), "build", str(p), "-o", str(out_bin)],
                cwd=str(ROOT),
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(b.returncode, 0, f"Reverse AD build failed:\n{b.stdout}\n{b.stderr}")
            env["ASAN_OPTIONS"] = "detect_leaks=1"
            env["UBSAN_OPTIONS"] = "print_stacktrace=1:halt_on_error=1"
            r = subprocess.run([str(out_bin)], env=env, capture_output=True, text=True, timeout=30)
            self.assertEqual(r.returncode, 0, f"Reverse AD ASan/FD failed:\n{r.stderr}")
            self.assertEqual(r.stdout.strip(), "reverse_ad_fd_ok")

    def test_02_windows_exe_suffix_in_cli(self):
        """WS1.2: Verify cfg!(windows) .exe suffix handling in both build and run modes."""
        cli_src = (ROOT / "ailc-rs" / "ailc-cli" / "src" / "main.rs").read_text(encoding="utf-8")
        self.assertIn('if cfg!(windows) { p.with_extension("exe") } else { p.with_extension("") }', cli_src)
        self.assertIn('stem.with_extension(if cfg!(windows) { "exe" } else { "out" })', cli_src)

    def test_03_repo_wide_check_and_execution_parity(self):
        """WS2.1: Full check parity across all 55 repo .ail files + build/run parity on executable targets."""
        files = []
        for d in ("examples", "tools", "frameworks", "stdlib"):
            p = ROOT / d
            if p.is_dir():
                files.extend(sorted(p.rglob("*.ail")))
        self.assertGreaterEqual(len(files), 50)

        for f in files:
            py_r = subprocess.run(
                [sys.executable, "-m", "ailc.cli", "check", "--json", "--compact", str(f)],
                cwd=str(ROOT),
                capture_output=True,
                text=True,
            )
            rs_ok, _, rs_out = _rs_check_file(f)
            self.assertEqual(
                py_r.returncode == 0,
                rs_ok,
                f"Check parity mismatch on {f}: py_rc={py_r.returncode} rs_ok={rs_ok}\npy={py_r.stdout}\nrs={rs_out}",
            )

        # Executable build/run parity across representative repo examples + flagship tool
        exec_targets = [
            (ROOT / "examples" / "01_hello_world" / "main.ail", []),
            (ROOT / "examples" / "15_windows_kmdf_driver" / "main.ail", []),
            (ROOT / "examples" / "16_windows_dx12_game" / "main.ail", []),
            (ROOT / "examples" / "06_mlp_autodiff" / "main.ail", []),
            (ROOT / "examples" / "13_windows_winui_app" / "main.ail", []),
            (ROOT / "examples" / "14_windows_service" / "main.ail", []),
            (ROOT / "examples" / "17_cross_platform_app" / "main.ail", []),
            (ROOT / "examples" / "18_fullstack_web" / "main.ail", []),
            (ROOT / "examples" / "19_ai_inference_server" / "main.ail", []),
            (ROOT / "tools" / "ail_kv" / "main.ail", ["--self-test"]),
        ]
        with tempfile.TemporaryDirectory() as td:
            for src_p, run_args in exec_targets:
                stem = src_p.parent.name + "_" + src_p.stem
                py_bin = Path(td) / f"{stem}_py"
                rs_bin = Path(td) / f"{stem}_rs"
                py_b = subprocess.run(
                    [sys.executable, "-m", "ailc.cli", "build", str(src_p), "-o", str(py_bin)],
                    cwd=str(ROOT),
                    capture_output=True,
                    text=True,
                )
                rs_b = subprocess.run(
                    [str(AILC_RS), "build", str(src_p), "-o", str(rs_bin)],
                    cwd=str(ROOT),
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(py_b.returncode, 0, f"py build failed on {src_p}:\n{py_b.stderr}")
                self.assertEqual(rs_b.returncode, 0, f"rs build failed on {src_p}:\n{rs_b.stderr}")
                py_r = subprocess.run([str(py_bin)] + run_args, cwd=str(ROOT), capture_output=True, text=True, timeout=20)
                rs_r = subprocess.run([str(rs_bin)] + run_args, cwd=str(ROOT), capture_output=True, text=True, timeout=20)
                self.assertEqual(rs_r.returncode, py_r.returncode, f"rc mismatch on {src_p}")
                self.assertEqual(rs_r.stdout, py_r.stdout, f"stdout mismatch on {src_p}")

    def test_04_seeded_1050_randomized_differential_parity(self):
        """WS2.2: 1,050 seeded randomized valid & negative programs asserting Python vs Rust parity."""
        cases = _gen_randomized_programs(seed=41100, count=1050)
        self.assertGreaterEqual(len(cases), 1000)

        with tempfile.TemporaryDirectory() as td:
            td_p = Path(td)
            paths = []
            for idx, (_, _, _, src) in enumerate(cases):
                fp = td_p / f"fuzz_{idx:04d}.ail"
                fp.write_text(src, encoding="utf-8")
                paths.append(fp)

            # Run ailc-rs check in parallel threads across all 1,050 files
            with ThreadPoolExecutor(max_workers=8) as ex:
                rs_results = list(ex.map(_rs_check_file, paths))

            mismatches = []
            for idx, ((kind, exp_ok, exp_code, src), (rs_ok, rs_codes, rs_raw)) in enumerate(zip(cases, rs_results)):
                py_ok, py_codes = _py_check_source(src)
                if py_ok != rs_ok or py_ok != exp_ok:
                    mismatches.append((idx, kind, f"ok mismatch py={py_ok} rs={rs_ok} exp={exp_ok} rs_raw={rs_raw[:80]}"))
                elif exp_code is not None:
                    if exp_code not in py_codes or exp_code not in rs_codes:
                        mismatches.append((idx, kind, f"code mismatch exp={exp_code} py={py_codes} rs={rs_codes}"))

            self.assertEqual(mismatches, [], f"Found {len(mismatches)} parity mismatches (first 5): {mismatches[:5]}")

            # Also compile + run a stratified sample of valid randomized programs (1 from each valid bucket)
            for sample_idx in (0, 1, 2, 3, 4, 10, 11, 12, 13, 14):
                fp = paths[sample_idx]
                py_bin = td_p / f"s_{sample_idx}_py"
                rs_bin = td_p / f"s_{sample_idx}_rs"
                self.assertEqual(
                    subprocess.run([sys.executable, "-m", "ailc.cli", "build", str(fp), "-o", str(py_bin)], cwd=str(ROOT), capture_output=True).returncode,
                    0,
                )
                self.assertEqual(
                    subprocess.run([str(AILC_RS), "build", str(fp), "-o", str(rs_bin)], cwd=str(ROOT), capture_output=True).returncode,
                    0,
                )
                py_r = subprocess.run([str(py_bin)], capture_output=True, text=True, timeout=15)
                rs_r = subprocess.run([str(rs_bin)], capture_output=True, text=True, timeout=15)
                self.assertEqual(rs_r.returncode, py_r.returncode)
                self.assertEqual(rs_r.stdout, py_r.stdout)

    def test_05_binary_size_latency_and_version_gates(self):
        """WS2.3 & WS3: Binary size < 5 MB, median cold-start check < 5 ms, AIL_SPEC_MINI < 650 tokens."""
        size_bytes = AILC_RS.stat().st_size
        self.assertLess(size_bytes, 5 * 1024 * 1024, f"ailc-rs binary too large: {size_bytes:,} bytes")

        kv = ROOT / "tools" / "ail_kv" / "main.ail"
        cold_ms = []
        for _ in range(15):
            t0 = time.perf_counter()
            r = subprocess.run([str(AILC_RS), "check", "--compact-json", str(kv)], cwd=str(ROOT), capture_output=True, text=True)
            cold_ms.append((time.perf_counter() - t0) * 1000.0)
            self.assertEqual(r.returncode, 0)
        med_cold = statistics.median(cold_ms)
        self.assertLess(med_cold, 5.0, f"Median cold-start check latency too high: {med_cold:.2f} ms")

        spec = (ROOT / "AIL_SPEC_MINI.md").read_text(encoding="utf-8")
        self.assertLess(len(spec) // 4, 650)
        self.assertTrue(LANGUAGE_VERSION.startswith(("4.", "1.")))


if __name__ == "__main__":
    unittest.main()
