use std::fs;
fn main() {
    let p = "/tmp/rs_bench16.txt";
    let mut s = String::from("hello ");
    s.push_str("owned ");
    s.push_str("ail_string!!");
    fs::write(p, &s).unwrap();
    let got = fs::read_to_string(p).unwrap();
    let eq = if got == s { 1 } else { 0 };
    let _ = fs::remove_file(p);
    println!("len={} eq={}", got.len(), eq);
}
