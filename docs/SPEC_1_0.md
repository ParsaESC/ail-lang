# AIL 1.0 Language Surface, C ABI & Stability Specification

**Status**: Frozen at `AIL v4.6.0` (Phase 1 Baseline)  
**License**: Dual-licensed under `MIT OR Apache-2.0` (`LICENSE-MIT`, `LICENSE-APACHE`).

---

## 1. Frozen Core Type System

### 1.1 Primitive (`Copy`) Types
| Type | C11 Representation | Notes |
|---|---|---|
| `i64`, `i32`, `u64`, `usize` | `int64_t`, `int32_t`, `uint64_t`, `size_t` | Fixed-width integers |
| `f64`, `f32` | `double`, `float` | IEEE 754 floating-point |
| `bool` | `bool` (`<stdbool.h>`) | `true` / `false` |
| `str` | `const char*` | Borrowed NUL-terminated UTF-8 slice |
| `void` | `void` | Unit / empty return |

### 1.2 Owned RAII (Non-`Copy`, Move-by-Default) Types
All owned heap types automatically invoke their C11 destructor on scope exit (LIFO drop order with boolean drop flags to prevent double-free on moved values):
- **`String`** (`AilString`): heap-owned, length-tracked UTF-8 string (`string_new`, `string_from`, `.len()`, `.is_empty()`, `.push_str()`, `.as_str()`, `.clone()`, `.clear()`, `.eq()`, auto-`ail_string_free`). Arbitrary lengths (> 64 KB) and arbitrary simultaneous live values.
- **`VecI64` / `VecF64`** (`AilVecI64`, `AilVecF64`): typed dynamic arrays with `.push()`, `.pop()`, `.get()`, `.set()`, `.len()`, `.clear()`, `.sum()`, `.min()`, `.max()`, `.map()`, `.filter()`, `.fold()`.
- **`VecStr`** (`AilVecStr`): owned string vector (deep-copies pushed strings; self-alias safe across `realloc`; `.push()`, `.get()`, `.set()`, `.len()`, `.pop()`, `.clear()`, `.clone()`).
- **`MapI64`** (`AilMapI64`): owned open-addressing hash map (`str -> i64`; `.set()`, `.has()`, `.get()`, `.del()`, `.len()`, `.clear()`, `.clone()`, `.keys()`).
- **`Tensor<f64, [R, C]>` / `Tensor<f32, [R, C]>`** (`AilTensor`, `AilTensorF32`): 64-byte aligned, statically shape-checked 2D tensors (`E0301` on compile-time mismatch).
- **`Arena`** (`AilArena`): deterministic bump allocator.

### 1.3 Compound, Algebraic & Functional Types
- **References**: `&T` (shared immutable borrow), `&mut T` (exclusive mutable borrow), governed by Non-Lexical Lifetimes (NLL).
- **Structs**: `struct Point { x: i64, y: i64 }` with field-shorthand `Point { x, y }`.
- **Algebraic Data Types (`enum`)**: Tagged unions with payload variants, exhaustive `match` (`E0204`), and generic `Option<T>` (`Some(T)`, `None`) / `Result<T, E>` (`Ok(T)`, `Err(E)`) with `?` early-return propagation.
- **Closures**: `|x| expr` and `|x: T| -> R { ... }` with immutable `Copy` capture snapshots (non-escaping; non-`Copy` capture rejected with `E0603`; mutating capture rejected with `E0403`).

---

## 2. Ownership, Contracts, Testing & Autodiff

- **Ownership & Borrowing**:
  - Assigning or passing an owned value by value moves ownership; subsequent use raises `E0401`.
  - Simultaneous `&mut` with active `&` or `&mut` raises `E0402`.
  - Mutating an immutable binding (including `String.push_str` / `String.clear` or `&mut x` on non-`let mut`) raises `E0403`.
  - Unsynchronized mutable capture in `spawn` raises `E0501`.
  - Use `.clone()` for explicit deep copies or `&x` / `&mut x` for borrows.
