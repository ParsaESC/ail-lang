fn bin_search(arr: &[i64], target: i64) -> i64 {
    let (mut lo, mut hi) = (0_i64, arr.len() as i64 - 1);
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let v = arr[mid as usize];
        if v == target { return mid; }
        if v < target { lo = mid + 1; } else { hi = mid - 1; }
    }
    -1
}
fn main() {
    let v: Vec<i64> = (0..32).map(|i| i * 3).collect();
    println!("{}", bin_search(&v, 51));
}
