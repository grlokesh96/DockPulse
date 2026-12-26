# DockPulse — Implementation Roadmap

Eleven phases. Each ends with a runnable application, the five mandatory gates
passing, and a documented exit criterion. Phase 00 is **done** `[verified]`.

Effort is in **engineer-days for one experienced Rust engineer**, including tests
and documentation but excluding review latency. These are `[estimates]` with no
historical baseline in this repository — re-estimate at every phase exit.

---

## 1. Phase table

| Phase | Scope | Effort | Cumulative | Leaves the app… |
|-------|-------|--------|-----------|-----------------|
| [00](../phases/PHASE-00-FOUNDATION.md) | Foundation: CLI, terminal lifecycle, demo shell | **2** (done) | 2 | …running, quitting cleanly, with a static screen |
| [01](../phases/PHASE-01-DASHBOARD.md) | Interactive dashboard + replay-driven demo | 4 | 6 | …with adaptive layout, keymap, sparklines, scripted demo |
| [02](../phases/PHASE-02-SYSTEM-METRICS.md) | Host resource monitoring | 4 | 10 | …showing real CPU/mem/disk/net with history |
| [03](../phases/PHASE-03-DOCKER.md) | Docker Engine integration (read-only) | 7 | 17 | …listing and graphing real containers |
| [04](../phases/PHASE-04-LOGS.md) | Logs, navigation, filtering, configuration | 6 | 23 | …with streamed logs and a config file |
| [05](../phases/PHASE-05-DIAGNOSTICS.md) | Intelligent rule-based diagnostics | 5 | 28 | …explaining suspicious behaviour with evidence |
| [06](../phases/PHASE-06-REPLAY.md) | Incident recording + offline replay | 8 | 36 | …able to record and replay an incident offline |
| [07](../phases/PHASE-07-AUTOMATION.md) | CLI automation: `check`, `report`, CI exit codes | 4 | 40 | …usable in CI with machine-readable output |
| [08](../phases/PHASE-08-PODMAN.md) | Podman + guarded actions (`--allow-actions`) | 5 | 45 | …working with Podman and opt-in lifecycle ops |
| [09](../phases/PHASE-09-PERFORMANCE.md) | Performance engineering + optimisation | 5 | 50 | …with measured, documented budgets |
| [10](../phases/PHASE-10-RELEASE.md) | CI/CD, docs, SBOM, cross-platform release | 4 | 54 | …released as v1.0.0 |

Contingency: +30 % (≈ 70 days) for review, CI debugging, and platform surprises.
A less experienced Rust engineer should plan 1.8–2.2× these numbers `[estimate]`.

## 2. Dependency graph

```mermaid
graph LR
  P00 --> P01 --> P02 --> P03
  P01 --> P06
  P03 --> P04 --> P05 --> P06
  P06 --> P07
  P03 --> P08
  P07 --> P09 --> P10
  P05 --> P09
  P02 --> P09
```

Hard prerequisites (not just ordering):

| Phase | Needs |
|-------|-------|
| 01 | nothing beyond Phase 00 |
| 02 | Phase 01 layout + `Clock` seam |
| 03 | Phase 02 (`HostSample` type, `spawn_blocking` pattern) |
| 04 | Phase 03 (log stream), Phase 01 (panels) |
| 05 | Phase 02 + 03 (metric windows), Phase 04 (log context) |
| 06 | Phase 05 (findings to record), Phase 01 (replay UI shell) |
| 07 | Phase 06 (reader) |
| 08 | Phase 03 (adapter trait), Phase 07 (audit gates) |
| 09 | Phases 02–07 (something to measure) |
| 10 | everything |

Note Phase 06 depends on 05 for findings, but the **demo scenario** in Phase 01
uses the replay path early — this is deliberate: the flagship mechanism is proven
before the engine exists, and it doubles as the UI's test fixture.

## 3. Milestones

| Milestone | Phases | Meaning |
|-----------|--------|---------|
| M1 — Shell | 00 ✅, 01 | A polished TUI with fake data; `demo` shows the product vision |
| M2 — Live host | 02 | Real system monitoring replaces the fake host data |
| M3 — Live containers | 03, 04 | The "one screen instead of two tools" promise is real |
| M4 — MVP | 05, 06 | Diagnostics + record/replay = the differentiator is shippable (v0.1.0) |
| M5 — Automation | 07 | CI usage and shareable report files |
| M6 — Breadth | 08 | Podman + guarded actions |
| M7 — v1.0.0 | 09, 10 | Measured budgets, released artefacts |

## 4. What "done" means for every phase

1. The five gates pass: `fmt --check`, `check --locked --all-targets`,
   `clippy --locked --all-targets -D warnings`, `test --locked`,
   `build --locked --release`.
2. The application runs and quits cleanly on Linux; terminal restoration tests
   still pass.
3. New behaviour has named tests (unit or snapshot) and new caps have assertions.
4. `PROGRESS.md` updated with what was built, what was measured (never invented),
   and what is still unverified.
5. The phase document's checkbox list is complete, and its exit criteria are met.

## 5. Scope guardrails

| Allowed to grow | Not allowed to grow |
|-----------------|---------------------|
| Collector coverage within the documented metric list | New engine APIs not in `Engine` trait |
| Rules within the documented 10 | Plugins, scripting, dynamic rules |
| UI polish (themes, ASCII, layouts) | New panels for image/volume/network management |
| Docs, ADRs, tests | A second binary, a daemon, a web UI, TLS |

## 6. Post-1.0 backlog (explicitly deferred)

Compressed recordings (`.zst`), incident diffing, multi-file sessions,
`--from/--to` export, pinned multi-container logs beyond 4, mouse polish,
`.deb`/`.rpm`/Homebrew/Scoop manifests, musl static builds, Prometheus export
(rejected for 1.0), Kubernetes (never), rootless Podman block-I/O workarounds,
Windows performance sign-off.

## 7. Readiness for Phase 00 completion → Phase 01 start

Phase 00 is complete; Phase 01 can start when:

- [x] `monitor`/`demo` exist, quit keys work, terminal cleanup is verified
- [x] Non-interactive guard returns exit 2 with guidance
- [x] Release build passes with `panic = "unwind"` and `strip = true`
- [x] Binary size measured (1.15 MiB)
- [ ] **Registry access confirmed** (`cargo add --dry-run tokio`) — blocked in the
      planning sandbox; must be checked before Phase 01 Task 1
- [ ] Windows/macOS build of Phase 00 attempted (deferred to Phase 10 with
      documented status)
