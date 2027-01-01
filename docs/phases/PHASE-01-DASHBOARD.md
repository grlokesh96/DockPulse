# Phase 01 — Interactive Terminal Dashboard and Demo Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** turn the Phase 00 static screen into the real dashboard shell — adaptive
layout, container table, host strip with sparklines, full keymap, themes — driven
by fake data, plus a deterministic `demo` that walks the replay code path.

**Architecture:** introduce a library target, a `Clock` seam, `AppState` owned by a
single event loop (`tokio::select!` with a frame throttle), a pure reducer, and a
pure `ui::render(&UiState)`. A minimal in-memory replay player serves the demo so
the flagship mechanism exists before any engine code.

**Tech Stack:** + Tokio (`rt, macros, sync, time`), `anyhow`; Ratatui widgets
(`Table`, `Sparkline`, `Gauge`, `List`, `Paragraph`, `Clear`).

**Spec:** [TERMINAL-UI-DESIGN](../architecture/TERMINAL-UI-DESIGN.md) ·
[SYSTEM-ARCHITECTURE §5, §6](../architecture/SYSTEM-ARCHITECTURE.md) ·
[ADR-0004](../adr/0004-ratatui-crossterm.md) ·
[ADR-0005](../adr/0005-async-runtime-selection.md) ·
[ADR-0007](../adr/0007-state-ownership.md)

## Global Constraints

- Edition 2024, MSRV 1.85; one binary; all five gates with `--locked`.
- `update(&mut AppState, AppEvent) -> Changed` performs **no I/O and no awaits**.
- No `Mutex`/`RwLock` anywhere; producers send `AppEvent`s over bounded channels.
- Frame throttle ≤ 33 ms; zero frames when nothing changed.
- Every panel must render at 80×24, 120×30, 160×50 without panicking.
- No engine, no network, no file writes in this phase (`demo --record` is Phase 06).
- Terminal guarantees from Phase 00 must still pass unchanged.

## Review Focus

Five failure modes this phase can introduce:

1. **Frozen UI under load** — a full event queue must not delay a keystroke; pinned
   by `input_precedes_metric_batch` (biased select) and `queued_events_are_drained_in_bounded_slices`.
2. **Panic on a tiny terminal** — 40×12 must show the `TooSmall` message, never a
   `Rect` arithmetic panic; pinned by `layout_never_panics_for_small_sizes`.
3. **Ghost updates while paused** — `P` freezes displayed values but keeps input
   live; pinned by `pause_freezes_values_but_not_input`.
4. **Selection pointing at a removed row** — filtering/sorting must keep the
   selection valid; pinned by `selection_is_clamped_after_filter_change`.
5. **Demo drift** — the scripted scenario must be identical every run; pinned by
   `demo_produces_identical_frame_sequence_twice`.

---

## 1. Objective

Ship the interactive shell: layout, keymap, table, host strip, overlays, themes,
and a deterministic demo, all backed by fake/scripted data.

## 2. Business and technical value

Makes the product's shape reviewable in one day (`demo` needs no Docker), and
locks the two interfaces everything later depends on: the reducer and the render
signature. Cheapest possible point to fix UX mistakes.

## 3. Prerequisites

Phase 00 complete. Registry access available (blocked in planning sandbox).

## 4. Required skills

Ratatui layout/widgets, Tokio `select!`, reducer-style state machines, snapshot
testing with `TestBackend`.

## 5. Dependencies

Add `tokio` (features `rt, macros, sync, time`; dev adds `test-util`), `anyhow`
(no `backtrace`). Ratatui/Crossterm unchanged unless the Task 1 spike upgrades
them. **No** serde/sysinfo/bollard in this phase.

## 6. Files to create

