# Phase 06 — Incident Recording and Offline Replay Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** `record` a live incident to a bounded JSONL file, `replay` it offline with
playback controls, and keep `demo` running through the same engine — with the
schema frozen at `/1` by the end of the phase.

**Architecture:** an `EventSink` writer task behind a bounded queue (producer
assigns `seq`), a streaming reader that builds a capped seek index, a `ManualClock`
playback state machine, and one reducer shared with the live monitor. Replay
constructs no engine, no collector, and no socket.

**Tech Stack:** + `serde`/`serde_json` with internally tagged enums (no `Value`).

**Spec:** [INCIDENT-REPLAY](../architecture/INCIDENT-REPLAY.md) ·
[ADR-0009](../adr/0009-incident-storage-format.md) ·
[ADR-0010](../adr/0010-offline-replay.md) ·
[MODULE-DESIGN M14/M15](../architecture/MODULE-DESIGN.md)

## Implementation status

Implemented on the Phase 06 branch (PR requested against `main`, not
merged). Schema `dockpulse.record/1` frozen. Acceptance R-1…R-15 pinned
by `tests/record_replay.rs` and `tests/replay_offline.rs` with fixtures
in `tests/fixtures/recordings/`. Known limitations: D009 (Mount)
findings are not recorded (schema subject is host|container) and do not
re-derive on replay; see `PROGRESS.md` Phase 06 section.

## Global Constraints

- Format `dockpulse.record/1`; envelope `{v, seq, t_ms, kind, …}`; additive changes only.
- `t_ms` relative and non-decreasing; `seq` assigned before enqueue; file order == seq order.
- Caps: file `--max-bytes` (default 64 MiB), line 1 MiB, index 50 000 entries, window 4 MiB, queue 256.
- No logs/env/cmd/hostname/digests by default; `0600` on Unix; refuse to overwrite without `--force`.
- Replay: no engine/collector/socket; `ManualClock` only; determinism is a test, not an aspiration.
- `demo` uses the replay engine (one implementation).
- All five gates `--locked`.

## Review Focus

1. **Hostile recording crashes the reader** — caps and schema validation;
   pinned by `corrupt_line_reports_line_number`, `huge_line_is_rejected`, `unknown_kind_is_skipped`.
2. **Replay diverges from live** — one reducer; pinned by `replay_matches_live_findings` and
   `replaying_twice_yields_identical_frames`.
3. **Recording slows the UI or grows unbounded** — `try_send` + caps + counters;
   pinned by `recorder_never_blocks_the_producer` and `size_cap_finalises_with_reason`.
4. **Truncated file silently loses the tail** — no `end` ⇒ `truncated: true` banner;
   pinned by `truncated_recording_is_detected` and `missing_end_sets_completeness`.
5. **Sensitive data leaks into a shared file** — selection policy + byte-level audit;
   pinned by `recording_contains_no_env_or_cmd` and `logs_are_excluded_by_default`.

---

## 1. Objective

Record → replay → (Phase 07) report, offline and deterministic, with a frozen schema.

## 2. Business and technical value

The flagship differentiator: incidents become shareable artefacts instead of Slack
memories. Also makes the diagnostics engine regression-testable against real
incidents.

## 3. Prerequisites

Phase 05 complete (findings to record), Phase 01's `Player` (to be replaced by the
real engine).

## 4. Required skills

Streaming JSON design, schema versioning, seek/index structures, file safety
(permissions, atomic finalise), determinism testing.

## 5. Dependencies

`serde` (derive), `serde_json` (`std` only). No compression, no time crate.

## 6. Files to create

```text
src/record/mod.rs             # Recorder orchestration + selection policy
src/record/schema.rs          # RecordEvent (tagged enum) + per-kind structs + Header
src/record/writer.rs          # EventSink trait, BufWriter impl, caps, finalise
src/record/limits.rs          # size/line/queue caps + drop counters
src/replay/mod.rs             # ReplaySession, ReplayFrame, event mapping
src/replay/reader.rs          # streaming reader + index builder + validation
src/replay/index.rs           # bounded seek index
src/replay/player.rs          # replaces Phase 01 stub: speeds, seek, ended
src/ui/replay.rs              # timeline scrubber, speed/head display
tests/record_replay.rs        # round trip + determinism
tests/replay_offline.rs       # env-scrubbed process test
tests/fixtures/recordings/*.jsonl
```

