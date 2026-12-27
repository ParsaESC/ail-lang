fn main() {
    let x = [2.0_f64, -1.0];
    let w = [0.5_f64, 0.25];
    let y = 1.0_f64;
    let pred = x[0] * w[0] + x[1] * w[1];
    let dpred = 2.0 * (pred - y);
    let (gw0, gw1) = (dpred * x[0], dpred * x[1]);
    let ok = if (gw0 - (-1.0)).abs() < 1e-4 && (gw1 - 0.5).abs() < 1e-4 { 1 } else { 0 };
    println!("grad_ok={}", ok);
}
