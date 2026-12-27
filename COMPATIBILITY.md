# AIL Backward-Compatibility Policy

- **Minor releases (`1.x.0`)**: Strictly backward-compatible for valid AIL programs and `API_VERSION = "1.x.y"` compiler plugins.
- **Deprecations**: Deprecated APIs emit compiler warnings for at least two minor releases before removal in a major release.
- **Edition Opt-In**: Breaking syntax evolutions are gated behind `[package] edition = "YYYY"` in `ail.toml`.
