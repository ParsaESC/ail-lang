use std::thread;
fn main() {
    let t1 = thread::spawn(|| (0_i64..500).sum::<i64>());
    let t2 = thread::spawn(|| (500_i64..1000).sum::<i64>());
    println!("{}", t1.join().unwrap() + t2.join().unwrap());
}
