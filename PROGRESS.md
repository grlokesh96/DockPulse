# DockPulse progress

Single source of truth for what is actually built, verified, and still open. Labels:
`[verified]` = executed here, `[measured]` = a number from a real run,
`[estimate]` = arithmetic/judgement, `planned` = designed, not built.

---

## Planning — architecture and implementation plan

Status: **complete** on 2026-12-26. No application code was written, no dependency
was added, no build was run (planning mode).

Created:

- `MASTER-PLAN.md`, `ROADMAP.md`, this file, `AGENTS.md`
- `docs/architecture/`: SYSTEM-ARCHITECTURE, MODULE-DESIGN, DATA-FLOW,
  MEMORY-MANAGEMENT, CONCURRENCY-MODEL, TERMINAL-UI-DESIGN, INCIDENT-REPLAY,
  SECURITY-ARCHITECTURE
- `docs/planning/`: PRODUCT-REQUIREMENTS, TECHNOLOGY-EVALUATION,
  IMPLEMENTATION-ROADMAP, PERFORMANCE-BUDGET, TESTING-STRATEGY, RISK-ASSESSMENT,
  COMPATIBILITY-MATRIX
- `docs/adr/`: index + ADR-0002 … ADR-0013 (requested ADR-001 … ADR-012);
  ADR-0001 unchanged
- `docs/phases/`: PHASE-00 … PHASE-10

Method notes:

- The `writing-plans` skill (`obra/superpowers`, `skills/writing-plans/SKILL.md`) was
  read before writing. Its default save path (`docs/superpowers/plans/`) was
  overridden by the requested documentation tree; phase plans live in `docs/phases/`.
- Upstream versions/features were checked against GitHub on 2026-12-26 because
  crates.io was unreachable from the planning sandbox. **No version in this
  documentation is a resolved lockfile entry** — Phase 01 Task 1 must verify with
  Cargo before anything is added.
- No benchmark was run. The only measured number in the repository remains the Phase
  00 binary size.

---

## Phase 00 — Create the smallest runnable app

Status: **complete** on Linux x86_64. Native Windows and macOS runs remain
unverified.

Files:

- `Cargo.toml`, `Cargo.lock`
- `src/main.rs`, `src/cli.rs`, `src/app.rs`, `src/terminal.rs`, `src/error.rs`
- `tests/cli.rs`
- `README.md`, `.gitignore`, `PROGRESS.md`
- `docs/adr/0001-phase-00-cli-terminal.md`

Implemented:

- One Rust 2024 binary package, `dockpulse`, with stable Rust 1.85+ MSRV.
- Default `monitor`, explicit `monitor` and `demo`, Clap help/version, and
  unknown-command/flag rejection.
- Actionable errors for interactive commands without an interactive stdin and
  stdout; redirected help and version remain available.
- Minimal mode-labelled Ratatui screen and `q`/`Esc`/`Ctrl+C` quit handling,
  plus Unix SIGINT flag handling for externally delivered interrupts.
- Reverse-order terminal cleanup on normal return, partial setup failure,
  errors, and unwinding, with fake-terminal ordering/failure tests.
- Unwind-capable, stripped release profile and deterministic offline demo text.

Verification environment:

- Stable Rust/Cargo 1.85.0 on Linux x86_64.
- Direct crates.io archive downloads were unavailable in the sandbox. The
  checks used a temporary `/tmp` directory source containing the locked crate
  versions, assembled from permitted GitHub sources. No vendor directory or
  Cargo source-replacement configuration was added to the repository.
- `Cargo.lock` was generated through Cargo's Git index protocol and accepted by
  stable Cargo in all `--locked` checks below.

Commands and results:

- `cargo fmt --all -- --check` — passed.
- `cargo check --locked --all-targets` — passed.
- `cargo clippy --locked --all-targets -- -D warnings` — passed.
- `cargo test --locked` — passed: 11 unit tests and 4 integration tests (15
  total), including injected setup failure, cleanup ordering, and unwinding.
- `cargo build --locked --release` — passed.
- Redirected CLI smoke — `--help` and `--version` exited 0; an unknown flag
  exited 2; redirected `monitor` and `demo` exited 2 with actionable terminal
  guidance.
- Fake-terminal tests — partial initialization failure and reverse cleanup
  ordering passed; cleanup continues after an injected cleanup error.
- Real pseudo-terminal smoke (80×24) — `monitor` quit with `q`, `demo` quit with
  `Esc`, and `monitor` quit with `Ctrl+C`; all exited 0, displayed the active
  mode, left the alternate screen, showed the cursor, and restored the original
  terminal attributes. An externally delivered Unix SIGINT also exited 0 with
  the same cleanup checks passing.
- Initial stripped release binary size — **1,202,760 bytes (about 1.15 MiB)**;
  `readelf` found no `.symtab` section.

Limitations and unmeasured stretch goals:

- No collectors, Docker/Podman integration, incident replay, or real workload
  mutations are included in Phase 00.
- Native Windows 11 and macOS terminal behavior is unverified; Crossterm and
  Rust `IsTerminal` are used for portability.
- Resident memory, CPU use, time to first usable frame, and p95 input latency
  were not measured in this phase. Only the release binary size target was
  measured; it is below the 10 MiB stretch goal.

---

## Phase 01 — Interactive dashboard and offline demo

Status: **implemented, gates green on Linux x86_64**. Not merged. Branch
`arena/8a3b3a15-dockpulse`. Native Windows and macOS runs are unverified.
`[verified]` unless tagged otherwise.

What was built:

- Library target (`src/lib.rs`) with the binary as a thin shell (`src/main.rs`).
  `#![forbid(unsafe_code)]` is set on both targets.
- Runtime (`src/app.rs`): current-thread tokio loop, biased `select!` (input first),
  `FRAME_BUDGET` 33 ms, `DRAIN_LIMIT` 256, 100 ms tick, input on a dedicated thread
  behind a bounded channel. Terminal restoration is unchanged from Phase 00
  (`TerminalGuard`, with `--no-alt-screen` support).
- Single owner `AppState`; `update()` is the only mutator, does no I/O, and never
  awaits. No `Mutex`, `RwLock`, or `Rc<RefCell>`.
- Layout (`src/ui/layout.rs`): five size classes from TERMINAL-UI-DESIGN §2. The class
  is the smaller of the width and height classes.
- Container table with stable selection by id, sort (stable, unknown values last),
  `/` incremental filter, and stopped-container toggle. Sorting touches only the
  visible index.
- Host strip with a 120-sample ring buffer and sparklines (missing samples drawn as a
  gap, never zero).
- Header, footer, help overlay, notices (TTL 8 s, capped at 8), themes dark / light /
  no-color, and `--ascii`. Severity always carries a glyph and a word.
- Keymap (`src/ui/keys.rs`): `action_for` maps keys to actions; the help overlay reads
  `HELP_ROWS`, which is maintained by hand. `keymap_table` pins the bindings, but nothing
  yet checks that `HELP_ROWS` matches them.
