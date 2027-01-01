# Async decision packet (AIL-1)

- **Status**: Draft decision packet — **not accepted, no semantics merged**.
  Expands `rfcs/0001-async-decision.md` with verified current state,
  cancellation/timeout and error-propagation design, a costed phased plan,
  kill criteria, and the red-test list a prototype must start from.
- **Verified against**: `integration/week-2027-01` @ `2c2d645`, 2027-01-01,
  Linux x86_64. Branch: `slice/ail-async-packet` (local only).
- **Recommendation in one line**: **Option C now** (no async; keep `W0602`
  honesty), **Option A pre-designed and gated** (thread-backed limited
  `Future<T>`, est. 15–25M agent tokens) to build only on Parsa's explicit
  decision or a real corpus need; **Option B rejected** until a
  many-connection use case exists.

## 1. Verified current state (code, not docs)

| Fact | Evidence |
|---|---|
| `async fn` / `.await` parse, run **synchronously**, warn `W0602` | `ailc-parser::concurrency_warnings` emits `W0602` for `is_async` fns and `await` unary exprs; fix hint "remove async or wait for async support" |
| `.await` lowers to its operand (true no-op, not a C call) | `ailc-codegen` `Expr::Unary { op: "await" }` arm; regression case `tests-rs/cases/async_honesty/await_runs_synchronously` (green) |
| `spawn { }` runs on a real OS thread, task-group joined before the next non-spawn statement / return / fn exit | `ailc-codegen` `Stmt::Spawn` + `emit_spawn_join`; runtime `ail_task_group_spawn`/`ail_task_group_join_all` (pthread) |
| Thread-create failure in a task group: join existing, retry once, then **run inline silently** | `runtime/src/ail_runtime.c` `ail_task_group_spawn`. `ail_thread_spawn` (non-group) panics instead. This silent degradation must not be inherited by futures |
| `Send`/capture and data-race checks exist for spawn | `ailc-borrow`: non-`Send` capture in spawn rejected (Mutex/Channel are `Send`; String/Tensor/Arena/Tape/heap collections are not), mutating an outer variable inside spawn is a data-race error |
| Effect rows are checked through function values | `E0701` machinery in `ailc-parser` (row slots, closure rows, `dyn Trait` union, generic instantiation) — the substrate a `Future<T>` row would reuse |
| `std::async` is meta-only | `stdlib/async.ail`: `TaskHandle`/`PollState`/`ChannelConfig` structs + pure constructors; no executor, no polling of real work. Its header ("executor queues") overclaims and should be relabeled under any option |
| WASI target: no threads, `spawn` is a hard `E0603`-style codegen error; `async`/`.await` keep synchronous `W0602` semantics | `ailc-codegen` wasm32-wasi spawn arm; `docs/wasi.md` |
| No `Future<T>` type, no cancellation, no timeout API, no executor | grep over `ailc-rs/`, `runtime/`, `stdlib/` (2027-01-01) |

### Spike finding on this branch (bug, fixed here, not async semantics)

Writing the manual-future spike case (4 spawns in one fn) exposed a codegen
bug: the spawn env variable was minted as `__ail_senv_N` via
`fresh_tmp("senv")`, the same namespace as the spawn env typedefs
`__ail_senv_<sid>`. With ≥3 spawns in a function the variable shadows the
typedef in C and compilation fails (`'__ail_senv_5' undeclared`) even though
`check` passes. Fixed by minting `__ail_spawn_env_N`
(`ailc-codegen` `Stmt::Spawn` arm). Regression/spike case:
`tests-rs/cases/async_honesty/manual_thread_future_pattern` — red before,
green after (2/2 `async_honesty` cases pass). Lesson for Option A: the
thread substrate works but is not battle-tested at fan-out widths a future
API would invite; fan-out cases belong in the red list (§7).

## 2. Use-case corpus (fresh grep, 2027-01-01)

`async fn` / `.await` in `examples/ apps/ tools/ stdlib/ tests-rs/cases/`:
exactly two files —

1. `examples/03_async_web_server/main.ail`: `async fn handle_request` passed
   as a plain callback to synchronous `http_serve`; **never awaits**. Under
   any option this must keep working or be migrated in the same slice.
2. `tests-rs/cases/async_honesty/await_runs_synchronously`: the honesty case.

