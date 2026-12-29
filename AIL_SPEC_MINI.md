# AIL Spec Mini (v2)
Zero-GC RAII systems/AI language (C11).

## Types
- Prim: i64 i32 u64 usize f64 f32 bool str void
- Owned: String VecI64 VecF64 VecStr MapI64 Vec<T> HashMap<K,V> Tensor Arena &T &mut T Option<T> Result<T,E> fn(T)->R
- Bindings: `let x = 1;` `let mut y = 2;` `const N: i64 = 8;` `struct Pt { x: i64 }` `enum E { A, B(i64) }`
- Ownership: owned move on assign/push/insert; `.clone()` (T: Clone); `&x`/`&mut x` (NLL).

## Syntax
- Fn: `fn sq(x: i64) -> i64 = x * x;` trailing expr returns; exhaustive `match`, `?`
- Loops: `for i in 0..n`/`0..=n` `while c` `loop { break; }`
- Iter: `for x in vec` `for (k,v) in map` `for ch in s` `.enumerate()/.zip(w)/.take(n)/.skip(n)`; mutate iterated E0402
- Strings: `string_new(s)` push_str/as_str/len/clone; `f"x={x}"`
- Closures: `|x| x+k` owned captures move, Copy copy; FnMut/FnOnce; escape `fn(T)->R` (return/field/Vec); borrowed capture E0603; `.map(f).filter(p).fold(i,f)`

## Attributes
- `@pre(c)` `@post(result >= 0)` (contract_failure JSON; stripped `--release`)
- `@prop(50) fn p(a: i64)->bool` (`test --repro SEED`) `@test` `@bench` `@diff` (`f_grad`)
- `@derive(Debug,Clone,Eq,Serialize)` structs -> `debug_print()` `clone()` `eq(o)` `schema_json()`

## Builtins
- IO/Math: print println assert assert_eq min max clamp abs sqrt exp log sin cos pow
- Vec<T>: `let mut v: Vec<Pt> = Vec::new();` annot. req.; push get->&T pop->Option<T> set len clear clone contains(&x) sort(scalar/str/String) map/filter/fold; HashMap<K,V> K=str|i64: insert(k,v)->bool get->Option<&V> has del keys len clear clone; vec_i64_new/map_i64_new old
- Stdlib: fs_read_to_string fs_write_string env_args env_get proc_run time_monotonic_ms
- JSON/Net: json_is_valid json_get_str json_get_i64 net_tcp_listen/accept/connect/send/recv/close
- Str/AD: str_eq str_len str_find str_slice str_parse_i64 tensor_zeros/get/set ad_matmul ad_relu ad_backward

## CLI & Errors
- `ailc-rs check f.ail --compact-json` `fix f.ail --all --json` `test f.ail --json --repro SEED` `verify --json`
- `ailc-rs fmt f.ail --check` `lint|bench f.ail --json` `explain CODE` `query SYM`
- `ailc-rs index|context --json` `refactor rename f OLD NEW` `repl` `doc -o api.md` `run|build [--shared|--debug|--link-c f.c]|map|init|lock|mcp|lsp`
- E0001 lex E0002 syntax E0201 type E0202 undef E0204 match E0205 trait E0301 shape E0401 move E0403 mut E0603 backend

## Example
```ail
@pre(v >= 0) @post(result <= hi)
fn bound(v: i64, hi: i64) -> i64 = clamp(v, 0, hi);
@diff fn poly(x: f64) -> f64 = 3.0 * x * x + 2.0 * x;
fn main() { println(f"b={bound(9,5)} d={poly_grad(2.0)}"); }
```
