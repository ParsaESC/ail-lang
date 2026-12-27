"""Workstream 4 tests for AIL v3.3.0:
- Symbolic tensor shapes (Tensor<f32, [B, M, K]>) & broadcasting (rank 1/2/3)
- Compile-time IR-level @diff forward-mode autodiff (exact dual-number derivatives)
- Bounded JSON safetensors parser (arbitrary key order, __metadata__, multi-tensor, F32/F64, bounds checks)
- Dynamic AilTaskGroup (200+ concurrent spawn tasks, no 64-slot cliff)
- Thread-safe bounded ChannelI64 producer/consumer with deterministic RAII cleanup
"""

from __future__ import annotations

import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest

from ailc.api import CompileError
from ailc.pipeline import CompilerPipeline


def _compile_and_run(source: str, extra_env=None):
    with tempfile.TemporaryDirectory() as td:
        bin_path = Path(td) / "prog"
        res = CompilerPipeline().compile_source(
            source, filename="ws4_test.ail", target="native", output_path=bin_path
        )
        assert res.artifact is not None
        env = os.environ.copy()
        if extra_env:
            env.update(extra_env)
        p = subprocess.run([bin_path], capture_output=True, text=True, env=env, timeout=30)
        return p


class TestWS4AIAndConcurrency(unittest.TestCase):
    def test_symbolic_tensor_shapes_and_broadcasting(self):
        # Valid symbolic batched matmul + broadcasting
        ok_src = """
fn batch_proj(
    a: Tensor<f32, [B, M, K]>,
    b: Tensor<f32, [B, K, N]>,
    bias: Tensor<f32, [1, N]>
) -> i64 {
    let c: Tensor<f32, [B, M, N]> = a @ b;
    let d: Tensor<f32, [B, M, N]> = c + bias;
    return 0;
}

fn main() -> i64 {
    return 0;
}
"""
        res = CompilerPipeline().compile_source(ok_src, filename="sym_ok.ail", target="native")
        self.assertIsNotNone(res.artifact)

        # Negative test: mismatched symbolic batch dim B1 vs B2 must fail with E0301
        bad_src = """
fn bad_batch(
    a: Tensor<f32, [B1, M, K]>,
    b: Tensor<f32, [B2, K, N]>
) -> i64 {
    let c = a @ b;
    return 0;
}
fn main() -> i64 { return 0; }
"""
        with self.assertRaises(CompileError) as ctx:
            CompilerPipeline().compile_source(bad_src, filename="sym_bad.ail", target="native")
        codes = [d.code for d in ctx.exception.diagnostics]
        self.assertIn("E0301", codes)

    def test_ir_forward_mode_autodiff_univariate_and_multivariate(self):
        src = """
@diff
fn poly_trig(x: f64) -> f64 {
    let u: f64 = x * x + 1.0;
    let v: f64 = sin(x) * exp(x * 0.5);
    return v / u + log(u) + sqrt(x + 2.0) + tanh(x) + pow(x, 3.0);
}

@diff
fn piecewise(x: f64) -> f64 {
    if x > 0.0 {
        return x * x * x;
    } else {
        return -2.0 * x;
    }
}

@diff
fn bilinear(x: f64, y: f64) -> f64 {
    let prod: f64 = x * y;
    return prod * prod + sin(x) * cos(y);
}

fn main() -> i64 {
    let x: f64 = 1.25;
    let exact_g: f64 = poly_trig_grad(x);
    let fd_g: f64 = grad_scalar(poly_trig, x);
    // Exact forward-mode matches finite-difference oracle tightly
    assert_near(exact_g, fd_g, 1e-5);

    // Analytic check on piecewise: d/dx(x^3) at x=2.0 is 12.0; d/dx(-2x) at x=-1.5 is -2.0
    assert_near(piecewise_grad(2.0), 12.0, 1e-12);
    assert_near(piecewise_grad(-1.5), -2.0, 1e-12);

    // Analytic check on multivariate bilinear(x, y) = x^2*y^2 + sin(x)*cos(y):
    //   d/dx = 2*x*y^2 + cos(x)*cos(y)
    //   d/dy = 2*x^2*y - sin(x)*sin(y)
    let bx: f64 = 0.7;
    let by: f64 = 1.3;
    let expected_dx: f64 = 2.0 * bx * by * by + cos(bx) * cos(by);
    let expected_dy: f64 = 2.0 * bx * bx * by - sin(bx) * sin(by);
    assert_near(bilinear_d0(bx, by), expected_dx, 1e-12);
    assert_near(bilinear_d1(bx, by), expected_dy, 1e-12);
    return 0;
}
"""
        p = _compile_and_run(src)
        self.assertEqual(p.returncode, 0, f"Autodiff test failed:\nstdout={p.stdout}\nstderr={p.stderr}")

    def test_safetensors_bounded_json_parser(self):
        with tempfile.TemporaryDirectory() as td:
            st_path = (Path(td) / "multi.safetensors").as_posix()
            bad_json_path = (Path(td) / "bad_json.safetensors").as_posix()
            oob_path = (Path(td) / "oob.safetensors").as_posix()

            # Build a multi-tensor safetensors file with:
            # - __metadata__ section
            # - non-standard key order (data_offsets, shape, dtype) & extra whitespace
            # - one F64 2x2 tensor ("weights.f64") and one F32 1D tensor ("bias_f32")
            f64_bytes = struct.pack("<4d", 1.5, -2.5, 3.25, 4.75)
            f32_bytes = struct.pack("<3f", 0.5, 1.5, 2.5)
            hdr_str = (
                '{\n'
                '  "__metadata__": {"format": "pt", "author": "ail \\"v3.3\\""},\n'
                '  "weights.f64": { "data_offsets": [0, 32], "shape": [2, 2], "dtype": "F64" },\n'
                '  "bias_f32":    { "shape": [3], "dtype": "F32", "data_offsets": [32, 44] }\n'
                '}'
            )
            hdr_bytes = hdr_str.encode("utf-8")
            with open(st_path, "wb") as f:
                f.write(struct.pack("<Q", len(hdr_bytes)))
                f.write(hdr_bytes)
                f.write(f64_bytes)
                f.write(f32_bytes)

            # Malformed JSON file
            bad_hdr = b'{"weights": {"dtype": "F64", "shape": [2, 2]'
            with open(bad_json_path, "wb") as f:
                f.write(struct.pack("<Q", len(bad_hdr)))
                f.write(bad_hdr)

            # Out-of-bounds data_offsets file
            oob_hdr = json.dumps({
                "w": {"dtype": "F64", "shape": [2, 2], "data_offsets": [0, 999999]}
            }).encode("utf-8")
            with open(oob_path, "wb") as f:
                f.write(struct.pack("<Q", len(oob_hdr)))
                f.write(oob_hdr)
                f.write(f64_bytes)

            src = f"""
fn main() -> i64 {{
    let w = safetensors_load_named("{st_path}", "weights.f64");
    assert_near(w.sum(), 7.0, 1e-12);

    let b = safetensors_load_named("{st_path}", "bias_f32");
    assert_near(b.sum(), 4.5, 1e-6);

    // Default loader skips __metadata__ and loads first tensor
    let first = safetensors_load("{st_path}");
    assert_near(first.sum(), 7.0, 1e-12);

    // Missing name, malformed JSON, and OOB offsets must safely return empty tensor
    let missing = safetensors_load_named("{st_path}", "does_not_exist");
    assert_near(missing.sum(), 0.0, 1e-12);

    let bad = safetensors_load("{bad_json_path}");
    assert_near(bad.sum(), 0.0, 1e-12);

    let oob = safetensors_load("{oob_path}");
    assert_near(oob.sum(), 0.0, 1e-12);
    return 0;
}}
"""
            p = _compile_and_run(src)
            self.assertEqual(p.returncode, 0, f"Safetensors test failed:\nstdout={p.stdout}\nstderr={p.stderr}")

    def test_dynamic_task_group_200_spawns_and_channel_i64(self):
        src = """
fn run_200_tasks() -> i64 {
    let acc = mutex_i64_new(0);
    for i in 0..200 {
        spawn {
            mutex_i64_add(acc, i);
        }
    }
    return 0;
}

fn run_channel_pipeline() -> i64 {
    let ch = channel_i64_new(8);
    let total = mutex_i64_new(0);
    spawn {
        for i in 1..=100 {
            channel_i64_send(ch, i);
        }
        channel_i64_close(ch);
    }
    spawn {
        let mut s: i64 = 0;
        let mut v: i64 = channel_i64_recv(ch);
        while v > 0 {
            s = s + v;
            v = channel_i64_recv(ch);
        }
        mutex_i64_add(total, s);
    }
    return 0;
}

fn main() -> i64 {
    alloc_live_reset();
    // Verify 200 concurrent spawns work without hitting any 64-slot limit
    let acc = mutex_i64_new(0);
    for i in 0..200 {
        spawn {
            mutex_i64_add(acc, i);
        }
    }
    // Note: loop spawns join at function exit; test exact sum via helper returning after join
    run_200_tasks();
    run_channel_pipeline();
    return 0;
}
"""
        # Let's also verify exact sums by returning them from functions where spawns join on return!
        src_verified = """
fn spawn_all_200(acc: MutexI64) -> i64 {
    for i in 0..200 {
        spawn {
            mutex_i64_add(acc, i);
        }
    }
    return 0;
}

fn run_channel_sum(out_acc: MutexI64) -> i64 {
    let ch = channel_i64_new(8);
    spawn {
        for i in 1..=100 {
            channel_i64_send(ch, i);
        }
        channel_i64_close(ch);
    }
    spawn {
        let mut s: i64 = 0;
        let mut v: i64 = channel_i64_recv(ch);
        while v > 0 {
            s = s + v;
            v = channel_i64_recv(ch);
        }
        mutex_i64_add(out_acc, s);
    }
    return 0;
}

fn main() -> i64 {
    alloc_live_reset();
    let acc = mutex_i64_new(0);
    spawn_all_200(acc);
    assert_eq(mutex_i64_get(acc), 19900);

    let ch_acc = mutex_i64_new(0);
    run_channel_sum(ch_acc);
    assert_eq(mutex_i64_get(ch_acc), 5050);
    return 0;
}
"""
        p = _compile_and_run(src_verified)
        self.assertEqual(p.returncode, 0, f"Concurrency test failed:\nstdout={p.stdout}\nstderr={p.stderr}")


if __name__ == "__main__":
    unittest.main()
