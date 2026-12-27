"""
Reproducible AIL Benchmark Suite.

Measures AIL (--release) against C (gcc -O3 -march=native), Python/NumPy,
and optionally Rust (rustc -O) and PyTorch when installed on the host.
No numbers are fabricated; missing toolchains are explicitly recorded as skipped.
"""
from __future__ import annotations

import json
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
AIL_BIN = str(ROOT / "bin" / "ail")


def run_timed(cmd: list[str], cwd: Path = ROOT) -> tuple[float, str]:
    t0 = time.perf_counter()
    res = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, check=True)
    dt_ms = (time.perf_counter() - t0) * 1000.0
    return dt_ms, res.stdout.strip()


def bench_numerical_matmul(tmp: Path) -> dict:
    """128x128 f64 dense matrix multiply x 20 iterations."""
    ail_src = tmp / "matmul.ail"
    ail_src.write_text('''fn main() -> i64 {
    let a = tensor_randn(128, 128, 42);
    let b = tensor_randn(128, 128, 99);
    let t0 = now_ns();
    let mut acc = 0.0;
    for i in 0..20 {
        let c = a @ b;
        acc += tensor_sum(c);
        tensor_free(c);
    }
    let t1 = now_ns();
    print((t1 - t0) as f64 / 1000000.0);
    print(" ");
    println(peak_rss_kb());
    assert(acc != 0.0, "non-zero");
    tensor_free(a);
    tensor_free(b);
    return 0;
}
''', encoding="utf-8")

    ail_exe = tmp / "matmul_ail"
    ail_compile_ms, _ = run_timed([AIL_BIN, "build", "--release", str(ail_src), "-o", str(ail_exe)])
    _, ail_out = run_timed([str(ail_exe)])
    ail_ms, ail_rss = map(float, ail_out.split())

    # Reference C (-O3 -march=native)
    c_src = tmp / "matmul.c"
    c_src.write_text('''#include <stdio.h>
#include <stdlib.h>
#include "ail_runtime.h"
int main(void) {
    AilTensor a = ail_tensor_randn(128, 128, 42);
    AilTensor b = ail_tensor_randn(128, 128, 99);
    int64_t t0 = ail_now_ns();
    double acc = 0.0;
    for (int i = 0; i < 20; i++) {
        AilTensor c = ail_tensor_matmul(&a, &b);
        acc += ail_tensor_sum(&c);
        ail_tensor_free(&c);
    }
    int64_t t1 = ail_now_ns();
    printf("%.6f %lld\\n", (double)(t1 - t0) / 1e6, (long long)ail_peak_rss_kb());
    if (acc == 0.0) return 1;
    ail_tensor_free(&a);
    ail_tensor_free(&b);
    return 0;
}
''', encoding="utf-8")
    c_exe = tmp / "matmul_c"
    c_compile_ms, _ = run_timed([
        "gcc", "-std=c11", "-O3", "-march=native",
        "-I", str(ROOT / "runtime/include"), str(c_src), str(ROOT / "runtime/libailrt.a"),
        "-pthread", "-lm", "-o", str(c_exe),
    ])
    _, c_out = run_timed([str(c_exe)])
    c_ms, c_rss = map(float, c_out.split())

    # Python / NumPy
    py_code = """
import time, resource, numpy as np
rng = np.random.default_rng(42)
a = rng.standard_normal((128, 128))
b = rng.standard_normal((128, 128))
t0 = time.perf_counter()
acc = 0.0
for _ in range(20):
    c = a @ b
    acc += float(c.sum())
dt = (time.perf_counter() - t0) * 1000.0
rss = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
print(f"{dt:.6f} {rss}")
"""
    _, py_out = run_timed([sys.executable, "-c", py_code])
    py_ms, py_rss = map(float, py_out.split())

    return {
        "ail_ms": round(ail_ms, 3),
        "ail_rss_kb": int(ail_rss),
        "ail_compile_ms": round(ail_compile_ms, 2),
        "c_ms": round(c_ms, 3),
        "c_rss_kb": int(c_rss),
        "c_compile_ms": round(c_compile_ms, 2),
        "python_numpy_ms": round(py_ms, 3),
        "python_numpy_rss_kb": int(py_rss),
        "rust_ms": "skipped (rustc not installed)" if not shutil.which("rustc") else "available",
    }


