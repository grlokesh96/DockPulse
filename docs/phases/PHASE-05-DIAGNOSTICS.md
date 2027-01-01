# Phase 05 — Intelligent Diagnostics Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use checkbox (`- [x]`) syntax.

**Goal:** a rule-based diagnostics engine that explains suspicious behaviour with
evidence, distinguishes observed facts from suspected causes, and never escalates
`exit 137` to "OOM" without engine-reported proof.

**Architecture:** a pure `evaluate(&DiagInputs) -> Vec<Finding>` called by the
reducer on a 5 s cadence; per-(rule, subject) trackers hold windows, cooldowns and
hysteresis; findings are state machines (`Open → Escalating → Resolved`) recorded
into the incident timeline.

**Tech Stack:** `std` only (no new crates).

**Spec:** [PRODUCT-REQUIREMENTS §5](../planning/PRODUCT-REQUIREMENTS.md#5-diagnostics-rules) ·
[MODULE-DESIGN M13](../architecture/MODULE-DESIGN.md) ·
[Incident Replay §5.1](../architecture/INCIDENT-REPLAY.md#51-deterministic-demonstration-scenario-fixed-script)

## Global Constraints

- Exactly the 10 documented rules (D001–D010); adding one requires a PRD change.
- Each rule declares: inputs, window, min samples, threshold, severity, recovery,
  cooldown, evidence keys (≤ 8, values ≤ 64 chars), investigation hint.
- `exit 137` alone ⇒ `info` "possible signal termination"; `crit` OOM requires
  `oom_killed == true` from the engine's `die` event.
- No rule mutates state, no auto-remediation, no network, no shell.
- Evaluation is pure, deterministic, and bounded: ≤ 500 µs for 100 containers × 10 rules `[target]`.
- All five gates `--locked`.

## Review Focus

1. **False OOM claim** — severity must depend on Q7 evidence, not the exit code;
   pinned by `exit_137_without_oom_flag_is_info_not_crit`.
2. **Flapping findings** — cooldown + hysteresis must prevent duplicates; pinned by
   `flapping_metric_produces_single_finding` and `cooldown_suppresses_reopen`.
3. **Leak claim on a step change** — D004 requires monotone growth over the window;
   pinned by `step_increase_is_not_a_leak`.
4. **Unbounded tracker growth** — cap 512 subjects with LRU eviction of inactive
   trackers; pinned by `tracker_table_is_capped`.
5. **Rule reads a metric that is `None`** — absence must mean "no finding", never a
   zero; pinned by `unavailable_metric_never_triggers_a_rule`.

---

## 1. Objective

Ten rules with documented thresholds and evidence, plus a diagnostics panel, an
incident timeline, and recorded findings.

## 2. Business and technical value

Converts raw graphs into answers ("what changed, when, and how sure are we"), which
is the second pillar of the product and the input to the replay narrative.

## 3. Prerequisites

Phases 02–04 (metrics windows, lifecycle events, config thresholds).

## 4. Required skills

Time-window statistics, hysteresis/cooldown design, epistemics of monitoring (false
positives), fixture-driven rule testing.

## 5. Dependencies

None new — deliberately no statistics crate; the maths are means/slopes/counts.

## 6. Files to create

```text
src/diag/mod.rs               # DiagnosticsEngine, evaluate(), DiagState
src/diag/finding.rs           # Finding, Severity, State, Evidence (bounded)
src/diag/tracker.rs           # RuleTracker: window, counters, cooldown, hysteresis
src/diag/threshold.rs         # DiagConfig defaults + validation
src/diag/rules/mod.rs         # rule registry (static list)
src/diag/rules/{cpu,memory,leak,oom,restarts,health,exit,disk,underutilized}.rs
src/ui/diagnostics.rs         # panel + severity glyphs
src/ui/incidents.rs           # timeline (live; replay reuses it)
tests/diag_rules.rs           # per-rule fixtures
tests/diag_scenario.rs        # golden demo scenario (shared with Phase 06)
tests/fixtures/diag/*.json    # scripted metric timelines
```

## 7. Files to modify

| File | Change |
|------|--------|
| `src/app/event.rs` | `AppEvent::Findings(Vec<FindingDelta>)` |
| `src/app/update.rs` | evaluate every 5 s; update `DiagState` + `IncidentTimeline` |
| `src/app/state.rs` | `Diagnostics`, `IncidentTimeline` |
| `src/ui/mod.rs`, `ui/table.rs` | severity glyph in the row, diagnostics panel rows |
| `src/config/mod.rs` | `DiagConfig` thresholds + per-rule enable flags |
| `src/demo/mod.rs` | emit the scripted finding schedule |
| `src/replay/player.rs` | carry findings (Phase 06 freezes the schema) |

## 8. Tasks

### Task 1: Finding, Evidence, Severity, State

**Files:** Create `src/diag/finding.rs`.
**Interfaces:**
```rust
pub enum Severity { Info, Warn, Crit }
pub enum Observedness { Observed, Suspected }
pub struct Evidence { pairs: Vec<(Arc<str>, Arc<str>)> }   // ≤ 8 pairs, value ≤ 64 chars
pub struct Finding { pub rule: RuleId, pub subject: Subject, pub severity: Severity,
  pub observedness: Observedness, pub title: Arc<str>, pub evidence: Evidence,
  pub first_seen: TickMs, pub last_seen: TickMs, pub occurrences: u32 }
pub enum Subject { Host, Container(ContainerId) }
```
- [x] Step 1: Tests `evidence_is_capped_at_8_pairs`, `evidence_values_are_truncated_to_64`, `severity_orders_info_lt_warn_lt_crit`, `finding_requires_title_and_rule`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement constructors that enforce caps.
- [x] Step 4: Run — expect pass.
- [x] Step 5: Commit.

### Task 2: Tracker with window, cooldown, hysteresis

**Files:** Create `src/diag/tracker.rs`.
**Interfaces:** `pub struct RuleTracker { samples: u32, breaches: u32, clears: u32, opened_at: Option<TickMs>, cooldown_until: Option<TickMs>, last_seen: TickMs }`; `pub fn observe(&mut self, now: TickMs, breached: bool, min_samples: u32, clear_samples: u32, cooldown: Duration) -> Option<TrackerEvent>`; `pub enum TrackerEvent { Open, Escalate, Resolve, None }`.

- [x] Step 1: Tests `opens_only_after_min_samples`, `flapping_metric_produces_single_finding`,
      `cooldown_suppresses_reopen`, `resolves_after_clear_samples`, `escalates_severity_once`,
      `tracker_table_is_capped` (LRU eviction of inactive subjects).
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement; cap the tracker map inside `DiagState`, not the tracker.
- [x] Step 4: Run — expect pass.
- [x] Step 5: Commit.

### Task 3: Rules D001–D003 (CPU, host CPU, memory pressure)

**Files:** Create `src/diag/rules/{cpu,memory}.rs`; Test `tests/diag_rules.rs`.
- [x] Step 1: Tests `d001_fires_after_20_sustained_samples`, `d001_ignores_short_spike`,
      `d002_fires_on_host_saturation`, `d003_skips_unlimited_memory`,
      `d003_escalates_to_crit_at_95`, `unavailable_metric_never_triggers_a_rule`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement exactly the thresholds in PRD §5.
- [x] Step 4: Run — expect pass.
- [x] Step 5: Commit.

### Task 4: Rules D004–D006 (leak, OOM, restarts)

**Files:** Create `src/diag/rules/{leak,oom,restarts}.rs`.
- [x] Step 1: Tests `step_increase_is_not_a_leak`, `monotone_growth_over_window_is_a_suspected_leak`,
      `leak_requires_mem_limit_to_be_meaningful` (skips unlimited),
      `exit_137_without_oom_flag_is_info_not_crit`,
      `oom_flag_produces_crit_observed`, `three_restarts_in_10min_fires_d006`, `restart_after_cooldown_reopens`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement; leak uses least-squares slope over ≤ 30 samples with a
      `growth_pct` evidence value; OOM reads only `oom_killed`.
- [x] Step 4: Run — expect pass.
- [x] Step 5: Commit.

### Task 5: Rules D007–D010 (health, exit, disk, underutilised)

**Files:** Create `src/diag/rules/{health,exit,disk,underutilized}.rs`.
- [x] Step 1: Tests `unhealthy_for_3_observations_fires_d007`, `health_recovers_after_3_healthy`,
      `non_zero_exit_without_oom_is_d008`, `disk_over_95_is_crit_d009`, `underutilized_is_info_and_opt_in`,
      `d010_disabled_by_default`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement.
- [x] Step 4: Run — expect pass.
- [x] Step 5: Commit.

### Task 6: Engine integration + reducer cadence

**Files:** Create `src/diag/mod.rs`; Modify `src/app/update.rs`, `src/app/event.rs`.
**Interfaces:** `pub fn evaluate(inputs: &DiagInputs<'_>, cfg: &DiagConfig, now: TickMs) -> Vec<FindingDelta>`; `pub enum FindingDelta { Opened(Finding), Updated(Finding), Resolved(RuleId, Subject) }`.

- [x] Step 1: Tests `evaluation_is_pure_and_repeatable` (same inputs twice ⇒ equal output),
      `evaluation_runs_on_every_fifth_tick`, `resolved_findings_are_removed_from_the_panel`,
      `resolved_findings_stay_in_the_timeline`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement; wire the cadence (every 5 ticks, plus immediately on lifecycle events).
- [x] Step 4: Run — expect pass.
- [x] Step 5: Commit.

### Task 7: UI — diagnostics panel, timeline, row glyphs

**Files:** Create `src/ui/diagnostics.rs`, `src/ui/incidents.rs`; Modify `src/ui/table.rs`, `src/ui/mod.rs`, `src/ui/keys.rs` (`d`, `i`, `E`).
- [x] Step 1: Tests `panel_shows_rule_id_severity_and_evidence_snippet`,
      `timeline_is_ordered_by_time`, `row_shows_worst_open_severity_glyph`,
      `no_colour_mode_keeps_glyphs`, `help_overlay_lists_diagnostic_keys`.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement; evidence rendering is a single line with `observed`/`suspected` label.
- [x] Step 4: Run — expect pass; snapshots for panel + timeline at 160×50.
- [x] Step 5: Commit.

### Task 8: Golden scenario test (shared with Phase 06)

**Files:** Create `tests/diag_scenario.rs`, `tests/fixtures/diag/demo_timeline.json`.
- [x] Step 1: Test `demo_scenario_yields_expected_findings` — asserts exactly
      D004 (suspected, ~6:00), D003 (warn, ~7:20), D005 (crit, 8:30), D006 (warn, ~9:05),
      all resolved by 12:00, with the documented subjects.
- [x] Step 2: Run — expect failure.
- [x] Step 3: Implement the scripted timeline consumed by `demo` (same data Phase 06 records).
- [x] Step 4: Run — expect pass. **This test is the contract for replay fidelity.**
- [x] Step 5: Commit.

## 9. Architecture decisions

- Rules are a static registry of pure functions over borrowed inputs; no trait objects,
  no dynamic plugin system.
- Two-axis labelling (`Severity` × `Observedness`) keeps the product honest:
  "crit + observed" means the engine told us; "warn + suspected" means arithmetic.
- Trackers, not a global window buffer: memory is O(rules × active subjects).
- Findings are deltas; the timeline keeps closed findings so replay can narrate them.

## 10. Data structures and interfaces

`Finding`, `FindingDelta`, `Evidence`, `RuleId` (`D001`…`D010`), `DiagInputs { host: &HostHistory, containers: &ContainerTable, journal: &LifecycleJournal, logs: &LogStore }`, `DiagState { trackers: HashMap<(RuleId, Subject), RuleTracker>, open: BTreeMap<(Severity, Subject), Finding> }`.

## 11. Testing requirements

≥ 30 rule tests (positive/negative/flapping/cooldown/recovery per rule), tracker unit
tests, purity test, cadence test, UI snapshots, and the golden scenario.

## 12. Performance requirements

- `evaluate` ≤ 500 µs with 100 containers × 10 rules `[target]`, measured in Phase 09.
- No allocation when no rule state changes (reuse evidence `Vec`s where practical).
- Tracker map ≤ 512 entries.

## 13. Security considerations

Evidence strings come from container metadata → sanitized before render. No shell,
no network, no file access. No auto-remediation by design (ADR-0012).

## 14. Validation commands

> **Execution note (Phase 05, this branch):** all tasks and acceptance
> criteria implemented. Deviations/interpretations, flagged for review:
> the engine lives in a single `src/diag/mod.rs` with
> `DiagEngine::evaluate(&mut self, ...)` (the spec's free-function form
> has no place to keep tracker state); rules files are sections of that
> module rather than `src/diag/rules/*.rs`. Thresholds the PRD leaves
> numeric-free are config keys with documented defaults: D001/D002 breach
> 90% (`diag.cpu_saturation_pct`, recovery 70% per PRD), D004 growth 25%
> (`diag.leak_growth_pct`), D010 ceilings 5%/10%
> (`diag.underutilized_{cpu,mem}_pct`). D006 recovery implements the
> trailing-600 s window dropping below 3 restarts (PRD "none in 600 s"
> read with §5.1's "findings close"). Exit 137 without `oom_killed` is
> info-level per the PRD table and this doc's global constraint, despite
> INCIDENT-REPLAY §5.2's "warn" wording. Demo restart script gained one
> early restart at 60 s so D006 sees three deltas inside 600 s by 540 s.
> `cargo fmt`/`clippy`/`audit`/`deny` binaries were unavailable in the
> sandbox and are not claimed; `cargo test` (349 passed) and
> `-D warnings` check ran clean. See PROGRESS.md Phase 05 for evidence.

```console
cargo fmt --all -- --check && cargo check --locked --all-targets \
  && cargo clippy --locked --all-targets -- -D warnings \
  && cargo test --locked && cargo build --locked --release
./target/release/dockpulse demo      # manual: watch findings appear and resolve
```

## 15. Acceptance criteria

- [x] All 10 rules implemented with documented window/threshold/cooldown/recovery
- [x] Evidence shown inline; observed vs suspected labelled
- [x] `exit 137` alone never yields a `crit` OOM finding
- [x] Findings resolve and appear as `resolved` in the timeline
- [x] Golden scenario test passes with the documented finding set and times
- [x] `d`/`i`/`E` navigation works; no-colour mode remains readable

## 16. Definition of done

Tasks checked; thresholds documented in README/PRD; golden scenario committed;
`PROGRESS.md` records the finding set demonstrated by `demo`.

## 17. Risks and mitigation

| Risk | Mitigation |
|------|-----------|
| False positives erode trust (C4) | min samples, hysteresis, cooldowns, suspected/observed labelling, per-rule fixtures |
| Thresholds wrong for small hosts | configurable via TOML with documented defaults; absolute values in evidence |
| Rules fight each other (D003+D004+D005 on one container) | deliberate severity ordering; timeline shows the narrative, panel shows worst-open only |
| Evaluation cost at scale | O(rules × subjects), pure, 5 s cadence, benchmarked in Phase 09 |

## 18. Estimated development effort

5 engineer-days (framework 1.5, rules 2, UI 1, scenario/tests 0.5).

## 19. Exit criteria

Diagnostics are demonstrable in `demo` and correct under fixtures; Phase 06 can
record and replay findings verbatim.

## 20. Next phase dependencies

Phase 06 records `finding` events using this exact `Finding` shape; changing it after
Phase 06 requires a schema version bump.
