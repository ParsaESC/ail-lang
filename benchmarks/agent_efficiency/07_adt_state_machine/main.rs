enum State { Idle, Running(i64), Done(i64) }
fn step(s: State) -> i64 {
    match s { State::Idle => 0, State::Running(n) => n * 2, State::Done(n) => n }
}
fn main() { println!("{}", step(State::Running(21))); }
