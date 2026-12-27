# The AIL Programming Language Book (v1.0.0)

## 1. Philosophy & Design Trade-offs
AIL bridges two worlds that historically forced developers to split codebases across Python and C++/Rust:
- **Zero-GC native systems control**: Deterministic memory via ownership, arenas, and C11 native binaries (`libailrt.a`).
- **AI-native first-class abstractions**: Static `Tensor<dtype, [M, N]>` shape checking, `@` matmul, reverse-mode `Tape` autodiff, and `@kernel` GPU/SIMT programming.

**Documented Trade-offs**:
- *Static Shape Checking vs. Flexibility*: AIL checks statically known dimensions at compile time (`E0301`) while permitting symbolic/dynamic dimensions (`[M, N]`) so dynamic batch sizes remain ergonomic.
- *Value Ownership vs. Ergonomics*: Scalar primitives (`i64`, `f64`, `bool`, `str`) are `Copy`; heap-backed resources (`Tensor`, `Vec`, `Arena`, `struct`) are `Move`, preventing silent deep copies and double-frees without requiring a garbage collector.
- *C11 Native Backend vs. Direct Machine Code*: Lowering LIR to C11 gives immediate portability across GCC/Clang, AVX2/SSE auto-vectorization, and trivial C/libc FFI, at the cost of a ~55 ms C linker step and dependence on a host C compiler.

## 2. Bindings, Functions & Control Flow
```ail
let x: i64 = 10;          // immutable by default
let mut sum = 0;          // mutable, type inferred
for i in 0..x {
    sum += i;
}
```

## 3. Ownership, Borrowing & Concurrency Safety
- Assigning a non-Copy value moves ownership; subsequent use triggers `E0401`.
- Only one `&mut` borrow OR multiple `&` borrows may be active at once (`E0402`).
- Mutating an immutable binding triggers `E0403`.
- Mutating an outer local variable inside `spawn { ... }` triggers `E0501` (data race). Use `MutexI64` (`std::sync`) for shared mutable state.

## 4. First-Class Tensors & Reverse-Mode Autodiff
```ail
let a: Tensor<f64, [2, 3]> = tensor_fill(2, 3, 2.0);
let b: Tensor<f64, [3, 4]> = tensor_fill(3, 4, 1.0);
let c: Tensor<f64, [2, 4]> = a @ b; // verified at compile time!
```
See `examples/06_mlp_autodiff/main.ail` for a full trained neural network using `std::nn` and `std::autodiff`.

## 5. GPU Kernels, WebAssembly & Interop
- **GPU Kernels**: Annotate `@kernel fn ...` and launch with `launch my_kernel<<<grid, block>>>(...)`. Emit CUDA `.cu` with `ail build --target cuda`.
- **WebAssembly**: Compile directly to `.wasm` with `ail build --target wasm`.
- **C / Python / ONNX**: Declare `extern "C" fn ...;` to import C libraries, or `pub extern "C" fn ... { ... }` with `ail build --shared` to export native `.so` libraries callable from Python/NumPy `ctypes` and verified against ONNX Runtime.
