# DockPulse — Complete Phase-by-Phase Implementation Prompt Guide

**Repository:** https://github.com/grlokesh96/DockPulse  
**Language:** Rust 2024  
**Application:** Lightweight Docker and host resource monitoring TUI  
**Current status:** Phase 00 completed; Phases 01–10 planned.

## Global instructions — Apply to every phase

You are working in the existing DockPulse repository.

Before changing code:

1. Read `AGENTS.md`.
2. Read `MASTER-PLAN.md`.
3. Read `PROGRESS.md`.
4. Read the complete corresponding `docs/phases/PHASE-XX-*.md` document.
5. Read the architecture and ADR documents relevant to the phase.
6. Inspect the current source code and Git status.
7. Identify completed functionality, missing functionality and dependencies.

The existing phase specification is authoritative. Do not replace its architecture or invent alternative features.

### Implementation rules

- Preserve Rust 2024 and the existing MSRV.
- Preserve the single-binary, single-library architecture.
- Follow the existing module boundaries and dependency direction.
- Use TDD: write a focused failing test, verify the failure, implement, and verify again.
- Preserve all established architecture invariants.
- Do not add unnecessary dependencies.
- Evaluate every proposed dependency using the existing technology evaluation process.
- Never use unsafe Rust.
- Never silently discard errors or data.
- Never claim a test, benchmark or platform verification was completed unless it actually ran.

### Git workflow

For each phase:

1. Start from the latest `main`.
2. Check that the working tree is clean.
3. Create a dedicated feature branch.
4. Implement only the current phase.
5. Run the required focused tests and repository gates.
6. Update the corresponding phase document and `PROGRESS.md`.
7. Commit only the changes belonging to this phase.
8. Push the feature branch.
9. Create a pull request against `main`.
10. Do not merge the PR.

Do not overwrite, reset, discard or include unrelated user changes.

### Required verification gates

Run the repository-required commands:

```bash
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
```

From Phase 03 onward, also run:

```bash
cargo audit --deny warnings
cargo deny check
```

If a required command cannot run because of unavailable tooling, network access or environment limitations, report the exact blocker. Never claim it passed.

### Standard completion report

At the end of each phase, report:

- Phase and implementation summary.
- Files created, modified and removed.
- Features completed.
- Tests and commands executed.
- Verification results.
- Dependencies added or updated, with justification.
- Security considerations.
- Performance implications.
- Documentation updated.
- Known limitations and unverified behavior.
- Git branch and commit hash.
- Pull request URL.
- Remaining work for the next phase.

---

# Phase 01 — Interactive Dashboard and Demo

**Branch:** `feat/phase-01-dashboard-demo`

Read the Phase 01 specification and implement the complete interactive terminal dashboard.

Requirements:

- Inspect and improve the current terminal interface.
- Implement the planned dashboard layout and panels.
- Implement navigation, keyboard handling and panel transitions.
- Display realistic resource information using the project's existing state model.
- Upgrade Ratatui only if the documented version spike justifies it.
- Implement the deterministic offline demo using the same application update and rendering paths as the real monitor.
- Keep demo mode independent of Docker, Podman and network access.
- Preserve terminal restoration and graceful shutdown.
- Add tests for layout, reducer transitions, keyboard interactions and demo behavior.

Do not introduce real host or Docker metrics prematurely. Those belong to later phases.

Acceptance criteria:

- Dashboard renders correctly.
- Navigation works.
- Demo is deterministic.
- No Docker daemon is required for demo mode.
- Terminal cleanup remains reliable.
- Phase 01 tests and all required gates pass.

Update `PROGRESS.md` and the Phase 01 specification.

Create and push the feature branch, then open a PR against `main`. Do not merge.

---

# Phase 02 — Host Metrics

**Branch:** `feat/phase-02-host-metrics`

Implement actual host resource monitoring.

Requirements:

- Integrate the approved `sysinfo` dependency and minimal feature set.
- Implement host CPU collection.
- Implement memory and swap collection.
- Implement disk usage and disk statistics.
- Implement network interface statistics.
- Implement metric sampling and derived values.
- Integrate collected data with the existing application state and event loop.
- Provide bounded historical metric buffers.
- Handle missing, unsupported and temporarily unavailable metrics safely.
- Ensure slow or unavailable metric sources do not freeze the terminal interface.
- Display resource information in the Phase 01 dashboard.

Testing:

