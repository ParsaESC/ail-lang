fn parse_port(flag: &str, val: i64) -> i64 {
    if flag == "--port" && val > 0 && val < 65536 { val } else { 3000 }
}
fn main() { println!("{}", parse_port("--port", 8080)); }
