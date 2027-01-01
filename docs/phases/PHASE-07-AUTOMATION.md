# Phase 07 — CLI Automation and Reports Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** make DockPulse usable in CI and in tickets: `check` with policy exit
codes, `report` in JSON/CSV from a recording or a live window, and a clean,
machine-readable stdout contract.

**Architecture:** `check` runs the same collectors and the same diagnostics rules
non-interactively for a bounded window; `report` reduces a recording through the
Phase 06 reader into a `Summary` and renders it with a hand-written formatter. Both
return an explicit outcome instead of printing directly.

**Tech Stack:** `std` + `serde_json` (JSON), hand-written CSV (no `csv` crate).

**Spec:** [PRODUCT-REQUIREMENTS §6](../planning/PRODUCT-REQUIREMENTS.md#6-cli-contract) ·
[INCIDENT-REPLAY §2](../architecture/INCIDENT-REPLAY.md#2-file-format--dockpulserecord1) ·
[PRODUCT-REQUIREMENTS §7 NFRs](../planning/PRODUCT-REQUIREMENTS.md#7-non-functional-requirements)

## Implementation status

Implemented on the Phase 07 branch (PR requested against `main`, not
merged). `check` (live window + `--from`), `report` (text/JSON/CSV),
single `Outcome` exit-code mapping, golden JSON fixture committed.
Interpretation notes vs the plan sketches (all documented in README):
`report --format` defaults to `text`; `--window` accepts `30s`/`2m`/`1h`
or bare seconds; completeness adds a `missing_end` value beside the
PRD's `complete|truncated`; `summarize` streams the Phase 06 `Reader`
(plan's `&Recording` adapted to the shipped reader); live-window
`report` (Goal prose) scoped out per tasks/PRD/acceptance. See
`PROGRESS.md` Phase 07 section.

## Global Constraints

- Exit codes: `0` all checks passed · `1` confirmed policy violation · `2` invalid input / missing evidence / engine failure.
- Machine formats: stdout contains **only** the document; warnings and progress to stderr; no ANSI, no spinners.
- `check` never opens the alternate screen and never draws a frame.
- One implementation of rules and metric derivation — `check` must not fork logic.
- JSON schema name: `dockpulse.report/1`; CSV is RFC 4180 with `\n` terminators.
- All five gates `--locked`; `cargo audit` + `cargo deny` remain gates.

## Review Focus

1. **ANSI leaking into CI logs** — pinned by `json_output_has_no_escape_bytes` and
   `csv_output_has_no_escape_bytes`.
2. **Exit code lies** — "no evidence" must be 2, not 0 or 1; pinned by
   `zero_containers_is_exit_2` and `no_findings_is_exit_0`.
3. **CSV injection / broken rows** — quoting of `,`, `"`, newlines, and leading
   `=`/`+`/`-`/`@`; pinned by `csv_escapes_hostile_container_names`.
4. **Report disagrees with the TUI** — same reader, same rules; pinned by
   `report_findings_match_replay_findings`.
5. **`check` hangs a pipeline** — bounded window with a hard deadline; pinned by
   `check_respects_window_deadline`.

---

## 1. Objective

Two non-interactive commands with stable output and honest exit codes.

## 2. Business and technical value

Turns DockPulse from a viewer into something a pipeline can call (DevSecOps/Platform
personas) and makes incident reports shareable without sending a 50 MB recording.

## 3. Prerequisites

Phase 06 (reader, `Recording`) and Phase 05 (rules).

## 4. Required skills

CLI output-contract design, JSON/CSV rendering, CI semantics, exit-code discipline.

## 5. Dependencies

None new. Uses `serde_json` already present.

## 6. Files to create

```text
src/check/mod.rs              # CheckOutcome, run_check(), policy mapping
src/check/window.rs           # bounded sampling window + deadline
src/report/mod.rs             # Summary, summarize(&Recording)
src/report/json.rs            # schema dockpulse.report/1
src/report/csv.rs             # RFC 4180 writer + formula-injection guard
src/report/text.rs            # human summary for terminals
tests/cli_check.rs            # exit codes + stdout purity
tests/cli_report.rs           # schema + CSV escaping + golden files
tests/fixtures/reports/*.json
```

## 7. Files to modify

| File | Change |
|------|--------|
| `src/cli.rs` | `check` (`--fail-on`, `--format`, `--window`, `--samples`, `--from`), `report` (`--format`, `--output`, `--from`) |
| `src/main.rs` | non-interactive dispatch before TTY checks; `ExitCode` mapping |
| `src/error.rs` | `ExitCode` mapping table + tests |
| `src/app/mod.rs` | expose a headless `run_headless(window)` used by `check` |
| `README.md` | CI examples (GitHub Actions snippet) |
| `PROGRESS.md` | exit-code matrix verified |

## 8. Tasks

### Task 1: Exit-code contract and mapping

**Files:** Modify `src/error.rs`, `src/main.rs`; Test inline.
**Interfaces:** `pub enum Outcome { Passed, Violated, Invalid(String) }`; `pub fn exit_code(o: &Outcome) -> ExitCode`.

- [ ] Step 1: Tests `passed_is_0`, `violated_is_1`, `invalid_is_2`, `non_tty_tui_is_2` (existing), `engine_failure_is_2`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement a single mapping function used by every command.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 2: Headless window sampler

**Files:** Create `src/check/window.rs`; Modify `src/app/mod.rs`.
**Interfaces:** `pub async fn sample_window(engine: Arc<dyn Engine>, window: Duration, interval: Duration) -> Result<WindowSamples, EngineError>` with a hard deadline of `window + 2s`.

- [ ] Step 1: Tests (paused time) `collects_expected_sample_count`, `check_respects_window_deadline`, `engine_unavailable_is_error_not_timeout`, `zero_containers_is_reported_as_a_flag`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement with the scheduler from Phase 03 (no duplicated sweep logic).
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 3: `check` command

**Files:** Create `src/check/mod.rs`; Modify `src/cli.rs`.
**Interfaces:** `pub async fn run_check(opts: CheckOptions) -> CheckOutcome`; `CheckOutcome { findings: Vec<Finding>, evaluated: usize, containers: usize, evidence_sufficient: bool }`.

- [ ] Step 1: Tests `no_findings_is_exit_0`, `warn_with_fail_on_any_is_exit_1`,
      `crit_with_fail_on_critical_is_exit_1`, `warn_with_fail_on_critical_is_exit_0`,
      `zero_containers_is_exit_2`, `unhealthy_with_fail_on_unhealthy_is_exit_1`,
      `json_output_is_valid_and_has_schema`, `check_never_draws_a_frame` (no alt-screen bytes on stdout).
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement; run the real rules over the sampled window (no fake logic).
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 4: Report summary

**Files:** Create `src/report/mod.rs`; Test inline.
**Interfaces:**
```rust
pub struct Summary { pub schema: &'static str, pub tool_version: &'static str,
  pub recording: RecordingMeta, pub host: HostSummary, pub containers: Vec<ContainerSummary>,
  pub findings: Vec<FindingSummary>, pub gaps: Vec<Gap>, pub completeness: Completeness }
pub fn summarize(rec: &Recording) -> Result<Summary, ReplayError>
```
- [ ] Step 1: Tests `summarises_peak_and_mean_cpu`, `counts_restarts_and_oom_events`,
      `groups_findings_by_rule_and_subject`, `records_gaps_from_seq_jumps`,
      `report_findings_match_replay_findings`, `truncated_recording_is_flagged`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement one streaming pass (no full load).
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 5: JSON and CSV renderers

**Files:** Create `src/report/{json,csv,text}.rs`; Test `tests/cli_report.rs`.
- [ ] Step 1: Tests `json_output_has_no_escape_bytes`, `json_schema_is_stable` (golden file),
      `csv_has_header_row`, `csv_escapes_hostile_container_names` (commas/quotes/newlines),
      `csv_masks_formula_prefixes` (`=`, `+`, `-`, `@` prefixed cells), `csv_uses_lf_endings`,
      `text_format_is_human_readable_and_not_machine_parsed`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement a minimal RFC 4180 writer with formula-injection guarding.
- [ ] Step 4: Run — expect pass; commit golden fixtures.
- [ ] Step 5: Commit.

### Task 6: Wire commands + docs + CI snippet

**Files:** Modify `src/cli.rs`, `src/main.rs`, `README.md`, `PROGRESS.md`.
- [ ] Step 1: Tests `report_from_file_writes_to_stdout`, `report_output_path_is_respected`,
      `check_fail_on_validation_rejects_unknown_value`, `help_lists_new_commands`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement dispatch; ensure `report`/`check` never require a TTY.
- [ ] Step 4: Run — expect pass. Add a README GitHub Actions example:
      `dockpulse check --fail-on critical --format json > check.json`.
- [ ] Step 5: Commit.

## 9. Architecture decisions

- `Outcome` enum instead of ad-hoc exit codes: one mapping, one test table.
- Headless window reuses the scheduler: no second collection path.
- CSV written by hand (≈ 60 lines) rather than adding a crate for one shape.
- Formula-injection guard added because reports are often opened in spreadsheets.

## 10. Data structures and interfaces

`CheckOptions { fail_on: FailOn, format: Format, window: Duration, samples: usize, from: Option<PathBuf> }`,
`CheckOutcome`, `Summary`, `Completeness { Complete, Truncated, MissingEnd }`, `CSV` row model.

## 11. Testing requirements

Exit-code table (≥ 8 cases), stdout purity (ANSI-free), golden JSON, CSV escaping,
headless deadline with paused time, and a cross-check that `report` findings equal
`replay` findings for the same file.

## 12. Performance requirements

- `check` completes within `window + 2 s` (deadline enforced).
- `report` on a 100 MiB recording < 5 s `[target]`, streaming, memory ≤ 2 MiB beyond the summary.

## 13. Security considerations

No ANSI to non-TTY stdout; CSV formula injection guarded; report contains no logs by
default; error messages never include recording contents beyond a line number.

## 14. Validation commands

```console
cargo fmt --all -- --check && cargo check --locked --all-targets \
  && cargo clippy --locked --all-targets -- -D warnings \
  && cargo test --locked && cargo build --locked --release
./target/release/dockpulse report tests/fixtures/recordings/demo.jsonl --format json | python3 -m json.tool
./target/release/dockpulse check --fail-on critical --format json; echo "exit=$?"
```

## 15. Acceptance criteria

- [ ] `check` exit codes 0/1/2 match the documented policy in all six scenarios
- [ ] `report --format json` validates against `dockpulse.report/1` and is ANSI-free
- [ ] `report --format csv` is RFC 4180 compliant with injection guarding
- [ ] Both work with `--from <recording>` (no live engine needed)
- [ ] One rule implementation, shared with the TUI

## 16. Definition of done

Tasks checked; golden fixtures committed; README has CI usage; `PROGRESS.md` records
the verified exit-code matrix.

## 17. Risks and mitigation

| Risk | Mitigation |
|------|-----------|
| Divergent rule logic in `check` | single registry, shared types, cross-check test |
| Unstable JSON breaking consumers | `schema` field + golden test; additive changes only |
| CI hangs | hard deadline + timeout in the example workflow |
| Spreadsheet formula injection | prefix guard + test |

## 18. Estimated development effort

4 engineer-days.

## 19. Exit criteria

Automation usable in CI; report shareable; Phase 08 and 09 can rely on headless
execution for their benchmarks.

## 20. Next phase dependencies

Phase 09 uses `check`/`run_headless` for container-scale benchmarks; Phase 10 uses
the CI example in documentation.
