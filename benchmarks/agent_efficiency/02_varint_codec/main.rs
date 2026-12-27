fn varint_roundtrip(val: i64) -> i64 {
    let b0 = (val & 127) | 128;
    let b1 = (val >> 7) & 127;
    (b0 & 127) | (b1 << 7)
}
fn main() { println!("{}", varint_roundtrip(300)); }
