fn poly_deriv(x: f64) -> f64 { 9.0 * x * x - 4.0 * x + 5.0 }
fn main() { println!("{}", poly_deriv(2.5) as i64); }
