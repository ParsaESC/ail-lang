# AIL 1.0.0 Spec Mini (1.0 Frozen)
Statically typed zero-GC RAII systems & AI language (C11).

## Types & Bindings
- Prim: i64 i32 u64 usize f64 f32 bool str void
- Owned: String VecI64 VecF64 VecStr MapI64 Tensor|Tensor<f64,[R,C]> Arena &T &mut T Option<T> Result<T,E> fn(T)->R
- Bindings: `let x = 1;` `let mut y = 2;` `const N: i64 = 8;` `struct Pt { x: i64, y: i64 }` `Pt { x, y }` `enum E { A, B(i64) }`
- Ownership: String/Vec/Map/Tensor/Arena move on assign; use `.clone()` or `&x`/`&mut x` (NLL).

## Syntax & Control Flow
- Fn: `fn sq(x: i64) -> i64 = x * x;` | `fn main() { ... }` | trailing expr returns | exhaustive `match` | `?`
- Loops: `for i in 0..n` `0..=n` `while c` `loop { break; }`
- Strings: `string_new(s)` (push_str as_str len eq clone clear) `f"x={x}"` (`{{ }}` braces)
- Closures: `|x| x + k` (Copy captures; non-escaping) `.map(f)` `.filter(p)` `.fold(init, f)`

## Attributes
- `@pre(c)` `@post(result >= 0)` (JSON contract_failure; stripped in `--release`)
- `@prop(50) fn p(a: i64)->bool` (`ail test --json --repro SEED`) `@test` `@bench` `@diff` (`f_grad`)
- `@derive(Debug, Clone, Eq, Serialize)` on structs -> `debug_print()` `clone()` `eq(o)` `schema_json()`

## Builtins
- IO/Math: print println assert assert_eq assert_near min max clamp abs sqrt exp log sin cos pow
- Vec/Map: vec_i64_new vec_str_new map_i64_new push get set has del len pop clear keys clone
- Stdlib: fs_read_to_string fs_write_string fs_exists fs_remove fs_list_dir env_args env_get env_has env_cwd proc_run proc_exit time_monotonic_ms time_unix_ms time_sleep_ms
- JSON/Net: json_is_valid json_escape json_has_key json_get_str json_get_i64 net_tcp_listen net_tcp_local_port net_tcp_accept net_tcp_connect net_tcp_send net_tcp_recv net_tcp_close
- Str/AD: str_eq str_len str_find str_slice str_split_lines str_is_i64 str_parse_i64 tensor_zeros tensor_get tensor_set tensor_clone ad_matmul ad_add ad_tanh ad_relu ad_mse ad_backward ad_sgd_step

## CLI & Errors
- `ailc-rs check f.ail --compact-json` `ailc-rs fix f.ail --all --json` `ailc-rs test f.ail --json --repro SEED`
- `ailc-rs fmt f.ail --check` `ailc-rs lint f.ail --json` `ailc-rs bench f.ail [iters] --json` (`--check` = check timing)
- `ailc-rs run|build --release|map|init|lock|mcp|lsp`
- E0001 lex E0002 syntax E0201 type E0202 undef E0204 match E0205 trait E0301 shape E0401 move E0403 mut E0603 backend

## Example
```ail
@pre(v >= 0) @post(result <= hi)
fn bound(v: i64, hi: i64) -> i64 = clamp(v, 0, hi);
@diff fn poly(x: f64) -> f64 = 3.0 * x * x + 2.0 * x;
fn main() { println(f"b={bound(9,5)} d={poly_grad(2.0)}"); }
```
