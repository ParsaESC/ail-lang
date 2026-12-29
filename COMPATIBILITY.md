# AIL Backward-Compatibility Policy

- **Minor releases (`1.x.0`)**: Strictly backward-compatible for valid AIL programs for valid AIL programs (the Python plugin API was retired in v2).
- **Deprecations**: Deprecated APIs emit compiler warnings for at least two minor releases before removal in a major release.
- **Edition Opt-In**: Breaking syntax evolutions are gated behind `[package] edition = "YYYY"` in `ail.toml`.
