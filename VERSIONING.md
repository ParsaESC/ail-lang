# AIL Versioning Policy

AIL follows **Semantic Versioning 2.0.0** across two independent version numbers:
- `LANGUAGE_VERSION` (currently `1.0.0`): Language syntax, standard library, and CLI behavior.
- `API_VERSION` (currently `1.0.0`): Public compiler plugin interfaces (`CompilerPass`, `CodegenBackend`, `DeriveMacro`, and stage IR contracts).

`PassRegistry`, `BackendRegistry`, and `MacroRegistry` verify major-version compatibility at registration time and reject plugins targeting an incompatible major `API_VERSION`.