- Replay player (`src/replay/`) and deterministic demo (`src/demo/`): 721 events over
  720 simulated seconds, no RNG, no clock, no Docker, no network. The demo runs on the
  same `update()` / `render()` path as monitor mode.
- Display pause (`P`) freezes values and keeps input live; resume rebuilds the view.

Test evidence:

- `cargo test --locked`: 92 unit tests + 4 integration tests = **96 passed**, 0 failed.
  Includes keymap table, Esc precedence, layout boundaries, sort / filter / selection
  invariants, ring capacity, sanitization, demo determinism, pause, notice expiry,
  render smoke at 40×12 / 60×16 / 80×24 / 120×30 / 160×50 / 200×60 in both modes, and
  event-loop tests under paused time (no real sleeps, no TTY).
- Pseudo-terminal smoke, `demo` at 120×30: exited 0 on `q`; alternate screen entered
  and left; cursor shown on exit `[verified]`. One run; no timing claim.
- Release binary: **1,663,864 bytes** `[measured]` (Phase 00: 1,202,760). Growth comes
  from tokio and the Ratatui widget set.

Spike decision (spec Task 1, rule: adopt 0.30 only if one crossterm version and all
Phase 00 tests pass):

- Outcome: **stayed on ratatui 0.29.0 / crossterm 0.28.1.** The 0.30 trial was not
  executed because its crate tree could not be vendored offline, so the rule could
  not be tested. Phase 01 needs no 0.30 feature.
- `cargo tree --locked -i crossterm` shows one version, 0.28.1 `[verified]`.

Dependency changes (all in `docs/planning/TECHNOLOGY-EVALUATION.md`):

- Added `tokio` **1.50.0** `=` pin (not latest 1.54.2; vendor constraint). Dev adds
  `test-util`.
- `anyhow` was added, found unused, and removed again before commit.

Deviations from the spec (also listed in PHASE-01 §21):

- Monitor mode shows an honest "engine not connected" view, not the spec's synthetic
  `FakeLive` data, so fake numbers are never presented as real host or Docker data.
- Layout fuzz uses a boundary-value grid, not 0..=300 × 0..=100. The exhaustive sweep
  took about 60 s in a debug build.
- Tests assert rendered text; no golden snapshot files were stored.
- The demo memory ramp ends at 451 MiB (88% of the 512 MiB limit), not 512 MiB. §5.1 is
  internally inconsistent (phase 3 starts at 88%). Recorded in `src/demo/mod.rs`.
- Ratatui 0.29 has no bar or ASCII symbol set module (`symbols/bar.rs` is absent).
  Glyph tables are project code (`src/ui/theme.rs`) `[verified]`.

Not measured (all `[planned]`, Phase 09): resident memory, idle CPU, time to first
frame, input latency, and frame cost at 160×50.

Not verified: MSRV 1.85 `[assumption]` (built and tested with Rust 1.88.0 only);
Windows and macOS behaviour.

---

## Phase 02 — Host resource monitoring

Status: **implemented, gates green on Linux x86_64**. Branch
`feat/phase-02-host-metrics`; PR open against `main`, not merged. Native
Windows and macOS runs remain unverified. `[verified]` unless tagged.

Architecture (as built):

- `src/metrics/source.rs` — `HostSource` trait, `RawHost` counters,
  `HostError`, and `FakeHost` (recorded samples/errors) for tests.
- `src/metrics/host.rs` — `SysinfoSource`, the only `sysinfo` caller for
  system data. `System`/`Disks`/`Networks` are built once; a baseline
  refresh is taken in `new()`, and the first emitted sample reports
  `cpu_pct: None` because sysinfo needs two refreshes. Refreshes cover
  CPU usage (global + per-core) and memory/swap only — no process refresh.
- `src/metrics/derive.rs` — pure derivation (`pct`, `rate`, `HostDeriver`):
  one-decimal clamped percentages, saturating rate math, counter-reset and
  long-gap (> 3 × interval) suppression, zero totals → `None`.
- `src/metrics/disks.rs` / `networks.rs` — pseudo-filesystem filtering
  (incl. `overlay`, `tmpfs`, `/proc`, `/sys`, `/dev`) with top-8 mounts by
  used %; interface reconcile-by-name with per-interface and aggregate
  rx/tx rates and packet counters carried through.
- `src/metrics/collector.rs` — one background task; each tick moves the
  source into `spawn_blocking` (single refresh in flight, `Delay` missed
  ticks, interval clamped to ≥ 250 ms via `--refresh-ms`), derives, and
  `try_send`s into a bounded queue of 8. Drops are folded into the next
  delivered sample (`dropped_since_last`) and counted by the reducer.
- Reducer (`src/app/update.rs`) — `AppEvent::HostSample` /
  `HostError` applied in `update()` only: sanitizes platform strings,
  appends to the bounded 120-sample history rings (cpu/mem/swap/net),
  keeps previous values on failure with one notice per streak, marks
  silence stale after 3 s with one notice per streak, and freezes values
  while display-paused. Rendering never queries the system.
- Dashboard (`src/ui/host.rs`, header) — CPU/mem/swap/net sparklines plus
  detail rows as height allows (swap+disk, per-core, interfaces, mounts,
  disk I/O + load + uptime); compact/short areas collapse to dense text
  lines. OS + kernel appear in the header. Unavailable ⇒ `-`. Demo mode
  keeps its scripted `HostSample`s (no collector is spawned).