`spawn` users: `examples/04_systems_program`, `examples/16_windows_dx12_game`,
and safety/effects cases (200-spawn task group + channel producer/consumer,
non-`Send` capture rejection, spawn data-race rejection). Parallelism demand
that exists is already served by `spawn` + `channel_i64_*` + `MutexI64`.

Hypothetical demand async would serve, honestly graded:

| Use case | Needs | Served today? |
|---|---|---|
| Parallel file reads / HTTP client fan-out (≤ dozens) | overlap of blocking IO | Yes, awkwardly: manual spawn+channel (spike case proves the pattern; RFC 0001 measured 8×50 ms: sync 401 ms vs manual future 51 ms) |
| Agent/human familiarity (Rust/JS arrivals expect `async`) | surface ergonomics | No — `W0602` is the mitigation; syntax is a known trap |
| Many-connection server (100s–1000s sockets) | cooperative multiplexing | No. Option A does **not** solve this either (thread per call); only B does, and `http_serve` is a synchronous C loop today |
| Cancellation / timeouts of in-flight work | cancel tokens | No — and A cannot truly cancel a running thread (§4) |
| Structured concurrency with values (join returns `T`, not just side effects) | typed join | Partially: channel recv is the untyped-i64 version |

Conclusion: zero corpus programs are blocked on async. The value is
ergonomics + familiarity, which is real but does not justify irreversible
semantics merged while the user is away.

## 3. Options

### A. Thread-backed limited `Future<T>` (smallest honest step)

Semantics sketch (all points are decisions for Parsa, §8):

- Calling an `async fn` **starts eagerly** on a new OS thread and returns
  `Future<T>`; `.await` joins and yields `T`. (Lazy start would need a
  scheduler to ever run it — that is option B in disguise.)
- Owned, `Send` arguments and results only. Borrowed args/results,
  non-`Send` captures, `async` methods/trait fns, and recursive async get a
  **hard diagnostic**, never silent synchronous fallback.
- **Effect row checked at the call (spawn) site**, carried on the
  `Future<T>` type; `.await` itself is effect-free. Checking at await would
  be unsound: the effects already happened on the other thread. Reuses the
  `E0701` row machinery; a future created under `@fs` must not be awaitable
  into a pure context as a laundering trick — the row travels with the type.
- **Drop joins.** Dropping an un-awaited future blocks until it finishes;
  it never detaches silently. (Detach-on-drop is the classic footgun and
  breaks structured concurrency; join-on-drop can deadlock in
  spawn-then-consumer patterns — documented, same class as today's
  spawn-then-consumer-loop limitation.)
- Thread-create failure is a **trap**, not inline execution (diverges from
  current task-group fallback deliberately; see §1).
- Resource bound: thread-per-call must be documented as such; consider a
  documented soft cap diagnostic is *not* proposed — honesty in docs plus
  the trap on OS refusal. A bounded pool is a follow-up decision, not v1.
- WASI: `async fn` call / `.await` on wasm32-wasi stays synchronous-with-
  `W0602` **or** becomes a hard error like `spawn`. Recommendation: hard
  error, matching `spawn`, so semantics do not silently differ per target.
  This is a gate question (§8).

### B. Cooperative executor (real async)

State-machine lowering (or stackful coroutines), waker/poll protocol, timer
wheel, nonblocking rewiring of `@net`/`@fs` runtime calls, cancellation
points, locals-across-await ownership/drop elaboration interacting with the
borrow checker everywhere. Lazy futures, true cancellation, many-connection
servers. Cost is a multiple of A (§6) and every async fn's codegen changes.
Benefit materializes only with many concurrent IO tasks, which the corpus
does not have. **Rejected for now**; revisit only with a concrete
many-connection program in `apps/`.

### C. No async (RFC-only) — recommended now

Keep `W0602`; keep this packet + RFC 0001 as the public decision record;
spend the budget where the corpus actually exercises the language
(stdlib/registry depth). Cheap honesty improvements that are *not* async
semantics and can land anytime: relabel `std::async` header (meta-only),
document the manual spawn+channel future pattern (spike case is the
example), keep QUICKSTART/VERIFY wording accurate. Risk: `async` syntax
remains a trap for newcomers — mitigated by the warning text naming the
remedy.

### Comparison

