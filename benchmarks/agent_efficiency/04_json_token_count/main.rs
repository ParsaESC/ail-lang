fn main() {
    let s = r#"[{"a":1},{"b":2},{"c":3}]"#;
    println!("{}", s.bytes().filter(|&b| b == b'{').count());
}
