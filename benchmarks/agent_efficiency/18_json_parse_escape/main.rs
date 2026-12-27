fn get_str(doc: &str, key: &str) -> String {
    let pat = format!("\"{}\":\"", key);
    let i = doc.find(&pat).unwrap() + pat.len();
    let j = doc[i..].find('"').unwrap();
    doc[i..i + j].to_string()
}
fn get_i64(doc: &str, key: &str) -> i64 {
    let pat = format!("\"{}\":", key);
    let i = doc.find(&pat).unwrap() + pat.len();
    let rest = &doc[i..];
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    rest[..end].parse().unwrap()
}
fn main() {
    let doc = r#"{"name":"ail","score":99}"#;
    let esc = "a\"b".replace('\\', "\\\\").replace('"', "\\\"");
    println!("valid=1 name={} score={} esc={}", get_str(doc, "name"), get_i64(doc, "score"), esc);
}
