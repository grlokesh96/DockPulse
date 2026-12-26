# Phase 09 — Performance Engineering and Optimisation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** replace every performance assumption with a measurement, tune the release
profile and hot paths, and publish budgets that are true — or explicitly re-budget
what cannot be met.

**Architecture:** no architectural change is planned. This phase changes *numbers*,
*profile settings*, and a small number of hot paths, each behind a benchmark.

**Tech Stack:** + `criterion` (dev), `hyperfine` (CI script), `cargo-bloat`,
`cargo-flamegraph` (manual).

**Spec:** [PERFORMANCE-BUDGET](../planning/PERFORMANCE-BUDGET.md) ·
[ADR-0011](../adr/0011-performance-optimization.md) ·
[MEMORY-MANAGEMENT §6](../architecture/MEMORY-MANAGEMENT.md#6-verification-plan) ·
[CONCURRENCY-MODEL §9](../architecture/CONCURRENCY-MODEL.md#9-open-measurement-phase-09)

## Global Constraints

- `panic = "unwind"` never changes; terminal-restoration tests must pass after any
  profile change.
- Every reported number names the machine, OS, toolchain, and method
  ([PERFORMANCE-BUDGET §3](../planning/PERFORMANCE-BUDGET.md#3-measurement-environment-must-be-recorded-with-every-result)).
- No optimisation without a benchmark that shows the improvement, or a size
  measurement for dependency removal.
- Baselines are committed; regressions > 10 % on gated benches fail CI.
- All five gates `--locked`.

## Review Focus

1. **Optimisation breaks terminal cleanup** — pinned by re-running the Phase 00
   cleanup suite after each profile change.
2. **A "faster" change regresses another path** — pinned by the full bench suite
   comparison, not a single number.
3. **Benchmarks measure the wrong thing** — `render_frame` must use `TestBackend`, and
   `stats_derive` must use fixtures with resets/unlimited values.
4. **Soak reveals growth** — RSS slope gate; pinned by the 2 h soak script.
5. **Fabricated or sandbox-tainted numbers in docs** — every table row carries the
   environment line; sandbox results are labelled as such and not published.

---

## 1. Objective

Meet or truthfully re-budget: binary size, idle RSS/CPU, startup, input latency,
100-container cadence, recording overhead, and 2 h stability.

## 2. Business and technical value

The performance promise is the product's identity ("extremely lightweight"). This
phase is what makes that a fact instead of a claim, and it prevents silent
regressions from this point on.

## 3. Prerequisites

Phases 02–07 merged (there must be something to measure).

## 4. Required skills

Criterion, perf/flamegraph, memory measurement (`smaps_rollup`), release-profile
tuning, statistical hygiene.

## 5. Dependencies

Dev-only: `criterion`, `hyperfine` (script). No new runtime crates; dependency
*removals* are in scope.

## 6. Files to create

```text
benches/stats_derive.rs
benches/ring_push.rs
benches/log_sanitize.rs
benches/render_frame.rs
benches/record_serialize.rs
benches/replay_read.rs
benches/diag_eval.rs
benches/baselines/*.json
scripts/bench.sh            # runs all benches + comparison
scripts/soak.sh             # 2 h soak, RSS sampling, CSV output
scripts/size.sh             # release size + cargo bloat summary
docs/planning/PERFORMANCE-RESULTS.md   # measured numbers + environments
```

## 7. Files to modify

| File | Change |
|------|--------|
| `Cargo.toml` | `[profile.release]` candidates; `[[bench]]` entries; dev-dep criterion |
| `src/ui/*.rs` | only if `render_frame` shows a hot allocation |
| `src/engine/stats.rs` | only if `stats_derive` is a bottleneck (unlikely) |
| `.github/workflows/ci.yml` (Phase 10) | bench job on main/release |
| `PROGRESS.md`, `README.md` | measured numbers with environment |

## 8. Tasks

### Task 1: Bench harness and baselines

**Files:** Create `benches/*.rs`, `scripts/bench.sh`, `benches/baselines/*.json`.
- [ ] Step 1: Write `stats_derive` bench over 1000 fixtures (including resets/unlimited).
- [ ] Step 2: Write `ring_push`, `log_sanitize`, `render_frame` (TestBackend 120×30/160×50 with 100 rows), `record_serialize`, `replay_read`, `diag_eval`.
- [ ] Step 3: Run on the reference machine; commit baselines with an environment header.
- [ ] Step 4: Add a comparison step that fails on > 10 % median regression for the four gated benches.
- [ ] Step 5: Commit.

### Task 2: Release profile matrix

**Files:** Modify `Cargo.toml`; measure with `scripts/size.sh` + `scripts/bench.sh`.
- [ ] Step 1: Measure baseline (current profile: `panic=unwind`, `strip=true`).
- [ ] Step 2: Measure `opt-level=3 + lto=thin + cgu=1`; then `opt-level="s"`, then `"z"`.
- [ ] Step 3: Record size, build time, and the four gated benches for each row in
      `PERFORMANCE-RESULTS.md`.
- [ ] Step 4: Choose the smallest binary with no > 5 % regression; re-run the Phase 00
      terminal suite on the chosen profile.
- [ ] Step 5: Commit.

### Task 3: Dependency size and feature audit

**Files:** Modify `Cargo.toml` as findings require; document in `PRODUCT-REQUIREMENTS`/`TECHNOLOGY-EVALUATION`.
- [ ] Step 1: `cargo bloat --crates --release` and `cargo tree -e features` review.
- [ ] Step 2: Attempt removals: clap default features, `futures-util` (if only used once),
      tracing subscriber from the release build, `tokio-util` if only `CancellationToken` is used.
- [ ] Step 3: Measure each change (size + benches) and keep only justified ones.
- [ ] Step 4: Record the before/after table.
- [ ] Step 5: Commit.

### Task 4: Runtime and cadence measurement

**Files:** Create `scripts/bench_scale.sh`; Modify `PERFORMANCE-RESULTS.md`.
- [ ] Step 1: Run W0/W1/W2/W3 with the MockEngine and record idle CPU, RSS, and achieved cadence.
- [ ] Step 2: Compare `current_thread` vs `rt-multi-thread(2)` on W3; record `tick_lag` p99, CPU, RSS.
- [ ] Step 3: Apply the ADR-0005 decision rule; if switching, keep the change behind a
      single attribute edit and re-run the full suite.
- [ ] Step 4: Measure input latency p95 with a synthetic 10 Hz key injector.
- [ ] Step 5: Commit.

### Task 5: Soak and leak verification

**Files:** Create `scripts/soak.sh`; Modify `PERFORMANCE-RESULTS.md`.
- [ ] Step 1: 2 h soak at W3 with RSS sampled every 10 s.
- [ ] Step 2: Assert slope ≤ +1 MiB over 2 h; investigate any growth (allocator vs leak).
- [ ] Step 3: 10 000-frame render test; assert RSS delta < 1 %.
- [ ] Step 4: Log-flood run (W5) and channel-saturation run; assert caps hold.
- [ ] Step 5: Commit.

### Task 6: Recording and replay cost

**Files:** Modify `PERFORMANCE-RESULTS.md`.
- [ ] Step 1: W11 A/B: record vs no-record at 100 containers; record overhead %.
- [ ] Step 2: Replay open (index build) for a 100 MiB file; seek p95 over 200 seeks.
- [ ] Step 3: Decide `stats_every` default if overhead > 2 % (documented change + PRD update).
- [ ] Step 4: Update ADR-0009/ADR-0010 status if measurements contradict assumptions.
- [ ] Step 5: Commit.

### Task 7: Publish or re-budget

**Files:** Modify `PERFORMANCE-RESULTS.md`, `README.md`, `docs/planning/PERFORMANCE-BUDGET.md`, `PROGRESS.md`.
- [ ] Step 1: Fill the results table with measured values + environment lines.
- [ ] Step 2: For any miss, either fix or re-budget with an explicit
      "target vs measured" note (no silent edits).
- [ ] Step 3: Remove the word "target" from README claims that are now measured; keep
      "unverified" labels for platforms not exercised.
- [ ] Step 4: Re-run the five gates and the terminal suite.
- [ ] Step 5: Commit (`perf: publish measured budgets`).

## 9. Architecture decisions

Decisions this phase may change: runtime flavour (ADR-0005), release profile
(ADR-0011), `stats_every` default (ADR-0009), and dependency set (Technology
Evaluation). **Not** on the table: `panic=unwind`, single-binary shape, bounded
memory model, offline replay.

## 10. Data structures and interfaces

Bench fixtures (JSON), baseline JSON (`{bench, env, median_ns, p95_ns, unit}`),
soak CSV (`t_s,rss_kb,fd_count,threads`).

## 11. Testing requirements

Benches compile and run in CI (main/release only); regression gate script; soak
script; profiler instructions documented. No new unit tests unless a hot path changes.

## 12. Performance requirements

See [PERFORMANCE-BUDGET §1](../planning/PERFORMANCE-BUDGET.md#1-targets-realism-and-acceptance).
This phase's deliverable is the *evidence*, not a new promise.

## 13. Security considerations

`cargo audit`/`deny` re-run after any dependency change; `--print-startup-timing`
must not print to stdout in machine formats (stderr only).

## 14. Validation commands

```console
cargo fmt --all -- --check && cargo check --locked --all-targets \
  && cargo clippy --locked --all-targets -- -D warnings \
  && cargo test --locked && cargo build --locked --release
cargo bench --locked
hyperfine --warmup 3 './target/release/dockpulse --version'
scripts/soak.sh 7200
```

## 15. Acceptance criteria

- [ ] Every budget in PERFORMANCE-BUDGET has a measured value or an explicit re-budget note
- [ ] Benchmarks pass with baselines committed; regression gate works (prove it by
      temporarily slowing a path)
- [ ] Terminal restoration verified after the final profile change
- [ ] Soak shows no unbounded growth
- [ ] README contains only true claims

## 16. Definition of done

`PERFORMANCE-RESULTS.md` complete with environments; profile chosen and justified;
dependency audit done; ADRs updated to `accepted`/`provisional` per evidence.

## 17. Risks and mitigation

| Risk | Mitigation |
|------|-----------|
| Sandbox/VM numbers are misleading | label the environment; never publish sandbox results as product claims |
| Optimisation breaks cleanup | mandatory post-change terminal suite |
| Benchmarks noisy in CI | dedicated bench job, medians, comparison thresholds |
| Scope creep into micro-optimisation | only the four gated benches block; others are informational |

## 18. Estimated development effort

5 engineer-days (harness 1.5, matrix 1, scale/soak 1.5, publish 1).

## 19. Exit criteria

Measured budgets documented and enforced by regression tests; no unmeasured claim
left in the README.

## 20. Next phase dependencies

Phase 10 publishes the numbers, the sizes, and the SBOM.