Dependency: `sysinfo =0.40.5`, `default-features = false`, features
`system,disk,network` only `[verified: cargo tree -e features -i sysinfo]`.
Note: sysinfo 0.40.5 declares `rust-version = 1.95`, so the effective MSRV
for building is now higher than the package's stated 1.85 `[verified]`
(crates.io index metadata, read 2026-12-26 in this session's environment).

Test evidence:

- `cargo test --locked`: **144 passed** (133 unit + 4 CLI + 7 new
  `tests/host_metrics.rs`), 0 failed. New tests use `FakeHost`/recorded
  raw samples only — no test reads the host machine's real values.
  Coverage: percent/rate table math (reset, zero-dt, long gap, zero
  totals), mount selection/caps, interface reconcile/removal, ring caps
  and `None` gaps, collector tick/drop/cancel/blocking-pool behaviour
  under paused time, reducer failure/stale/notice semantics, sanitization
  of hostile mount/interface/OS strings, and a 60-sample
  `FakeHost` → deriver → reducer → 160×50 snapshot integration test.
- All five gates green: `fmt --check`, `check --locked --all-targets`,
  `clippy --locked --all-targets -- -D warnings`, `test --locked`,
  `build --locked --release`.
- Real PTY smoke (Alpine Linux v3.25 container, x86_64, Rust 1.101.0,
  kernel 6.18.60-instabox): `monitor` at 120×30 and 160×50 showed live
  CPU %, memory used/total, swap, network rates, per-core values,
  interface totals, load and uptime, and header `Alpine Linux
  6.18.60-instabox`; exited 0 on `q` with the alternate screen left
  `[verified]`. In this container the only root filesystem is `overlay`
  (filtered as pseudo) and the remaining mounts are bind-mounted files
  (also filtered), so `DISK`/`MOUNTS` correctly showed `-` here; disk
  percentages themselves are covered by mocked-source tests.
- Refresh cost `[measured]`: `SysinfoSource::sample()` median 538 µs
  (min 486 µs, max 599 µs, n=20, 250 ms apart) on the container above,
  via a throwaway example binary that was removed before commit.
- Release binary: **1,999,888 bytes** `[measured]` (Phase 01: 1,663,864).
  Growth is `sysinfo` and its platform libraries.

Platform behaviour (documented seams, not all exercised):

- Load average is `None` where sysinfo cannot provide it (Windows).
- Disk I/O totals may be all-zero on some platforms; rates then derive
  from those totals and show `0` only when the platform reports zero —
  they are `None` (shown `-`) until a baseline exists.
- First sample after startup has no CPU value and no rates (`-`).

Not measured: idle CPU/RSS of the collector loop, refresh cost on
non-Linux platforms, Windows/macOS behaviour.

---

## Phase 03 — Docker engine monitoring

Status: **implemented** on Linux x86_64. Live-daemon behaviour is unverified
in this sandbox (no Docker socket exists here); all ordinary tests are
daemon-free by design, and an opt-in live test is provided.

Files created:

- `src/engine/{mod,endpoint,docker,stats,health,dto,mock}.rs`
- `src/collect/{mod,inventory,stats,events}.rs`
- `src/app/update/engine.rs`
- `tests/engine_fixtures.rs`, `tests/scheduler.rs`, `tests/live_engine.rs`
  (ignored), `tests/fixtures/docker/*.json` (7 payloads)

Files modified: `Cargo.toml`/`Cargo.lock` (Bollard `=0.22.0` with only
`http,pipe`; `serde`, `serde_json`, `futures-util` direct pins),
`src/cli.rs` (`--docker-host`), `src/lib.rs`, `src/app.rs` (collector spawn +
engine channel in the loop), `src/app/event.rs`, `src/app/state.rs` (row
fields, engine health fields, table helpers), `src/app/update.rs`,
`src/sanitize.rs` (status text), `src/ui/{header,table,details}.rs`,
`src/demo/mod.rs` (new row fields), `README.md`.

Implemented:

- One object-safe read-only `Engine` trait; Bollard types exist only in
  `engine/docker.rs`. The adapter connects pinned at API 1.24 and negotiates
  to the daemon's version once, then maps list/inspect/one-shot stats/
  windowed events to domain types via `engine::dto` (pure `Value` mapping,
  fixture-tested). Failures map to `EngineError` with status-code-only
  messages — no socket paths, credentials, or daemon payloads.
- Endpoint resolution: explicit `--docker-host`, then `$DOCKER_HOST`, then
  the platform default. `unix://`, `npipe://`, `tcp://`/`http://` supported;
  `https://` and `ssh://` are rejected as incompatible with operator guidance.
- Connection health machine: Disabled/Connecting/Connected/Degraded/
  Reconnecting/Disconnected/Error/Incompatible, exponential backoff
  1s→30s with deterministic ±20% jitter, fixed 30s retry for
  permission/incompatible failures, epoch bumped exactly once per
  (re)connection. Per-container failures never degrade global health.
- Collector poll loop (ping on reconnect → events window → inventory with
  targeted inspects → stats sweep): max 8 stats requests in flight, sweep
  deadline at 80% of the cycle interval, 5s per-request timeout. Event
  cursor and inspect-on-change keep inventory honest without per-cycle
  inspect storms; bounded channel (`try_send`) so the engine can never stall
  the UI thread.
- Derivation (pure, table-tested): CPU% via online CPUs, cgroup v1 `cache`
  and v2 `inactive_file` memory accounting, unlimited/sentinel limits have
  no percentage, counter resets and >3×interval gaps suppress one rate tick
  instead of spiking.
- UI: header engine state + epoch, health-aware empty states, stale rows
  dimmed (never dropped) with a details-panel explanation, NET/BLK columns
  at wide widths, details rows for engine status text, created/started/
  finished stamps, memory available, network/block totals and stats age.
  OOM and destroy events land immediately; reducer drops old-epoch data and
  sanitizes every engine string.

Verification:

- `cargo test --locked`: **212 passed** (187 unit + 4 CLI + 7
  `tests/host_metrics.rs` + 8 `tests/engine_fixtures.rs` + 6
  `tests/scheduler.rs`), 0 failed, 1 ignored (`live_engine`, needs a real
  daemon). Spec-named tests present: `cpu_pct_uses_online_cpus`,
  `unlimited_memory_has_no_percentage`,
  `restart_resets_baseline_without_spike`,
  `sweep_deadline_abandons_slow_requests`,
  `max_in_flight_never_exceeds_limit`, `reconnect_bumps_epoch_once`,
  `rows_are_stale_marked_not_dropped`, `stats_from_old_epoch_are_ignored`.
  `[verified]`
- `RUSTFLAGS="-D warnings" cargo check --locked --all-targets` clean.
  `[verified]`
- **Not run (environment blockers, not claimed):** `cargo fmt --check`,
  `cargo clippy` (no `rustfmt`/`clippy` binaries in the sandbox toolchain),
  `cargo audit --deny warnings` and `cargo deny check` (binaries absent;
  outbound registry access is restricted in this sandbox — the lockfile was
  resolved against a local index mirror and compiled from a vendored source
  tree, 171 packages). Re-run all four with a full toolchain before merge.
- Release binary: **4,095,592 bytes** `[measured]` (Phase 02: 1,999,888).
  Growth is the Bollard/hyper HTTP stack; still under the 10 MiB budget.
- Real PTY smoke `[verified]` (release binary, xterm-256color, 160×45):
  `demo` renders and exits 0 on `q`; `monitor` with no socket present shows
  the engine connecting/reconnecting state and exits 0;
  `monitor --docker-host ssh://...` shows `engine: incompatible` and exits 0.
  No live daemon exists in this sandbox, so the Connected rendering path is
  covered by the mock-pipeline tests only.

Not measured: live-daemon end-to-end behaviour, polling overhead/latency
against a real engine, Windows/macOS (named-pipe code is cfg-gated and
uncompiled here), RSS/idle CPU.

---

## Phase 04 — Secure logs and configuration

Status: **implemented** on Linux x86_64. The live-daemon log path is
unverified in this sandbox (no Docker socket); the whole pipeline is
exercised daemon-free through `MockEngine`, and `tests/live_engine.rs`
remains the opt-in live check from Phase 03.

Files created:

- `src/logs/{mod,sanitize,filter,stream}.rs`
- `src/config/{mod,file,env,merge}.rs`
- `src/ui/logs.rs`, `src/ui/overlays/filter.rs`
- `tests/logs_sanitize.rs`, `tests/logs_stream.rs`,
  `tests/config_precedence.rs`, `tests/fixtures/logs/hostile.bin`

Files modified: `Cargo.toml`/`Cargo.lock` (`toml =1.2.3`, parse+serde only;
176 packages total), `src/engine/{mod,docker,mock}.rs` (read-only
`logs_stream` + mock paging), `src/cli.rs` (`--config`, `--log-tail`,
`--mouse` wiring, layered `Settings`), `src/main.rs` (config resolves
before the TTY check; errors exit 2, clamps warn on stderr),
`src/app.rs` (log-stream manager + bounded log channel in the loop),
`src/app/{event,state}.rs`, `src/app/update/{logs,containers,ui,engine}.rs`,
`src/ui/{mod,keys,table,theme}.rs`, `src/terminal.rs` (opt-in mouse
capture), `src/demo/mod.rs` (compose projects), `src/sanitize.rs`,
`src/metrics/history.rs` (configurable capacity), `README.md`.

Implemented:

- Sanitizer (`logs::sanitize`, single-pass byte state machine, no regex):
  strips CSI/OSC/DCS/APC/PM/SOS, 8-bit C1 introducers, C0 except tab/newline,
  DEL; normalizes CRLF/CR; bidi overrides become `?`; unterminated sequences
  drop whole; idempotent and linear. Applied at ingestion **and** again at
  render. Per-line 4 KiB truncation with a `… (+N bytes)` marker.
- Bounded `LogStore`: 500 lines **and** 512 KiB independently (charged
  bytes = text + 24/line), oldest evicted; `dropped`/`decode_errors`
  counters surfaced in the panel title. No disk persistence.
- Async streaming over the existing Engine trait: one cancellable stream
  for the focused (or pinned) container; `StreamKey{id, epoch, generation}`
  tags every `LogBatch` (≤16 lines / 8 KiB, bounded `try_send` with
  drop accounting); focus switch cancels and joins within 250 ms before
  starting the next stream; late batches from a previous stream are
  discarded by the reducer. Per-kind line reassembly tolerates arbitrary
  chunk splits; daemon RFC3339 timestamps split into the gutter.
- Logs panel: pause state, freeze (view anchored at freeze-time lines),
  scroll (clamped), wrap toggle, timestamp toggle, stdout/stderr filter
  toggles, case-insensitive substring search with live highlight and
  `n`/`N` stepping; stdout/stderr distinguished by glyph, not colour alone.
  Visible indices are precomputed on state change, never per frame.
  Single pinned container only — multi-container pinning (FR-L-09) stays
  deferred as specified.
- Navigation polish: Compose project grouping (header rows, groups sorted
  by name, active sort within group, unprojected tail; `[`/`]` jump
  between groups, `z` collapses/expands), filter-state display in the
  table title, an `f` filter menu applying hide-stopped + lifecycle-state
  criteria together (draft until Enter, Esc discards), opt-in `--mouse`
  (click-to-select, wheel move/scroll; keyboard unchanged), and Esc
  clearing the filter before it can quit.
- Configuration: flags > `DOCKPULSE_*` env > `./dockpulse.toml` > user
  config > defaults; `deny_unknown_fields` at every level; 1 MiB file cap;
  unknown keys are errors naming the key; out-of-range values clamp with a
  startup warning; invalid env values are errors naming the variable
  (values never echoed); secrets in `host` userinfo redacted from
  descriptions. Resolved once before any TTY work; errors exit 2.

Verification:

- `cargo test --locked`: **297 passed** (244 unit + 4 CLI + 7 host_metrics
  + 8 engine fixtures + 6 scheduler + 13 logs_sanitize + 8 logs_stream +
  7 config_precedence), 0 failed, 1 ignored (`live_engine`).
  Spec-named tests present: `sanitizer_strips_osc_52_and_dcs`,
  `no_ansi_reaches_the_buffer`, `late_batches_from_previous_stream_are_discarded`,
  `flood_keeps_line_count_and_bytes_under_caps`,
  `rapid_switching_leaves_no_running_streams`,
  `unknown_config_key_is_an_error`, `batch_carries_stream_key`,
  `cancel_ends_task_within_250ms`, `stream_end_emits_single_event`,
  `no_events_after_stop`, `dropped_counter_increases_when_channel_is_full`,
  `logs_panel_shows_pause_and_filter_state`, `search_highlights_matches`,
  `scroll_is_clamped_to_content`,
  `stderr_lines_are_distinguished_by_glyph_not_only_colour`,
  `compose_project_groups_and_sorts_within_group`,
  `collapse_hides_group_members`, `filter_menu_applies_multiple_criteria`,
  `mouse_click_selects_row`, `escape_clears_filter_before_leaving`,
  `missing_config_is_not_an_error`, `oversized_config_is_rejected_at_1mib`,
  `out_of_range_is_clamped_with_warning`, `env_invalid_value_is_exit_2`,
  plus the Task 1 sanitizer corpus and the precedence matrix. `[verified]`
- `RUSTFLAGS="-D warnings" cargo check --locked --offline --all-targets`
  clean. `[verified]`
- **Not run (environment blockers, not claimed):** `cargo fmt --check`,
  `cargo clippy` (binaries absent from the sandbox toolchain),
  `cargo audit` / `cargo deny` (binaries absent; registry restricted —
  lockfile resolved via local index mirror, compiled from the vendored
  tree, now 176 packages). Re-run all four with a full toolchain.
- Release binary: **4,622,808 bytes** `[measured]` (Phase 03: 4,095,592).
  Growth is `toml` plus the log pipeline; still under the 10 MiB budget.
- Real PTY smokes `[verified]` (release binary, xterm-256color, 160×45):
  `demo` renders compose groups and exits 0; `demo` logs navigation
  (`l`, `/api`, Esc, `q`) exits 0; `monitor` with no socket shows
  reconnecting and exits 0; `monitor --mouse` exits 0. Non-TTY:
  `--config /nope.toml` exits 2 naming the file; a clamped
  `refresh_ms = 10` project config prints the warning on stderr before
  the TTY guidance exit 2.
- Test-hygiene fix (unrelated to the feature): the Phase 02
  construction-counter test raced a sibling test building the same
  global-counter source in parallel; the two are now serialized by a
  test-local lock. It flaked intermittently in full-suite runs before.

Not measured: live-daemon log streaming end-to-end (no socket in this
sandbox — mock pipeline + the ignored live test cover the shape), log
panel render time at 120×30/500 lines (Phase 09 bench), sanitizer
throughput (inline 1 MiB linearity guard only), Windows/macOS
(named-pipe and mouse-capture code paths are cfg-gated/uncompiled here),
RSS/idle CPU. Known boundary: while frozen, a flood that evicts the
anchored lines shifts the frozen view (indices are positional); unfreeze
to resync.

---

## Phase 05 — Evidence-based diagnostics

Status: **implemented** on Linux x86_64. The engine is daemon-free and
fully exercised by unit/integration tests; the live-daemon path stays
unverified in this sandbox (no Docker socket), as in Phases 03–04.

Files created:

- `src/diag/mod.rs` (pure D001–D010 engine, trackers, timeline)
- `src/ui/diagnostics.rs`, `src/ui/incidents.rs`
- `tests/diag_rules.rs` (39 tests), `tests/diag_ui.rs` (11 tests),
  `tests/diag_scenario.rs`, `tests/fixtures/diag/demo_timeline.json`

Files modified: `src/config/{mod,file,env,merge}.rs` (`[diag]` thresholds,
`DOCKPULSE_DIAG_*`), `src/cli.rs` (`Settings` derives `PartialEq`),
`src/app/state.rs` (engine state, buffered samples/events, `Panel::Incidents`),
`src/app/update.rs` (5-tick cadence + buffering + snapshot/host feeds),
`src/app/update/engine.rs` (stats/event buffering, immediate lifecycle
evaluation), `src/ui/{mod,keys,table}.rs` (panels, `i`/`E` keys, row
glyphs), `src/ui/details.rs` (old findings strip removed; engine-driven),
`src/demo/mod.rs` (restart script 0→1 at 60 s; scripted findings removed —
the engine derives them), `src/lib.rs`, `README.md`. No new dependencies
(176 packages, unchanged).

Implemented:

- Pure deterministic engine (`DiagEngine::evaluate(inputs, cfg, now)`):
  no I/O, clock, or RNG; identical input sequences produce identical
  delta sequences; re-evaluating identical inputs is a no-op (timestamp
  dedupe). Called by the reducer every 5th tick and immediately on
  lifecycle events. Diagnostics never mutate containers/host and never
  execute the PRD §5.1 hints (shown in the expanded panel only).
- Rules (all thresholds PRD §5; breach thresholds where the PRD gives only
  recovery values are config with documented defaults): D001 container CPU
  ≥90% (cfg) 20 samples/30 s, recovery 10 <70%; D002 host CPU same; D003
  memory pressure ≥85% warn / ≥95% crit (skips unlimited), recovery 10
  <80%; D004 suspected leak — least-squares growth ≥25% (cfg) over 300 s
  with monotone/max-step tests (a step increase is not a leak), info→warn
  at ≥85% of limit, recovery growth-stops + ≥20% drop from peak; D005 OOM
  — crit **only** on engine evidence (`oom_killed=true` die event or the
  `oom` action), exit 137 alone is info "possible signal termination";
  D006 ≥3 restarts in trailing 600 s (restart-count deltas; first sighting
  is a baseline), recovery when the trailing window drops below 3; D007 3
  consecutive unhealthy / 3 healthy to recover (unknown health neither
  breaches nor resets); D008 non-zero exit ≠ OOM (137-no-flag routes to
  D005-info), recovery 60 s running; D009 per-mount ≥85/95%, recovery 10
  <80% (unknown total ⇒ unknown pct, never zero); D010 underutilised
  (cpu <5% and mem <10%, cfg) 3600 s/60 samples, **opt-in only** (disabled
  by default even with `enabled_rules` empty). Every rule is individually
  disableable via `[diag] enabled_rules` / `DOCKPULSE_DIAG_RULES`.
- Trackers: per (rule, subject) windows with breach/clear streaks,
  hysteresis, and post-resolution cooldowns (60–3600 s per PRD). Hard cap
  512 trackers (`diag.trackers_max`, clamped 1..=512) with LRU eviction of
  inactive trackers; evicting an open finding resolves it loudly.
  Missing/`None`/stale metrics are never fed as zero and never fire.
- Findings: rule, subject (full `ContainerId` — never a name; a same-named
  recreation is a new isolated subject, disappearance resolves), severity
  `Info|Warn|Crit`, observedness `Observed|Suspected` (D004/D010 and the
  137-info case are suspected; causes are never stated as fact), title,
  bounded evidence (≤8 pairs, values ≤64 chars), first/last seen,
  occurrences. Bounded incident timeline (`diag.timeline_max`, default
  500) keeps resolved findings.
- UI: `d` diagnostics panel (worst-first open findings, single-line
  evidence), `E` expanded evidence/hints, `i` incident timeline
  (bottom-anchored, time-ordered), bottom strip summary, worst-open
  severity glyph prefixed to container rows; glyphs kept in no-color
  mode (only styling changes).
- Demo now goes through the reducer + engine like live mode: the 12-minute
  script yields D004 (suspected, ~4:14 — inside the fixture's 240–420 s
  window; narrative says ~6:00), D003 warn (~7:20 window), D005 crit at
  the 8:30 die event, D006 warn at the third restart (~9:00), all resolved
  by 12:00 — asserted by `tests/diag_scenario.rs` against
  `tests/fixtures/diag/demo_timeline.json`.

Interpretation notes (documented ambiguities, flagged for review):
D001/D002 breach % (90) and D004 growth % (25) and D010 ceilings (5/10)
are not numerically fixed by the PRD; they are config keys with these
defaults. D006 recovery reads PRD "none in 600 s" together with §5.1's
"findings close" — the trailing window dropping below 3 restarts.
INCIDENT-REPLAY §5.2's "possible signal termination at warn" conflicts
with the PRD table + Phase 05 global constraint (info); info is
implemented.

Verification:

- `cargo test --locked --offline`: **349 passed, 1 ignored**
  (`live_engine`), 0 failed. New suites: `diag_rules` (39: every pinned
  rule test — `exit_137_without_oom_flag_is_info_not_crit`,
  `d001_fires_after_20_sustained_samples`, `step_increase_is_not_a_leak`,
  `cooldown_suppresses_reopen`, `tracker_table_is_capped`,
  `unavailable_metric_never_triggers_a_rule`, `evaluation_is_pure_and_repeatable`,
  …), `diag_ui` (11: `evaluation_runs_on_every_fifth_tick`,
  `panel_shows_rule_id_severity_and_evidence_snippet`,
  `row_shows_worst_open_severity_glyph`, `no_colour_mode_keeps_glyphs`,
  `help_overlay_lists_diagnostic_keys`, …), `diag_scenario`
  (`demo_scenario_yields_expected_findings`), plus 2 config tests.
- `RUSTFLAGS="-D warnings" cargo check --locked --offline --all-targets`
  clean. `[verified]`
- **Not run (environment blockers, not claimed):** `cargo fmt --check`,
  `cargo clippy`, `cargo audit`, `cargo deny` (binaries absent from the
  sandbox toolchain, as in Phases 03–04). Re-run with a full toolchain.
- Release binary: **4,685,968 bytes** `[measured]` (Phase 04: 4,622,808;
  +63 KiB, no new crates).
- PTY smokes `[verified]` (release binary, xterm-256color): `demo`
  renders, accelerates, and the strip shows D004 by the incident; `d`
  opens the diagnostics panel, `E` expands evidence, `i` opens the
  incident timeline; `monitor` without a socket renders the diagnostics
  strip and exits 0; clean quits throughout.
- Deterministic frame tests cover the 160×50 panels (panel/timeline/
  row glyph/no-color/help) in `tests/diag_ui.rs`.

Known limitations: rule windows assume stats cadence ≲ window/min-samples
(e.g. D001 needs ~1.5 s sampling to accumulate 20 samples inside 30 s);
at coarse `--refresh-ms` values sustained saturation may never reach the
sample floor inside the window. Tracker eviction over the cap can drop
streak state for quiet containers (documented LRU). Engine evaluation
cost at 100 containers × 10 rules is within the module-design target by
construction (bounded series, O(1) streaks) but unmeasured until the
Phase 09 bench.

---

## Phase 06 — Incident recording and offline replay

**Implemented.** Schema `dockpulse.record/1` is frozen (JSON Lines,
envelope `{v, seq, t_ms, kind, …}`; additive changes only, `/2` reserved).

- `record` (bounded, `0600`, size/duration caps, `reason:"size_limit"`
  finalisation, honest dropped/failed reporting), `replay <file>`
  (streaming reader, capped seek index, scrubber overlay, truncated/gap
  banners, fully offline), `demo --record` (byte-identical dump) and
  `demo --speed`. Recording to stdout (`--output - --format jsonl`) puts
  the UI on stderr so the payload stays clean. `report`/`check` remain
  Phase 07.
- One reducer serves live, record-tap, demo, and replay: recorded events
  are re-fed through the same `update()` on a `ManualClock`; recorded
  `finding` lines are ingested display-only. Determinism (R-4),
  seek-equals-linear-playback (R-10), mock record→replay finding
  identity (R-3), truncated tail (R-6), corrupt middle line → exit 2
  (R-7), unknown future kind skipped/counted (R-8), scrubbed-environment
  offline replay (R-9), `0600` (R-14), and the no-sensitive-fields byte
  audit (R-15) are pinned by `tests/record_replay.rs` (18 tests) and
  `tests/replay_offline.rs` (3 tests) plus fixtures under
  `tests/fixtures/recordings/`.
- Limits: line 1 MiB, queue 256 (counted drops), index 50 000 entries
  (~500 ms spacing, 200-entry window), file bytes default 64 MiB.
- Known limitations: Mount findings (D009) are not recorded (schema
  subject is host|container only) and are not re-derived on replay;
  duration/streak rules also re-derive in real 1 s-cadence recordings.
  Recording failure at shutdown exits 1 after the UI restores.
- Release binary 5,064,048 B (~4.83 MiB). fmt/clippy/audit/deny binaries
  remain unavailable in the sandbox (`cargo check --all-targets` clean,
  zero warnings).

---

## Phase 07 — Automation and CI-friendly output

**Implemented.** `check` (live window or `--from <recording>`) and
`report` (recording → text/JSON/CSV) run headless with the shared
exit-code contract `0` passed / `1` violated / `2` invalid, missing
evidence, or execution error (`src/error.rs::Outcome`, one mapping).

- `check`: production collector window (hard deadline
  max(window, samples×interval)+2s) or the Phase 06 streaming pass;
  `--fail-on any|critical|unhealthy` (default critical); JSON schema
  `dockpulse.check/1`; text format for humans. Execution errors emit
  no stdout document; insufficient evidence renders
  `outcome:"insufficient_evidence"` and exits 2.
- `report`: schema `dockpulse.report/1` (golden-pinned at
  `tests/fixtures/reports/demo_report.json`), RFC 4180 CSV with
  formula-injection guard and `\n` endings, and a text summary.
  Findings come from the identical reducer pass replay uses
  (cross-checked in `tests/cli_report.rs`).
- 61 new tests: exit-code matrix (unit + binary spawns), stdout
  purity (no ANSI), JSON/CSV golden + escaping/hostile-name fixtures,
  MockEngine live-window evaluation, deadline enforcement, and
  tick-cadence equivalence with replay.
- Interpretation notes (documented in README): `report --format`
  defaults to `text` (PRD shows it unbracketed; every documented
  invocation passes it explicitly); `--window` accepts `30s`/`2m`/`1h`
  or bare seconds; completeness emits a third value `missing_end`
  alongside PRD's `complete|truncated`; live-window `report` (plan
  Goal prose) is not implemented — tasks/PRD/acceptance scope
  `report` to recordings.
