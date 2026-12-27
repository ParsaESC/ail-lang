# AIL Standard Library API Reference

## Module `alloc`

### `fn make_arena(bytes: i64) -> Arena`
AIL Standard Library — std::alloc
Deterministic, zero-GC arena allocation helpers.
Allocate a new fixed-capacity bump arena in bytes.

## Module `async`

### `fn async_now_ms() -> f64`
AIL Standard Library — std::async
Asynchronous task helpers and cooperative scheduling primitives.
Return current monotonic timestamp in milliseconds for async deadlines.

## Module `autodiff`

### `fn new_tape() -> Tape`
AIL Standard Library — std::autodiff
Reverse-mode automatic differentiation tape helpers.
Create a new autodiff computation tape.

## Module `bench`

### `fn elapsed_ms(start_ms: f64) -> f64`
AIL Standard Library — std::bench
Benchmarking utilities for @bench functions.
Return elapsed milliseconds since `start_ms`.

## Module `collections`

### `fn sum_vec_i64(v: &VecI64) -> i64`
AIL Standard Library — std::collections
Owned, dynamically-sized vectors and numeric collection utilities.
Sum all elements in a VecI64.

### `fn mean_vec_f64(v: &VecF64) -> f64`
Compute the arithmetic mean of a VecF64.

## Module `core`

### `fn min_i64(a: i64, b: i64) -> i64`
AIL Standard Library — std::core
Fundamental identity, comparison, clamping, and option/result helpers.
Return the minimum of two i64 values.

### `fn max_i64(a: i64, b: i64) -> i64`
Return the maximum of two i64 values.

### `fn clamp_i64(x: i64, lo: i64, hi: i64) -> i64`
Clamp an i64 value to the inclusive range [lo, hi].

### `fn abs_i64(x: i64) -> i64`
Return the absolute value of an i64.

## Module `fs`

### `fn file_line_count(path: str) -> i64`
AIL Standard Library — std::fs
Filesystem read/write and text analysis helpers.
Read a file and return its line count.

### `fn file_word_count(path: str) -> i64`
Read a file and return its word count.

## Module `interop`

### `fn numpy_eval(expr: str) -> f64`
AIL Standard Library — std::interop
Foreign function interface helpers for Python/NumPy, C, and ONNX.
Evaluate a Python/NumPy expression returning a float64.

## Module `io`

### `fn print_metric_i64(label: str, val: i64) -> void`
AIL Standard Library — std::io
Standard output and command-line argument utilities.
Print a key-value integer metric line.

### `fn print_metric_f64(label: str, val: f64) -> void`
Print a key-value floating-point metric line.

## Module `math`

### `fn pi() -> f64`
AIL Standard Library — std::math
Mathematical constants and scalar functions.
Return mathematical constant pi.

### `fn sigmoid_f64(x: f64) -> f64`
Compute the sigmoid activation 1 / (1 + exp(-x)).

### `fn relu_f64(x: f64) -> f64`
Compute the ReLU activation max(0, x).

### `fn sq_f64(x: f64) -> f64`
Compute the square of a float.

## Module `net`

### `fn http_health_body() -> str`
AIL Standard Library — std::net
POSIX TCP & HTTP/1.1 networking helpers.
Build a simple plain-text health response body.

## Module `nn`

### `fn linear_tanh(tape: Tape, x: i64, w: i64, b: i64) -> i64`
AIL Standard Library — std::nn
Neural network building blocks (linear layers, activations, losses, optimizers).
Apply a linear layer followed by tanh activation on an autodiff tape: tanh(x @ w + b).

### `fn linear_sigmoid(tape: Tape, x: i64, w: i64, b: i64) -> i64`
Apply a linear layer followed by sigmoid activation on an autodiff tape: sigmoid(x @ w + b).

### `fn linear_relu(tape: Tape, x: i64, w: i64, b: i64) -> i64`
Apply a linear layer followed by ReLU activation on an autodiff tape: relu(x @ w + b).

## Module `serde`

### `fn json_quote(s: str) -> str`
AIL Standard Library — std::serde
Lightweight JSON serialization helpers.
Wrap a string value in JSON quotes.

## Module `sync`

### `fn counter_new(initial: i64) -> MutexI64`
AIL Standard Library — std::sync
Thread-safe synchronization primitives (MutexI64).
Create a thread-safe integer counter protected by a POSIX mutex.

### `fn counter_inc(c: MutexI64, delta: i64) -> void`
Atomically increment a thread-safe counter by delta.

### `fn counter_get(c: MutexI64) -> i64`
Read the current value of a thread-safe counter.

## Module `tensor`

### `fn tensor_frobenius_sq(t: &Tensor<f64, [?, ?]>) -> f64`
AIL Standard Library — std::tensor
First-class dense N-D tensor utilities (backed by SIMD-vectorized C11 runtime).
Compute the Frobenius norm squared (sum of squares) of a 2D tensor.

## Module `test`

### `fn check(cond: bool, msg: str) -> void`
AIL Standard Library — std::test
Testing assertion utilities for @test functions.
Assert that a condition is true.

