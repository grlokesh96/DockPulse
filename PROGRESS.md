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

## Phase status board

| Phase | Status | Evidence / blocker |
|-------|--------|--------------------|
| 00 Foundation | **complete** | gates + pty smoke + 1.15 MiB binary |
| 01 Dashboard + demo | **implemented** | 96 tests, five gates, pty smoke, 1.59 MiB binary; not merged |
| 02 Host metrics | **implemented** | 144 tests, five gates, pty smoke on Linux x86_64 (Alpine/musl container); PR open, not merged |
| 03 Docker | planned | depends on 02 |
| 04 Logs + config | planned | depends on 03 |
| 05 Diagnostics | planned | depends on 02/03/04 |
| 06 Record/replay | planned | depends on 05; schema `/1` freezes at its DoD |
| 07 Automation | planned | depends on 06 |
| 08 Podman + actions | planned | depends on 03/07 |
| 09 Performance | planned | depends on 02–07 |
| 10 Release | planned | depends on all |

## Verified capability matrix (repository-level)

| Capability | Status |
|-----------|--------|
| `monitor` / `demo` commands, default command | verified |
| `--help` / `--version` with redirected output | verified |
| Non-TTY guard → exit 2 with guidance | verified |
| Terminal restore: normal, error, Ctrl+C, SIGINT, panic | verified (Linux x86_64) |
| Reverse cleanup after partial failure | verified (fake terminal) |
| Release profile `panic=unwind`, `strip=true` | verified |
| Binary size < 10 MiB | measured 1.15 MiB |
| Interactive dashboard, keymap, themes, ASCII, layout classes | verified (tests + pty smoke) |
| Offline deterministic demo (replay) | verified (tests) |
| Host metrics (CPU/mem/swap/disk/network) | verified (Linux x86_64 container; mocked-source tests for gaps/caps/resets) |
| Containers, logs, diagnostics | planned |
| Windows 11 / macOS behaviour | unverified |
| RSS, idle CPU, startup, input latency | unmeasured |

## Next actions (require explicit instruction)

1. Review and merge the Phase 01 PR (not merged by the agent), then the
   Phase 02 PR (not merged by the agent).
2. Phase 03: Docker engine behind the same collector pattern.
3. Re-run the Ratatui 0.30 spike only if a later phase needs a 0.30 feature.