- Known limitations: duration-based rules need their accumulation
  windows (a short `--window` catches count/event/state policies
  first); at replay speeds ≠1× the TUI's finding timestamps compress
  against recorded time (pre-existing Phase 06 behaviour; report
  always stamps recorded-time ms).
- Release binary 5,355,848 B (~5.11 MiB). fmt/clippy/audit/deny
  binaries remain unavailable in the sandbox (`cargo check
  --all-targets` clean, zero warnings).

## Phase 08 — Podman support and guarded lifecycle actions

**Implemented.** Podman (rootless/rootful) runs through the existing
`Engine` trait over the shared Bollard transport (`engine/podman.rs`),
with `--engine auto|docker|podman` and documented socket discovery
(`engine/discovery.rs`): explicit `--host`/`DOCKER_HOST` wins outright,
then `$XDG_RUNTIME_DIR/podman/podman.sock`, then
`/run/podman/podman.sock`, then an actionable error naming every
candidate (the manual `podman system connection list` step is
documented, never parsed). No silent cross-engine fallback. Compat
differences are isolated in the adapter/DTO layer: libpod state
spellings normalized, rootless block-I/O absent (renders `-`, never
zero), health evidence rules shared with Docker. The collector,
log manager, and action executor all connect through one
`EngineSource`, so they can never target different engines; the
collector re-probes on reconnect, so a restarted Podman is picked up
without an app restart.

