# DockPulse — Technology Evaluation

Ten-point evaluation of every dependency, the async runtime, and the crates we
deliberately refused. **No benchmark numbers are claimed**: runtime overhead is
qualitative unless it comes from a phase measurement.

## 0. How versions were checked (read this first)

| Item | Fact |
|------|------|
| Sandbox network | `crates.io` and `docs.rs` were **not reachable**; GitHub (`api.github.com`) was. |
| Method | Latest release tags/branches read from upstream repositories on **2026-12-26**, plus `[features]` blocks from upstream `Cargo.toml` files. |
| What that proves | The feature names and the existence of a version. |
| What it does **not** prove | That a version resolves against MSRV 1.85, that its `Cargo.lock` entry matches, or that all transitive features are as expected. |
| Consequence | The first task of Phase 01 is `cargo update --dry-run`/`cargo add --dry-run` verification (see [PHASE-01](../phases/PHASE-01-DASHBOARD.md)). Nothing in this document should be treated as a resolved lockfile. |

Observed upstream state (informational, not a recommendation to jump versions):

| Crate | Current repo pin `[verified: Cargo.lock]` | Latest observed upstream | Note |
|-------|-------------------------------------------|--------------------------|------|
| ratatui | 0.29.0 | 0.30.2 | 0.30 splits the crossterm backend into `ratatui-crossterm` (supports crossterm 0.29 by default, 0.28 via feature) |
| crossterm | 0.28.1 | 0.29.x | upgrade only together with ratatui |
| clap | 4.5.23 | 4.6.x | minor |
| tokio | not yet a dependency | 1.55.0 | feature list fixed in this document |
| bollard | not yet | 0.22.0 (repo `fussybeaver/bollard`) | default features `http`,`pipe` |
| sysinfo | =0.40.5 | 0.40.5 | added in Phase 02 with `system,disk,network` only `[verified: cargo tree -e features -i sysinfo]`; note its declared `rust-version = 1.95` raises the effective build MSRV above the package's stated 1.85 |
| serde | not yet | 1.0.230 | |
| serde_json | not yet | (follows serde) | |
| anyhow / thiserror | not yet | 1.0.105 / 2.0.24 | |
| toml | not yet | 0.25.x | parse-only |
| futures-util | not yet | 0.3.34 | |
| tracing / tracing-subscriber | not yet | 0.3.x / 0.3.24 | subscriber only behind a feature |
| criterion | not yet | 0.7.0 | dev-only |
| insta | not yet | 1.49.0 | **not adopted** initially |

## 1. Language and toolchain

- Rust stable, edition 2024, MSRV 1.85 `[verified: Cargo.toml, PROGRESS.md]`.
  Edition 2024 is the first with the new borrow-checker ergonomics that make the
  reducer pleasant; 1.85 is the first stable edition-2024 toolchain, so it is the
  cheapest possible MSRV.
- `rust-toolchain.toml` is **not** added (users on stable keep working); CI pins
  the version instead.

## 2. Dependency verdicts

Legend for each entry: **Purpose · Why · Lighter alternative · Features · Disable ·
Runtime overhead · Maintenance · Cross-platform · Security · Phase**.

### 2.1 `clap` 4.5.23 (keep) — Phase 00 `[verified]`

- **Purpose**: argv parsing, subcommands, help/version.
- **Why**: derive API keeps the CLI declarative; error messages and exit code 2 on
  misuse are exactly the contract we need `[verified: tests/cli.rs]`.
- **Lighter**: `pico-args` (~no derive, no help). Rejected: we would hand-write
  help, suggestions, and validation, which is more code than the dependency.
- **Features**: `derive` only. **Disable**: `color`, `suggestions`, `wrap_help`,
  `cargo`, `env`, `unicode` (default `std` + `color` come with `derive`; Phase 01
  task: try `default-features = false, features = ["std","derive","help","usage",
  "error-context"]` and keep it only if help text stays correct).
- **Overhead**: parse once at startup, ~1 ms `[estimate]`; no runtime cost.
- **Maintenance**: high (very active). **Cross-platform**: yes.
- **Security**: low risk; argv is untrusted input, validated by us afterwards.
- **Size**: ~200–400 KiB of the stripped binary `[estimate]`.

### 2.2 `crossterm` 0.28.1 (keep) — Phase 00 `[verified]`

- **Purpose**: raw mode, alternate screen, cursor, key/mouse events, resize.
- **Why**: cross-platform console support (Windows VT + legacy console), event
  polling with timeouts, already integrated and tested with the `TerminalOps` seam.