```text
src/lib.rs                       # module declarations + run() orchestration
src/app/mod.rs                   # App + event loop + effect dispatch
src/app/state.rs                 # AppState, UiState, ContainerTable, Notice queue
src/app/event.rs                 # AppEvent, Effect, Changed
src/app/update.rs                # reducer entry + submodules
src/app/update/{containers,ui,overlays}.rs
src/app/shutdown.rs              # root cancellation token + deadline policy
src/clock.rs                     # Clock, RealClock, ManualClock
src/ui/mod.rs                    # render(frame, &UiState)
src/ui/layout.rs                 # LayoutSpec + select()
src/ui/theme.rs                  # dark/light/no-color + ascii glyph table
src/ui/keys.rs                   # KeyEvent -> Action mapping
src/ui/header.rs ui/footer.rs ui/host.rs ui/table.rs ui/details.rs
src/ui/overlays/{help,confirm,notice}.rs
src/ui/widgets/sparkline.rs      # thin wrapper adapting ring data to Sparkline
src/replay/mod.rs                # player state machine (in-memory events)
src/replay/player.rs             # speed/seek/pause over Vec<RecordEvent-like>
src/demo/mod.rs                  # scripted 6-phase scenario
tests/tui_snapshots.rs           # TestBackend snapshots
tests/demo.rs                    # determinism + offline assertions
benches/                         # (deferred to Phase 09; no files yet)
```

## 7. Files to modify

| File | Change |
|------|--------|
| `Cargo.toml` | add tokio/anyhow; add `[[bin]]`/lib implicitly; keep release profile |
| `src/main.rs` | delegate to `dockpulse::run()`; keep TTY guard and exit-code mapping |
| `src/app.rs` → `src/app/mod.rs` | move Phase 00 loop into the real loop, keep quit semantics |
| `src/cli.rs` | add `--theme`, `--ascii`, `--no-alt-screen`, `--mouse` (accepted, no-op until Phase 04), `--plain` reserved |
| `src/terminal.rs` | support `--no-alt-screen` (skip alternate screen only) |
| `README.md`, `PROGRESS.md` | document the dashboard and demo |

## 8. Tasks

### Task 1: Version spike, library target, runtime skeleton

**Files:** Modify `Cargo.toml`, `src/main.rs`; Create `src/lib.rs`.
**Interfaces:** `pub fn run() -> anyhow::Result<ExitCode>`; `pub mod {app, cli, clock, demo, error, replay, terminal, ui}`.

- [ ] Step 1: Add `tokio`, `anyhow`; run `cargo add --dry-run tokio --features rt,macros,sync,time` and record the resolved version in the PR.
- [ ] Step 2: Spike Ratatui 0.30 + Crossterm 0.29 in a scratch branch of the working tree; run the Phase 00 terminal tests. **Decision rule:** adopt only if `cargo tree -e features` shows a single crossterm version and all 15 existing tests pass; otherwise revert to 0.29.0/0.28.1 and note it in `PROGRESS.md`.
- [ ] Step 3: Create `src/lib.rs`; move `mod` declarations; `main` calls `run()`.
- [ ] Step 4: Run `cargo test --locked` — expect the 15 Phase 00 tests still pass (`test_phase00_regression_still_passes`).
- [ ] Step 5: Commit (`refactor: add library target and async runtime`).

### Task 2: Clock seam and state skeleton

**Files:** Create `src/clock.rs`, `src/app/state.rs`, `src/app/event.rs`.
**Interfaces:**
```rust
pub trait Clock: Send + Sync { fn now_tick(&self) -> TickMs; fn now_unix(&self) -> UnixMs; }
pub struct ManualClock { /* advance(ms), set_unix(ms) */ }
pub struct AppState { pub mode: Mode, pub epoch: u32, pub ui: UiState, pub counters: DropCounters, /* placeholders */ }
pub enum AppEvent { Tick(TickMs), Input(KeyEvent), Resize(u16,u16), Shutdown }
pub struct Changed { pub redraw: bool }
```
- [ ] Step 1: Tests `manual_clock_advances_exactly`, `tick_is_monotonic` in `src/clock.rs`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement `ManualClock::new()/advance()`, `RealClock` from `Instant::now`.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 3: Event loop with frame throttle

**Files:** Create `src/app/mod.rs`, `src/app/shutdown.rs`; Modify `src/main.rs`.
**Interfaces:** `App::new(state, clock) `; `App::run(event_rx, cancel) -> anyhow::Result<()>`; `const FRAME_BUDGET: Duration = 33ms`, `const DRAIN_LIMIT: usize = 256`.

- [ ] Step 1: Tests (`#[tokio::test(start_paused = true)]`): `frame_is_not_drawn_when_nothing_changed`, `resize_forces_a_frame`, `shutdown_returns_within_deadline`, `queued_events_are_drained_in_bounded_slices`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement `select!` with `biased` (input first), tick branch `MissedTickBehavior::Delay`, frame branch guarded by `needs_redraw && elapsed >= FRAME_BUDGET`.
- [ ] Step 4: Run — expect pass; then `cargo clippy -D warnings`.
- [ ] Step 5: Commit.