## 7. Files to modify

| File | Change |
|------|--------|
| `Cargo.toml` | serde + serde_json |
| `src/cli.rs` | `record`, `replay` subcommands; `demo --record`, `--speed` |
| `src/main.rs` | dispatch; `record` needs TTY only if interactive output requested |
| `src/app/mod.rs` | recorder wiring; replay mode wiring |
| `src/app/state.rs` | replay fields (`head`, `speed`, `duration`, `completeness`) |
| `src/demo/mod.rs` | scenario → `Vec<RecordEvent>` (delete the Phase 01 `ScriptEvent`) |
| `src/ui/header.rs`, `ui/footer.rs` | replay head/speed; recording indicator |
| `README.md` | record/replay/demo usage with a real example |

## 8. Tasks

### Task 1: Schema types and round-trip

**Files:** Create `src/record/schema.rs`; Test inline + `tests/record_replay.rs`.
**Interfaces:**
```rust
#[derive(Serialize, Deserialize)] #[serde(tag = "kind")]
pub enum RecordBody { Header(Header), HostMetric(HostMetricV1), Inventory(InventoryV1),
  ContainerStat(ContainerStatV1), Lifecycle(LifecycleV1), Finding(FindingV1),
  Dropped(DroppedV1), End(EndV1) }
pub struct Envelope { pub v: u8, pub seq: u64, pub t_ms: u64, #[serde(flatten)] pub body: RecordBody }
```
- [ ] Step 1: Tests `header_serialises_with_schema_field`, `envelope_round_trips_for_every_kind`,
      `unknown_kind_is_skipped`, `unknown_field_is_ignored`, `finding_matches_diag_shape`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement; **no `#[serde(flatten)]` on the envelope tag path** — flatten only on the body, and verify (Step 4) that `deny_unknown_fields` still behaves.
- [ ] Step 4: Run — expect pass; print one sample line by hand to compare with the documented example.
- [ ] Step 5: Commit.

### Task 2: Writer with caps, permissions, finalise

**Files:** Create `src/record/writer.rs`, `src/record/limits.rs`.
**Interfaces:** `pub trait EventSink { fn write_line(&mut self, bytes: &[u8]) -> Result<(), RecordError>; fn sync(&mut self) -> Result<(), RecordError>; }`; `pub struct Recorder { sink, written_bytes, capped, dropped }`; `pub async fn writer_task(rx: mpsc::Receiver<RecordEvent>, …) -> RecordStats`.

- [ ] Step 1: Tests (in-memory sink): `writer_preserves_seq_order`, `writer_counts_bytes`,
      `size_cap_finalises_with_reason`, `write_error_stops_recording_once`,
      `recorder_never_blocks_the_producer` (full queue ⇒ drops counted),
      `file_mode_is_0600_on_unix`, `existing_file_requires_force`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement with `OpenOptions::mode(0o600)` on Unix, `create_new` when `!force`, `BufWriter` 64 KiB, flush every 1 s/32 KiB.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 3: Recording selection + wiring

**Files:** Create `src/record/mod.rs`; Modify `src/app/mod.rs`, `src/cli.rs`, `src/ui/header.rs`.
**Interfaces:** `pub struct RecordOptions { pub duration: Option<Duration>, pub output: PathBuf, pub include_logs: bool, pub stats_every: u32, pub max_bytes: u64, pub force: bool }`; `pub fn select_event(ev: &AppEvent, opts: &RecordOptions, tick: u64) -> Option<RecordEvent>`.

- [ ] Step 1: Tests `host_metric_is_recorded_every_tick`, `container_stat_respects_stats_every`,
      `inventory_recorded_on_change_and_every_30s`, `finding_always_recorded`,
      `logs_are_excluded_by_default`, `recording_contains_no_env_or_cmd` (byte scan).
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement; header written before the first sample; SIGINT/`q` finalises with `reason`.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 4: Reader, validation, index

