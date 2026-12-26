# ADR-0005: Async runtime selection and shape

Requested identifier: ADR-004 · Status: **provisional** (Phase 09 gate)

## Context

Bollard is Tokio-native, so a Tokio runtime is effectively required for the
engine layer. DockPulse has ~10 tasks, all I/O-bound except `sysinfo` refresh and
JSON (de)serialization. Budgets: < 1 % idle CPU, < 15 MiB RSS, < 200 ms startup.

## Problem

Which runtime flavour, and with which features, without pulling in the whole of
Tokio?

## Decision

`tokio` with `default-features = false`, features
`["rt", "macros", "sync", "time", "net", "io-util"]`; `#[tokio::main(flavor =
"current_thread")]`. All blocking work (`sysinfo`, file I/O) goes to
`spawn_blocking`. Terminal input keeps its dedicated OS thread (it is a blocking
poll by nature). `rt-multi-thread`, `full`, `fs`, `signal`, `process`,
`parking_lot`, `test-util` (in the binary) stay off.

## Alternatives

| Alternative | Trade-off |
|-------------|-----------|
| `rt-multi-thread` (default) | +N threads and stacks, more cross-thread wakeups, nondeterministic tests. Justified only if one core is saturated by CPU-bound work at 500 containers. |
| `full` features | Adds `fs`, `process`, `signal`, `parking_lot`, `rt-multi-thread` — we use none of them in the binary (`fs` is replaced by `spawn_blocking` + `std::fs`), and each adds code size. |
| `tokio::signal` for SIGINT instead of `signal-hook` | Would unify shutdown, but Phase 00's `signal-hook` path is implemented and tested `[verified]`; a second SIGINT mechanism is a correctness risk. Migrate only if both can be replaced in one reviewed change. |
| `smol`/`async-std` | Bollard requires Tokio; mixing executors is not worth it. |
| Threads + blocking sockets | Reimplements timeouts/cancellation Bollard already needs; higher per-container cost. |

## Advantages

- One poller thread: minimal RSS, no cross-thread synchronization in the hot path.
- Deterministic with `start_paused` for tests.
- Explicit feature list keeps binary size and CVE surface down.

## Disadvantages

- A CPU-heavy task (stats JSON parsing at 500 containers) shares the thread with
  rendering; mitigated by measuring and by `spawn_blocking` for the truly
  expensive parts.
- `current_thread` requires discipline: any accidental `std::fs` call in an async
  fn blocks the UI. Mitigation: `#![deny(clippy::await_holding_lock)]` plus a
  review rule, and clippy's `blocks_in_async`-style lints where applicable.

## Consequences

- If Phase 09 shows `tick_lag` p99 > 200 ms or idle CPU > 1 %, switch to
  `rt-multi-thread` with `worker_threads = 2` behind a one-line change (the
  runtime attribute is the only switch).
- `spawn_blocking` pool size is left at default but the app must never queue more
  than 2 concurrent blocking jobs (asserted in tests via a counter).

## Validation

- Phase 01: loop latency test with `start_paused`, asserting tick handling and
  frame throttle.
- Phase 09: measure idle CPU, `tick_lag` p99, and RSS for current_thread vs
  multi_thread(2) at 10/100/500 containers; record the numbers in
  `PERFORMANCE-BUDGET.md` before changing the decision.