- **Lighter**: `termion` (no Windows). **Disable**: `event-stream` (we do not need
  a stream; we poll on a dedicated thread), `serde`, `bracketed-paste` unless
  needed, `filedescriptor` is required.
- **Overhead**: one blocking poll thread (~8 KiB stack); negligible CPU.
- **Maintenance**: active. **Cross-platform**: Windows/Linux/macOS verified by
  upstream; native Windows unverified here.
- **Security**: interprets terminal input; no injection surface from us. We must
  never enable bracketed paste without sanitising pasted bytes into logs.
- **Phase**: 00 (present), revisited in 01 with the ratatui version spike.

### 2.3 `ratatui` 0.29.0 (keep, upgrade candidate) — Phase 00 `[verified]`

- **Purpose**: widgets, layout constraints, buffer diffing.
- **Why**: immediate-mode rendering fits the single-owner state model; diffing
  makes idle frames free.
- **Lighter**: hand-rolled ANSI buffer + diff (~1–2 kloc, weeks of wide-char
  bugs). Not worth it.
- **Features**: `crossterm` backend only; **default-features = false** (already)
  → excludes `palette`, `serde`, `underline-color`, `layout-cache`.
- **Overhead**: two cell buffers (≈ 400 KiB at 160×50); frame cost proportional
  to changed cells.
