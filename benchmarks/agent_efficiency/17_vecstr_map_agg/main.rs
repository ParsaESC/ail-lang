use std::collections::HashMap;
fn main() {
    let lines: Vec<&str> = "INFO\nERROR\nINFO\nERROR\nINFO\n".lines().collect();
    let mut m: HashMap<&str, i64> = HashMap::new();
    for &k in &lines {
        *m.entry(k).or_insert(0) += 1;
    }
    println!("lines={} info={} err={}", lines.len(), m["INFO"], m["ERROR"]);
}
