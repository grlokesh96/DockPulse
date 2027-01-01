# DockPulse — Master Plan

> **Status update (Phase 10, v1.0.0 release candidate):** Phases 00–09 are
> implemented (see `PROGRESS.md` for per-phase verification and
> `docs/planning/RELEASE-AUDIT.md` for the release audit, including what
> remains unverified live). CI, dependency audit policy, SBOM and the
> approval-gated release workflow are implemented on
> `release/phase-10-v1.0.0`. The production v1.0.0 release has not been
> published. Tables below are the original plan and are retained as-is.

Entry point for every planning document in this repository. Read this page, then
follow the links.

Status: **planning complete** for Phases 01–10. Phase 00 is implemented and verified.
No Phase 01 code has been written.

---

## 1. What DockPulse is

A single-binary, offline-first terminal monitor for hosts and containers, written in
Rust, with three differentiators:

1. **Offline incident replay** — record a real incident, replay it anywhere with no
   Docker, no Podman, no network, no root; `demo` uses the same engine.
2. **Rule-based diagnostics with evidence** — ten documented rules that separate
   observed facts from suspected causes, never auto-remediate, and never call
   `exit 137` an OOM without engine proof.
3. **Automation-grade output** — `check` / `report` with exit codes 0/1/2 and stable
   JSON/CSV for CI.

## 2. Documentation map

| Area | Documents |
|------|-----------|
| **Architecture** | [System](docs/architecture/SYSTEM-ARCHITECTURE.md) · [Modules](docs/architecture/MODULE-DESIGN.md) · [Data flow](docs/architecture/DATA-FLOW.md) · [Memory](docs/architecture/MEMORY-MANAGEMENT.md) · [Concurrency](docs/architecture/CONCURRENCY-MODEL.md) · [Terminal UI](docs/architecture/TERMINAL-UI-DESIGN.md) · [Incident replay](docs/architecture/INCIDENT-REPLAY.md) · [Security](docs/architecture/SECURITY-ARCHITECTURE.md) |
| **Planning** | [Product requirements](docs/planning/PRODUCT-REQUIREMENTS.md) · [Technology evaluation](docs/planning/TECHNOLOGY-EVALUATION.md) · [Roadmap](docs/planning/IMPLEMENTATION-ROADMAP.md) · [Performance budget](docs/planning/PERFORMANCE-BUDGET.md) · [Testing strategy](docs/planning/TESTING-STRATEGY.md) · [Risk assessment](docs/planning/RISK-ASSESSMENT.md) · [Compatibility matrix](docs/planning/COMPATIBILITY-MATRIX.md) |
| **Decisions** | [ADR index](docs/adr/README.md) — 0001 (Phase 00, existing) + 0002…0013 |
| **Phases** | [00](docs/phases/PHASE-00-FOUNDATION.md) · [01](docs/phases/PHASE-01-DASHBOARD.md) · [02](docs/phases/PHASE-02-SYSTEM-METRICS.md) · [03](docs/phases/PHASE-03-DOCKER.md) · [04](docs/phases/PHASE-04-LOGS.md) · [05](docs/phases/PHASE-05-DIAGNOSTICS.md) · [06](docs/phases/PHASE-06-REPLAY.md) · [07](docs/phases/PHASE-07-AUTOMATION.md) · [08](docs/phases/PHASE-08-PODMAN.md) · [09](docs/phases/PHASE-09-PERFORMANCE.md) · [10](docs/phases/PHASE-10-RELEASE.md) |
| **Status** | [PROGRESS.md](PROGRESS.md) · [ROADMAP.md](ROADMAP.md) · [Agent rules](AGENTS.md) |

Plan-location note: the `writing-plans` skill defaults to
`docs/superpowers/plans/YYYY-MM-DD-<feature>.md`. Your requested documentation tree
is the explicit, binding preference, so the phase plans live in `docs/phases/` and
the roadmap in `docs/planning/`. No duplicate copy was created.

## 3. Recommended architecture in one paragraph

One process. One binary. `AppState` has exactly one owner — the main event-loop task
running a Tokio `current_thread` runtime — and is mutated only by a pure
`update(&mut AppState, AppEvent) -> Changed` reducer. Host sampling, container
statistics, log streams, and the recorder are separate bounded tasks that publish
immutable payloads over `mpsc` channels using `try_send`, so a slow renderer can
never stall collection and a slow daemon can never stall the UI. Rendering is a pure
function of `&UiState` through Ratatui's diffing buffer, throttled to 30 fps and
skipped entirely when nothing changed. Incidents are append-only JSON Lines with
relative timestamps and monotonic sequence numbers; replay feeds the *same* reducer
through a `ManualClock`, which makes it structurally impossible for replay to
construct a Docker client. `demo` is that same replay engine over an embedded
scripted scenario.

