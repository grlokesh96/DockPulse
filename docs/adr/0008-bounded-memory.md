# ADR-0008: Bounded memory management

Requested identifier: ADR-007 · Status: **accepted** (validated by Phase 09 soak)

## Context

DockPulse is expected to run for days next to containers that churn, log floods,
and restart. Targets: < 15 MiB idle RSS, predictable growth, no leaks.

## Problem

How do we guarantee that memory is a function of configured caps rather than of
uptime and workload?

## Decision

Every allocation that can grow is capped, and caps are testable:

| Structure | Cap |
|-----------|-----|
| Host history | `history_samples` (60 default, 600 max) |
| Per-container trend | 60 samples of `(cpu, mem)` |
| Container table | 1024 rows, LRU eviction of non-running rows |
| Log store | 500 lines **and** 512 KiB |
| Log line | 4 KiB (truncated with marker) |
| Channels | 1024 / 256 / 256 (`AppEvent` / log batches / record events) |
| Diagnostics trackers | 512 |
| Incident timeline | 256 entries |
| Replay index | 50 000 entries |
| Replay window | 4 MiB |
| Recorder buffer | 64 KiB (+ `--max-bytes` file cap) |
| Notification queue | 8 |

Mechanisms: fixed-capacity rings (`Vec` + head index, not unbounded `VecDeque`
growth), `Arc<str>` interning for repeated names, reusable per-task buffers,
`try_send` on every producer, and `serde_json` streaming instead of `Value` trees.

## Alternatives

| Alternative | Why not |
|-------------|---------|
| Unbounded history with downsampling | Downsampling still grows; ring is simpler and matches the "60 samples" requirement. |
| Let the allocator handle it (`jemalloc`, `mimalloc`) | Adds a dependency and binary size; masks rather than bounds growth. Revisit only if Phase 09 shows arena bloat. |
| Backpressure instead of drop (`await` on full queues) | A stalled UI would then stall log decoding and metric collection, making the whole app freeze instead of dropping one sample. Dropping counters are visible, so loss is honest. |
| Memory-mapped log buffers | Complexity and platform differences for no measurable gain at 512 KiB. |

## Advantages

- Worst-case memory is arithmetic, not empirical — auditable in review.
- Caps are visible to users: dropped samples/lines are shown in the header/footer.
- Tests can assert caps directly, so regressions fail CI immediately.

## Disadvantages

- Data loss under overload is by design; mitigated by counters and by sizing
  defaults generously.
- Hard caps can surprise a user with 2000 containers; mitigated by a visible
  notice and a config knob.

## Consequences

- Any new buffer must add a cap, a test, and a row in
  [Memory Management §3](../architecture/MEMORY-MANAGEMENT.md#3-per-component-budget).
- The 15 MiB idle target should be tightened internally to 12 MiB idle / 20 MiB at
  100 containers based on the estimates in that table.

## Validation

- Per-phase cap tests; Phase 04 log-flood test; Phase 09 2-hour soak with RSS
  sampling (assert slope ≈ 0), plus a 10 000-frame render test for per-frame leaks.
