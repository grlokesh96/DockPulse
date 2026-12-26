# ADR-0010: Offline replay architecture

Requested identifier: ADR-009 · Status: **accepted** (implemented in Phase 06)

## Context

An SRE debugging an incident should be able to hand a colleague a file and have
them see what happened — with no Docker, no Podman, no network, no root, and
without the original host.

## Problem

How do we replay recorded state faithfully while guaranteeing zero coupling to
live systems, deterministic output, bounded memory, and fast seeking?

## Decision

1. **Replay is a first-class command, not a mode toggle on the live app**: it
   constructs no engine, no host collector, and no socket. A test poisons engine
   construction so any accidental use fails loudly.
2. **One reducer**: replay converts recorded events into the same `AppEvent`s the
   live monitor uses and calls the same `update()`. There is no second state
   machine to drift.
3. **One clock**: `ManualClock`, advanced by `tick_ms × speed`. Nothing reads the
   wall clock. Timestamps are relative to the header.
4. **Bounded seek index**: `(t_ms, byte_offset, seq)` every ~500 ms or 200 events,
   capped at 50 000 entries; seeks reopen the file at the nearest offset and scan
   forward with rendering suppressed.
5. **Playback is a state machine** (`Ready/Playing/Paused/Seeking/Ended`) with
   speeds {0.25…8}, forward/backward seek, and a timeline overlay. A seek always
   lands paused.
6. **Demo is replay**: `dockpulse demo` plays an embedded, deterministic
   `Vec<RecordEvent>`; `demo --record` dumps exactly that stream. This makes the
   demo a regression fixture, not a separate code path.

## Alternatives

| Alternative | Why not |
|-------------|---------|
| Toggle inside the live monitor (`R` to replay a file) | Entangles engine state with replay state; the offline guarantee becomes a runtime check instead of a structural one. |
| Load the whole file into memory and index in RAM | Unbounded memory for a long incident; conflicts with ADR-0008. |
| Re-run collectors against the recorded host | Impossible offline, and non-deterministic. |
| Record a video/asciicast of the TUI | Not queryable, not inspectable, huge, and cannot produce a report. |
| Store precomputed rendered frames | Fragile across terminal sizes and versions; defeats adaptive layout. |

## Advantages

- Structural offline guarantee (no engine code in the path) is easy to test and
  easy to explain.
- Determinism means replay is a regression test for the diagnostics engine.
- Seeking stays O(index spacing) instead of O(file).
- Demo runs in CI with no daemon, which makes the flagship feature demoable on
  every PR.

## Disadvantages

- Replay sees only what was recorded; anything not selected at record time is
  absent (mitigated by recording findings and lifecycle by default).
- Rendering cannot be reconstructed exactly if the terminal size differs (by
  design: layout adapts).
- Seek-backward requires file re-open; acceptable for local files.

## Consequences

- Recording selection policy becomes part of the product contract (changing it is
  a schema-level decision).
- `report` shares the reader, so machine output and visual replay cannot disagree.
- Any new live event kind must be added to the recorder, the replay mapping, and
  the `/1` docs in the same PR.

## Validation

- Phase 06 acceptance criteria R-1…R-16, especially determinism (R-4), offline
  operation (R-9), and seek equivalence (R-10).
- Phase 01 ships the demo scenario through this path before any engine code
  exists, which proves the offline design early.
