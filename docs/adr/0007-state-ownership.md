# ADR-0007: Single-owner state and event processing

Requested identifier: ADR-006 · Status: **accepted**

## Context

Three producers (host collector, engine sweep, log streams) and one consumer (the
UI) need to share evolving state. Rendering must never block on I/O, and tests
must be deterministic.

## Problem

How is application state owned and mutated without locks, without stale reads,
and without making every test a concurrency test?

## Decision

- Exactly one owner: `AppState` lives in the main event-loop task; no other task
  holds a reference to it.
- Producers hold **no** application state; they own only their own scratch
  state (previous counters, line buffers) and publish immutable payloads
  (`Arc<HostSample>`, `Vec<ContainerSnapshot>`, `LogBatch`) over bounded `mpsc`
  channels.
- All mutation happens in `update(&mut AppState, AppEvent) -> Changed`. It is a
  total, I/O-free function; side effects are returned as `Effect`s and dispatched
  by the loop.
- Staleness is prevented structurally: payloads carry `epoch` (bumped on engine
  reconnect) and monotonic `tick`; the reducer discards anything older.
- Duplicate collection requests are prevented by the scheduler's in-flight set
  and a per-sweep token.

## Alternatives

| Alternative | Why not |
|-------------|---------|
| `Arc<RwLock<AppState>>` | Rendering takes a write/read lock per frame; a slow producer can stall a frame; lock ordering becomes a review burden; tests need real threads. |
| `Rc<RefCell<_>>` in one thread | Same as above without the `Send` problem, but it invites mutation from widgets and breaks the "render is pure" property. |
| Actor per panel with requested state | More channels, correlation ids, and duplicated state; no benefit at 30 fps. |
| `dashmap`/sharded state | Overkill for a single-threaded consumer; adds a dependency. |
| Snapshot-per-frame full clone | Allocates 100 rows per frame (≈ 90 KiB/frame at 30 fps) and defeats the memory budget. |

## Advantages

- No locks anywhere in the hot path → no deadlock class, no priority inversion.
- `update()` is a pure function → dozens of tests per phase with zero async.
- Backpressure and dropping are explicit (`try_send` + counters), so a slow UI
  cannot OOM the process.
- Rendering reads a borrow of live state, so no copy cost per frame.

## Disadvantages

- The reducer can become a large `match`; mitigated by splitting per domain
  (`update/containers.rs`, `update/logs.rs`) while keeping one entry point.
- Producers must copy data out of their own buffers (one copy per sample) —
  accepted, because it is one allocation per second per producer, not per frame.
- If a future feature needs cross-task shared caches (e.g. an image cache), it
  will need its own ADR; the default answer is "send it to the loop".

## Consequences

- Any code review that adds `Mutex`, `RwLock`, or a second `mpsc` consumer of
  `AppState` must reference this ADR and justify the change.
- Tests drive `update()` directly; the loop itself is tested once, not per feature.

## Validation

- Phase 01: reducer tests for selection, sorting, filtering, pause, overlay.
- Phase 03: stale-epoch test (a stats batch from `epoch 1` is ignored after an
  `epoch 2` reconnect) and a duplicate-suppression test.
- Phase 09: soak test asserts no lock contention exists (no locks) and RSS stays
  flat.