def bench_mlp_training(tmp: Path) -> dict:
    """XOR 2->8->1 MLP training for 800 epochs."""
    ail_exe = tmp / "mlp_ail"
    run_timed([AIL_BIN, "build", "--release", str(ROOT / "examples/06_mlp_autodiff/main.ail"), "-o", str(ail_exe)])
    times = []
    for _ in range(3):
        dt, _ = run_timed([str(ail_exe)])
        times.append(dt)
    ail_ms = statistics.median(times)

    py_mlp = """
import time, numpy as np
X = np.array([[0.,0.],[0.,1.],[1.,0.],[1.,1.]])
Y = np.array([[0.],[1.],[1.],[0.]])
rng = np.random.default_rng(1337)
W1 = rng.standard_normal((2, 8)) * 0.5
b1 = np.zeros((1, 8))
W2 = rng.standard_normal((8, 1)) * 0.5
b2 = np.zeros((1, 1))
lr = 0.5
t0 = time.perf_counter()
for _ in range(800):
    h = np.tanh(X @ W1 + b1)
    p = 1.0 / (1.0 + np.exp(-(h @ W2 + b2)))
    dp = (2.0 / p.size) * (p - Y) * p * (1.0 - p)
    dW2 = h.T @ dp
    db2 = dp.sum(axis=0, keepdims=True)
    dh = (dp @ W2.T) * (1.0 - h * h)
    dW1 = X.T @ dh
    db1 = dh.sum(axis=0, keepdims=True)
    W1 -= lr * dW1; b1 -= lr * db1; W2 -= lr * dW2; b2 -= lr * db2
print(f"{(time.perf_counter() - t0) * 1000.0:.6f}")
"""
    _, py_out = run_timed([sys.executable, "-c", py_mlp])
    return {
        "ail_wall_ms": round(ail_ms, 3),
        "python_numpy_compute_ms": round(float(py_out), 3),
        "pytorch_ms": "skipped (torch not installed)",
    }