## 4. Final technology stack

| Layer | Choice | Version status |
|-------|--------|----------------|
| Language | Rust stable, edition 2024, MSRV 1.85 | verified in repo |
| TUI | Ratatui 0.29.0 (0.30 upgrade = Phase 01 spike) + Crossterm 0.28.1 | verified; upgrade unverified |
| Runtime | Tokio `current_thread`, features `rt, macros, sync, time, net, io-util` | planned |
| Docker | Bollard, features `http`+`pipe` only | planned (latest tag observed 0.22.0) |
| Podman | same adapter, different endpoint — no new crate | Phase 08 |
| Host metrics | sysinfo, features `system,disk,network` only | planned (latest 0.40.5) |
| CLI / config | Clap 4.5.23 · TOML | verified / planned |
| Serialization | serde + serde_json (no `Value` in hot paths) | planned |
| Errors | thiserror (subsystems) + anyhow (composition root) + existing `AppError` | planned / verified |
| Diagnostics | `tracing` (subscriber off in release unless enabled) | planned |
| Storage | JSON Lines `/1` + `VecDeque`/ring buffers; **no database** | planned |
| Tests | `cargo test`, `TestBackend` snapshots; insta not adopted initially | planned |
| Benchmarks | Criterion + hyperfine + cargo-bloat | Phase 09 |
| CI/CD | GitHub Actions (`--locked` everywhere), audit + deny + SBOM | Phase 10 |

Refused by design: chrono/time/jiff, regex, dirs, bytesize, human-panic, parking_lot,
crossbeam, rayon, reqwest, tokio `full`, TLS/SSH Docker transports, `panic = "abort"`.

## 5. Architecture diagrams