- **Contracts**: `@pre(cond)` and `@post(cond)` (binding `result`) emit structured JSON `contract_failure` checks in debug/test builds and are zero-overhead stripped under `--release`.
- **Property & Unit Testing**: `@test` and `@prop(N)` executed via `ail test --json [--repro SEED]`.
- **Forward-Mode Autodiff**: `@diff fn f(x: f64) -> f64` generates `f_grad(x: f64) -> f64`.
- **Reverse-Mode Tensor AD**: `ad_matmul`, `ad_add`, `ad_sub`, `ad_mul`, `ad_relu`, `ad_tanh`, `ad_sum`, `ad_mse` backed by explicit `AilTape` gradient accumulation.

---

## 3. Frozen Core Standard Library (`stdlib/`)

| Module | Frozen Primitives & Wrappers |
|---|---|
| **`std::fs`** | `fs_read_to_string(path) -> String`, `fs_write_string(path, content) -> bool`, `fs_exists(path) -> bool`, `fs_remove(path) -> bool`, `fs_list_dir(path) -> VecStr` (empty `String` on missing/I/O error with `ferror(f)` check); additive `fs_try_read_to_string` / `fs_try_write_string` / `fs_try_remove` / `fs_try_list_dir` + `fs_last_error() -> i64` (0 = ok, else OS error code, read immediately after) and `std::fs` `try_*` wrappers returning Result structs whose `error` carries the path and code, so empty vs missing is distinguishable |
| **`std::env`** | `env_args() -> VecStr`, `env_get(key) -> String`, `env_has(key) -> bool`, `env_cwd() -> String` |
| **`std::process`** | `proc_exit(code: i64) -> void`, `proc_run(cmd: str) -> i64` (*safety: invokes system shell — never pass untrusted input*), `proc_exec(program: str, args: &VecStr) -> i64` (direct exec, literal argv, no shell; exit code, 128+signal on POSIX signal death, -1 if the program could not start) |
| **`std::rand`** | `rand_next(state: &mut i64) -> i64`, `rand_below(state, n) -> i64` ([0,n), no modulo bias), `rand_range(state, lo, hi) -> i64` ([lo,hi)), `rand_f64(state) -> f64` ([0,1)), `rand_bool(state) -> bool` — deterministic SplitMix64, explicit caller-owned state; not cryptographic |
| **`std::encoding`** | `hex_encode` / `hex_decode` / `hex_is_valid`, `base64_encode` / `base64_decode` / `base64_is_valid` (strict alphabet/length/padding, no whitespace; decode of invalid input is empty — use `std::encoding` `try_decode_hex` / `try_decode_base64` Result wrappers) |
| **`std::time`** | `time_monotonic_ms() -> i64`, `time_unix_ms() -> i64`, `time_sleep_ms(ms: i64) -> void` |
| **`std::json`** | `json_is_valid(s) -> bool`, `json_escape(s) -> String`, `json_has_key(json, key) -> bool`, `json_get_str(json, key) -> String`, `json_get_i64(json, key) -> i64`, `json_get_f64(json, key) -> f64`, `json_get_bool(json, key) -> bool` (strict RFC 8259; `MAX_JSON_DEPTH = 64`) |
| **`std::net`** | `net_tcp_listen(host, port) -> i64` (`port` in `0..=65535`; `0` = OS-assigned ephemeral port; `SO_REUSEADDR`), `net_tcp_local_port(fd) -> i64`, `net_tcp_accept(fd, timeout_ms) -> i64`, `net_tcp_connect(host, port, timeout_ms) -> i64`, `net_tcp_send(fd, data) -> i64`, `net_tcp_recv(fd, max_bytes, timeout_ms) -> String`, `net_tcp_close(fd) -> void` (POSIX `poll()` + `EINTR` retry; Windows Winsock2 `WSAStartup`) |
| **`std::collections`** | `VecI64`, `VecF64`, `VecStr`, `MapI64` constructors & methods |
| **`std::math`** | `min`, `max`, `clamp`, `abs`, `fabs`, `sqrt`, `exp`, `log`, `sin`, `cos`, `pow` |
| **`std::tensor`** | `Tensor` creation, `@` matmul, elementwise ops, reductions, and SafeTensors I/O |

