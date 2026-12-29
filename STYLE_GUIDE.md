# AIL Style Guide

1. **Indentation**: 4 spaces, no tabs (`ailc-rs fmt` enforces this automatically).
2. **Naming**:
   - Functions, methods, variables, modules: `snake_case` (`W0001`).
   - Structs, enums, derive macros, type parameters: `PascalCase` (`W0002`).
   - Unused variables: prefix with `_` (`W0004`).
3. **Mutability**: Prefer immutable `let` bindings by default; only use `let mut` when mutated (`W0003`).
4. **Documentation**: Document every `pub fn` and `pub struct` with `///` doc comments so `ailc-rs doc` produces Markdown API pages.
5. **Tensors**: Annotate static shapes (`Tensor<f64, [M, N]>`) at function boundaries so shape errors are caught at compile time.
