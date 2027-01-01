# AIL Spec Mini (v2)
Zero-GC RAII (C11).

## Types
- Prim: i64 i32 i16 i8 u64 u32 u16 u8 usize isize f64 f32 bool str void
- Owned: String VecI64/F64/Str MapI64 Vec<T> HashMap<K,V> Tensor Arena &T/&mut T Option<T> Result<T,E> @fs fn(T)->R dyn Trait
- Bind: `let x=1;` `let mut y=2;` `const N:i64=8;` `struct Pt{x:i64}` `enum E{A,B(i64)}`
- Ownership: move on assign/push; `.clone()`; `&x`/`&mut x` (NLL).

## Syntax
- Fn: `fn sq(x: i64) -> i64 = x * x;` trailing expr returns; exhaustive `match`, `?`
- Loops: `for i in 0..n`/`0..=n` `while c` `loop { break; }`
- Iter: `for x in vec` `for (k,v) in map` `for ch in s` `.enumerate()/.zip(w)/.take(n)/.skip(n)`
- Strings: `string_new(s)` push_str/as_str/len; `f"x={x}"`
- Closures: `|x| x+k` captures move; FnMut/FnOnce escape `fn(T)->R`; borrowed E0603; `.map/.filter/.fold`
- Traits: `trait T{fn m(&self)->i64;} impl T for S{..}` `<T:Trait>`; `dyn Trait` box+vtable E0205
- Lifetimes: `struct V<'a>{d:&'a VecI64}` `fn f<'a>(v:&'a T)->&'a T` dangling E0402

## Attributes
- `@pre(c)` `@post(result >= 0)` (contract_failure JSON; stripped `--release`)
- `@prop(50) fn p(a: i64)->bool` (`test --repro SEED`) `@test` `@bench` `@diff` (`f_grad`)
- `@derive(Debug,Clone,Eq,Serialize)` -> debug_print/clone/eq/schema_json
- Effects: `@fs @net @proc @env @unsafe` caps on fn+fn-types; pure default; caller superset; E0701

## Builtins
- IO/Math: print println assert assert_eq min max clamp abs sqrt exp log sin cos pow
- Arith: checked ops trap overflow/bad shift; wrapping_add/sub/mul/shl/shr wrap
- Vec<T>: `let mut v: Vec<Pt> = Vec::new();` push get->&T pop->Option<T> set len clone contains sort map/filter/fold; HashMap<K,V> K=str|i64: insert get->Option<&V> has del keys clone
- Stdlib: fs_read_to_string fs_try_*+fs_last_error env_args env_get proc_run(shell) proc_exec(argv,no shell) rand_*(SplitMix64,&mut state) hex_*/base64_*
- JSON/Net: json_is_valid/get_str/get_i64/get_f64/get_bool net_tcp_*
- Str/AD: str_eq/len/find/slice/parse_i64 tensor_* ad_*

## CLI & Errors
- `ailc-rs check f.ail --compact-json` `fix f.ail --all --json` `test f.ail --json --repro SEED` `verify --json`
- `ailc-rs fmt f.ail --check` `lint|bench f.ail --json` `explain CODE` `query SYM`
- `ailc-rs index|context --json` `refactor rename f OLD NEW` `repl` `doc` `run|build|map|init|lock|publish --dry-run|mcp [--http]|lsp`
- E0001 lex E0002 syntax E0201 type E0202 undef E0204 match E0205 trait E0301 shape E0401 move E0403 mut E0603 backend E0701 effect

## Example
```ail
@pre(v >= 0) @post(result <= hi)
fn bound(v: i64, hi: i64) -> i64 = clamp(v, 0, hi);
@diff fn poly(x: f64) -> f64 = 3.0 * x * x + 2.0 * x;
fn main() { println(f"b={bound(9,5)} d={poly_grad(2.0)}"); }
```
