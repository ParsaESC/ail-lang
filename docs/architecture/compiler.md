# AIL Modular Compiler Architecture (API v1.0.0)

> **Historical (pre-v2):** this document describes the retired Python
> compiler era. Python was deleted in v2 Phase 2; see GAPS.md and
> PLAN_V2.md for current truth. Kept as record, not current claims.


`ailc` is organized into 8 strictly separated, independently testable stages:

| Stage | Module | Input | Output | Key Invariants & Error Codes | Extension Point |
|---|---|---|---|---|---|
| 1. Lexer | `ailc.lexer` | `str` source | `List[Token]` | Exact 1-indexed `Span`; preserves `///` docs; `E0001` | — |
| 2. Parser | `ailc.parser` | `List[Token]` | `ast_nodes.Program` | Fuzz-safe recursion guard; `E0002` | — |
| 3. Macros | `ailc.macros` | `Program` + `MacroRegistry` | Expanded `Program` | Synthesizes `ImplDecl` for `@derive(...)`; `E0101` | `MacroRegistry` |
| 4. HIR | `ailc.hir` | Expanded `Program` | `HIRModule` | Concrete `Ty` on every expr; static Tensor shape/dtype checks (`E0201..E0203`, `E0301..E0302`) | — |
| 5. MIR | `ailc.mir` | `HIRModule` + `PassRegistry` | `MIRModule` | Ownership/borrow checker (`E0401..E0403`), `spawn` data-race checker (`E0501`), optimization passes | `PassRegistry` |
| 6. LIR | `ailc.lir` | `MIRModule` | `LIRModule` | Deterministic LP64 struct sizes, alignments, and byte offsets | — |
| 7. Codegen | `ailc.codegen` | `LIRModule` + `BackendRegistry` | `CodegenArtifact` | Target-specific emission (`native`, `wasm`, `cuda`, custom) | `BackendRegistry` |
| 8. Linker | `ailc.linker` | `CodegenArtifact` | Binary / `.so` / `.wasm` / `.cu` | Links `libailrt.a` (`-O3 -march=native -pthread -lm`); `E0601` | — |