**Files:** Create `src/replay/reader.rs`, `src/replay/index.rs`.
**Interfaces:** `pub fn open(path: &Path) -> Result<Recording, ReplayError>`; `Recording { header, index, total_events, last_seq, completeness }`; `pub fn read_from(&self, offset: u64) -> impl Iterator<Item = Result<RecordEvent, ReplayError>>`.

- [ ] Step 1: Tests `bad_schema_is_unsupported_version`, `corrupt_line_reports_line_number`,
      `truncated_tail_is_a_warning`, `huge_line_is_rejected`, `duplicate_seq_is_corrupt`,
      `index_is_capped_at_50000_entries`, `backwards_t_ms_is_counted_not_fatal`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement streaming via `serde_json::Deserializer::from_reader` over `BufReader`, with a 1 MiB line guard (`take`).
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 5: Playback engine

**Files:** Create `src/replay/player.rs`; Modify `src/replay/mod.rs`, `src/app/state.rs`.
**Interfaces:** `pub struct Player { head_ms: u64, speed: Speed, state: PlayState }`; `impl Player { pub fn advance(&mut self, dt_ms: u64) -> Advance; pub fn seek(&mut self, target_ms: u64); pub fn set_speed(&mut self, s: Speed); }`; `pub enum Speed { X0_25, X0_5, X1, X2, X4, X8 }`.

- [ ] Step 1: Tests `advance_applies_events_up_to_head`, `seek_backward_reopens_from_index`,
      `seek_always_lands_paused`, `speed_scales_head_progress`, `ended_state_is_sticky`, `gap_between_events_is_reported`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement; reuse `AppEvent` mapping so `update()` is untouched.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 6: Replay wiring + offline guarantee + UI

**Files:** Create `src/ui/replay.rs`; Modify `src/app/mod.rs`, `src/app/state.rs`, `src/ui/{header,footer,keys}.rs`; Test `tests/replay_offline.rs`.
- [ ] Step 1: Tests `replay_constructs_no_engine` (poisoned factory panics if used),
      `replay_works_with_scrubbed_env` (spawn binary with `PATH=""`, no `DOCKER_HOST`),
      `replay_keys_follow_the_documented_map`, `scrubber_seeks_on_enter`, `truncated_banner_is_shown`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement replay mode (header `replay · mm:ss/mm:ss · speed`), keys `Space ←/→ , . g G t E q`.
- [ ] Step 4: Run — expect pass; snapshot the replay screen.
- [ ] Step 5: Commit.

### Task 7: `demo` on the replay engine + `demo --record`

**Files:** Modify `src/demo/mod.rs`, `src/cli.rs`; Test `tests/demo.rs`.
- [ ] Step 1: Tests `demo_plays_through_replay_engine`,
      `demo_record_is_byte_identical_across_runs`, `demo_recording_replays_to_the_same_findings`,
      `demo_works_without_engine_and_network`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Replace `ScriptEvent` with `Vec<RecordEvent>` (delete the Phase 01 stub); wire `--record` and `--speed` (default 4×, PRD PQ-4).
- [ ] Step 4: Run — expect pass; commit the generated `tests/fixtures/recordings/demo.jsonl`.
- [ ] Step 5: Commit.

### Task 8: Freeze `/1`, run the acceptance suite

