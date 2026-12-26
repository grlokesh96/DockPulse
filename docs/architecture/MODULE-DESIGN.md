# DockPulse — Module Design

Every module below is a **contract**, not an implementation. Signatures are the
decisions an implementer cannot re-derive; bodies are theirs to write.
Memory figures are **estimates** unless marked `[measured]`.

Shared vocabulary (defined once here, referenced everywhere):

```rust
// util/time.rs
pub struct TickMs(pub u64);            // monotonic ms since App start
pub struct UnixMs(pub i64);            // wall clock ms, marshal only
pub trait Clock: Send + Sync { fn now_tick(&self) -> TickMs; fn now_unix(&self) -> UnixMs; }
pub struct RealClock; pub struct ManualClock { /* test-only, advance(ms) */ }

// app/state.rs
pub struct AppState {
    pub mode: Mode,                    // Monitor | Demo | Replay | Report | Check
    pub epoch: u32,                    // bumped on engine (re)connect
    pub host: HostHistory,             // ring buffers, capacity = cfg.history_samples
    pub containers: ContainerTable,    // Vec<ContainerRow> + index by ContainerId
    pub logs: LogStore,                // bounded ring, one active filter
    pub diagnostics: DiagState,        // live findings
    pub incidents: IncidentTimeline,   // live or replayed findings
    pub ui: UiState,                   // focus, selection, scroll, overlays
    pub engine: EngineHealth,
    pub counters: DropCounters,        // dropped samples/lines/events
}

// app/event.rs
pub enum AppEvent {
    Input(KeyEvent), Resize(u16, u16), Tick(TickMs),
    HostSample(Arc<HostSample>), ContainerStats { epoch: u32, items: Vec<ContainerSnapshot> },
    Inventory { epoch: u32, items: Vec<ContainerInfo> }, Lifecycle(LifecycleEvent),
    LogBatch(LogBatch), LogStreamEnded { container: ContainerId, reason: LogEnd },
    EngineHealth(EngineHealth), ReplayAdvanced(Box<ReplayFrame>),
    RecorderError(String), Shutdown,
}
pub enum Effect { StartLogs(StreamKey), StopLogs(StreamKey), RefreshNow,
                  Record(RecordEvent), PersistConfig, Quit }

// engine/stats.rs + engine/mod.rs
pub struct ContainerMetrics { pub cpu_pct: Option<f32>, pub mem_used: Option<u64>,
    pub mem_pct: Option<f32>, pub net_rx_bps: u64, pub net_tx_bps: u64,
    pub blk_read_bps: u64, pub blk_write_bps: u64, pub reset: bool }
pub struct ContainerStatUpdate { pub id: ContainerId, pub metrics: ContainerMetrics }

// logs/mod.rs
pub struct StreamKey { pub id: ContainerId, pub epoch: u32, pub gen: u64 }
```

---

## M00 · Application core (`src/app/mod.rs`)

- **Responsibility** — Own `AppState`; run the `select!` loop; dispatch effects; enforce frame budget.
- **Inputs** — `Command` (from CLI), `AppEvent`s from the channel, `CancellationToken`.
- **Outputs** — `Result<(), AppError>`; `Effect`s to tasks; frames to `ui`.
- **Dependencies** — `tokio::{select, time, sync}`, `app::{state,event,update,shutdown}`, `ui`, `terminal`.
- **Data ownership** — Sole owner of `AppState` (boxed once at startup, moved into the loop).
- **Communication** — `mpsc::Receiver<AppEvent>` (capacity 1024) + `mpsc::Sender<Effect>`.
- **Error handling** — Fatal `AppError` only for terminal/reducer failures; everything else becomes a `Notification` in state.
- **Memory limits** — `AppState` ≤ 4 MiB by budget; frame throttle ≤ 30 fps; no per-frame allocation beyond widget-local buffers.
- **Concurrency** — Single task. Never awaits inside `update()`.
- **Testing** — Drive `update()` directly with scripted event vectors; `#[tokio::test(start_paused = true)]` for loop timing; no real terminal (Crossterm behind `TerminalOps`).

## M01 · CLI parser (`src/cli/`)