### Task 4: Layout selection and `TooSmall`

**Files:** Create `src/ui/layout.rs`, `src/ui/mod.rs`.
**Interfaces:** `pub struct LayoutSpec { pub class: SizeClass, pub areas: Areas }`; `pub fn select(width: u16, height: u16) -> LayoutSpec`; `pub enum SizeClass { TooSmall, Compact, Standard, Wide, Large }`.

- [ ] Step 1: Tests: `classifies_80x24_as_standard`, `classifies_120x30_as_wide`, `classifies_160x50_as_large`, `classifies_40x12_as_too_small`, `layout_never_panics_for_small_sizes` (fuzz over 0..=300 × 0..=100).
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement thresholds exactly as [TERMINAL-UI-DESIGN §2](../architecture/TERMINAL-UI-DESIGN.md#2-layout-contract).
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 5: Container table, selection, sort, filter

**Files:** Create `src/app/update/containers.rs`, `src/ui/table.rs`; Modify `src/app/state.rs`.
**Interfaces:**
```rust
pub struct ContainerRow { pub id: ContainerId, pub name: Arc<str>, pub image: Arc<str>, pub state: ContainerState, pub cpu_pct: Option<f32>, pub mem_used: Option<u64>, pub mem_limit: Option<u64>, pub restarts: u32, pub uptime_ms: Option<u64>, pub trend: Trend }
pub struct ContainerTable { rows: Vec<ContainerRow>, index: HashMap<ContainerId, u32>, visible: Vec<u32>, sort: SortKey, filter: Filter }
impl ContainerTable { pub fn reconcile(&mut self, items: Vec<ContainerRow>); pub fn select_next(&mut self); pub fn cycle_sort(&mut self); pub fn set_filter(&mut self, f: Filter); }
pub enum SortKey { Cpu, Mem, Net, Blk, Name, Restarts, State, Uptime }
```
- [ ] Step 1: Tests `sort_is_stable_for_equal_keys`, `filter_resets_visible_indices`, `selection_is_clamped_after_filter_change`, `selection_survives_reconcile_by_id`, `reconcile_removes_missing_rows`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement (sort the `visible` index vector, never the rows).
- [ ] Step 4: Run — expect pass; add `TestBackend` snapshot for 12 fake rows at 120×30.
- [ ] Step 5: Commit.

### Task 6: Host strip and sparklines with a fake source

**Files:** Create `src/ui/host.rs`, `src/ui/widgets/sparkline.rs`, `src/metrics/history.rs` (ring only), fake data in `src/demo/fixtures.rs`.
**Interfaces:** `pub struct Ring<T> { /* Vec<T> + head, capacity fixed */ }` with `push`, `iter`, `len`; `HostHistory { cpu, mem, net_rx, net_tx }`.

- [ ] Step 1: Tests `ring_wraps_and_keeps_order`, `ring_with_capacity_one`, `sparkline_values_are_clamped_0_100`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement ring + a `Sparkline` adapter that maps `Option<f32>` → `u64` with `—` handled as a gap.
- [ ] Step 4: Run — expect pass; snapshot the host strip at 80×24, 120×30, 160×50.
- [ ] Step 5: Commit.

### Task 7: Header, footer, overlays, themes, ASCII

**Files:** Create `src/ui/header.rs`, `src/ui/footer.rs`, `src/ui/theme.rs`, `src/ui/keys.rs`, `src/ui/overlays/*`.
**Interfaces:** `pub enum Action { Quit, Help, TogglePause, CycleSort, ReverseSort, NextRow, PrevRow, OpenLogs, Filter, … }`; `pub fn action_for(key: KeyEvent, ctx: Context) -> Option<Action>`; `Theme::{dark,light,no_color}` with `glyph(Severity) -> &'static str`.

- [ ] Step 1: Tests: full keymap table (one assertion per documented binding), `esc_precedence_overlay_then_filter_then_quit`, `theme_no_color_has_no_color_calls` (assert rendered buffer carries no fg/bg colors), `ascii_mode_replaces_all_non_ascii_glyphs`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement mapping table + rendering; force `no_color` when `NO_COLOR` is set or `--ascii`.
- [ ] Step 4: Run — expect pass; snapshots for help overlay and confirm dialog.
- [ ] Step 5: Commit.

### Task 8: Replay player + deterministic demo

**Files:** Create `src/replay/mod.rs`, `src/replay/player.rs`, `src/demo/mod.rs`; Modify `src/app/mod.rs`, `src/cli.rs`.
**Interfaces:**
```rust
pub struct ScriptEvent { pub t_ms: u64, pub kind: ScriptKind }   // in-memory analogue of RecordEvent
pub struct Player { /* head, speed, state: Ready|Playing|Paused|Ended */ }
impl Player { pub fn advance(&mut self, dt_ms: u64); pub fn seek_to(&mut self, t_ms: u64); pub fn set_speed(&mut self, s: Speed); }
pub fn scenario() -> Vec<ScriptEvent>;   // 6 phases, 12 simulated minutes, no RNG
```
- [ ] Step 1: Tests `demo_produces_identical_frame_sequence_twice`, `player_seek_lands_paused`, `player_clamps_at_end`, `speed_doubling_halves_ticks_needed`, `demo_runs_without_engine` (construct with an `Engine`-poisoning guard absent in this phase).
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement the table-driven scenario exactly as
      [Incident Replay §5.1](../architecture/INCIDENT-REPLAY.md#51-deterministic-demonstration-scenario-fixed-script) (values from the table, no random numbers).
- [ ] Step 4: Wire `Mode::Demo` → `Player` over `scenario()`; `Mode::Monitor` → fake streaming data behind a `FakeLive` source used only until Phase 02/03 replace it.
- [ ] Step 5: Run — expect pass; snapshot the demo frame at 120×30.
- [ ] Step 6: Commit.

## 9. Architecture decisions

- Library target gained now, because tests, benches, and replay all need it
  ([ADR-0003](../adr/0003-single-binary-architecture.md)).
- `Clock` trait over `Instant::now()` calls everywhere: determinism is a feature,
  not a test convenience.
- Sorting/filtering operate on an index vector so row identity (`ContainerId`) is
  stable across reconciles.
- Demo is the replay player over an embedded script, not a special-cased screen.
- `--mouse` and `--plain` are parsed but inert (documented) to freeze the CLI
  surface early; they activate in Phase 04.

## 10. Data structures and interfaces

`AppState` as in [MODULE-DESIGN M05](../architecture/MODULE-DESIGN.md#m05--state-srcappstaters);
`UiState { focus: Panel, selected: Option<u32>, scroll: Scroll, overlay: Option<Overlay>, paused: bool, theme: ThemeKind, ascii: bool }`;
`Notice { text: String, severity: Severity, born: TickMs }` in a `VecDeque` cap 8.

## 11. Testing requirements

Unit tests per task above; ≥ 8 `TestBackend` snapshots (4 breakpoints × key states);
one determinism test for demo; all paused-time loop tests. No real terminal in CI.

## 12. Performance requirements

Frame ≤ 5 ms for 100 fake rows at 160×50 (asserted in a `#[ignore]`d dev test, no
numbers claimed until Phase 09). Zero frames when idle. Startup with `--version`
must stay under 100 ms locally (informational).

## 13. Security considerations

No I/O. Sanitizer stub added for `ContainerRow` strings (real corpus in Phase 04).
`--no-alt-screen` must not skip raw-mode restoration.

## 14. Validation commands

```console
cargo fmt --all -- --check && cargo check --locked --all-targets \
  && cargo clippy --locked --all-targets -- -D warnings \
  && cargo test --locked && cargo build --locked --release
./target/release/dockpulse demo     # manual: watch, pause, speed, quit
```

## 15. Acceptance criteria

- [x] Dashboard renders at 80×24, 120×30, 160×50 and shows `TooSmall` at 40×12 (render smoke tests)
- [x] Full keymap implemented and covered by a table test (`keymap_table`)
- [x] `demo` plays the 6-phase scenario deterministically (default 4×, decided in Task 8; see §21)
- [x] Pause freezes values and keeps input live (`pause_freezes_the_replay_display_and_resume_catches_up`)
- [x] Themes (dark/light/no-colour) and `--ascii` render legibly with no colour in no-colour mode (text-level tests; legibility on a real terminal is unverified)
- [x] Phase 00 terminal guarantees still pass
- [x] Five gates pass (fmt, check, clippy -D warnings, test, release build; all `--locked`)

## 21. Phase 01 status and deviations

Implemented on branch `arena/8a3b3a15-dockpulse`. Evidence and measurements are in
`PROGRESS.md`. Each deviation below was a deliberate decision, not an oversight.

| Spec item | What was done | Why |
|-----------|---------------|-----|
| Task 1 Step 2: Ratatui 0.30 spike | Not executed. Stayed on 0.29.0 / 0.28.1. | The 0.30 crate tree could not be vendored offline, so the decision rule could not be tested. No Phase 01 feature needs 0.30. |
| Task 1 Step 1: `cargo add` tokio, anyhow | tokio pinned `=1.50.0`; anyhow added, then removed as unused. | 1.54.2 needs `tokio-macros ~2.7`, which is not vendored. |
| Task 1 Step 3: `main` calls `run()` | `main` calls `app::run(settings)`. | Settings carry the resolved theme and alt-screen flag. |
| Task 2: `DropCounters` | Removed. | Nothing in the loop could report drops back into state, so the counter would always read zero. |
| Task 3: `MissedTickBehavior::Delay` | `Skip` for the tick and frame timers. | `Skip` avoids a burst of catch-up ticks after a stall. |
| Task 4 fuzz over 0..=300 × 0..=100 | Boundary-value grid around every breakpoint. | The exhaustive sweep took about 60 s in a debug build. |
| Task 5 `TestBackend` snapshot of 12 rows | Substring assertions; no golden files. | Stable, reviewable tests; no snapshot files in Git. |
| Task 6 `Sparkline` adapter | Project `Spark` widget, because Ratatui 0.29's `Sparkline` has no custom glyph set. | Needs ASCII and gap glyphs. |
| Task 7 bar / ASCII symbol set | Project glyph tables in `src/ui/theme.rs`. | Ratatui 0.29 has no `symbols/bar.rs` and no ASCII bar set. |
| Task 7 theme override by `NO_COLOR` | `NO_COLOR` is resolved in `cli.rs` through an injected env lookup. | Testable without touching the process environment. |
| Task 8 `FakeLive` for monitor mode | Monitor shows the "engine not connected" view, with no synthetic data. | Never present fake numbers as real host or Docker data. |
| Task 8 demo memory 210 → 512 MiB | Ramp ends at 451 MiB (88% of the 512 MiB limit). | §5.1 says both "→512 MiB" and "88% of limit at 7:00". Phase 3 starts at 88%, so the handover must match. |
| Task 8 `demo_runs_without_engine` guard | Demo never constructs an engine; it is not enforced by a type guard. | Phase 01 has no engine type yet. Phase 02 adds the `Engine` seam. |

Open items carried to later phases `[planned]`: engine and host collectors (Phase 02),
Docker integration (Phase 03), and the performance measurements (Phase 09).

## 16. Definition of done

All tasks checked; snapshots reviewed; `PROGRESS.md` records test counts and any
version-spike outcome; no `unwrap` in the render path; no `Mutex` in the tree.

## 17. Risks and mitigation

| Risk | Mitigation |
|------|-----------|
| Ratatui 0.30 upgrade churn | Task 1 spike with an explicit decision rule; pin otherwise |
| Layout code panics on tiny rects | Fuzz test over all sizes `0..=300 × 0..=100` |
| Reducer grows into a god-function | Domain submodules from day one; > 500 lines triggers a split |
| Snapshot tests become brittle | Assert selected lines/regions, not the full frame, where the footer is noisy |
| Demo perceived as fake product | Header clearly labels `demo · scripted`, footer shows it is a simulation |

## 18. Estimated development effort

4 engineer-days (layout 1, state/reducer 1, table+host 1, theme/overlays/demo 1).

## 19. Exit criteria

Runnable dashboard with adaptive layout and a deterministic demo; all gates green;
Phase 02 can replace fake data with real host data without touching UI code.

## 20. Next phase dependencies

Phase 02 needs: `Clock`, `AppState.host` history rings, the `AppEvent::HostSample`
variant, and the host strip widget. Phase 03 needs the table and `AppEvent` shapes.
Phase 06 needs the `Player` and script types to become the real replay engine.