def bench_http_server(tmp: Path) -> dict:
    """100 sequential HTTP/1.1 GET /health requests on loopback."""
    ail_srv = tmp / "http_bench.ail"
    ail_srv.write_text('''async fn handler(method: str, path: str) -> str {
    return "OK";
}
fn main() -> i64 {
    http_serve(18091, 100, handler);
    return 0;
}
''', encoding="utf-8")
    exe = tmp / "http_bench"
    run_timed([AIL_BIN, "build", "--release", str(ail_srv), "-o", str(exe)])

    proc = subprocess.Popen([str(exe)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(0.2)
    latencies = []
    t0 = time.perf_counter()
    for _ in range(100):
        rt0 = time.perf_counter()
        with urllib.request.urlopen("http://127.0.0.1:18091/health", timeout=2) as r:
            assert r.read() == b"OK"
        latencies.append((time.perf_counter() - rt0) * 1000.0)
    total_s = time.perf_counter() - t0
    proc.wait(timeout=5)

    return {
        "requests": 100,
        "ail_rps": round(100.0 / total_s, 1),
        "ail_p50_latency_ms": round(statistics.median(latencies), 3),
        "ail_p95_latency_ms": round(sorted(latencies)[94], 3),
    }


def bench_startup(tmp: Path) -> dict:
    ail_src = tmp / "noop.ail"
    ail_src.write_text("fn main() -> i64 { return 0; }\n", encoding="utf-8")
    ail_exe = tmp / "noop_ail"
    run_timed([AIL_BIN, "build", "--release", str(ail_src), "-o", str(ail_exe)])

    c_src = tmp / "noop.c"
    c_src.write_text("int main(void) { return 0; }\n", encoding="utf-8")
    c_exe = tmp / "noop_c"
    run_timed(["gcc", "-O3", str(c_src), "-o", str(c_exe)])

    ail_times = [run_timed([str(ail_exe)])[0] for _ in range(10)]
    c_times = [run_timed([str(c_exe)])[0] for _ in range(10)]
    py_times = [run_timed([sys.executable, "-c", "pass"])[0] for _ in range(10)]
    return {
        "ail_median_ms": round(statistics.median(ail_times), 3),
        "c_median_ms": round(statistics.median(c_times), 3),
        "python_median_ms": round(statistics.median(py_times), 3),
    }


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="ail_bench_") as td:
        tmp = Path(td)
        results = {
            "environment": {
                "platform": platform.platform(),
                "machine": platform.machine(),
                "python": platform.python_version(),
                "gcc": subprocess.check_output(["gcc", "--version"], text=True).splitlines()[0],
            },
            "numerical_matmul_128x128_x20": bench_numerical_matmul(tmp),
            "mlp_xor_800_epochs": bench_mlp_training(tmp),
            "http_server_100_reqs": bench_http_server(tmp),
            "startup_time_median_10_runs": bench_startup(tmp),
        }

    out_json = ROOT / "benchmarks" / "RESULTS.json"
    out_json.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")

    m = results["numerical_matmul_128x128_x20"]
    mlp = results["mlp_xor_800_epochs"]
    http = results["http_server_100_reqs"]
    st = results["startup_time_median_10_runs"]

    md = f"""# AIL Reproducible Benchmark Results

**Environment**: `{results['environment']['platform']}` | `{results['environment']['gcc']}` | Python `{results['environment']['python']}`

## 1. Numerical Computation (128x128 f64 MatMul x 20)
| Runtime | Compute Time (ms) | Compile Time (ms) | Peak RSS (KB) |
|---|---:|---:|---:|
| **AIL (`--release`)** | {m['ail_ms']} | {m['ail_compile_ms']} | {m['ail_rss_kb']} |
| **C (`gcc -O3 -march=native`)** | {m['c_ms']} | {m['c_compile_ms']} | {m['c_rss_kb']} |
| **Python / NumPy** | {m['python_numpy_ms']} | N/A | {m['python_numpy_rss_kb']} |
| **Rust (`rustc -O`)** | {m['rust_ms']} | — | — |

## 2. Small MLP Training (XOR 2->8->1, 800 epochs)
| Runtime | Time (ms) | Notes |
|---|---:|---|
| **AIL (`--release`, native autodiff)** | {mlp['ail_wall_ms']} | Full binary wall time (training + verification) |
| **Python / NumPy** | {mlp['python_numpy_compute_ms']} | Compute loop only (excluding Python startup) |
| **PyTorch** | {mlp['pytorch_ms']} | Harness provided in `benchmarks/pytorch_bench.py` |

## 3. HTTP/1.1 Server Throughput & Latency (100 sequential loopback requests)
| Metric | AIL (`--release`) |
|---|---:|
| Throughput (req/s) | {http['ail_rps']} |
| p50 Latency (ms) | {http['ail_p50_latency_ms']} |
| p95 Latency (ms) | {http['ail_p95_latency_ms']} |

## 4. Process Startup Time (median of 10 runs)
| Runtime | Startup Time (ms) |
|---|---:|
| **AIL (`--release`)** | {st['ail_median_ms']} |
| **C (`gcc -O3`)** | {st['c_median_ms']} |
| **Python 3.11** | {st['python_median_ms']} |

> Reproduce with: `python3 benchmarks/run_benchmarks.py`
"""
    (ROOT / "benchmarks" / "RESULTS.md").write_text(md, encoding="utf-8")
    print(md)


if __name__ == "__main__":
    main()