- **Responsibility** — Declarative argv surface (`monitor|demo|record|replay|check|report`) plus value validation that Clap cannot express.
- **Inputs** — `std::env::args_os()`; `--help`/`--version`.
- **Outputs** — `Command` enum, or exit code 2 with an actionable message.
- **Dependencies** — `clap` (derive). No I/O.
- **Data ownership** — Owns parsed values only; no globals.
- **Communication** — Return value; `Cli::command() -> Result<Command, CliError>`.
- **Error handling** — Clap errors → exit 2 (Clap's own codes preserved); semantic errors (`--duration 0`, unknown format) → `CliError`.
- **Memory limits** — Negligible (<2 KiB); no allocations beyond Clap's.
- **Concurrency** — None; runs before any runtime starts.
- **Testing** — `Cli::try_parse_from` unit tests per command; `tests/cli.rs` binary tests for exit codes; `insta` unnecessary.

## M02 · Configuration manager (`src/config/`)

- **Responsibility** — Discover, parse, merge and validate configuration; expose an immutable `Config`.
- **Inputs** — argv overrides, `DOCKPULSE_*` env vars, `dockpulse.toml` (project then user), defaults.
- **Outputs** — `Config` (plain data, `Clone`), `ConfigError` with file/line context.
- **Dependencies** — `serde` (derive), `toml` (parse only), `std::env`, `util::path`.
- **Data ownership** — Owns all scalar config. Runtime buffers are sized *from* `Config` but not owned by it.
- **Communication** — Passed by reference at startup; hot-reload is explicitly out of scope.
- **Error handling** — Unknown keys are denied (`#[serde(deny_unknown_fields)]`) so typos fail loudly; out-of-range values clamped with a visible warning.
- **Memory limits** — <8 KiB.
- **Concurrency** — None (resolved once, then read-only).
- **Testing** — Table tests over fixture TOML files; precedence matrix test (flag > env > project > user > default); invalid-value tests asserting the exact message.

Precedence (`[planned]`): **flags → env → `./dockpulse.toml` → `$XDG_CONFIG_HOME/dockpulse/config.toml`
(Windows `%APPDATA%\dockpulse\config.toml`, macOS `~/Library/Application Support/dockpulse/config.toml`) → defaults.**

## M03 · Terminal lifecycle manager (`src/terminal/`)

- **Responsibility** — Raw mode, alternate screen, cursor visibility, and their guaranteed reverse teardown.
- **Inputs** — `TerminalOps` implementation (`CrosstermTerminal` in prod, `FakeTerminal` in tests).
- **Outputs** — `TerminalGuard`; on drop/`cleanup()` returns `Result<(), AppError>`.
- **Dependencies** — `crossterm`. No Tokio.
- **Data ownership** — Tracks attempted steps in a small bitmask.
- **Communication** — RAII + explicit `cleanup()` (explicit call is what preserves error reporting).
- **Error handling** — Attempts every remaining cleanup step after a failure and reports the first error `[verified]`.
- **Memory limits** — Trivial.
- **Concurrency** — Main thread only.
- **Testing** — Ordering/failure-injection tests already exist `[verified]`; extend with a pseudo-TTY smoke test per platform in Phase 10.

## M04 · Event & update reducer (`src/app/event.rs`, `src/app/update.rs`)

- **Responsibility** — The event vocabulary and total, I/O-free state transitions.
- **Inputs** — `AppEvent`, current `&mut AppState`.
- **Outputs** — `Changed { redraw: bool, effects: SmallVec<[Effect;4]> }` (or `Vec` — avoid a dep if 0.02 ms is irrelevant).
- **Dependencies** — `app::state`, `diag` (read-only queries), `ui::keys` (Action mapping).
- **Data ownership** — Mutates `AppState` in place; never retains references to event payloads beyond cloning fields it needs.
- **Communication** — Direct calls.
- **Error handling** — Total function: invalid transitions are no-ops, and a `state.ui.notice` explains refusals.
- **Memory limits** — No buffering; effects are small and drained per iteration.
- **Concurrency** — Caller (M00) is single-threaded.
- **Testing** — The primary test surface: one test per transition (selection bounds, sorting stability, filter application, pause, log focus switch, epoch invalidation, seek clamping).

## M05 · State (`src/app/state.rs`)

- **Responsibility** — The single aggregate the UI reads: history rings, container rows, log ring, diagnostics, UI view state, counters.
- **Inputs** — Only via M04.
- **Outputs** — `&UiState` (a borrowed view struct) to `ui::render`.
- **Dependencies** — `util::history`, `logs::LogStore`, `diag`, `metrics`, `engine::stats` types.
- **Data ownership** — Sole owner of every runtime buffer.
- **Communication** — Borrowed immutably during render.
- **Error handling** — None; invariants are upheld by constructors (`ContainerTable::insert` keeps the id index in sync).
- **Memory limits** — Declared per field in [Memory Management](MEMORY-MANAGEMENT.md#3-per-component-budget).
- **Concurrency** — Main task only.
- **Testing** — Invariant tests (index/vec consistency, ring wraparound, selection after removal).

## M06 · System metrics collector (`src/metrics/`)

- **Responsibility** — Sample host CPU/memory/swap/disk/network/uptime/load and derive rates.
- **Inputs** — `sysinfo::System`, `Disks`, `Networks` handles owned by the collector task.
- **Outputs** — `AppEvent::HostSample(Arc<HostSample>)`.
- **Dependencies** — `sysinfo` (feature-reduced), `tokio::task::spawn_blocking`, `util::bytes`.
- **Data ownership** — Owns the `sysinfo` handles and previous counters; **not** the history ring.
- **Communication** — `mpsc::Sender<AppEvent>`; `try_send` + drop counter.
- **Error handling** — Missing metric → `None` in the sample (per-field `Option`), never a panic; refresh failure → skip sample and increment `failed_samples`.
- **Memory limits** — <256 KiB (per-core vector sized once; `Disks`/`Networks` are fixed after first refresh).
- **Concurrency** — One task; refresh inside `spawn_blocking`; one refresh in flight (guarded by an `AtomicBool` or by loop structure).
- **Testing** — Pure derivation functions tested with synthetic counter pairs; `sysinfo` itself is not mocked (it is the platform edge); a `FakeHostSource` trait seam enables replay-driven UI tests.

## M07 · Docker adapter (`src/engine/docker.rs`)

- **Responsibility** — Implement `Engine` over Bollard: ping/version, list, inspect, stats (one-shot), logs (follow), events, and (guarded) start/stop/restart.
- **Inputs** — `Endpoint` (unix socket / named pipe / `tcp://`), `EngineLimits` (timeouts, concurrency).
- **Outputs** — Typed domain values (`ContainerInfo`, `ContainerStatsRaw`, `LifecycleEvent`), never Bollard types across the boundary.
- **Dependencies** — `bollard` (default features `http`+`pipe` only), `tokio::time::timeout`.
- **Data ownership** — Owns the `Docker` client handle; no domain state.
- **Communication** — `async fn` calls made by `collect`; results returned via channel by the caller.
- **Error handling** — Maps daemon/transport errors to `EngineError::{Unavailable, Forbidden, NotFound, Timeout, Api, Incompatible}` with the daemon's message preserved.
- **Memory limits** — Per-call request/response bounded by `--max-response-bytes` guard on log frames; stats payloads are parsed then dropped.
- **Concurrency** — One client, many concurrent calls; total in-flight bounded by `Semaphore(8)`.
- **Testing** — `MockEngine` covers the trait; Bollard DTO → domain mapping tested with recorded JSON fixtures (no live daemon in CI); one optional `#[ignore]` live test.

## M08 · Podman adapter (`src/engine/podman.rs`) — Phase 08

- **Responsibility** — Same `Engine` trait against Podman: compat API socket first, libpod differences isolated here.
- **Inputs** — Rootless/rootful socket discovery, `ConnectionKind`.
- **Outputs** — Domain values, identical to Docker's.
- **Dependencies** — Reuses `engine::docker` transport with a different endpoint; **no new crate**.
- **Data ownership** — None beyond discovery results.
- **Communication** — Identical trait, so `collect` is engine-agnostic.
- **Error handling** — Rootless socket missing/quota errors mapped distinctly (`PodmanNotRunning`, `PodmanRootlessPermission`).
- **Memory limits** — Same as M07.
- **Concurrency** — Same as M07.
- **Testing** — Mock responses captured from Podman compat API; unit tests for socket discovery order; documented manually verified matrix.

## M09 · Container statistics math (`src/engine/stats.rs`)

- **Responsibility** — Convert raw counters + previous sample into CPU %, memory %, and byte rates; handle resets and unlimited limits.
- **Inputs** — `ContainerStatsRaw { cpu_total_ns, system_ns, online_cpus, mem_usage, mem_cache, mem_limit_raw, net_rx, net_tx, blk_read, blk_write, read_at_unix_ms }`, `Option<&PrevSample>`.
- **Outputs** — `ContainerMetrics { cpu_pct: Option<f32>, mem_pct: Option<f32>, net_rx_bps, net_tx_bps, blk_read_bps, blk_write_bps, reset: bool }`.
- **Dependencies** — `std` only (pure functions; no clock, no allocator beyond `PrevSample`).
- **Data ownership** — Stateless; caller keeps `PrevSample` per container.
- **Communication** — Pure functions.
- **Error handling** — `system_delta == 0` → `None`; counter decrease → `reset: true`, deltas 0; `mem_limit` absent/`0`/≥ host memory → `None` (rendered `∞`).
- **Memory limits** — Zero allocation.
- **Concurrency** — Pure; safe to call from any task.
- **Testing** — Highest-value test target: table-driven cases for first sample, reset, `n` cores, delta ordering, cache subtraction per cgroup version, unlimited memory, and `docker stats` parity vectors.

## M10 · Collection scheduler (`src/collect/`)

- **Responsibility** — Decide *when* to sweep, keep concurrency bounded, coalesce duplicate requests, and account for drops.
- **Inputs** — `Config.refresh_interval`, container inventory, engine health, `CancellationToken`.
- **Outputs** — `AppEvent::ContainerStats`, `AppEvent::Inventory`, `AppEvent::EngineHealth`.
- **Dependencies** — `engine`, `tokio::sync::Semaphore`, `tokio::task::JoinSet`.
- **Data ownership** — Owns the `PrevSample` map (one entry per container) and the inventory cache.
- **Communication** — `mpsc::Sender<AppEvent>`.
- **Error handling** — Per-container failure increments a failure count and keeps the row with a `stale` marker; a sweep that overruns its budget is abandoned and retried next tick (no queue growth).
- **Memory limits** — `PrevSample` ≈ 96 B × containers; inventory ≈ 512 B × containers; no unbounded futures.
- **Concurrency** — One sweeper task + `Semaphore(≤8)`; `JoinSet` drained per sweep so abandoned futures cannot leak.
- **Testing** — Deterministic scheduler tests with a paused clock and a `MockEngine` whose latency is scripted; assert max in-flight ≤ limit, no duplicate in-flight per container, drop counters increment, and sweep overrun aborts cleanly.

## M11 · Log streaming manager (`src/logs/`)

- **Responsibility** — Follow the focused container's logs, sanitize them, keep them in a bounded ring, and serve filtering/search.
- **Inputs** — `Effect::StartLogs(id)` / `StopLogs(id)`, Bollard log stream, filter query.
- **Outputs** — `AppEvent::LogBatch { container, lines, dropped }`, `AppEvent::LogStreamEnded`.
- **Dependencies** — `engine`, `logs::{sanitize, filter, store}`, `tokio::select!`, `CancellationToken`.
- **Data ownership** — `LogStore` lives in `AppState`; the *stream task* owns only a reusable line buffer.
- **Communication** — `mpsc::Sender<AppEvent>` with `try_send` batch drops counted.
- **Error handling** — Decode/UTF-8 errors are non-fatal (lossy + counted); stream end → single terminal event; focus switch cancels the old token *before* starting the new stream, and late batches for the previous container are discarded by tag.
- **Memory limits** — Ring: 500 lines / 512 KiB hard cap; per line ≤ 4 KiB (truncated with marker); batch ≤ 16 lines / 8 KiB; channel depth 256 batches.
- **Concurrency** — One task per active stream (focused + pinned, ≤ 4 by default); cancellation via its own `CancellationToken` child.
- **Testing** — Sanitizer unit tests (ANSI/OSC/C0/8-bit, invalid UTF-8, 1 MiB single line); ring cap tests; interleaving test proving two containers' lines never mix; cancellation test asserting no events after `StopLogs`.

## M12 · History and aggregation (`src/metrics/history.rs`)

- **Responsibility** — Fixed-capacity ring buffers and windowed aggregation (min/max/avg/EWMA/percentile-free).
- **Inputs** — Pushed samples.
- **Outputs** — Slices/spans for sparklines and rule windows.
- **Dependencies** — `std::collections::VecDeque` (or a fixed `Vec` + head index; choose `Vec`+index to avoid `VecDeque`'s two-slice iteration cost — decided in Phase 02 after a micro-benchmark).
- **Data ownership** — Owns its storage.
- **Communication** — Push/query.
- **Error handling** — Empty-window queries return `None`, never panic.
- **Memory limits** — `capacity × size_of::<T>()`, capacity fixed at construction from config (`history_samples` default 60, max 600).
- **Concurrency** — Single owner (state).
- **Testing** — Wraparound, `len<capacity`, `capacity=1`, aggregate correctness vs a `Vec` reference implementation, property test with `proptest`? → **no new dep**; use deterministic pseudo-random sequences instead.

## M13 · Diagnostics engine (`src/diag/`)

- **Responsibility** — Evaluate a fixed rule set against state and manage finding lifecycles.
- **Inputs** — `DiagInputs { host: &HostHistory, containers: &ContainerTable, events: &LifecycleJournal, windows }`, `ManualClock`-driven tick.
- **Outputs** — `Vec<Finding>` deltas + updated `DiagState`.
- **Dependencies** — `std` only; pure.
- **Data ownership** — Owns per-(rule, subject) trackers: sample counts, first/last seen, cooldown deadlines, hysteresis state.
- **Communication** — Called by M04 every 5 s (deterministic, no task).
- **Error handling** — Insufficient evidence → no finding (never a guess); rules are individually toggleable in config.
- **Memory limits** — ≤ 256 B per (rule, subject); trackers capped at 512 subjects with LRU eviction of *inactive* subjects.
- **Concurrency** — Main task only.
- **Testing** — One fixture timeline per rule (positive, negative, flapping, cooldown, recovery); golden test that `exit 137` alone yields only "possible OOM / signal" and never "confirmed OOM".

## M14 · Incident recorder (`src/record/`)

- **Responsibility** — Serialize selected events to JSONL with sequence numbers, caps, and atomic finalisation.
- **Inputs** — `RecordEvent`s (`try_send`), shutdown token.
- **Outputs** — File on disk + `RecorderError` events + `RecordStats` (events written, bytes, dropped).
- **Dependencies** — `serde`, `serde_json`, `std::fs` (in a blocking task), `util::time`.
- **Data ownership** — Owns the `BufWriter<File>`; no app state.
- **Communication** — Bounded `mpsc` (256 events) → blocking writer task; `try_send` so recording can never stall the UI.
- **Error handling** — Write failure → stop recording, emit one error notification, keep the partial file with a `truncated` marker in the `end` event if possible.
- **Memory limits** — 64 KiB buffer + one serialized event at a time (≤ 64 KiB guarded).
- **Concurrency** — One writer task; no locking.
- **Testing** — Schema round-trip; seq monotonicity; cap enforcement; injected short-write/ENOSPC via an `EventSink` trait; permission bits assertion on Unix.

## M15 · Offline replay engine (`src/replay/`)

- **Responsibility** — Read a recording, validate it, build a bounded seek index, and advance a deterministic playback clock.
- **Inputs** — Path or `stdin`, `PlaybackOptions { speed, start_ms }`, key actions.
- **Outputs** — `AppEvent::ReplayAdvanced(ReplayFrame)` where `ReplayFrame` carries the state delta up to `t_ms`.
- **Dependencies** — `serde_json` (streaming `Deserializer`), `util::time::ManualClock`, no engine, no network, no host collectors.
- **Data ownership** — Owns the reader, the index (`Vec<IndexEntry>`), and the reconstructed state.
- **Communication** — Drives M04; never spawns more than one reader task.
- **Error handling** — `ReplayError::{BadHeader, UnsupportedVersion, CorruptLine, TruncatedTail}`; corrupt middle lines are *fatal*, truncated tail is a warning with a `gaps` entry.
- **Memory limits** — Index ≤ 50 000 entries ≈ 800 KiB; window buffer ≤ 4 MiB; no full-file load.
- **Concurrency** — One task; seeks re-read from the nearest index offset (no full buffering).
- **Testing** — Determinism test (same file → identical frame sequence twice); seek fuzz (every event boundary); truncated/corrupt fixtures; replay with `PATH` emptied and no Docker present.

## M16 · Reporting engine (`src/report/`) — Phase 07

- **Responsibility** — Reduce a recording to a stable summary and render JSON or CSV.
- **Inputs** — Recording path, `ReportFormat`.
- **Outputs** — Bytes on stdout (machine-readable, no colour, no progress).
- **Dependencies** — `replay::reader` (shared), `serde_json`, and a hand-rolled CSV writer (no `csv` crate needed for a fixed 3-sheet-equivalent shape).
- **Data ownership** — Owns the accumulator only.
- **Communication** — Pure function: `summarize(&Recording) -> Summary`; `render(summary, format) -> String`.
- **Error handling** — Partial recording → report includes `"completeness": "truncated"` and still exits 0; unreadable header → exit 2.
- **Memory limits** — Accumulator ≈ 1 KiB + per-container rows (`containers × 256 B`).
- **Concurrency** — Sequential; single pass.
- **Testing** — Golden JSON/CSV fixtures; CSV escaping tests (quotes, commas, newlines, non-ASCII); schema-version field test.

## M17 · Terminal rendering (`src/ui/`)

- **Responsibility** — Translate `&UiState` into frames: layout selection, widgets, theme, overlays.
- **Inputs** — `&UiState`, terminal `Rect` size, `Theme`.
- **Outputs** — Ratatui draw calls (no I/O of its own).
- **Dependencies** — `ratatui` (crossterm backend feature only), `ui::{layout,theme,keys,widgets}`.
- **Data ownership** — Owns no persistent state except theme tokens; scroll offsets live in `AppState.ui`.
- **Communication** — `render(frame: &mut Frame, ui: &UiState)`.
- **Error handling** — Unknown/oversized values render as placeholders (`—`); no panics on tiny rects (`Rect::new` clamps).
- **Memory limits** — Ratatui's two cell buffers: `2 × width × height × ~24 B` (≈ 400 KiB at 160×50, ≈ 1.4 MiB at 300×100).
- **Concurrency** — Main thread, inside the loop, after events are drained.
- **Testing** — `TestBackend` render → buffer string; snapshot assertions per breakpoint (80×24, 120×30, 160×50) and per state (empty, loading, degraded, error).

## M18 · Error management (`src/error.rs` + `src/error/`)

- **Responsibility** — One place where errors become user text and exit codes.
- **Inputs** — Subsystem errors.
- **Outputs** — `AppError`, `ExitCode`.
- **Dependencies** — `thiserror`, `anyhow` (root only).
- **Data ownership** — None.
- **Communication** — `From` impls; `ExitCode` mapping table.
- **Error handling** — Chain printed as `dockpulse: <context>: <cause>: <cause>`; no `Debug` dumps in user output.
- **Memory limits** — Negligible.
- **Concurrency** — N/A.
- **Testing** — Display-chain tests; exit-code table test.

## M19 · Shutdown coordinator (`src/app/shutdown.rs`)

- **Responsibility** — Single source of truth for "stop now", with per-stage deadlines.
- **Inputs** — `Shutdown::request(reason)`, second-signal escalation.
- **Outputs** — `CancellationToken` clones; `await_drained(deadline)`.
- **Dependencies** — `tokio_util::sync::CancellationToken` (or a hand-rolled `watch<bool>` if `tokio-util` proves too heavy — decided in Phase 01).
- **Data ownership** — Owns the token tree and the deadline policy.
- **Communication** — Token clones (cheap `Arc`).
- **Error handling** — Timeouts are logged, not fatal; cleanup always proceeds.
- **Memory limits** — Trivial.
- **Concurrency** — Clonable across tasks; children cancelled with parent.
- **Testing** — Ordering test (recorder finalised before terminal teardown), deadline test with paused time, idempotency test (double request).

## M20 · Check engine (`src/check/`) — Phase 07

- **Responsibility** — Non-interactive evaluation of health/policy for CI.
- **Inputs** — `--fail-on <unhealthy|critical|any>`, engine endpoint, `--window`, `--samples`.
- **Outputs** — Machine-readable verdict + exit code (0/1/2).
- **Dependencies** — `collect`, `engine`, `diag` (same rules as the TUI — one implementation).
- **Data ownership** — Local ephemeral state.
- **Communication** — Return `CheckOutcome`.
- **Error handling** — No engine → exit 2 with `{"error":"engine_unavailable"}`; findings present → exit 1; evidence insufficient (e.g. 0 containers) → exit 2.
- **Memory limits** — Same as a single TUI session without history rendering.
- **Concurrency** — Sequential sweeps, bounded pool.
- **Testing** — MockEngine scenarios for each exit code; JSON schema test; stdout purity test (no ANSI, no progress).

---

## Cross-module invariants

1. Only `app` mutates `AppState`; every other module returns values.
2. No module but `terminal` may write to the terminal.
3. No module but `cli` may call `std::process::exit`.
4. No module but `record` may open a file for writing (config reads are `config`'s, recordings/reports are `record`'s and `report`'s).
5. No module but `engine` may open a socket.
6. Every channel send from a producer uses `try_send`; only the app loop may block on `recv`.
7. Every buffer has a `const` or config-driven cap, asserted in tests.
8. Rendering never allocates per cell; strings are formatted into a reused `String` or via `Span::raw(&str)`.
