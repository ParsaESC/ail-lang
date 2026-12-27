fn dispatch(method: &str, path: &str) -> i64 {
    match (method, path) {
        ("GET", "/health") | ("GET", "/metrics") => 200,
        ("POST", "/users") => 201,
        _ => 404,
    }
}
fn main() { println!("{}", dispatch("GET", "/health")); }