**Files:** Modify `PROGRESS.md`, `docs/architecture/INCIDENT-REPLAY.md` (mark frozen), `README.md`.
- [ ] Step 1: Run acceptance tests R-1…R-15 from [INCIDENT-REPLAY §6](../architecture/INCIDENT-REPLAY.md#6-acceptance-criteria); record which pass.
- [ ] Step 2: Measure recording overhead (W11 A/B) on the dev machine with 100 mock containers; record the number and hardware.
- [ ] Step 3: Mark the schema frozen in ADR-0009 (status → accepted) and note the `/2` rule.
- [ ] Step 4: Manual end-to-end: record 60 s live → stop the daemon → replay offline → confirm identical findings.
- [ ] Step 5: Commit (`feat: freeze dockpulse.record/1`).

## 9. Architecture decisions

- Producer-side `seq` (not writer-side) so ordering survives the queue.
- Streaming reader with a bounded index instead of loading the file: keeps memory
  flat for 200 MiB recordings.
- `ManualClock` playback (not real-time sleeps) so 8× speed and tests are exact.
- One reducer for live and replay: any drift is a schema bug, which is what the
  round-trip test detects.
- Logs excluded by default and best-effort redaction when enabled (documented as
  best-effort, not a guarantee).

## 10. Data structures and interfaces

`RecordEvent`/`Envelope`, `Header { schema, tool_version, recorded_at_ms, tick_ms, first_seq, options, host }`,
`Recording { header, index, total_events, last_seq, completeness }`, `Player`, `Speed`,
`PlayState { Ready, Playing, Paused, Seeking, Ended }`.

## 11. Testing requirements

Schema round-trip per kind; writer caps/permissions/finalise; reader validation
corpus; player state machine; determinism (R-4); offline (R-9); byte-identical demo
(R-5); sensitive-field audit (R-15).

## 12. Performance requirements

- Recording overhead < 2 % of a core at 100 containers `[target, measured]`.
- Replay open (index build) of a 100 MiB file < 2 s `[target]`.
- Seek p95 < 50 ms `[target]`; playback at 8× without frame drops.
- Memory: index ≤ 800 KiB, window ≤ 4 MiB.

## 13. Security considerations

`0600`, no overwrite, path validation (no `/proc`, `/sys`, `/dev`), 1 MiB line cap,
schema-first validation, corrupt-file corpus, no logs by default, no env/cmd read at
all, best-effort redaction documented honestly.

## 14. Validation commands

```console
cargo fmt --all -- --check && cargo check --locked --all-targets \
  && cargo clippy --locked --all-targets -- -D warnings \
  && cargo test --locked && cargo build --locked --release
./target/release/dockpulse record --duration 60s --output /tmp/i.jsonl
./target/release/dockpulse replay /tmp/i.jsonl        # with the daemon stopped
./target/release/dockpulse demo --record /tmp/demo.jsonl && cmp /tmp/demo.jsonl tests/fixtures/recordings/demo.jsonl
```

## 15. Acceptance criteria

- [ ] `record` produces a valid `/1` file with header, events, and `end`
- [ ] Interrupted recording finalises; hard-kill leaves a readable file reported as truncated
- [ ] `replay` works with no engine, no network, scrubbed env
- [ ] Play/pause/speed/seek/timeline all functional; seek lands paused
- [ ] `demo` runs through the replay engine; `--record` is byte-identical across runs
- [ ] R-1…R-15 pass (R-16 measurement recorded)
- [ ] No sensitive fields in a default recording (byte audit)

## 16. Definition of done

Schema frozen and documented; acceptance suite green; recording overhead measured
and recorded with hardware; README shows a real record → replay → report flow
(report lands in Phase 07).

## 17. Risks and mitigation

| Risk | Mitigation |
|------|-----------|
| Recording too large (R4) | `stats_every`, inventory on change, no logs, `--max-bytes`, A/B measurement |
| Schema freeze too early (C6) | freeze only at DoD; additive-only policy; `/2` documented |
| Replay drift (C5) | single reducer + determinism tests |
| Reader exploited by a crafted file (S3) | caps + validation + corpus + optional fuzz in Phase 10 |
| File left behind on crash | per-line integrity + `end` marker + truncation banner |

## 18. Estimated development effort

8 engineer-days (schema 1, writer 1.5, reader/index 1.5, player 1.5, UI 1, demo migration 0.5, acceptance 1).

## 19. Exit criteria

Record/replay/demo complete and deterministic, schema frozen, offline guarantee
tested. Phase 07 can build `report`/`check` on the reader.

## 20. Next phase dependencies

Phase 07 needs `Recording`, `read_from`, `completeness`, and the finding/stat shapes.
Phase 09 needs the W11 recording benchmark and the replay fixtures.