| Axis | A: thread Future | B: cooperative | C: none |
|---|---|---|---|
| Overlap of blocking IO | yes (thread/call) | yes | manual spawn+channel |
| Many connections | no | yes | no |
| Cancellation | no (join-on-drop only) | yes | n/a |
| Timeout | poll-only, work continues (§4) | real | n/a |
| Effect-row risk | medium (row on type) | high (rows across suspension) | none |
| WASI story | hard error (proposed) | could run single-threaded | sync + `W0602` |
| Irreversibility | eager start, join-on-drop, effect-at-spawn | everything | none |
| Est. cost | 15–25M tokens | 60–120M (estimate, §6) | ~0–0.5M |

## 4. Cancellation & timeout

- **A has no cancellation.** An OS thread running arbitrary AIL/C cannot be
  safely killed. The honest v1 surface is: no `cancel()`, drop = join.
  Anything named `cancel` that merely detaches would lie.
- **Timeout under A** can only be `await_timeout(f, ms) -> Option<T>`-style
  polling: on expiry the caller proceeds but the thread keeps running and
  the future must still be joined at drop — so timeout does not bound total
  work, only waiting. If offered at all, it must be named/documented as
  wait-bounding, and the still-running thread's effects (already granted at
  spawn) continue. Recommendation: **not in A v1**; add only with a use case
  that accepts those semantics in writing.
- Cooperative cancellation *tokens* (a shared `MutexI64`/atomic flag the
  callee polls) already work today with spawn and need no language change;
  document the pattern instead of building it in.
- **B** is the only option with real cancellation (drop = cancel at next
  suspension point), which is precisely why B's drop/elaboration cost is
  high: every local live across an await needs a defined drop path.

## 5. Error propagation

- Today: traps/panics (`ail_panic`, checked-arithmetic traps, assert) abort;
  recoverable errors are values (`ResultI64`, `FsReadResult`, …). There is
  no exception unwinding to propagate.
- **A**: a trap in the callee thread must surface at `.await` as a trap with
  the callee's message preserved — never swallowed, never converted to a
  default value, and never aborting the process from the worker thread
  without the awaiter knowing which future failed. Implementation note:
  worker catches at the thread boundary, stores trap payload in the result
  slot, await re-raises. Value-errors (`Result`-shaped returns) need no
  special handling: `Future<FsReadResult>` awaits to the result value.
  `?`-style propagation through await is sugar, explicitly out of v1 scope.
- **B**: same trap story plus cancellation-as-error must be distinguishable
  from callee traps; another reason B is not a small step.
- Double-await, await on non-future, and use-after-await are compile errors
  (move semantics: await consumes the future).

## 6. Costed plan (agent tokens, incl. review loops; estimates)

### Option A — 15–25M total, phased with gates

| Phase | Work | Est. | Gate to proceed |
|---|---|---|---|
| A0 | Parsa accepts/amends semantics (§8 answers recorded in RFC 0001) | ~0 | decision exists |
| A1 | Red tests first (§7) as cases; `Future<T>` type + await typing + effect row on type in typeck | 3–5M | red list compiles as failing cases; effect-at-spawn tests red for the right reason |
| A2 | Borrow checker: move-into-thread, `Send` bounds on args/result, use-after-await, drop-joins elaboration | 3–5M | non-`Send`/borrowed rejections green; no `E0701` regressions |
| A3 | Codegen + runtime: env struct + result slot per async fn (reuse spawn helpers), trap capture at thread boundary, thread-create trap, WASI hard error | 5–8M | overlap timing case green; ASan/UBSan clean on future cases |
| A4 | Diagnostics/LSP/MCP, `W0602` retired for supported subset only, docs (GAPS/QUICKSTART/VERIFY/SPEC/spec-mini budget), example 03 migrated or exempted, `std::async` implemented-for-real or relabeled | 2–4M | honesty + toolchain + cases suites green |
| A5 | Hardening: fan-out width cases (≥8 futures), Windows compile-check in CI (execution labeled unverified until run on Windows), deadlock-pattern documentation | 2–3M | CI green on Linux/Windows/macOS |

### Option B — 60–120M (rough estimate, not measured)

Executor + state-machine codegen (25–45M), nonblocking `@net`/`@fs` runtime
rewiring (15–30M), cancellation/drop elaboration + borrow interactions
(10–25M), docs/diagnostics/hardening (10–20M). Uncertainty is high because
no part of the current codegen lowers suspension points.

### Option C — 0–0.5M

This packet, `std::async` relabel, manual-pattern documentation. Optional
spawn ergonomics (typed join handle without async syntax) would be a
separate 3–6M decision and is *not* smuggled into C.

