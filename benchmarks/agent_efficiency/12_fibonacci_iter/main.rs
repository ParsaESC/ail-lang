fn fib(n: i64) -> i64 {
    let (mut a, mut b) = (0_i64, 1_i64);
    for _ in 0..n { let t = a + b; a = b; b = t; }
    a
}
fn main() { println!("{}", fib(40)); }
