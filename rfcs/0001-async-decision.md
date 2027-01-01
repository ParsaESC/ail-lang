# RFC 0001: Async — thread-backed Future vs RFC-only

- **Author(s)**: Muse (autonomous week, integration prep)
- **Status**: Draft — decision packet, NOT accepted, nothing merged
- **Target Version**: 2.x.0 (only if Parsa accepts)

## Summary

`async fn` / `.await` are parsed today but run synchronously with warning
`W0602` (honesty test `async_warns`). `spawn { ... }` already runs on a real
OS thread (task groups, joined before the next non-spawn statement).
This packet evaluates (A) a thread-backed limited `Future<T>`, (B) a
cooperative executor, and (C) RFC-only / no async yet, and recommends
**C now, A later behind a gate** (see Recommendation).

## Motivation — use-case corpus (evidence, not vibes)

Searched `examples/`, `apps/`, `tools/`, `stdlib/`, `tests-rs/cases/` for
`async fn` / `.await`: exactly **one** user exists,
`examples/03_async_web_server/main.ail`, and it does not await anything —
`handle_request` is an `async fn` passed as a plain callback to the
synchronous C runtime loop `http_serve(port, max_reqs, handle_request)`.
No program in the repo needs to overlap two awaited operations, cancel
work, or multiplex many sockets. Parallelism needs that do exist
(200-spawn task group, channel producer/consumer) are already served by
`spawn` + `channel_i64_*` + `MutexI64`, with `Send` capture checks
(`E0603`), spawn data-race checks (`E0501`), and effect rows checked
through function values (`E0701`).

What async would unlock, honestly: ergonomic overlap of blocking IO
(parallel file reads, HTTP client fan-out) without manual channels, and
familiarity for agents/humans arriving from Rust/JS. It would not unlock
scalable many-connection servers under option A (one OS thread per
in-flight call), and nothing in the current corpus is blocked on it.

## Spike (prototype evidence, no compiler change)

A manual thread-backed future using only shipped primitives
(`spawn` + `channel_i64_*`, eager start, await = recv) was run against
the synchronous and current-`async` forms of the same workload
(8 × 50 ms sleeps, sum of squares = 204), Linux x86_64, single run each:
synchronous **401 ms**; manual thread-backed future **51 ms** (~7.9×,
i.e. full overlap); current `async`/`.await` form **401 ms** — and only
after fixing a bug the spike exposed: `.await` lowered to a C
`await(...)` call, so it previously failed C compilation despite `W0602`
claiming synchronous evaluation (regression case
`tests-rs/cases/async_honesty/await_runs_synchronously`).
The spike proves the runtime substrate (threads, channels, join) already
delivers the overlap; what is missing is purely language surface:
`Future<T>` typing, effect rows on futures, and drop/cancel semantics.

## Options

### A. Thread-backed limited `Future<T>` (smallest honest step)

Semantics: calling an `async fn` starts it eagerly on a new OS thread
and returns `Future<T>`; `.await` joins and yields `T`. Owned/`Send`
arguments and results only; the callee's effect row is carried on the
`Future<T>` type and must be granted at the call site (spawn point),
not at await. No cancellation: dropping a future joins it (documented),
it never detaches silently. Panic/trap in the callee propagates at
await as a trap, not a swallowed value. Unsupported shapes (borrowed
args/results, non-`Send` captures, `async` methods/trait fns, recursive
async) get a hard diagnostic, never silent synchronous fallback —
including the runtime's current thread-create-failure inline fallback,
which must become a trap or a documented, tested degradation for
futures.

Cost estimate (agent tokens, incl. review loops): 15–25M. Surface:
parser (already parses), typeck (`Future<T>` type, await typing, effect
row), borrow checker (move-into-thread, `Send` bounds, use-after-await),
codegen (env struct + result slot per async fn, reusing spawn helper
machinery), runtime (result slot + join handle), LSP/MCP diagnostics,
spec-mini + docs + example 03 migration. Risks: thread-per-call
resource exhaustion presented as "async" (must be documented as such);
deadlock class already known for spawn-then-consumer-loop; effect
soundness if the row is checked at await instead of spawn; Windows
thread runtime parity (pthread shim) unverified by execution here.

### B. Cooperative executor (spawn/yield, timers, structured concurrency)

Real async: state-machine lowering or stackful coroutines, waker/poll
protocol, timer wheel, cancellation. This is a new runtime + a new
codegen strategy for every async fn (locals across await points),
interacting with ownership/drop elaboration everywhere. Cost estimate:
well above A's 15–25M (plan estimate for full executor was rejected for
this week); kill criteria in the week plan (>2 days typeck/codegen
remaining at mid-build, or unsound effect checking → stop) would very
likely trigger. Benefit over A only materializes with many concurrent
IO-bound tasks, which the corpus does not have. **Rejected for now.**

### C. RFC-only, no async yet (recommended now)

Keep `W0602` honesty warning; spend the same budget on registry/stdlib
depth, which the corpus and agent-repair benchmark actually exercise.
Cost: this packet + keeping diagnostics accurate (~0). Risk: `async`
syntax stays a trap for newcomers — mitigated by the warning text,
QUICKSTART/VERIFY notes, and this RFC being the public decision record.

## Recommendation

**Adopt C now; pre-approve A behind the gate below, to build only when
a real program needs overlap that spawn+channels make painful** (e.g. a
parallel HTTP client or file-IO fan-out in `apps/`), or when Parsa
directs it. Rationale: zero corpus demand, spawn already covers
parallelism, A's semantics are irreversible once published (eager start,
join-on-drop, effect-at-spawn), and irreversible language decisions are
not merged while the user is away (week-plan hard rule). B is rejected
until a many-connection use case exists.

## Gate criteria for building A (all required)

1. Decision recorded by Parsa (accept this RFC or amend semantics).
2. Red tests first: spawn/await overlap timing, effect row denied at
   call site (`E0701`-style), non-`Send` arg/result rejection, borrowed
   arg rejection, drop-joins (no detached thread), trap propagation,
   double-await rejection, await on non-future rejection, recursive
   async diagnostic, example 03 either migrated or explicitly exempted.
3. No silent sync fallback anywhere, including thread-create failure.
4. Full honesty + toolchain + cases suites green; ASan/UBSan clean on
   future cases; Windows compile-checked in CI, execution labeled
   unverified until run on Windows.
5. Docs in the same slice: GAPS, QUICKSTART, VERIFY, SPEC, spec-mini
   token budget respected; `W0602` retired only for the supported
   subset, kept (or replaced by a hard error) for the rest.
6. Kill criteria: >2 days typeck/codegen remaining at mid-build, or
   effect checking unsound → stop, ship RFC + branch only.

## Compatibility & Migration

Today every `async fn` call is synchronous; under A it becomes eager
thread spawn, changing timing, effect timing, and thread-local state
visibility (e.g. `fs_last_error` is thread-local). Example 03's
`handle_request` passed to `http_serve` must keep working or be
migrated in the same slice. `std::async` is currently meta-only structs
(`TaskHandle`/`PollState`/`ChannelConfig`) — under A it must be either
implemented for real or removed/relabeled, not left as a fake executor.
