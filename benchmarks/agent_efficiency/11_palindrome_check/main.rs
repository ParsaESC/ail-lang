fn is_pal_num(n: i64) -> i64 {
    let (mut x, mut rev) = (n, 0);
    while x > 0 { rev = rev * 10 + x % 10; x /= 10; }
    if rev == n { 1 } else { 0 }
}
fn main() { println!("{}", is_pal_num(12321)); }