Guarded actions (`src/actions/`, ADR-0012): exactly `start`, `stop`,
`restart` exist — no delete/prune/kill/exec/cp/build/pull anywhere.
Unreachable without `--allow-actions` (per-invocation flag only, never
config-persisted; `--read-only` conflicts with it, clap exit 2). `A`
opens the menu in live monitor/record only; the confirmation dialog
defaults to Cancel and shows name, full id, image, state, engine
endpoint, and the exact `POST /containers/{id12}/<op>` call. At
execution the engine is re-inspected and identity + state must match
the confirmed snapshot exactly, under a 10 s deadline, with exactly
one attempt (no retries on timeout/5xx). Outcomes audit into
recordings as the additive `/1` `action` kind (old readers skip it).
Demo/replay/check/report cannot execute — gated in the reducer
(`allow_actions && replay.is_none()`), proven by tests.

- 49 new tests (511 total, 1 ignored live-daemon test): Podman
  fixture mapping (compat/libpod list + inspect + version), identical
  CPU/memory math vs Docker fixtures, discovery order + candidate
  errors, permission remediation, guard matrix (flag absent, cancel
  default, second-Enter, expired (guard + tick), id mismatch, state
  drift, disappearance, timeout/500 single-attempt, engine rejection,
  demo lockout, schema round-trip), CLI conflict exit codes.
