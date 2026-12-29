# AIL v3.1.0 Non-Tautological Agent Methodology (`audit/AGENT_METHODOLOGY.md`)

> **Historical (pre-v2):** measurements/record from the Python-compiler
> era; runners deleted in v2 Phase 2, task subjects kept as data.


## What Was Wrong in v3.0.0
The v3.0.0 agent benchmark scored other compilers against AIL's own JSON diagnostic schema, creating a tautological 100% vs 0% comparison.

## Corrected v3.1.0 Methodology
Every compiler is invoked in **its own native diagnostic format** (`ail check --json`, `rustc --error-format=json`, `gcc -fdiagnostics-format=json`, `clang`, `python3`, `node`) on an equivalent type-mismatch bug and scored against **6 objective, schema-agnostic "machine-actionable" criteria**:
1. Native structured JSON output available
2. Machine-distinguishable error code or category
3. Exact file + line + column span
4. Distinguishes expected vs actual type/token
5. Actionable repair hint / note
6. Concrete machine-applicable fix emitted on the diagnostic

### Live Measured Comparison (`benchmarks/raw/agent_bench_v31.json`)

| Compiler | Native Format | JSON | Code | Span | Exp/Act | Hint | Auto-Fix | Score | Check Time |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| AIL v3.1.0 | `ail check --json` | Yes | Yes | Yes | Yes | Yes | No | **5/6** | 91.16 ms |
| Rust 1.63 | `rustc --error-format=json` | Yes | Yes | Yes | Yes | No | No | **4/6** | 55.13 ms |
| GCC 12.2 | `gcc -fdiagnostics-format=json` | Yes | Yes | Yes | Yes | No | No | **4/6** | 9.17 ms |
| Clang 14.0 | `stderr text (caret + [-W...])` | No | Yes | Yes | Yes | No | No | **3/6** | 49.62 ms |
| Python 3.11 | `stderr traceback` | No | Yes | Yes | Yes | No | No | **3/6** | 11.83 ms |
| Node.js 18 | `stderr stack trace` | No | Yes | Yes | Yes | No | No | **3/6** | 146.05 ms |

*Honesty note*: AIL scores **5/6** (not 6/6) on an un-coercible `"hello"`-to-`i64` type mismatch because no safe mechanical auto-fix exists for an arbitrary string-to-integer mismatch.

## LLM API Token Cost Disclosure
**Status: UNVERIFIED** — No live external LLM API key is available in this sandbox. No synthetic token-cost or LLM-pass-rate numbers are claimed.

## Exact 6 `ail fix` Mechanical Auto-Repair Cases (Verified + Idempotent)
All 6 cases below were executed live via `benchmarks/agent_bench/run_agent_bench_v31.py`, passed `ail check` after repair, and were verified idempotent (a second pass produces 0 changes).

### `1_immutable_assign_E0403` (fixed=True, idempotent=True)
```diff
--- a/1_immutable_assign_E0403.ail
+++ b/1_immutable_assign_E0403.ail
@@ -1,5 +1,5 @@
 fn main() -> i64 {
-    let x = 10;
+    let mut x = 10;
     x = 20;
     return x;
 }
```
### `2_immutable_mut_borrow_E0403` (fixed=True, idempotent=True)
```diff
--- a/2_immutable_mut_borrow_E0403.ail
+++ b/2_immutable_mut_borrow_E0403.ail
@@ -1,5 +1,5 @@
 fn main() -> i64 {
-    let x = 10;
+    let mut x = 10;
     let r = &mut x;
     return 0;
 }
```
### `3_use_after_move_E0401` (fixed=True, idempotent=True)
```diff
--- a/3_use_after_move_E0401.ail
+++ b/3_use_after_move_E0401.ail
@@ -1,6 +1,6 @@
 struct BoxVal { v: i64 }
 fn main() -> i64 {
     let a = BoxVal { v: 1 };
-    let b = a;
+    let b = a.clone();
     return a.v;
 }
```
### `4_missing_stdlib_import_core_E0202` (fixed=True, idempotent=True)
```diff
--- a/4_missing_stdlib_import_core_E0202.ail
+++ b/4_missing_stdlib_import_core_E0202.ail
@@ -1,3 +1,4 @@
+use std::core;
 fn main() -> i64 {
     return clamp_i64(42, 0, 10);
 }
```
### `5_missing_stdlib_import_math_E0202` (fixed=True, idempotent=True)
```diff
--- a/5_missing_stdlib_import_math_E0202.ail
+++ b/5_missing_stdlib_import_math_E0202.ail
@@ -1,3 +1,4 @@
+use std::math;
 fn main() -> i64 {
     let y = relu_f64(-3.0);
     return (y as i64);
```
### `6_missing_semicolon_E0002` (fixed=True, idempotent=True)
```diff
--- a/6_missing_semicolon_E0002.ail
+++ b/6_missing_semicolon_E0002.ail
@@ -1,4 +1,4 @@
 fn main() -> i64 {
-    let x = 10
+    let x = 10;
     return x;
 }
```