- Use mocked host sources.
- Test metric calculations and invalid samples.
- Test buffer limits and sampling behavior.
- Test platform-specific behavior through the documented compatibility seams.
- Do not make tests depend on actual machine resource values.

Do not implement Docker collection in this phase.

Acceptance criteria:

- Real host metrics are displayed.
- Sampling remains bounded.
- Missing metrics are handled gracefully.
- The dashboard remains responsive.

Update documentation and `PROGRESS.md`.

Create and push the feature branch, then open a PR against `main`. Do not merge.

---

# Phase 03 — Docker Integration

**Branch:** `feat/phase-03-docker-integration`

Implement real Docker container monitoring.

Requirements:

- Integrate Bollard using only the approved HTTP and named-pipe features.
- Implement the Docker engine adapter.
- Support the documented local Docker connection methods.
- Discover running, stopped and unhealthy containers.
- Collect container CPU, memory, network and block I/O statistics.
- Collect container lifecycle and health information.
- Implement bounded container-statistics scheduling.
- Add connection lifecycle and reconnection handling.
- Implement capped concurrent requests and request deadlines.
- Show connection state and stale data honestly in the UI.
- Keep all Bollard-specific types inside `engine/docker.rs`.
- Convert engine failures into the established `EngineError` model.
- Keep Docker monitoring read-only.

Security requirements:

- Never expose Docker socket credentials or sensitive connection information.
- Never log environment variables or container command arguments.
- Treat Docker daemon responses as untrusted input.
- Never implement container mutation operations in this phase.

Testing:

- Use the existing Engine trait and MockEngine.
- Test discovery, statistics, reconnection and failures.
- Add opt-in integration tests requiring an actual Docker daemon.
- Keep ordinary tests independent of Docker.

Run the required security checks:

```bash
cargo audit --deny warnings
cargo deny check
```

Acceptance criteria:

- DockPulse connects to Docker.
- Container information is displayed.
- Statistics are collected safely.
- Docker disconnection does not crash the application.
- Collection remains bounded and the UI stays responsive.

Update documentation and `PROGRESS.md`.

Create and push the feature branch, then open a PR against `main`. Do not merge.

---

# Phase 04 — Logs and Configuration

**Branch:** `feat/phase-04-logs-config`

Implement container log viewing and application configuration.

Requirements:

- Implement bounded log storage.
- Implement log streaming using the approved Docker integration.
- Support the documented log filtering and viewing behavior.
- Implement focused and pinned log views only as specified in the phase document.
- Enforce line-count and byte-size limits.
- Sanitize untrusted log content at ingestion and again at the rendering boundary.
- Handle ANSI control sequences, OSC, DCS, APC, C0 controls and other documented terminal escape sequences.
- Ensure logs cannot manipulate the terminal.
- Add configuration discovery and TOML parsing.
- Implement the documented configuration precedence.
- Validate configuration and provide useful error messages.
- Keep sensitive configuration values out of logs and reports.

Testing:

- Test log sanitization with hostile input.
- Test line and byte caps.
- Test filters and stream shutdown.
- Test configuration precedence and invalid configuration.
- Ensure buffers cannot grow without bounds.

Do not add unnecessary log persistence or multi-host features.

Acceptance criteria:

- Logs can be viewed and filtered.
- Terminal escape injection is prevented.
- Memory usage is bounded.
- Configuration works predictably.

Update documentation and `PROGRESS.md`.

Create and push the feature branch, then open a PR against `main`. Do not merge.

---

# Phase 05 — Evidence-Based Diagnostics

**Branch:** `feat/phase-05-diagnostics`

Implement the ten documented diagnostic rules.

Requirements:

- Read the complete diagnostic rules and thresholds from the Phase 05 specification.
- Implement the rule engine.
- Separate observed facts from suspected causes.
- Generate structured findings with severity, evidence and affected container identity.
- Track finding state over time.
- Use the documented stable container-generation identifier rather than container names alone.
- Integrate diagnostic results into the terminal dashboard.
- Provide useful explanations and supporting observations.
- Handle incomplete or stale metrics without generating misleading conclusions.
- Keep diagnostic evaluation deterministic and testable.

Critical accuracy requirements:

- Never claim an OOM kill based only on exit code 137.
- Only report a confirmed OOM when the engine provides supporting evidence.
- Do not invent root causes.
- Never automatically remediate a finding.
- Do not execute container commands as part of diagnostics.

Testing:

- Add a dedicated fixture for every diagnostic rule.
- Test positive and negative cases.
- Test severity transitions.
- Test missing metrics and stale data.
- Test container recreation and identifier changes.