- Known limitations: no live Podman daemon exists in the sandbox, so
  the manual matrix (rootful/rootless/Podman machine) is **not**
  verified — compatibility rows stay unverified. Revalidation is not
  atomic with the mutation call (engine API limitation, documented).
  The `auto` dialog/audit endpoint label names the first candidate;
  execution always re-inspects through the actually-connected engine.
- Release binary 5,505,040 B (~5.25 MiB). fmt/clippy/audit/deny
  binaries remain unavailable in the sandbox (`cargo check
  --all-targets` clean, zero warnings).

## Phase 09 — Performance, memory and reliability

- Measured first (`docs/planning/PERFORMANCE-RESULTS.md`): std-only
  bench harness under `benches/` (Criterion unavailable offline),
  scale/soak/input probes in `examples/perf_scale.rs`, runners in
  `scripts/` (`bench.sh` with committed baselines + >10 % gate,
  `size.sh`, `soak.sh`, `bench_scale.sh`), and an opt-in
  `--print-startup-timing` stderr trace (process → terminal →
  engine-ready → first frame). All numbers sandbox-labelled; no
  daemon in the sandbox, so engine-connected legs are mock/fixture
  measured and say so.
- Headline (sandbox): binary 4.41 MiB after profile decision;
  startup-to-first-frame median 2 ms; idle 0.22–0.33 % core at
  ~6–6.7 MiB RSS; 100-container sweep 0.14 ms @ 1 s achieved
  cadence, tick_lag p99 ~1 ms; input p95 0.023 ms (channel→draw);
  replay ~690 k events/s, seek p95 ~14 ms.