---

## 4. Diagnostic Error Codes & Compact JSON Schema

### 4.1 Frozen Error Codes
| Code | Category | Meaning |
|---|---|---|
| `E0001` | Lexer | Invalid token, illegal character, or unknown escape sequence |
| `E0002` | Parser | Syntax error or unexpected token |
| `E0201` | Type | Type mismatch, incompatible return type, or invalid field type |
| `E0202` | Symbol | Undefined identifier, function, type, field, method, or variant |
| `E0203` | Arity | Wrong number of function/method/variant arguments |
| `E0204` | Exhaustiveness | Non-exhaustive `match` expression |
| `E0205` | Trait | Missing trait implementation or unsatisfied trait bound |
| `E0301` | Shape | Static tensor dimension mismatch |
| `E0401` | Ownership | Use of moved non-`Copy` value (including inside `f"..."`) |
| `E0402` | Borrowing | Conflicting mutable/shared borrow |
| `E0403` | Mutability | Mutation or `&mut` borrow of immutable binding or closure capture |
| `E0501` | Concurrency | Unsynchronized mutable capture inside `spawn` |
| `E0603` | Backend | Unsupported backend feature, invalid compile mode, or non-`Copy`/escaping closure capture |

### 4.2 Compact JSON Schema (`ailc-rs check --compact-json`)
Exit code is `0` when `"ok": true` and `1` whenever `"ok": false` (including lexer errors).
```json
{
  "ok": false,
  "e": [
    {
      "c": "E0401",
      "l": 4,
      "col": 23,
      "m": "Use of moved value 's'",
      "exp": "optional expected type",
      "act": "optional actual type",
      "fix": "optional deterministic repair hint"
    }
  ],
  "ms": 1.2
}
```
Keys `exp`, `act`, and `fix` are omitted when empty to keep each error strictly `<= 50` BPE-proxy tokens.

---

## 5. C ABI Interop Stability Contract

- **Symbol Mangling**: User-defined AIL functions emit C11 symbols named `__ail_fn_<name>` (with C-keyword collision avoidance). Functions declared `extern "C"` preserve their exact unmangled C symbol name and C11 calling convention.
- **Entry Point**: `fn main()` emits `int main(int argc, char** argv)` calling `ail_init_args(argc, argv)` before user code and returning `0` on normal `void` completion.
- **Struct & Builtin Layout**:
  - AIL `struct` declarations lower to standard C11 `struct <Name>` with declaration-order fields and platform-natural alignment.
  - Runtime structs (`AilString`, `AilVecI64`, `AilVecF64`, `AilVecStr`, `AilMapI64`, `AilTensor`, `AilArena`) are defined in `runtime/include/ail_runtime.h` and compiled strictly under `-std=c11 -Wall -Wextra -Werror`.
  - Owned values passed across FFI boundaries must be explicitly freed by their owning side using the matching `ail_*_free` function.

---

## 6. Semantic Versioning Stability Promise

Starting at **`AIL v4.6.0` (1.0 Language Surface Freeze)**:
1. **No Breaking Syntax or Core Stdlib Changes** will be introduced in any `4.x` (or `1.x`) minor/patch release without a major version bump.
2. **Additive Evolution Only**: New stdlib modules, compiler optimizations, backend targets, and `ailc-rs` native compilation stages may be added while preserving 100% source compatibility with this specification.
3. **Diagnostic Contract Stability**: Error codes `E0001`–`E0603` and the compact JSON field names (`ok`, `e`, `c`, `l`, `col`, `m`, `exp`, `act`, `fix`, `ms`) are frozen for automated AI-agent tooling.
