fn main() {
    let n = 16usize;
    let a = vec![1.0_f64; n * n];
    let b = vec![1.0_f64; n * n];
    let mut sum = 0.0_f64;
    for i in 0..n { for j in 0..n { let mut s = 0.0; for k in 0..n { s += a[i*n+k] * b[k*n+j]; } sum += s; } }
    println!("{}", sum as i64);
}