- Profile matrix (ADR-0011): adopted `codegen-units = 1` (−16 %
  size at parity, 3× repeated medians); rejected `opt-level="s"`
  (render +58 %, replay +39 %); thin LTO neutral (−3 KiB, not
  adopted). `panic="unwind"` unchanged; terminal-restoration tests
  re-run green.
- Bottleneck fixed: diagnostics tracker-cap (512) sits below the
  ~600 trackers 100 containers create, so every evaluation paid
  O(n·victims) eviction churn (~465 µs of a 586 µs eval) and ~88
  trackers lost history per cycle. `enforce_cap` is now single-pass
  (diag_eval buffered-2 586 → ~221 µs, window-60 3 210 →
  ~353 µs, both < 500 µs gate); `ingest_container` resolves each
  rule's tracker once per container. The cap *sizing* question is
  documented for an owner decision, not silently changed.
- Runtime decisions recorded with evidence: `current_thread` kept
  (tick_lag trigger nowhere near firing); sysinfo sampling inline
  kept (p95 0.21 ms « 40 ms thread threshold). Dependency audit is
  source-level (no unused direct deps to trim).
- Soak (2 h @ 100 mock containers): see PERFORMANCE-RESULTS §6 for
  the trace and certification status — a shortened soak is not
  reported as complete. 10 000-frame render RSS shows a constant
  ~140 KiB allocator step (no slope out to 200 000 frames); the
  literal <1 % criterion is flagged for re-budgeting, not waived.
- Tests: full suite **511 passed, 0 failed, 1 ignored** (identical
  to Phase 08); shutdown/backpressure/dropped-counter behaviour
  pinned by existing app/terminal/record/replay tests (§8 of the
  results doc). fmt/clippy/audit/deny remain unavailable.
- Remaining gaps: live-daemon startup leg + soak on target hardware,
  `layout_select` micro-bench, full 2 h soak certification if the
  sandbox trace ends early (exact elapsed recorded in results §6).

---

## Phase status board

| Phase | Status | Evidence / blocker |
|-------|--------|--------------------|
| 00 Foundation | **complete** | gates + pty smoke + 1.15 MiB binary |
| 01 Dashboard + demo | **implemented** | 96 tests, five gates, pty smoke, 1.59 MiB binary; not merged |
| 02 Host metrics | **implemented** | 144 tests, five gates, pty smoke on Linux x86_64 (Alpine/musl container); PR open, not merged |
| 03 Docker | **implemented** | 212 tests, PTY smokes, 3.91 MiB binary; live-daemon run unverified (no socket in sandbox); fmt/clippy/audit/deny binaries unavailable in sandbox; PR open, not merged |
| 04 Logs + config | **implemented** | 297 tests, PTY smokes, 4.41 MiB binary; live-daemon log path unverified (no socket in sandbox); fmt/clippy/audit/deny binaries unavailable in sandbox; PR open, not merged |
| 05 Diagnostics | **implemented** | 349 tests, PTY smokes, 4.47 MiB binary; thresholds partly config-defaulted where the PRD is silent (see Phase 05 section); fmt/clippy/audit/deny binaries unavailable in sandbox; PR open, not merged |
| 06 Record/replay | **implemented** | 401 tests, schema `/1` frozen, 4.83 MiB binary; R-1…R-15 pinned by `tests/record_replay.rs` + `tests/replay_offline.rs`; fmt/clippy/audit/deny unavailable in sandbox; PR open, not merged |
| 07 Automation | **implemented** | 462 tests, 5.11 MiB binary; exit-code matrix + golden JSON + CSV escaping pinned by `tests/cli_check.rs` + `tests/cli_report.rs`; fmt/clippy/audit/deny unavailable in sandbox; PR open, not merged |
| 08 Podman + actions | **implemented** | 511 tests, 5.25 MiB binary; Podman adapter + guarded actions pinned by `tests/podman_engine.rs` + `tests/actions_guard.rs`; live Podman matrix unverified (no daemon in sandbox); fmt/clippy/audit/deny unavailable in sandbox; PR open, not merged |
| 09 Performance | **implemented** | 511 tests, 4.41 MiB binary; sandbox-measured budgets + profile decision + diag cap-churn fix (`docs/planning/PERFORMANCE-RESULTS.md`); 2 h soak trace + live-daemon legs pending per results §6/§10; fmt/clippy/audit/deny unavailable in sandbox; PR open, not merged |
| 10 Release | **candidate implemented, publish approval-gated** | audit in `docs/planning/RELEASE-AUDIT.md`; CI/audit/SBOM/release workflows on `release/phase-10-v1.0.0`; production release NOT published |

## Verified capability matrix (repository-level)

