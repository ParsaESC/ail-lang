fn inc_clamped(val: i64, delta: i64, cap: i64) -> i64 {
    debug_assert!(val >= 0 && val <= cap);
    let nxt = (val + delta).clamp(0, cap);
    debug_assert!(nxt >= 0 && nxt <= cap);
    nxt
}
fn main() { println!("{}", inc_clamped(4, 3, 10)); }
