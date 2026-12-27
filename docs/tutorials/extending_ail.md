# Extending AIL: Verified Tutorials for External Developers

Every tutorial below is backed by runnable code in `extensions/` and automated tests in `tests/test_extensions.py`.

## 1. Adding a Compiler Pass
1. Create a Python module subclassing `ailc.api.CompilerPass` (see `extensions/example_pass/strength_reduce.py`).
2. Set `name` and `api_version = API_VERSION`.
3. Register on `PassRegistry` and pass to `CompilerPipeline(pass_registry=passes)`.
4. Verify with `python3 -m unittest tests.test_extensions.TestExternalExtensions.test_1_external_compiler_pass`.

## 2. Adding a Code-Generation Backend
1. Subclass `ailc.api.CodegenBackend` and implement `emit(self, lir_module, options=None) -> CodegenArtifact` (see `extensions/example_backend/js_backend.py`).
2. Register on `BackendRegistry` and invoke `pipeline.compile_source(..., target="js")`.
3. Verify with `python3 -m unittest tests.test_extensions.TestExternalExtensions.test_2_external_codegen_backend`.

## 3. Adding a Derive Macro
1. Subclass `ailc.api.DeriveMacro` and implement `expand(self, struct_decl)` returning `ImplDecl` nodes (see `extensions/example_macro/field_count_macro.py`).
2. Register on `MacroRegistry` and annotate any struct with `@derive(FieldCount)`.
3. Verify with `python3 -m unittest tests.test_extensions.TestExternalExtensions.test_3_external_derive_macro`.

## 4. Adding a Standard Library Module
1. Create `<module>.ail` with `pub fn` items and `///` doc comments (see `extensions/example_stdlib/stats.ail`).
2. Place it in `stdlib/` (or pass its directory in `search_paths`) and import with `use stats;`.
3. Verify with `python3 -m unittest tests.test_extensions.TestExternalExtensions.test_4_external_stdlib_module`.

## 5. Publishing and Consuming a Package
```bash
# 1. Publish a library crate
cd extensions/example_package/mathkit
../../../bin/ail publish --registry /tmp/my_ail_registry

# 2. Create a consumer app and add the dependency
cd /tmp
/path/to/ail-lang/bin/ail new consumer_app
cd consumer_app
/path/to/ail-lang/bin/ail add mathkit --registry /tmp/my_ail_registry
```
Verify end-to-end with `python3 -m unittest tests.test_extensions.TestExternalExtensions.test_5_external_package_publish_and_consume`.
