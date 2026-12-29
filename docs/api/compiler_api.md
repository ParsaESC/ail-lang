# AIL Public Compiler Developer API Reference (`API_VERSION = "1.0.0"`)

> **Historical (pre-v2):** this document describes the retired Python
> compiler era. Python was deleted in v2 Phase 2; see GAPS.md and
> PLAN_V2.md for current truth. Kept as record, not current claims.


All public plugin contracts live in `ailc.api`:

## `CompilerPass` & `PassRegistry`
```python
from ailc.api import API_VERSION, CompilerPass, PassRegistry

class MyPass(CompilerPass):
    name = "my-pass"
    api_version = API_VERSION
    def run(self, mir_module):
        # Inspect or rewrite mir_module.functions
        return mir_module
```

## `CodegenBackend` & `BackendRegistry`
```python
from ailc.api import API_VERSION, CodegenArtifact, CodegenBackend

class MyBackend(CodegenBackend):
    name = "my-target"
    target_triple = "custom-unknown-unknown"
    api_version = API_VERSION
    file_extension = ".out"
    def emit(self, lir_module, options=None) -> CodegenArtifact:
        ...
```

## `DeriveMacro` & `MacroRegistry`
```python
from ailc.api import API_VERSION, DeriveMacro

class MyDerive(DeriveMacro):
    name = "MyDerive"
    api_version = API_VERSION
    def expand(self, struct_decl) -> list:
        # Return List[ImplDecl | FnDecl]
        ...
```
