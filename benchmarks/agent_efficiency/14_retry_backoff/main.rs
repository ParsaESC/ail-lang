fn backoff_ms(base_ms: i64, attempt: u32, max_ms: i64) -> i64 {
    (base_ms.saturating_mul(1_i64 << attempt)).min(max_ms)
}
fn main() { println!("{}", backoff_ms(100, 4, 5000)); }
