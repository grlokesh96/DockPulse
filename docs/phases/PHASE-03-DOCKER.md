# Phase 03 — Docker Engine Integration Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** read-only Docker monitoring: inventory, per-container stats with correct
units, lifecycle events, a connection state machine with backoff, and 100+
containers without stalling the UI.

**Architecture:** an `Engine` trait with a Bollard-backed implementation; a
scheduler that sweeps stats with a `Semaphore(8)` and a deadline; pure
`engine::stats` math; an epoch that invalidates baselines on reconnect; domain
types only across the boundary.

**Tech Stack:** + `bollard` (`http`+`pipe`), `serde`/`serde_json` (DTO fixtures),
`thiserror`, `tracing`, `futures-util` (only if used twice).

**Spec:** [ADR-0006](../adr/0006-docker-podman-integration.md) ·
[MODULE-DESIGN M07/M09/M10](../architecture/MODULE-DESIGN.md) ·
[DATA-FLOW §1](../architecture/DATA-FLOW.md#1-metrics-collection-data-flow) ·
[PRODUCT-REQUIREMENTS §4.2](../planning/PRODUCT-REQUIREMENTS.md#42-container-monitoring-fr-c)

## Global Constraints

- GET-only API calls: `_ping`, `/version`, `/containers/json`, `/{id}/stats`,
  `/{id}/json`, `/{id}/logs`, `/events`.
- `bollard` features exactly `http`,`pipe`; `ssl`, `ssh`, `websocket`, `buildkit*` off.
- Max 8 concurrent stats requests; 5 s per-request timeout; sweep deadline 80 % of interval.
- `epoch` increments on every reconnect; stale-epoch payloads are dropped by the reducer.
- Domain types at the boundary: no Bollard type appears outside `engine/docker.rs`.
- All five gates `--locked`; `cargo audit` and `cargo deny` added as gates.

## Review Focus

1. **CPU % off by a factor of core count** — formula must include `online_cpus`;
   pinned by `cpu_pct_uses_online_cpus` with a 4-core fixture.
2. **Memory % nonsense for unlimited containers** — `limit == 0` or ≥ host memory
   ⇒ `None`, rendered `∞`; pinned by `unlimited_memory_has_no_percentage`.
3. **Absurd rates after a container restart** — counter reset detection + epoch
   invalidation; pinned by `restart_resets_baseline_without_spike`.
4. **UI stalls when the daemon hangs** — timeouts, sweep deadline, no unbounded
   fan-out; pinned by `sweep_deadline_abandons_slow_requests` and
   `max_in_flight_never_exceeds_limit`.
5. **Zombie data after a daemon restart** — rows must be marked stale, not deleted,
   and baselines rebased; pinned by `reconnect_bumps_epoch_once` and
   `rows_are_stale_marked_not_dropped`.

---

## 1. Objective

Live container visibility: table populated from the daemon, per-container stats at
a sustainable cadence, lifecycle events, and honest degradation.

## 2. Business and technical value

This is the phase where DockPulse becomes useful for the DevOps/SRE personas. It
also produces the numbers (sweep cost, achieved cadence) that Phase 09 validates,
and the `Engine` trait Phase 08 reuses for Podman.

## 3. Prerequisites

Phases 01–02. A local Docker daemon for manual verification only (CI uses fixtures).

## 4. Required skills

Docker Engine API, cgroups v1/v2 stats semantics, Tokio concurrency primitives,
backoff/reconnect design, fixture-based API testing.

## 5. Dependencies

`bollard` (default-features off, `http`+`pipe`), `serde`, `serde_json`, `thiserror`,
`tracing`, optionally `futures-util`. Dev: JSON fixtures captured from a real
daemon (committed, < 50 KiB).

## 6. Files to create

```text
src/engine/mod.rs              # Engine trait, domain types, EngineError
src/engine/endpoint.rs         # socket/pipe discovery + validation
src/engine/docker.rs           # DockerEngine (bollard) — the only bollard user
src/engine/stats.rs            # pure derivation (CPU%, mem%, rates, resets)
src/engine/health.rs           # probe/backoff/epoch state machine
src/engine/dto.rs              # fixture-deserializable raw payloads
src/engine/mock.rs             # MockEngine (scripted latency/faults/N containers)
src/collect/mod.rs             # scheduler: sweeps, semaphore, deadlines
src/collect/inventory.rs       # list/reconcile + events reconciliation
src/collect/stats.rs           # per-container stats sweep
src/collect/events.rs          # /events stream task
src/ui/details.rs              # container details panel (bounded key set)
tests/engine_fixtures.rs       # DTO -> domain mapping over fixtures
tests/scheduler.rs             # concurrency limits, overrun, backoff (paused time)
tests/fixtures/docker/*.json
```

## 7. Files to modify

| File | Change |
|------|--------|
| `Cargo.toml` | bollard + serde + thiserror + tracing; dev serde_json |
| `src/app/event.rs` | `ContainerStats`, `Inventory`, `Lifecycle`, `EngineHealth` variants |
| `src/app/state.rs` | `ContainerTable` filled from engine; `EngineHealth`; stale flags |
| `src/app/mod.rs` | spawn collector tasks in a `JoinSet`; dispatch `Effect`s |
| `src/app/shutdown.rs` | drain `JoinSet` with 3 s deadline |
| `src/cli.rs` | `--host`, `--read-only` (default, accepted explicitly), `--refresh` |
| `src/ui/header.rs`, `ui/table.rs`, `ui/details.rs` | engine status, stale markers, detail rows |
| `src/error.rs` | `EngineError` mapping + remediation text |

## 8. Tasks

### Task 1: Domain types, `Engine` trait, `EngineError`

**Files:** Create `src/engine/mod.rs`.
**Interfaces:**
```rust
pub trait Engine: Send + Sync {
  fn ping(&self) -> impl Future<Output = Result<EngineInfo, EngineError>> + Send;
  fn list(&self) -> impl Future<Output = Result<Vec<ContainerInfo>, EngineError>> + Send;
  fn inspect(&self, id: &ContainerId) -> impl Future<Output = Result<ContainerDetail, EngineError>> + Send;
  fn stats_once(&self, id: &ContainerId) -> impl Future<Output = Result<ContainerStatsRaw, EngineError>> + Send;
  // logs/events in Phase 04 with Stream returns
}
pub enum EngineError { Unavailable(String), Forbidden(String), NotFound, Timeout, Api{status:u16, message:String}, Incompatible(String) }
```
- [ ] Step 1: Tests `engine_error_forbidden_carries_remediation`, `container_id_new_rejects_non_hex`, `domain_types_do_not_import_bollard` (compile-time: `engine::mod` has no bollard in its public signature — asserted by a doc comment + review; add `#[deny(unreachable_pub)]`).
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement types + `ContainerId::new(&str) -> Result<Self, EngineError>` (`^[0-9a-f]{4,64}$`).
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 2: Pure stats derivation

**Files:** Create `src/engine/stats.rs`.
**Interfaces:** `pub fn derive(raw: &ContainerStatsRaw, prev: Option<&PrevSample>) -> ContainerMetrics`; `pub struct PrevSample { cpu_total: u64, system_total: u64, net_rx: u64, net_tx: u64, blk_r: u64, blk_w: u64, at: TickMs }`.

- [ ] Step 1: Tests (the core of the product — write them first, comprehensively):
  `first_sample_yields_no_cpu`, `cpu_pct_uses_online_cpus`, `zero_system_delta_yields_none`,
  `unlimited_memory_has_no_percentage`, `limit_above_host_mem_is_unlimited`,
  `cgroup_v1_subtracts_cache`, `cgroup_v2_subtracts_inactive_file`,
  `counter_reset_flags_and_zeroes_rates`, `restart_resets_baseline_without_spike`,
  `long_gap_suppresses_rates`, `rates_are_bytes_per_second`.
- [ ] Step 2: Run — expect 11 failures.
- [ ] Step 3: Implement the documented formulas
      ([DATA-FLOW §Unit and derivation contract](../architecture/DATA-FLOW.md#unit-and-derivation-contract)).
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 3: DTO fixtures and mapping

**Files:** Create `src/engine/dto.rs`, `tests/engine_fixtures.rs`, `tests/fixtures/docker/*.json`.
- [ ] Step 1: Tests `maps_running_container`, `maps_exited_with_exit_code`, `maps_health_status`, `maps_ports_and_compose_labels`, `maps_unlimited_memory`, `maps_cgroup_v1_stats`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Hand-write fixtures from the documented API shapes (no secrets, no real hostnames); implement `From<Dto> for Domain`.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 4: `DockerEngine` over Bollard

**Files:** Create `src/engine/docker.rs`, `src/engine/endpoint.rs`.
**Interfaces:** `DockerEngine::connect(ep: Endpoint) -> Result<Self, EngineError>`; `Endpoint::from_env_or_flag(Option<&str>) -> Result<Endpoint, EngineError>`; `Endpoint::{Unix(PathBuf), NamedPipe(PathBuf), Tcp(String)}`.

- [ ] Step 1: Tests `endpoint_prefers_flag_over_env`, `endpoint_rejects_relative_unix_path`, `endpoint_warns_for_tcp` (returns a warning string), `version_negotiation_error_is_incompatible`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement with `bollard::Docker::connect_with_unix`/`connect_with_named_pipe`/`connect_with_http`; wrap every call in `tokio::time::timeout`; map errors.
- [ ] Step 4: Run — expect pass; add one `#[ignore]`d live test (`cargo test -- --ignored` with a daemon).
- [ ] Step 5: Commit.

### Task 5: MockEngine

**Files:** Create `src/engine/mock.rs`.
**Interfaces:** `MockEngine::new(containers: usize)`; builders `.with_latency(Duration)`, `.failing_after(N)`, `.disconnect_at(N)`, `.counter_reset_at(N)`; exposes call counters.

- [ ] Step 1: Tests `mock_reports_configured_container_count`, `mock_latency_is_observable_with_paused_time`, `mock_disconnect_triggers_backoff_state`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement with deterministic pseudo-random data (LCG with a fixed seed — no rand crate).
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 6: Health state machine + backoff

**Files:** Create `src/engine/health.rs`.
**Interfaces:** `pub struct Health { state: State, epoch: u32, backoff: Jitter }`; `pub fn on_success(&mut self) -> Option<u32 /*new epoch*/>`; `pub fn on_failure(&mut self, kind: EngineError) -> Duration /*sleep*/`.

- [ ] Step 1: Tests `three_failures_enter_backoff`, `backoff_doubles_to_30s_cap`, `jitter_is_deterministic_with_seed`, `reconnect_bumps_epoch_once`, `forbidden_retries_slowly_30s`, `not_found_does_not_affect_health`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement per [SYSTEM-ARCHITECTURE §6](../architecture/SYSTEM-ARCHITECTURE.md#6-container-connection-lifecycle).
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 7: Scheduler (inventory + stats sweep)

**Files:** Create `src/collect/mod.rs`, `src/collect/inventory.rs`, `src/collect/stats.rs`.
**Interfaces:** `pub struct Scheduler { semaphore: Semaphore, in_flight: HashSet<ContainerId>, prev: HashMap<ContainerId, PrevSample> }`; `pub async fn sweep(&mut self, engine: &Arc<dyn Engine>, ids: &[ContainerId], deadline: Duration) -> SweepResult`.

- [ ] Step 1: Tests `max_in_flight_never_exceeds_limit`, `no_duplicate_in_flight_per_container`, `sweep_deadline_abandons_slow_requests`, `sweep_overrun_counts_dropped`, `inventory_change_removes_and_adds_rows`, `prev_map_evicts_missing_containers`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement with `JoinSet` + `Semaphore` + `timeout_at`; `effective_interval` from container count.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 8: Lifecycle events stream

**Files:** Create `src/collect/events.rs`.
- [ ] Step 1: Tests `die_event_carries_exit_code`, `oom_flag_is_propagated_verbatim` (never inferred), `stream_end_triggers_resync_inventory`, `events_are_epoch_tagged`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement `/events` with `filters=type=container`, `since`, reconnect on end.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 9: Wire into the app + UI

**Files:** Modify `src/app/mod.rs`, `src/app/state.rs`, `src/app/update.rs`, `src/ui/{header,table,details}.rs`, `src/app/shutdown.rs`.
- [ ] Step 1: Tests `rows_are_stale_marked_not_dropped` (reducer), `reconnect_bumps_epoch_once` (end-to-end with MockEngine), `stats_from_old_epoch_are_ignored`, `header_shows_engine_state_and_cadence`, `details_panel_shows_bounded_keys`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement task spawning in a `JoinSet` owned by `App`, effect dispatch, and the details panel.
- [ ] Step 4: Run — expect pass; snapshot the table with 12 containers, one stale, one unhealthy.
- [ ] Step 5: Commit.

### Task 10: Gates, audit, size note, manual verification

**Files:** Modify `PROGRESS.md`, `.github/` (workflow deferred to Phase 10 — run locally).
- [ ] Step 1: Add `cargo audit` and `cargo deny check` locally; fix or document findings.
- [ ] Step 2: `cargo bloat --crates --release` and record bollard/hyper cost in `PROGRESS.md`.
- [ ] Step 3: Manual run against a real daemon: 3 containers, one restart, one stop/start; verify cadence, no spikes, stale marking.
- [ ] Step 4: Update compatibility matrix rows actually exercised.
- [ ] Step 5: Commit.

## 9. Architecture decisions

- Trait-based engine with a mock from day one: without it, CI cannot test
  concurrency limits, and Phase 08 would need a refactor.
- Polled one-shot stats with a bounded sweep instead of N persistent streams:
  fewer sockets, simpler cancellation; revisit only on measurement (open decision O-3).
- Epoch-based invalidation rather than clearing state: the user keeps context while
  data is honestly marked stale.
- `bollard` confined to one file so a future engine or a Bollard major upgrade is a
  one-file change.

## 10. Data structures and interfaces

`ContainerInfo { id, name, image, state, health, ports, compose_project, started_at_unix_ms, mem_limit, restart_count }`,
`ContainerStatsRaw` (counters + `read_at`), `ContainerMetrics { cpu_pct, mem_used, mem_pct, net_rx_bps, net_tx_bps, blk_read_bps, blk_write_bps, reset }`,
`EngineHealth { state: Disabled|Probing|Connected|Degraded|Unavailable|Incompatible, epoch, last_success }`.

## 11. Testing requirements

≥ 11 stats tests, ≥ 6 fixture tests, ≥ 6 scheduler tests, ≥ 6 health tests, 4 event
tests, 5 reducer/UI tests. No test requires a daemon; one `#[ignore]`d live test.

## 12. Performance requirements

- Sweep at 100 containers: achieved interval ≤ 3 s; measured and recorded (hardware
  named) in `PROGRESS.md`.
- Sweep CPU: target < 5 % of a core at 100 containers `[target]`.
- UI: `tick_lag` p99 ≤ 200 ms during a sweep (asserted by the scheduler test with
  paused time and by a manual measurement).

## 13. Security considerations

Read-only API usage; no TLS/SSH features; socket path validated; `Forbidden` maps to
remediation text that never suggests `sudo`; container names/labels go through the
sanitizer before render (corpus arrives in Phase 04, the call site is added now).

## 14. Validation commands

```console
cargo fmt --all -- --check && cargo check --locked --all-targets \
  && cargo clippy --locked --all-targets -- -D warnings \
  && cargo test --locked && cargo build --locked --release
cargo audit --deny warnings && cargo deny check
cargo tree -e features -i bollard      # expect: http, pipe only
./target/release/dockpulse monitor     # manual against a real daemon
```

## 15. Acceptance criteria

- [ ] Containers listed with id/name/image/state/health/ports/compose
- [ ] CPU %, memory used/limit/%, net and block rates correct against `docker stats` (manual spot check)
- [ ] Unlimited memory renders `∞`; missing stats render `—`
- [ ] Restart produces no rate spike; baseline resets
- [ ] Daemon stop → degraded with backoff; restart → epoch bump, rows recover
- [ ] 100 containers via MockEngine: bounded in-flight, achieved cadence shown
- [ ] `cargo audit`/`cargo deny` clean or documented

## 16. Definition of done

Tasks checked; fixtures committed; manual verification recorded; binary size
recorded; no Bollard type outside `engine/docker.rs` (grep check in review).

## 17. Risks and mitigation

| Risk | Mitigation |
|------|-----------|
| Stats cost at 100+ containers (R1) | bounded sweep, deadline, visible cadence, `stats_every`, measured in Phase 09 |
| cgroup v1/v2 differences | explicit per-version rules + fixtures + spot check vs `docker stats` |
| Bollard API churn | pinned version, single adapter file, `#[ignore]`d live test |
| Docker Desktop socket path variance | `DOCKER_HOST` first, then documented candidates, clear error text |
| Timeout storms causing retry amplification | single sweep, semaphore, deadline, no retry inside a sweep |

## 18. Estimated development effort

7 engineer-days (types/trait 0.5, stats math 1.5, DTOs/fixtures 1, Docker adapter 1.5, scheduler 1.5, events/health 1).

## 19. Exit criteria

Read-only Docker monitoring works end to end with honest degradation; Phase 04 can
stream logs through the same engine trait.

## 20. Next phase dependencies

Phase 04 needs: `Engine::logs`, `EngineError`, `ContainerId`, the scheduler's
per-sweep token pattern, and the sanitizer call site.
