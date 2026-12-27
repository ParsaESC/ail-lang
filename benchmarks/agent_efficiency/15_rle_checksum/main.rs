fn fnv1a_seq(n: i64) -> i64 {
    let mut h: i64 = 2166136261;
    for i in 0..n { h = ((h ^ i).wrapping_mul(16777619)) & 0x7fff_ffff; }
    h
}
fn main() { println!("{}", fnv1a_seq(64)); }
