# AIL Diagnostics JSON — Schema v1

Stable, versioned machine-readable diagnostics for agents, editors, and CI.
Machine-readable schema: [`diagnostics-v1.schema.json`](diagnostics-v1.schema.json).
Conformance tests: `python3 tests-rs/check_lsp_mcp_diag.py`.

## Envelope

```json
{
  "schema": "ail-diagnostics",
  "version": 1,
  "ok": false,
  "diagnostics": [
    {
      "code": "E0202",
      "severity": "error",
      "message": "undefined variable missing_name",
      "span": {
        "file": "main.ail",
        "start": { "line": 1, "column": 20 },
        "end": { "line": 1, "column": 32 }
      },
      "fix_hint": "define missing_name",
      "example": "fn main() { let y = missing_fn(1); }"
    }
  ]
}
```

## Rules

- `schema` is always `"ail-diagnostics"`; `version` is the integer schema
  version. Within v1, fields are only added, never removed or retyped.
  A breaking change bumps `version`; consumers must check it.
- `ok` means "no diagnostic that fails this operation": for `check`,
  errors fail and warnings (e.g. W0602 async-not-lowered) do not; for
  `lint`, warnings are the findings, so any warning makes `ok` false.
- `code` is the stable diagnostic code (`E####` error, `W####` warning);
  `severity` is derived from it. Codes are never reused for a new meaning.
- `span` lines/columns are 1-based; columns are UTF-8 **byte** columns
  (the lexer's native unit), `end` is exclusive. The LSP server converts
  to UTF-16 code units at its protocol boundary; other consumers that
  need character columns must convert using the source line. When the
  producer has the source, an E0202 span is refined from the enclosing
  call/statement to the named identifier token itself.
- `fix_hint` is the diagnostic's own fix text, falling back to the
  catalog fix for the code; it may be empty only if neither exists.
- `example` is the catalog's minimal failing example for the code
  (same text as `ailc-rs explain <CODE>`), or `null` for codes not in
  the catalog. It is illustrative, not the user's code.

## Producers

| Producer | How |
| :--- | :--- |
| CLI check | `ailc-rs check --diag-json <file>` (exit 1 on errors; warnings included with `ok:true`) |
| CLI lint | `ailc-rs lint --diag-json [file-or-dir]` |
| MCP `ail_check` | argument `"diagnostics": "v1"` (default remains the compact `{ok,e:[{c,l,col,m,fix}]}` form) |
| MCP `ail_lint` | always v1 |

The compact form remains the default where it already existed, for token
economy; v1 is the stable contract for new consumers.
