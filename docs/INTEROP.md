# AIL C ABI & Foreign Function Interop (`docs/INTEROP.md`)

AIL compiles to strict ISO C11 (`gcc -std=c11 -Wall -Wextra -Werror`) and interoperates cleanly with C, C++, Rust, and Python (`ctypes`) through a predictable ABI.

---

## 1. Symbol Mangling Rules

- **Regular AIL functions** (`fn foo(...)`) are emitted with the `__ail_fn_` prefix (`__ail_fn_foo`) to prevent symbol collisions with ISO C standard library functions (`bsearch`, `qsort`, `atoi`, `div`, `exit`, `rand`).
- **Exported / imported C ABI functions** declared with `extern "C"` keep their **exact unmangled C symbol name**.
- **Entry point**: `fn main()` is emitted as `__ail_main()` and invoked by a generated C `int main(int argc, char** argv)` wrapper that initializes the AIL runtime (`ail_runtime_init`).

## 2. Primitive & Struct Layout Mapping

| AIL Type | ISO C11 Type | ABI Notes |
| --- | --- | --- |
| `i64` | `int64_t` | 8-byte signed two's complement |
| `f64` | `double` | IEEE-754 binary64 |
| `bool` | `bool` (`<stdbool.h>`) | 1-byte boolean |
| `str` | `const char*` | NUL-terminated UTF-8 string |
| `String` | `AilString` | `{ char* data; int64_t len; int64_t cap; }` |
| `struct S { a: i64, b: f64 }` | `struct S { int64_t a; double b; }` | Standard C11 struct layout (field order preserved) |
| `enum E { A, B(i64) }` | `struct E { int32_t tag; union { ... } data; }` | Tagged union (`tag = 0, 1, ...` in declaration order) |

## 3. Calling C Functions from AIL (`extern "C"`)

Declare external C functions with `extern "C"`:

```ail
extern "C" fn fabs(x: f64) -> f64;

fn main() -> i64 {
    let v = fabs(-42.5);
    println(f"fabs = {v}");
    return 0;
}
```

Link additional C object/source files with `ail build app.ail --link-c helper.c -o app`.

## 4. Calling AIL from Python via `ctypes`

### Step 1: Write an AIL library (`math_lib.ail`)

```ail
extern "C" fn ail_dot2(x1: f64, x2: f64, w1: f64, w2: f64, bias: f64) -> f64 {
    return x1 * w1 + x2 * w2 + bias;
}
```

### Step 2: Build a shared library (`.so` / `.dylib` / `.dll`)

```sh
python3 -m ailc.cli build --shared --release math_lib.ail -o libmath_lib.so
```

*(Or emit C with `ailc-rs emit-c math_lib.ail -o math_lib.c` and compile with `gcc -std=c11 -O2 -shared -fPIC -Iruntime/include math_lib.c runtime/src/ail_runtime.c -o libmath_lib.so -lm -lpthread`.)*

### Step 3: Load & call from Python (`ctypes`)

```python
import ctypes

lib = ctypes.CDLL("./libmath_lib.so")
lib.ail_dot2.argtypes = [
    ctypes.c_double,
    ctypes.c_double,
    ctypes.c_double,
    ctypes.c_double,
    ctypes.c_double,
]
lib.ail_dot2.restype = ctypes.c_double

result = lib.ail_dot2(2.0, 3.0, 0.5, 1.5, 1.0)
print(f"ail_dot2 = {result:.2f}")  # ail_dot2 = 6.50
```

See `examples/11_onnx_interop/` for a full end-to-end shared-library interop example verified against ONNX Runtime.
