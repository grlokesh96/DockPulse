# ADR-0009: Incident storage format

Requested identifier: ADR-008 · Status: **provisional** until Phase 06 freezes `/1`

## Context

Recordings are the product's differentiator and are shared with other people
(tickets, chats, CI artefacts). Requirements: streaming writes, bounded memory,
crash tolerance, deterministic replay, human inspectability, schema evolution,
no mandatory compression or database.

## Problem

Which on-disk format satisfies all of that with the smallest dependency and
implementation cost?

## Decision

**JSON Lines**, one self-describing object per line, with an explicit envelope
`{v, seq, t_ms, kind, …}` and `header.schema = "dockpulse.record/1"`
(see [Incident Replay §2](../architecture/INCIDENT-REPLAY.md#2-file-format--dockpulserecord1)).

Key choices:

- Relative `t_ms` (monotonic, non-decreasing) + one absolute `recorded_at_ms` in
  the header → deterministic playback, no timestamp crate needed.
- `seq` assigned by the producer before queueing → file order proves ordering and
  gaps prove loss.
- Flat envelope, unknown-kind-skip policy, additive-only changes within `/1`.
- No logs, env, cmdline, hostname, or digests by default.

## Alternatives

| Alternative | Why not |
|-------------|---------|
| CBOR/MessagePack | Smaller, but unreadable in a terminal and needs an extra crate; debugging a user's incident would require our own tooling. |
| Protobuf | Needs codegen/build step and a schema compiler; hostile to "read it with `jq`". |
| SQLite | Violates "no mandatory database", adds a C library to the build, complicates streaming/append semantics. |
| Custom binary framing | Best density, worst inspectability and worst forward compatibility; error-prone to implement. |
| Compressed JSONL (`.zst`) | Good later; rejected for MVP to avoid a compression dependency (documented as deferred). |

## Advantages

- `tail -f`, `jq`, `grep` work on an incident file with no tooling.
- A truncated last line is detectable and ignorable — crash tolerance for free.
- Schema evolution is trivial and reviewable.
- Size is acceptable: ~2 events/s idle + 100 stat events/s ≈ 40–60 MB/hour at 100
  containers `[estimate]`; `stats_every` and `--max-bytes` bound it.

## Disadvantages

- 2–4× larger than binary formats; mitigated by the size cap and `stats_every`.
- JSON numbers lose nothing here (u64 counters are serialized as integers by
  serde; floats are `f32` → serialized as `f64`-compatible decimals).
- No built-in integrity hash; mitigated by `seq` monotonicity plus optional
  checksum in `/2` if requested.

## Consequences

- The writer never emits a partial line (single `write_all` per line from the
  buffer).
- Readers must tolerate unknown kinds and fields forever.
- `report` reads the same file, so no second format for machine consumption.

## Validation

- Phase 06 acceptance criteria R-1…R-15 (round-trip, truncation, corruption,
  unknown kinds, permissions, no sensitive fields).
- Freeze `/1` in the Phase 06 Definition of Done; further changes require `/2`.