Acceptance criteria:

- All ten documented rules are implemented.
- Every finding contains supporting evidence.
- False certainty is avoided.
- Diagnostics do not modify workloads.

Update documentation and `PROGRESS.md`.

Create and push the feature branch, then open a PR against `main`. Do not merge.

---

# Phase 06 — Incident Recording and Replay

**Branch:** `feat/phase-06-record-replay`

Implement offline incident recording and deterministic replay.

Requirements:

- Implement the documented JSON Lines recording schema.
- Use schema version `/1` as defined by the phase specification.
- Implement append-only recording.
- Use monotonic sequence numbers and relative timestamps.
- Implement recording limits and bounded writes.
- Implement recording reader and schema validation.
- Implement incident indexing and replay.
- Replay events through the same application reducer used by live monitoring.
- Use `ManualClock` during replay.
- Keep replay completely independent of Docker, Podman and network clients.
- Preserve the ability to replay the embedded deterministic demo.
- Exclude sensitive information from recordings by default.

Recording security:

- Do not record environment variables, command-line arguments, hostname or container digests by default.
- Do not include raw logs by default.
- Apply restrictive file permissions.
- Validate schema and input sizes before allocating memory.
- Reject unsupported versions and malformed data safely.
- Do not trust recording files.

Testing:

- Test schema compatibility.
- Test malformed and oversized recordings.
- Test deterministic replay.
- Test replay with no engine client available.
- Test recording failure and graceful shutdown.
- Test sensitive-data exclusion.

Acceptance criteria:

- Incidents can be recorded.
- Recordings can be replayed offline.
- Replay produces deterministic application state.
- Untrusted recordings cannot cause unbounded allocation.

Update documentation and `PROGRESS.md`.

Create and push the feature branch, then open a PR against `main`. Do not merge.

---

# Phase 07 — Automation and CI-Friendly Output

**Branch:** `feat/phase-07-automation`

Implement headless reporting and policy checks.

Requirements:

- Implement the documented `report` command.
- Support stable JSON output.
- Support stable CSV output.
- Implement text output where specified.
- Implement the `check` command.
- Support documented policy evaluation against live monitoring and incident recordings.
- Support `check --from` if specified in the phase plan.
- Implement stable exit codes:
  - 0: policy passed.
  - 1: policy findings or failed checks.
  - 2: invalid usage, configuration or execution error.
- Make output deterministic and suitable for CI.
- Ensure JSON output does not contain terminal formatting.
- Keep headless commands independent of TTY requirements.
- Preserve existing interactive command behavior.

Testing:

- Test every output format.
- Test JSON schema stability.
- Test CSV escaping.
- Test every exit-code category.
- Test CI usage with redirected stdout and stdin.
- Test recorded incident checks.

Acceptance criteria:

- Reports work without a terminal.
- Automation output is stable.
- Exit codes are reliable.
- CI systems can consume DockPulse output.

Update documentation and `PROGRESS.md`.

Create and push the feature branch, then open a PR against `main`. Do not merge.

---

# Phase 08 — Podman and Guarded Lifecycle Actions

**Branch:** `feat/phase-08-podman-actions`

Implement Podman compatibility and only the lifecycle actions explicitly permitted by the Phase 08 specification.

Podman requirements:

- Reuse the existing engine abstraction.
- Implement the Podman adapter.
- Use the documented endpoint and connection behavior.
- Reuse the established container domain types.
- Avoid duplicating Docker-specific business logic.
- Test Podman connection failures and reconnection.

Guarded actions:

- Keep monitoring read-only by default.
- Implement only the three lifecycle operations specified in the phase document.
- Require explicit `--allow-actions`.
- Require an explicit user confirmation.
- Revalidate container identity and current state immediately before performing an action.
- Display the exact target and action before confirmation.
- Record the result and errors.
- Never implement delete, prune, kill, exec, copy, build or pull operations.
- Never allow replay or demo mode to execute actions.

Testing:

- Mock all action requests.
- Test missing permission.
- Test missing confirmation.
- Test container identity changes.
- Test stale state and rejected actions.
- Test Docker and Podman behavior independently.

Acceptance criteria:

- Podman monitoring works.
- Actions are disabled by default.
- Only approved, confirmed, revalidated operations are available.
- No dangerous operations are introduced.

Update documentation and `PROGRESS.md`.

Create and push the feature branch, then open a PR against `main`. Do not merge.