## 7. Red-test list for the prototype (write before A1 code)

Each becomes a `tests-rs/cases/async_future/<name>/` case; all must be red
for the stated reason before implementation and green after. Proposed new
diagnostic codes are placeholders for Parsa/RFC to assign.

| # | Case | Mode | Expected |
|---|---|---|---|
| 1 | `overlap_timing` | run | 8 futures × 50 ms sleep, sum correct, wall < 200 ms (vs ~400 ms sync) |
| 2 | `await_value_types` | run | `Future<i64>`, `Future<str>`, `Future<struct>` await to correct values |
| 3 | `effect_denied_at_call_site` | check | `@fs async fn` called from pure fn → `E0701`-class error at call, even if never awaited |
| 4 | `effect_row_travels_with_future` | check | future created under `@fs`, passed to pure fn and awaited there → error (no laundering) |
| 5 | `non_send_arg_rejected` | check | `Tensor`/`String` arg to async fn → hard error naming `Send` |
| 6 | `non_send_result_rejected` | check | async fn returning non-`Send` → hard error |
| 7 | `borrowed_arg_rejected` | check | `&T` param on async fn → hard error |
| 8 | `drop_joins` | run | un-awaited future's side effect (channel send / mutex add) visible after scope exit; no detached thread |
| 9 | `trap_propagates_at_await` | run | callee assert/trap → await traps with callee message; process does not silently continue |
| 10 | `double_await_rejected` | check | second `.await` on same future → move/use-after-await error |
| 11 | `await_non_future_rejected` | check | `.await` on `i64` → type error (today: `W0602` no-op) |
| 12 | `recursive_async_rejected` | check | async fn awaiting itself (direct cycle) → hard diagnostic |
| 13 | `async_method_rejected` | check | `async` impl/trait method → hard diagnostic in v1 |
| 14 | `fanout_width_64` | run | 64 futures in one fn complete correctly (guards the §1 env-name class of bug) |
| 15 | `wasi_async_hard_error` | check | async call under `--target wasm32-wasi` → hard error like `spawn` (if §8 Q3 = hard error) |
| 16 | `example03_compat` | run/check | `examples/03_async_web_server` still checks, or migrated form does |
| 17 | `no_silent_sync_fallback` | run | unsupported shape never runs synchronously without a diagnostic (meta-case over 5–7, 12, 13) |
| 18 | `result_value_passthrough` | run | `Future<FsReadResult>`-shaped value error awaits as a value, not a trap |

Already green and must stay green: `async_honesty/await_runs_synchronously`
(until `W0602` retirement is scoped in A4),
`async_honesty/manual_thread_future_pattern`, honesty suite, toolchain
suite, full cases suite.

## 8. Gate: decisions needed from Parsa (before any A code)

1. **Build A at all, or stay on C** until a real program needs overlap?
   (Recommendation: stay on C now.)
2. If A: **eager start + join-on-drop + effect-at-spawn** — accept these
   three irreversible semantics, or amend which?
3. If A: on WASI, async = **hard error** (like `spawn`, recommended) or
   synchronous-with-`W0602` (target-dependent semantics)?
4. If A: **no cancellation/timeout in v1** (recommended), or is
   wait-bounding `await_timeout` required despite work continuing?

## 9. Kill criteria (any one stops A, ship RFC + branch only)

- Mid-build (end of A2) estimate shows >2 days of typeck/codegen work
  remaining beyond the phase budget, or A1+A2 exceed 12M tokens.
- Effect checking cannot be made sound at spawn site without weakening
  existing `E0701` guarantees.
- Drop-joins elaboration requires changing ownership semantics for
  non-async code.
- ASan/UBSan findings on future cases that need runtime redesign rather
  than local fixes.
- Windows thread runtime parity cannot be compile-verified in CI.

## 10. Compatibility & migration

- Today every `async fn` call is synchronous; under A it becomes eager
  thread spawn — timing, effect timing, and thread-local visibility change
  (e.g. `fs_last_error` is thread-local). This is a breaking semantic change
  for the one corpus user (example 03) and must be versioned/documented as
  such, not slipped in as a bugfix.
- `W0602` is retired only for the supported subset; unsupported shapes move
  from warning to hard error in the same slice, so no program silently
  changes meaning.
- `std::async` meta-structs: implement for real under A or relabel/remove;
  under C, relabel header only. Leaving a fake executor in stdlib is the
  one outcome every option forbids.