High-level layering, runtime topology, event lifecycle, container connection
lifecycle, and graceful shutdown are Mermaid diagrams in
[SYSTEM-ARCHITECTURE](docs/architecture/SYSTEM-ARCHITECTURE.md#2-layered-view);
metrics/log/incident data flows in [DATA-FLOW](docs/architecture/DATA-FLOW.md);
the render loop in [TERMINAL-UI-DESIGN](docs/architecture/TERMINAL-UI-DESIGN.md#4-rendering-lifecycle);
replay and reconnection state machines in
[INCIDENT-REPLAY](docs/architecture/INCIDENT-REPLAY.md#42-playback-state-machine)
and [CONCURRENCY-MODEL](docs/architecture/CONCURRENCY-MODEL.md#7-error-recovery-and-reconnection).

## 6. Repository structure (target)

```text
DockPulse/
├── Cargo.toml, Cargo.lock, LICENSE, README.md
├── MASTER-PLAN.md, ROADMAP.md, PROGRESS.md, AGENTS.md, CHANGELOG.md
├── src/
│   ├── main.rs                 # thin: argv → Command → exit code
│   ├── lib.rs                  # module tree + run() orchestration
│   ├── cli/                    # parse, validate, exit codes
│   ├── config/                 # discovery, toml, env, precedence
│   ├── clock.rs                # Clock / RealClock / ManualClock
│   ├── app/                    # state, event, update, shutdown, loop
│   ├── terminal/               # guard, session, pane-less lifecycle
│   ├── metrics/                # host sampling, derive, history, disks, networks
│   ├── engine/                 # trait, docker, podman, discovery, stats, health, mock
│   ├── collect/                # scheduler, inventory, stats sweep, events
│   ├── logs/                   # store, sanitize, stream, filter
│   ├── diag/                   # rules, tracker, finding, thresholds
│   ├── record/                 # schema, writer, limits
│   ├── replay/                 # reader, index, player
│   ├── report/                 # summary, json, csv, text
│   ├── check/                  # headless policy evaluation
│   ├── actions/                # guarded lifecycle ops (Phase 08)
│   ├── demo/                   # scripted scenario
│   ├── ui/                     # layout, theme, keys, panels, overlays, widgets
│   ├── error.rs                # AppError + exit mapping
│   └── util/                   # time, bytes, text
├── tests/                      # integration + fixtures (docker/, podman/, recordings/, diag/)
├── benches/                    # criterion benches + baselines
├── scripts/                    # bench.sh, soak.sh, size.sh
├── docs/
│   ├── architecture/ (8 docs) · adr/ (0001…0013 + index)
│   ├── planning/ (7 docs) · phases/ (11 docs) · skills/ (project skill)
└── .github/workflows/          # ci, audit, bench, release
```

Every directory's purpose, dependency direction, and target phase is specified in
[SYSTEM-ARCHITECTURE §4](docs/architecture/SYSTEM-ARCHITECTURE.md#4-module-inventory)
and each phase doc's "Files to create" table. No further nesting is planned: files
map to one responsibility, they are not organised by technical layer.

## 7. Performance targets

| Metric | Target | Evidence today |
|--------|--------|----------------|
| Binary | < 10 MiB | **1.15 MiB measured** at Phase 00 |
| Idle RSS | < 15 MiB (internal 12) | budget arithmetic only |
| Idle CPU | < 1 % of a core | not measured |
| Startup | < 200 ms (250 on Windows) | not measured |
| Input latency p95 | < 100 ms | not measured |
| 100 containers | achieved interval ≤ 3 s, shown in UI | not measured |
| History / logs | 60 samples · 500 lines / 512 KiB | caps are design constants |

See [PERFORMANCE-BUDGET](docs/planning/PERFORMANCE-BUDGET.md) for workload
definitions, measurement methodology, and the benchmark plan. **No competitor
benchmark is claimed anywhere.**

## 8. Security model

Trust boundary: the engine socket, container metadata, log bytes, and recording files
are untrusted. Read-only API usage by default; delete/prune/exec/kill never exist;
`--allow-actions` adds three confirmed, re-validated operations; logs are sanitised of
CSI/OSC/DCS/APC/C0 at ingest and at render; recordings exclude logs, env, cmdline,
hostname and digests by default and are created `0600`; the reader validates schema
and caps before allocating; supply chain covered by `--locked`, audit, deny, SBOM,
checksums, and optional signing. Details:
[SECURITY-ARCHITECTURE](docs/architecture/SECURITY-ARCHITECTURE.md).

## 9. Phase roadmap (summary)

`00` done → `01` dashboard+demo (4d) → `02` host metrics (4d) → `03` Docker (7d) →
`04` logs+config (6d) → `05` diagnostics (5d) → **MVP v0.1.0** → `06` replay (8d) →
`07` automation (4d) → `08` Podman+actions (5d) → `09` performance (5d) →
`10` release v1.0.0 (4d). Total ≈ **54 engineer-days** `[estimate]`, +30 % contingency.

## 10. MVP scope

Phases 01–06: adaptive dashboard, real host metrics, read-only Docker monitoring,
bounded/sanitised logs, ten diagnostic rules, and record/replay with a deterministic
demo. Everything else (automation output, Podman, actions, optimisation, release) is
v1.0.0. Explicitly out of scope forever: multi-host, Kubernetes, web UI, image/volume
management, auto-remediation.

## 11. Major risks (top five)

1. Stats cost at 100+ containers (no bulk endpoint) → bounded sweep + visible cadence.
2. Windows terminal correctness unverified → static seam, CI build, manual checklist.
3. Dependency/version churn (Ratatui 0.30, sysinfo minors, MSRV) → pinning + spike task.
4. Recording size/overhead → `stats_every`, size caps, A/B measurement.
5. Scope creep into a management tool → PRD "Never" list + ADR-0012.

Full register with kill criteria: [RISK-ASSESSMENT](docs/planning/RISK-ASSESSMENT.md).

## 12. Final architecture review (answers)

| # | Question | Answer | Caveat |
|---|----------|--------|--------|
| 1 | Lightweight enough? | Yes: one binary, one runtime thread, ≤ 15 tasks regardless of container count | Unproven at 500 containers beyond a mock |
| 2 | Dependencies removable? | Yes — the refused list (§4) removes ~14 candidates; `futures-util`/`tokio-util` are conditional | Requires the Phase 09 audit |
| 3 | Works without Docker? | Yes: host-only monitor, and demo/replay/report need no engine at all | — |
| 4 | Memory bounded? | Yes, structurally (caps + rings + `try_send`), with counters instead of silent loss | Validated only by Phase 09 soak |
| 5 | Responsive during slow I/O? | Yes: no awaits in `update()`, no I/O in render, biased select for input | Must be measured |
| 6 | 100+ containers? | Yes for monitoring, with honest cadence degradation shown in the header | 1 s/container is not promised |
| 7 | Recovers from daemon failure? | Yes: health state machine, exponential backoff with cap, epoch invalidation, stale-marked rows | — |
| 8 | Replay fully offline? | Yes, by construction (no engine code in the path), plus an env-scrubbed test | — |
| 9 | Security boundaries clear? | Yes: four trust boundaries, read-only default, sanitised output sink, `0600` artefacts | Residual: bidi spoofing, best-effort redaction |
| 10 | Maintainable by a small team? | Yes: 20 modules with contracts, pure reducers, one file per responsibility, docs-first | Bus factor 1 today |
| 11 | Any features unnecessarily complex? | Yes — flagged and deferred: pinned multi-container logs, mouse polish, compressed recordings, `stdin` replay | Each is optional |
| 12 | Targets realistic? | Mostly yes; startup on Windows and 100-container cadence are the two honest risks | Re-budgeted proposals in PERFORMANCE-BUDGET §1 |
| 13 | Defer past MVP? | Automation output, Podman, actions, mouse, multi-log, packaging, musl builds | See ROADMAP |
| 14 | Five largest risks? | §11 | — |
| 15 | What first? | Phase 01 Task 1 (version spike) → sanitizer + reducer + schema early, because they are the expensive-to-change decisions | — |

Weaknesses found during this review and how the plan was revised:

- **Stats fan-out was unbounded in an early draft** → replaced with a semaphore +
  deadline + visible cadence, and "100+ containers" was re-worded from a guarantee to
  a measured degradation.
- **A separate render thread was considered and removed** — it bought nothing and
  added a channel and a state copy risk.
- **`record` was initially planned to start inside `monitor`** → deferred (PRD PQ-1),
  because it complicates shutdown and recording ownership.
- **The JSON envelope draft used `#[serde(flatten)]` on the tagged enum** → flagged as
  a trap (it breaks `deny_unknown_fields` and costs performance); the plan requires the
  tag on the body and a test.
- **Diagnostics originally keyed by container *name*** → changed to `id12`, because
  names are reused after recreation and would merge two generations of a container.

## 13. Phase 00 readiness checklist (for Phase 01)

- [x] Phase 00 delivered, merged, and recorded in `PROGRESS.md`
- [x] All five gates pass with `--locked` on Linux x86_64
- [x] Terminal restoration verified for normal exit, error, `Ctrl+C`, SIGINT, panic
- [x] Non-interactive guard returns exit 2 with guidance
- [x] Release profile pinned: `panic = "unwind"`, `strip = true`
- [x] Binary size measured: 1 202 760 bytes
- [x] Planning documents complete (this tree)
- [ ] Registry access verified (`cargo add --dry-run tokio`) — **blocked in the
      planning sandbox; verify before Task 1**
- [ ] Ratatui/Crossterm upgrade decision recorded (Phase 01 Task 1 output)
- [ ] Windows 11 and macOS builds attempted (may slip to Phase 10, but must be
      labelled `planned`, never implied)
- [ ] Branch strategy confirmed with the maintainer for Phase 01 work

## 14. Outstanding decisions

| ID | Decision needed | Default if nobody decides | Decide by |
|----|-----------------|---------------------------|-----------|
| O-1 | Runtime flavour at scale | `current_thread` | Phase 09 |
| O-2 | Ratatui 0.30 vs 0.29 | stay 0.29.0 | Phase 01 |
| O-3 | Persistent log streams beyond focus | focus + ≤ 4 pinned | Phase 04 |
| O-4 | Time crate vs hand-rolled epoch formatting | hand-rolled | Phase 06 |
| O-5 | Insta snapshots | no | Phase 09 review |
| PQ-1 | Record from inside `monitor`? | no (CLI only) | Phase 06 |
| PQ-2 | Default `stats_every` at 100+ containers | 1, then measured | Phase 06 |
| PQ-3 | `check --from <recording>` | yes | Phase 07 |
| PQ-4 | Demo default speed | 4× | Phase 01 |

## 15. How to use this plan

1. Read the phase document end to end before touching code.
2. Work task by task; each task ends with a runnable tree and a commit.
3. Keep the five gates green: `fmt --check`, `check --locked --all-targets`,
   `clippy --locked --all-targets -D warnings`, `test --locked`,
   `build --locked --release`.
4. Update `PROGRESS.md` at the end of the phase — including what is *still unverified*.
5. Do not start Phase 01 (or any implementation) without explicit instruction.