---

# Phase 09 — Performance, Memory and Reliability

**Branch:** `perf/phase-09-performance`

Measure and optimize the completed application.

Do not optimize based on assumptions.

Requirements:

- Read `docs/planning/PERFORMANCE-BUDGET.md`.
- Read the documented benchmark methodology.
- Establish reproducible workloads.
- Benchmark host metric collection.
- Benchmark container statistics collection.
- Benchmark reducer and rendering performance.
- Measure startup time.
- Measure idle CPU and resident memory.
- Measure input latency.
- Test realistic container counts.
- Run the documented soak tests.
- Measure recording and replay overhead.
- Inspect allocation and buffer behavior.
- Verify backpressure and dropped-event counters.
- Identify the actual bottlenecks before changing code.

Optimization rules:

- Preserve bounded memory behavior.
- Preserve the single-owner state architecture.
- Preserve non-blocking reducer behavior.
- Avoid unnecessary threads and dependencies.
- Do not introduce unsafe code.
- Do not weaken correctness for benchmark improvements.
- Record before-and-after measurements with methodology.
- If a performance target cannot be met, document the actual result and explain why.

Testing:

- Run benchmarks with reproducible inputs.
- Run soak tests.
- Test 100+ container behavior within the documented workload.
- Verify degraded collection cadence is visible.
- Test shutdown during sustained activity.

Acceptance criteria:

- Performance targets have actual measurement evidence.
- No unsubstantiated performance claims remain.
- Memory and channel bounds are verified.
- Performance regressions are documented.

Update `PROGRESS.md` and the performance documentation.

Create and push the feature branch, then open a PR against `main`. Do not merge.

---

# Phase 10 — Production Release v1.0.0

**Branch:** `release/phase-10-v1.0.0`

Prepare DockPulse for its first stable production release.

Requirements:

- Audit all features against the Master Plan.
- Verify all Phase 01–09 acceptance criteria.
- Verify all required test gates.
- Implement GitHub Actions CI workflows.
- Add formatting, compilation, Clippy and test checks.
- Add dependency security auditing.
- Add cargo-deny validation.
- Generate a software bill of materials.
- Generate checksums for release artifacts.
- Configure release builds.
- Implement the documented supported-platform build matrix.
- Build Windows, Linux and macOS targets where supported.
- Package binaries and required documentation.
- Prepare installation and usage instructions.
- Verify clean installation and upgrade behavior.
- Publish versioned release assets through GitHub Releases.
- Document known platform limitations.
- Prepare CHANGELOG and release notes.

Release security:

- Use locked dependencies.
- Review dependency licenses.
- Keep signing credentials in GitHub Secrets.
- Never commit signing certificates or private keys.
- Verify artifact checksums.
- Do not publish unverified artifacts.
- Clearly document unsupported features.

Release validation:

- Verify `--version` and `--help`.
- Verify interactive startup and shutdown.
- Verify host-only mode.
- Verify Docker monitoring.
- Verify Podman support where supported.
- Verify recording and replay.
- Verify report and check commands.
- Verify behavior when no container engine is available.
- Verify the documented platform compatibility matrix.

Acceptance criteria:

- All planned v1.0.0 functionality is implemented.
- Required CI checks pass.
- Release artifacts are generated and verified.
- Documentation is complete.
- Release notes accurately describe the product.
- No planned feature is falsely reported as implemented.

Update `PROGRESS.md`, `ROADMAP.md`, `README.md` and `CHANGELOG.md`.

Create and push the release branch, then open a PR against `main`. Do not merge or publish a production release until the PR has been reviewed and approved.

---

## Final project completion requirements

DockPulse v1.0.0 must deliver:

1. Lightweight interactive terminal dashboard.
2. Real host resource monitoring.
3. Docker container monitoring.
4. Bounded and sanitized log viewing.
5. Ten evidence-based diagnostic rules.
6. Offline incident recording and replay.
7. JSON and CSV reporting.
8. CI-friendly policy checks and exit codes.
9. Podman monitoring.
10. Explicitly guarded lifecycle actions.
11. Verified performance and memory bounds.
12. Automated builds, security checks and versioned release artifacts.

Keep the product within its documented scope.

Do not introduce a web dashboard, Kubernetes monitoring, multi-host management, image/volume management or automatic remediation unless the maintainer explicitly approves a separate architecture change.

**Start only the phase explicitly requested by the maintainer. Never automatically proceed to the next phase.**