- **Maintenance**: active; 0.30 restructure is a real churn risk → pin.
- **Cross-platform**: inherits crossterm.
- **Security**: renders only sanitised strings (invariant in
  [Security §4](../architecture/SECURITY-ARCHITECTURE.md#4-terminal-escape-injection)).
- **Phase 01 spike `[planned]`, outcome: not adopted.** Ratatui 0.30 / Crossterm
  0.29 needs a vendor set that was not available offline (the 0.30 crate tree was
  not fetched), so the decision rule from PHASE-01 Task 1 could not be tested.
  Phase 01 needs no 0.30 feature, so 0.29.0 stays. Re-evaluate at Phase 02 only if
  a needed feature requires it.
- **Phase**: 00 present; 01 keeps 0.29.0 (spike not run, see above).
- **Symbols**: 0.29.0 has no `symbols/bar.rs` and no ASCII bar set. Phase 01
  therefore ships its own glyph tables (`src/ui/theme.rs`, `src/ui/widgets/sparkline.rs`)
  `[verified]`.

### 2.4 `tokio` 1.50.0 (add in Phase 01, pinned `=1.50.0`) — see [ADR-0005](../adr/0005-async-runtime-selection.md)

- **Phase 10 update**: pin bumped `=1.50.0` → `=1.55.1` (tokio-macros 2.7.2)
  to clear RUSTSEC-2026-0386 (unsound `AsyncFd` in 1.50.0, found by
  `cargo audit`); same feature set (`macros,rt,sync,time`), full suite
  re-run green. See `RELEASE-AUDIT.md` finding 7.
- **Version**: `=1.50.0` originally `[verified]` in `Cargo.lock`, with `tokio-macros` 2.6.1 and
  `pin-project-lite` 0.2.19. Upstream latest (1.54.2) was **not** used: its
  `tokio-macros ~2.7` could not be vendored in the verification environment. This is
  a sandbox constraint, not a technical defect; move to 1.54.x when the vendor set
  allows it `[planned]`.
- **Purpose**: current-thread runtime, timers and bounded channels for the event loop.
- **Why**: `select!` with `biased` gives input priority; `MissedTickBehavior` and
  paused time make the loop testable without sleeps.
- **Lighter**: a `std::thread` loop with `recv_timeout` would drop `select!` and paused
  time; Phase 02+ needs async I/O, so tokio stays.
- **Features**: `rt`, `macros`, `sync`, `time`; dev adds `test-util` for `start_paused`.
- **Disabled**: `full`, `rt-multi-thread`, `fs`, `signal`, `process`, `parking_lot`,
  `net`, `io-util` (not needed in Phase 01).
- **Overhead**: one current-thread runtime and one input thread `[assumption]`; idle
  wakes are the 100 ms tick. Memory not measured yet `[planned]` (Phase 09).
- **Maintenance**: high. **Cross-platform**: yes `[assumption]` (Linux verified only).
- **Security**: no network, no TLS. The reducer does no I/O and never awaits.
- **Phase**: 01 `[verified]` (builds and tests pass).

### 2.5 `bollard` 0.22.x (add in Phase 03) — see [ADR-0006](../adr/0006-docker-podman-integration.md)

- **Purpose**: Docker Engine API client (typed), unix socket + named pipe.
- **Why**: async, maintained, covers exactly our endpoints, supports Windows
  named pipes (`pipe` feature) — the deciding factor for platform parity.
- **Lighter**: `docker-api` (less complete pipe/windows support), raw hyper
  (re-implements everything), CLI shell-out (process-per-poll, fragile parsing).
- **Features**: `default-features = false, features = ["http","pipe"]`.
  Note `pipe` pulls `hyperlocal` + `hyper-named-pipe`, which is what provides
  unix-socket *and* named-pipe transports `[verified: upstream features]`.
- **Disable**: `ssl`, `aws-lc-rs`, `ssh`, `websocket`, `buildkit`,
  `buildkit_providerless`, `chrono`, `time`, `json_data_content`, all `test_*`.
- **Overhead**: pulls hyper stack (~several hundred KiB binary `[estimate]`);
  per-request allocations; no background work.
- **Maintenance**: active. **Cross-platform**: Linux/macOS/Windows.
- **Security**: the socket is a root-equivalent capability → read-only API usage
  by default ([ADR-0012](../adr/0012-read-only-security-model.md)); no TLS stack,
  so no TLS CVE surface.
- **Phase**: 03.

### 2.6 `sysinfo` 0.40.x (add in Phase 02)

- **Purpose**: host CPU/mem/swap/disk/network/uptime/load.
- **Why**: portable, no `unsafe` needed in our code, per-platform implementations
  for Linux `/proc`, macOS sysctl, Windows WMI/NT APIs.
- **Lighter**: `procfs` (Linux only), `heim` (unmaintained-ish, split crates),
  reading `/proc` ourselves (Linux only — breaks the cross-platform promise).
- **Features**: `system`, `disk`, `network` only. **Disable** defaults `gpu`,
  `component`, `user` (`[verified: upstream default list]` — `gpu` alone pulls WMI
  COM bindings on Windows).
- **Overhead**: a full refresh allocates and reads `/proc`; must run in
  `spawn_blocking`; `networks()`/`disks()` must be initialised once (they are
  expensive to create).
- **Maintenance**: active, but has had breaking API changes between minor
  versions → pin exactly (`=0.40.x`) and isolate every call behind `metrics/`.
- **Cross-platform**: yes, with documented metric gaps (load average on Windows,
  per-disk I/O on some macOS).
- **Security**: reads system files; no elevated privileges.
- **Phase**: 02.
- **Phase 02 outcome**: added as `sysinfo = "=0.40.5"` with
  `default-features = false`, features `["system", "disk", "network"]`
  only, exactly as evaluated above. All calls are isolated in
  `src/metrics/host.rs` behind the `HostSource` trait; refreshes run in
  `spawn_blocking`. Resolved version recorded here per AGENTS.md rule 10:
  **sysinfo 0.40.5** (lockfile-pinned).

### 2.7 `futures-util` 0.3.x (add in Phase 03)

- **Purpose**: `StreamExt` combinators for Bollard's log/event streams.
- **Why**: needed to consume `impl Stream` ergonomically; it is already a
  transitive dependency of Bollard, so adding it directly costs nothing extra.
- **Lighter**: hand-written `poll_next` in a `while let` loop — possible, and
  Phase 03 may do exactly that for the log path to avoid the trait surface; keep
  the dependency only if used in ≥ 2 places.
- **Features**: `std`, `async-await` (default).
- **Disable**: `sink`, `io`, `channel`, `compat`, `alloc` extras.
- **Overhead**: none at runtime beyond the futures themselves.
- **Maintenance**: stable. **Cross-platform**: yes. **Security**: low.
- **Phase**: 03.

### 2.8 `serde` + `serde_json` (add in Phase 03)

- **Purpose**: recording schema, report JSON, engine DTOs (via Bollard's own
  serde), config-free.
- **Why**: de-facto standard; derive keeps the schema and the structs together.
- **Lighter**: hand-written JSON writer (~300 lines, error-prone escaping) and a
  parser (weeks; not viable for reading untrusted files).
- **Features**: serde `derive` (`std` default); serde_json `std`.
  **Disable**: serde `rc`, `unbounded_depth`; serde_json `arbitrary_precision`,
  `preserve_order`, `raw_value` (each adds code and behaviour we do not want).
- **Overhead**: serialization of ≤ 400 B events; `Value` is **banned** in hot
  paths (streaming only).
- **Maintenance**: very high. **Cross-platform**: yes.
- **Security**: parses untrusted recordings → we add line caps, schema checks, and
  a fuzz target; no `#[serde(flatten)]` on the envelope (flatten defeats
  `deny_unknown_fields` and costs performance) — the envelope uses `tag = "kind"`
  on an internally tagged enum for events, with per-kind structs.
- **Phase**: 03 (DTOs), 06 (schema).

### 2.9 `toml` 0.25.x (add in Phase 04)

- **Purpose**: parse `dockpulse.toml`.
- **Why**: correct TOML parser; writing is never needed.
- **Lighter**: `toml_edit` (bigger, preserves formatting — unnecessary), hand-rolled
  INI/KDL (not TOML, surprising to users).
- **Features**: `parse`, `serde` (default). **Disable**: `display`, `preserve_order`.
- **Overhead**: one parse at startup (< 1 ms for a 1 KiB file `[estimate]`).
- **Maintenance**: active. **Cross-platform**: yes. **Security**: cap file size
  (1 MiB) and `deny_unknown_fields`.
- **Phase**: 04.

### 2.10 `anyhow` (deferred — not added in Phase 01) + `thiserror` (Phase 03)

- **Phase 01 outcome `[verified]`**: `anyhow` was declared, found unused, and removed
  from `Cargo.toml` and `Cargo.lock`. The Phase 00 `AppError` (`src/error.rs`) covers
  the operator-facing errors, so no new error crate is needed yet.

- **Purpose**: `anyhow` at the composition root (`main`, command dispatch);
  `thiserror` for subsystem errors that must be matched/rendered differently.
- **Why**: two error philosophies for two audiences — operator-facing context vs
  program logic. Using one for both produces either untyped soup or boilerplate.
- **Lighter**: `Box<dyn Error>` (loses context chaining ergonomics); a single
  hand-written enum (grows unbounded).
- **Features**: anyhow `std` (default); thiserror default (`std`).
  **Disable**: `backtrace` (anyhow) unless needed — it inflates binary and captures
  cost on every error.
- **Overhead**: error paths only.
- **Maintenance**: high. **Cross-platform**: yes. **Security**: ensure error text
  never contains secrets (we control the messages).
- **Phase**: 01 / 03.

### 2.11 `tracing` (add in Phase 03, subscriber only behind a flag)

- **Purpose**: structured diagnostics for *our* events (engine errors, reconnects,
  drops), written to a file or stderr, never to the TUI.
- **Why**: spans + fields beat `println!`; `tracing` is what the ecosystem uses.
- **Lighter**: `log` + `env_logger` (smaller); acceptable fallback if binary size
  matters more than structured fields.
- **Features**: `std`, `attributes` (only if `#[instrument]` is used);
  `tracing-subscriber` with `fmt`, `env-filter` **only in the debug/log-enabled
  build**.
- **Disable**: `json`, `registry`, `ansi` (in the TUI build), `tracing-log`.
- **Overhead**: if no subscriber is installed, a `tracing` event is a near-no-op
  `[assumption: level check + dispatch]`; with a subscriber it costs formatting.
- **Maintenance**: active. **Cross-platform**: yes. **Security**: logs must never
  contain container env/log content by default (`DOCKPULSE_LOG` opt-in).
- **Phase**: 03 (structured), full subscriber in 09/10 if needed.

### 2.12 `signal-hook` 0.3.18 (keep) — Phase 00 `[verified]`

- Purpose: SIGINT flag for externally delivered interrupts. Why: tiny, no runtime,
  already tested. Disable: default features (iterator/futures) already off.
  Overhead: an atomic read per loop iteration. Alternative: `tokio::signal` —
  rejected to avoid two SIGINT mechanisms ([ADR-0005](../adr/0005-async-runtime-selection.md)).
  Phase: 00.

### 2.13 `tokio-util` (conditional, Phase 01)

- Purpose: `CancellationToken` only.
- Why: cancellation trees (root → log streams → per-sweep) are exactly what it
  provides.
- Lighter: `watch::channel(false)` + a helper — ~40 lines, no dependency.
- **Decision**: implement with `watch` first; adopt `tokio-util` with
  `default-features = false, features = ["rt"]` only if the hand-rolled version
  proves error-prone. Recorded as an O-item in
  [SYSTEM-ARCHITECTURE §10](../architecture/SYSTEM-ARCHITECTURE.md#10-open-decisions).

### 2.14 `criterion` 0.7.x (dev-dependency, Phase 09)

- Purpose: statistical micro-benchmarks for stats math, ring buffers, render.
- Why: baseline comparison + regression detection; the de-facto standard.
- Lighter: `#[bench]` (nightly only) — rejected; hand-timed loops — rejected
  (noise).
- Features: `html_reports` off (artefact noise), `cargo_bench_support` on.
- Overhead: dev-only, does not affect the release binary.
- Alternative: `divan` (smaller/faster to run) — acceptable substitute; decide in
  Phase 09.
- Security: dev-only. **Phase**: 09.

### 2.15 `insta` (not adopted)

- Purpose would be TUI snapshot testing. Rejected for now: buffer-string assertions
  keep diffs reviewable and avoid a dev-dependency plus `.snap` churn across
  ratatui versions. Revisit only if snapshot maintenance becomes a real cost
  (O-5 in SYSTEM-ARCHITECTURE).

### 2.16 Deliberately refused crates

| Crate | Why refused |
|-------|-------------|
| `chrono` / `time` / `jiff` | We need epoch-ms + `HH:MM:SS` only. A ~30-line civil-time helper with tests replaces it; avoids a large dependency and its CVE history. Reconsider only if local-time formatting becomes a requirement (documented limit: timestamps render in UTC + relative). |
| `regex` | Search is case-insensitive substring; escape redaction is a hand-written scanner. Regex would add ~1 MiB potential and catastrophic-backtracking risk on untrusted logs. |
| `dirs` / `directories` | ~20 lines of `env::var("XDG_CONFIG_HOME"|"APPDATA"|"HOME")` logic covers our three platforms. |
| `bytesize` / `humansize` | Binary-unit formatting is 15 lines and must be locale-stable for tests. |
| `human-panic` / `color-eyre` / `better-panic` | Phase 00 already implements a panic hook + terminal restoration `[verified]`; these crates would fight it. |
| `once_cell` / `lazy_static` | `std::sync::OnceLock` is stable. |
| `parking_lot` | No locks in the hot path (ADR-0007). |
| `crossbeam` | Tokio channels suffice. |
| `rayon` | No data parallelism worth the threads. |
| `reqwest` | Bollard owns HTTP; a second client would duplicate policy. |
| `symbolic`/`nix` | No platform-specific syscalls needed; `std` + sysinfo cover us. |
| `ratatui` extra features | `layout-cache`, `palette`, `serde` unused. |
| `tui-logger` | Log storage is 60 lines and must be capped our way. |
| `slog`, `log4rs` | `tracing` covers it. |
| `openssl`/`rustls` | No TLS in MVP (Bollard `ssl` off). |
| `serde_yaml` | Config is TOML. |

## 3. Feature-reduction checklist (copy into every dependency PR)

- [ ] `default-features = false` unless a default is provably required.
- [ ] Explicit feature list with a comment explaining each entry.
- [ ] `cargo tree -e features -i <crate>` reviewed: no TLS, no async-std, no
      `openssl-sys`, no `windows` crate beyond what sysinfo/Bollard need.
- [ ] `cargo bloat --release --crates | head -30` shows the dependency's real cost
      (Phase 03+).
- [ ] Cross-platform build check (Windows + macOS) before merge.
- [ ] Added to this document with all ten fields.

## 4. Async runtime comparison (summary)

| Dimension | `current_thread` | `multi_thread(2)` | No Tokio |
|-----------|------------------|-------------------|----------|
| Idle RSS | lowest | +2 threads/stacks | medium (own threads) |
| Wakeup cost | one thread, no cross-CPU wake | cross-thread wakeups | n/a |
| CPU-bound tolerance | one core | two cores | n/a |
| Test determinism | high (`start_paused`) | lower | low |
| Bollard compatibility | yes | yes | no (Bollard is Tokio-native) |
| Chosen | **yes (MVP)** | fallback, measurement-gated | no |

## 5. Compile-time budget

`cargo check` is the inner loop; `cargo build --release` with thin LTO and
`codegen-units = 1` is the slow path. Mitigations: keep `bollard`/`sysinfo` behind
their modules so incremental builds stay small; run the release matrix only in CI
([Performance Budget §6](PERFORMANCE-BUDGET.md#6-build-and-compile-time)).