| Capability | Status |
|-----------|--------|
| `monitor` / `demo` commands, default command | verified |
| `--help` / `--version` with redirected output | verified |
| Non-TTY guard → exit 2 with guidance | verified |
| Terminal restore: normal, error, Ctrl+C, SIGINT, panic | verified (Linux x86_64) |
| Reverse cleanup after partial failure | verified (fake terminal) |
| Release profile `panic=unwind`, `strip=true`, `codegen-units=1` | verified |
| Binary size < 10 MiB | measured 4.41 MiB (Phase 09) |
| Interactive dashboard, keymap, themes, ASCII, layout classes | verified (tests + pty smoke) |
| Offline deterministic demo (replay) | verified (tests) |
| Host metrics (CPU/mem/swap/disk/network) | verified (Linux x86_64 container; mocked-source tests for gaps/caps/resets) |
| Containers (discovery, stats, health, lifecycle) | verified (Linux x86_64; live daemon unverified — mock/fixture pipeline + PTY failure paths) |
| Logs (bounded streaming, sanitizer, search) | verified (Linux x86_64; live daemon unverified — MockEngine pipeline + PTY failure paths) |
| Configuration (TOML/env precedence) | verified (tests + non-TTY exit-2 smokes) |
| Diagnostics (D001–D010, panel/timeline/row glyphs) | verified (Linux x86_64; engine/reducer/UI tests + golden demo scenario + PTY smokes; live-daemon findings unverified — no socket in sandbox) |
| Windows 11 / macOS behaviour | unverified |
| RSS, idle CPU, startup, input latency | measured in sandbox (Phase 09): idle ~6–6.7 MiB @ 0.22–0.33 % core; startup 2 ms to first frame (engine leg unmeasured, no daemon); input p95 0.023 ms channel→draw; see PERFORMANCE-RESULTS.md |

## Next actions (require explicit instruction)

1. Review and merge the open phase PRs (03/04/05 ride the session branch;
   phases 01–02 were merged upstream) — not merged by the agent.
2. On a machine with Docker and a full toolchain: run
   `cargo test --test live_engine -- --ignored` plus a manual
   chatty-container log check, `cargo fmt --check`,
   `cargo clippy --locked --all-targets -- -D warnings`,
   `cargo audit --deny warnings`, `cargo deny check`.
3. Phase 09 (performance gates; `check`/`run_headless` and the `/1`
   fixtures are its inputs). Phase 08's manual Podman matrix (rootful,
   rootless, Podman machine) still needs a machine with Podman.
   `tests/fixtures/diag/demo_timeline.json` remains the shared findings
   contract.
4. Re-run the Ratatui 0.30 spike only if a later phase needs a 0.30 feature.

---

## Phase 10 — Production release v1.0.0 (release candidate)

Status: **implemented on branch `release/phase-10-v1.0.0`; production
release NOT published** (approval-gated, see below). Full audit:
`docs/planning/RELEASE-AUDIT.md`.

- Master Plan / Phase 01–09 acceptance audit completed (see audit doc):
  foundation, dashboard, host metrics, diagnostics, record/replay and
  automation verified on Linux x86_64; Docker/Podman live-daemon paths
  implemented and fixture/MockEngine-verified but **not** exercised
  against a real daemon (none in sandbox); Phase 09 soak incomplete.
- Pre-existing gate debt found and fixed: the tree had never passed
  `cargo fmt --check` or Clippy with a full toolchain (Phases 03–09
  recorded the binaries as unavailable). Mechanical formatting plus
  lint fixes (and three targeted `#[allow]`s); suite still passes.
- Effective MSRV corrected 1.85 → 1.95 (pinned sysinfo 0.40.5 requires
  it); `Cargo.toml` version 1.0.0, repository/keywords/categories set.
  The MSRV correction surfaced 28 let-chain `collapsible_if` lints;
  Clippy rewrites applied, suite re-run green.
- Dependency security: `cargo audit --deny warnings` found **no
  vulnerabilities**; tokio unsoundness (RUSTSEC-2026-0386) fixed by
  pin bump 1.50.0 → 1.55.1, ratatui-bound `lru`/`paste` advisories are
  documented exceptions in `.cargo/audit.toml` + `deny.toml` (see
  RELEASE-AUDIT.md findings 6–7). `cargo deny check` passes
  (advisories/bans/licences/sources ok; duplicate-version warnings
  for syn/unicode-width/windows-link/windows-sys as configured).
- CI (`.github/workflows/ci.yml`): fmt/check/clippy/test on
  Linux/Windows/macOS + MSRV 1.95 job, `--locked`, pinned action SHAs,
  `contents: read`. `audit.yml`: `cargo audit --deny warnings` +
  `cargo deny check` (`deny.toml`), weekly and on lockfile changes.
  `bench.yml`: micro-benches with raw output uploaded (sandbox
  baselines are not comparable on hosted runners).
- Release workflow (`release.yml`): five ADR-0013 targets on native
  runners, CycloneDX SBOM, `SHA256SUMS` generated and verified before
  any publication, optional keyless cosign signing of the sums file.
  Publishing requires a tag or explicit `publish=true` **and** approval
  in the `production-release` environment. Candidate mode
  (`workflow_dispatch`, publish=false) uploads workflow artefacts only.
- Docs: `CHANGELOG.md` (1.0.0), `.github/release-notes/v1.0.0.md`,
  `docs/planning/RELEASE-CHECKLIST.md`, `RELEASE-AUDIT.md`, README
  installation/verification/upgrade sections, ROADMAP + compatibility
  matrix truth pass, PR/issue templates, project skill doc.

Local verification on this branch (Linux x86_64, musl sandbox):
fmt/check/clippy (`-D warnings`)/test all pass — 511 passed, 0 failed,
1 ignored (live_engine) — after the tokio 1.55.1 bump and the
collapsible-if rewrites. Release binary 4,745,552 bytes (4.53 MiB)
`[measured]`; `--version` prints `dockpulse 1.0.0`; `--help`/invalid
flag (exit 2)/non-TTY monitor (exit 2) verified; PTY `monitor` and
`demo` quit 0 on `q`; `demo --record` → `report` (JSON/CSV/text) and
`check --from` (exit 1 on the demo's critical finding) verified
headlessly. SBOM generated with cargo-cyclonedx 0.5.10
(`--format json --spec-version 1.5 --target all`): CycloneDX 1.5,
176 components from the locked tree. A local musl candidate archive
was packaged, SHA-256 checksummed and verified (`sha256sum -c`), and
clean-installed from the archive (`--version` OK). The five release
target archives are built by `release.yml` on native CI runners —
local verification in this sandbox is Linux x86_64 (musl host) only.

Blockers recorded in RELEASE-AUDIT.md: live Docker/Podman daemon runs,
Windows/macOS manual terminal checklist, 2 h soak completion, and no
long-lived signing certificate (checksums + optional keyless signing).
