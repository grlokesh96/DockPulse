# Phase 02 — Host Resource Monitoring Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.
>
> **Status: implemented** on branch `feat/phase-02-host-metrics` (PR open
> against `main`, not merged). See `PROGRESS.md` §Phase 02 for the verified
> evidence, measured refresh cost, and platform gaps. The implementation
> landed as one commit rather than per-task commits, so the per-task step
> boxes below are left as the original plan; §15 acceptance is ticked.

**Goal:** replace the fake host strip with real, isolated, rate-limited host
metrics (CPU, per-core, memory, swap, disk usage/IO, network, uptime, load,
OS/kernel) that degrade honestly on platforms that lack a metric.

**Architecture:** a `HostSource` trait over `sysinfo`, sampled by one collector
task in `spawn_blocking`, published as `Arc<HostSample>` over the existing bounded
channel; all rate math is pure and unit-tested; history is a fixed ring.

**Tech Stack:** + `sysinfo` (`system`, `disk`, `network` features only).

**Spec:** [PRODUCT-REQUIREMENTS §4.1](../planning/PRODUCT-REQUIREMENTS.md#41-host-monitoring-fr-h) ·
[MODULE-DESIGN M06/M12](../architecture/MODULE-DESIGN.md) ·
[MEMORY-MANAGEMENT §3](../architecture/MEMORY-MANAGEMENT.md#3-per-component-budget) ·
[COMPATIBILITY-MATRIX §4](../planning/COMPATIBILITY-MATRIX.md#4-metric-availability)

## Global Constraints

- `sysinfo` features: `system,disk,network` — **never** `gpu`, `component`, `user`.
- `sysinfo` calls only inside `metrics/`; every refresh inside `spawn_blocking`.
- Unsupported metric ⇒ `Option::None` ⇒ rendered `—`; never `0`.
- No new task beyond one host collector; no polling faster than `--refresh` (min 250 ms).
- History capacity fixed at construction (default 60); no growth with uptime.
- All five gates `--locked`.

## Review Focus

1. **CPU % wrong on first sample** — sysinfo needs two refreshes; first sample must
   be `None`; pinned by `first_host_sample_has_no_cpu`.
2. **Rate spikes after a pause/suspend** — Δt > 3 × interval suppresses the rate;
   pinned by `long_gap_suppresses_rate`.
3. **Blocking the UI with a refresh** — refresh must run off the runtime thread;
   pinned by `refresh_runs_in_blocking_pool` (blocking-job counter ≤ 2).
4. **Interface/disk churn growth** — networks/disks are initialised once and
   reconciled, not re-created per tick; pinned by `networks_are_reused_across_refreshes`.
5. **Fabricated metrics on Windows/macOS** — absent values stay `None`; pinned by
   `unsupported_metrics_render_as_dash` and a platform-gap table test.

---

## 1. Objective

Real host telemetry with correct units, sane rates, bounded memory, and explicit
platform gaps.

## 2. Business and technical value

The `H` in "host + containers in one screen". It also establishes the collector
pattern (spawn_blocking + channel + drop counters) that Phase 03 reuses, so a bug
here is caught before it is copied.

## 3. Prerequisites

Phase 01 merged (Clock, AppState, host strip, `AppEvent`).

## 4. Required skills

`sysinfo` API, `/proc` semantics (Linux), spawn_blocking, delta/rate math, fixture
testing.

## 5. Dependencies

`sysinfo` pinned exactly (e.g. `=0.40.5`), features `["system","disk","network"]`,
`default-features = false`. No other new crates.

## 6. Files to create

```text
src/metrics/mod.rs            # HostSample, HostRate, MetricAvailability
src/metrics/host.rs           # SysinfoSource (impl HostSource) + refresh policy
src/metrics/source.rs         # trait HostSource, FakeHost (tests/replay)
src/metrics/derive.rs         # pure rate/percent math
src/metrics/disks.rs          # mount selection, top-N by usage
src/metrics/networks.rs       # interface reconcile + aggregate
tests/host_metrics.rs         # integration: FakeHost -> AppState -> snapshot
```

## 7. Files to modify

| File | Change |
|------|--------|
| `Cargo.toml` | add sysinfo with reduced features |
| `src/app/event.rs` | `AppEvent::HostSample(Arc<HostSample>)`, `AppEvent::HostError(HostError)` |
| `src/app/update.rs` | append to history rings, update `counters.dropped_samples` |
| `src/ui/host.rs` | render real values + `—` for `None` + per-core row in `Wide`/`Large` |
| `src/demo/fixtures.rs` | drive the strip from `FakeHost` (keeps demo offline) |
| `PROGRESS.md` | record metric availability per platform actually tested |

## 8. Tasks

### Task 1: `HostSample` type and availability semantics

**Files:** Create `src/metrics/mod.rs`; Test inline.
**Interfaces:**
```rust
pub struct HostSample {
  pub tick: TickMs,
  pub cpu_pct: Option<f32>, pub per_core_pct: Vec<f32>,
  pub mem_used: u64, pub mem_total: u64, pub swap_used: Option<u64>, pub swap_total: Option<u64>,
  pub load1: Option<f32>, pub uptime_s: u64,
  pub net_rx_bps: Option<u64>, pub net_tx_bps: Option<u64>,
  pub disk_read_bps: Option<u64>, pub disk_write_bps: Option<u64>,
  pub mounts: Vec<MountUsage>,       // cap 8, sorted by used_pct desc
}
pub struct MountUsage { pub name: Arc<str>, pub used: u64, pub total: u64, pub used_pct: f32 }
```
- [ ] Step 1: Test `unsupported_metrics_are_none_not_zero`, `mounts_are_sorted_and_capped_at_8`, `per_core_is_capped_at_256_with_aggregate`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement the types + constructors that enforce caps.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 2: Pure derivation math

**Files:** Create `src/metrics/derive.rs`.
**Interfaces:** `pub fn rate(prev: u64, cur: u64, dt: Duration) -> (u64, bool /*reset*/)`; `pub fn pct(used: u64, total: u64) -> Option<f32>`; `pub struct HostBaseline { /* prev counters + at */ }`.

- [ ] Step 1: Tests: `rate_zero_dt_is_zero`, `rate_counter_reset_returns_zero_and_flag`, `pct_zero_total_is_none`, `pct_rounds_to_one_decimal`, `long_gap_suppresses_rate` (dt > 3× interval ⇒ `None`), `aggregate_net_sums_interfaces`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement with `u64` deltas and saturating arithmetic.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 3: `HostSource` trait + sysinfo implementation

**Files:** Create `src/metrics/source.rs`, `src/metrics/host.rs`.
**Interfaces:**
```rust
pub trait HostSource: Send { fn sample(&mut self) -> Result<RawHost, HostError>; }
pub struct SysinfoSource { /* System, Disks, Networks created once */ }
```
- [ ] Step 1: Test `fake_host_replays_recorded_samples` and `sysinfo_source_is_constructed_once` (constructor count via a test counter).
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement `SysinfoSource::new()` (first refresh discarded as baseline) and `sample()` with `RefreshKind` limited to CPU/memory/processes-free refresh.
- [ ] Step 4: Run `cargo test` — expect pass; `cargo tree -e features -i sysinfo` shows no `gpu`/`component`/`user`.
- [ ] Step 5: Commit.

### Task 4: Collector task wiring

**Files:** Create `src/metrics/collector.rs`; Modify `src/app/mod.rs`.
**Interfaces:** `pub async fn run_host_collector<S: HostSource + 'static>(src: S, interval: Duration, tx: mpsc::Sender<AppEvent>, cancel: CancellationToken)`.

- [ ] Step 1: Tests (paused time): `collector_emits_one_sample_per_interval`, `collector_uses_try_send_and_counts_drops`, `collector_refresh_runs_in_blocking_pool` (blocking-job counter), `collector_stops_on_cancel`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement with `tokio::time::interval`, `spawn_blocking` per refresh, single-in-flight guard.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 5: History rings + host panel

**Files:** Modify `src/app/state.rs`, `src/app/update.rs`, `src/ui/host.rs`; Create `src/metrics/history.rs` (move/rename from Phase 01 stub).
**Interfaces:** `HostHistory { cpu: Ring<Option<f32>>, mem: Ring<Option<f32>>, net_rx: Ring<Option<u64>>, net_tx: Ring<Option<u64>> }`.

- [ ] Step 1: Tests `history_caps_at_configured_samples`, `history_preserves_none_as_gaps`, `update_appends_and_never_grows`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement; render gaps as blank sparkline cells.
- [ ] Step 4: Run — expect pass; snapshot the strip with a `None` gap at 120×30.
- [ ] Step 5: Commit.

### Task 6: Disks, networks, uptime, load, OS info

**Files:** Create `src/metrics/disks.rs`, `src/metrics/networks.rs`; Modify `src/ui/host.rs`, `src/ui/header.rs`.
**Interfaces:** `pub fn select_mounts(all: &[MountUsage], max: usize) -> Vec<MountUsage>`; `pub fn reconcile_networks(prev: &mut HashMap<Arc<str>, u64>, cur: …)`.

- [ ] Step 1: Tests `mounts_excludes_pseudo_filesystems` (overlay/tmpfs/proc/sys/devfs), `network_interface_removal_rebaselines`, `header_shows_os_and_kernel`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement platform-aware filtering with a documented allow/deny list per OS.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 7: Degradation and error surfacing

**Files:** Modify `src/metrics/host.rs`, `src/app/update.rs`, `src/ui/header.rs`.
**Interfaces:** `pub enum HostError { RefreshFailed(String), Unsupported(&'static str) }`; `DropCounters { dropped_samples, failed_samples, .. }`.

- [ ] Step 1: Tests `refresh_failure_keeps_previous_values_and_flags_stale`, `unsupported_metric_shows_dash_row`, `consecutive_failures_show_notice_once`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement stale marking (`host stale 3s`) and a single de-duplicated notice.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 8: Integration test + documentation of gaps

**Files:** Create `tests/host_metrics.rs`; Modify `PROGRESS.md`, `docs/planning/COMPATIBILITY-MATRIX.md` (only the *verified* column).
- [ ] Step 1: Test `fake_host_drives_full_strip_snapshot` (FakeHost 60 samples → snapshot at 160×50).
- [ ] Step 2: Run on Linux; record actual availability of each metric (disk I/O, per-core, swap) in `PROGRESS.md`.
- [ ] Step 3: Update the matrix rows you actually exercised to `verified`; leave others `planned`.
- [ ] Step 4: Run all five gates.
- [ ] Step 5: Commit.

## 9. Architecture decisions

- `HostSource` trait now, not later: it makes UI/replay tests deterministic and is
  the seam Phase 02's own benchmarks need.
- One sample struct with `Option` fields instead of many metric structs: one
  channel message, one history push.
- `sysinfo` pinned exactly and isolated; the rest of the tree never imports it.

## 10. Data structures and interfaces

`RawHost` (sysinfo-shaped, all counters), `HostSample` (derived, renderable),
`HostBaseline` (previous counters + instant), `HostHistory` (4 rings).

## 11. Testing requirements

Pure math table tests (≥ 15 cases), collector timing tests with paused time,
`FakeHost` integration snapshot, cap assertions for mounts/cores/history.

## 12. Performance requirements

- Refresh ≤ 40 ms p95 on 16 cores (measured locally, recorded as environment-specific).
- One refresh in flight; no catch-up bursts after suspend (`Delay`).
- History allocation: exactly one per ring at construction (assert `capacity()` unchanged after 10⁴ pushes).

## 13. Security considerations

Reads system files only; no elevation. No hostname in output unless `--include-host`
(Phase 06). Mount names are sanitized before render like any untrusted string.

## 14. Validation commands

```console
cargo fmt --all -- --check && cargo check --locked --all-targets \
  && cargo clippy --locked --all-targets -- -D warnings \
  && cargo test --locked && cargo build --locked --release
cargo tree -e features -i sysinfo     # expect: system,disk,network only
./target/release/dockpulse monitor    # manual: values move, graphs fill, no >1% CPU idle
```

## 15. Acceptance criteria

- [x] All FR-H-01…FR-H-12 behaviours implemented (FR-H-02 may aggregate beyond 256 cores)
- [x] `—` shown for unsupported metrics; no fabricated zeros anywhere
- [x] History rings bounded at the existing 120-sample cap (no `--history-samples` flag exists in the CLI); gaps after suspend/long pauses render as blank sparkline cells
- [x] Collector never blocks the runtime thread; ≤ 1 refresh in flight
- [x] Demo still works offline (FakeHost)

## 16. Definition of done

Tasks checked; gaps documented per platform; `PROGRESS.md` records actual measured
availability and the refresh cost observed on the dev machine (with its specs).

## 17. Risks and mitigation

| Risk | Mitigation |
|------|-----------|
| sysinfo minor-version API break | pin `=0.40.x`, isolate in `metrics/`, one upgrade PR |
| Disk I/O unavailable on macOS | `—` + documented gap; no fallback guessing |
| Windows first refresh slow | `spawn_blocking` + lazy engine probe; measure later |
| Per-core display overflow | 256 cap + aggregate row; tested |

## 18. Estimated development effort

4 engineer-days.

## 19. Exit criteria

Real host metrics on Linux with honest gaps elsewhere; Phase 03 can add the
container collector using the identical pattern.

## 20. Next phase dependencies

Phase 03 reuses: `DropCounters`, the collector task shape, `Ring`, `Clock`, and the
stale-marking convention.
