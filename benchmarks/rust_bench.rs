// Rust comparison counterpart for 128x128 f64 MatMul x 20
// Compile & run: rustc -O -C target-cpu=native benchmarks/rust_bench.rs -o /tmp/rust_bench && /tmp/rust_bench
use std::time::Instant;

fn main() {
    let n = 128usize;
    let a = vec![0.5f64; n * n];
    let b = vec![0.25f64; n * n];
    let mut c = vec![0.0f64; n * n];
    let t0 = Instant::now();
    let mut acc = 0.0f64;
    for _ in 0..20 {
        c.fill(0.0);
        for i in 0..n {
            for k in 0..n {
                let aik = a[i * n + k];
                for j in 0..n {
                    c[i * n + j] += aik * b[k * n + j];
                }
            }
        }
        acc += c.iter().sum::<f64>();
    }
    let dt = t0.elapsed().as_secs_f64() * 1000.0;
    println!("Rust 128x128x20 matmul: {:.3} ms (acc={:.1})", dt, acc);
}
