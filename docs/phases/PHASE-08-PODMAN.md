# Phase 08 — Podman Integration and Guarded Actions Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** make DockPulse work against Podman (rootless and rootful) through the
existing `Engine` trait, and add opt-in lifecycle actions behind
`--allow-actions` with confirmation and re-validation.

**Architecture:** `PodmanEngine` reuses the Docker transport with Podman socket
discovery and isolates compat differences; actions are a separate module with a
two-step flow and an inspect-before-mutate guard. Diagnostics remain non-remediating.

**Tech Stack:** no new crates (Bollard `http`+`pipe` suffices).

**Spec:** [ADR-0006](../adr/0006-docker-podman-integration.md) ·
[ADR-0012](../adr/0012-read-only-security-model.md) ·
[SECURITY §9](../architecture/SECURITY-ARCHITECTURE.md#9-actions---allow-actions-safety-design) ·
[COMPATIBILITY-MATRIX §2](../planning/COMPATIBILITY-MATRIX.md#2-engines)

## Implementation status

Implemented on the Phase 08 session branch (PR requested against `main`,
not merged). `PodmanEngine` over the shared Bollard client + discovery
(`--engine`, candidate order, no silent fallback); guarded actions in
`src/actions/` (start/stop/restart only, Cancel-default confirmation,
inspect-before-mutate, 10 s single attempt, additive `/1` `action`
audit kind, demo/replay lockout in the reducer). 49 new tests
(`tests/podman_engine.rs`, `tests/actions_guard.rs`, fixtures under
`tests/fixtures/podman/`); full suite 511 passed / 1 ignored. No live
Podman daemon was available in the sandbox, so the manual matrix
(rootful/rootless/Podman machine) remains unverified — see
`PROGRESS.md` Phase 08 section.

## Global Constraints

- Default remains read-only; actions are **unreachable** without `--allow-actions`
  (no keybinding, no menu, no code path from the UI).
- Allowed actions: `start`, `stop`, `restart`. Never delete/prune/kill/exec/cp/build/pull.
- Confirmation dialog: Cancel focused by default; shows name, id12, image, current
  state, and the exact API call.
- Immediately before mutating: `inspect` and compare id + state; mismatch ⇒ abort.
- No retries for state-changing calls.
- Podman discovery order: `--host`/`DOCKER_HOST` → `$XDG_RUNTIME_DIR/podman/podman.sock`
  → `/run/podman/podman.sock` → `podman system connection list` (documented, not parsed)
  → actionable error.
- All five gates `--locked`.

## Review Focus

1. **Action reachable without the flag** — pinned by `actions_are_unreachable_without_flag`
   (keymap returns no action, menu renderer is not constructible).
2. **Stopping the wrong container** — identity re-validation; pinned by
   `aborts_when_state_changed_between_dialog_and_call` and `aborts_on_id_mismatch`.
3. **Retrying a restart** — non-idempotent calls must not retry; pinned by
   `restart_is_not_retried_on_timeout`.
4. **Podman counter differences causing bogus rates** — pinned by
   `podman_missing_block_io_is_none_not_zero` and `podman_restart_policy_differs_but_no_spike`.
5. **Rootless permission errors handled as generic failures** — pinned by
   `rootless_permission_maps_to_remediation`.

---

## 1. Objective

Podman parity for monitoring, plus a deliberately small, safe action surface.

## 2. Business and technical value

Podman is the default on many Fedora/RHEL and rootless setups; supporting it doubles
the addressable audience for monitoring. Guarded actions answer the "but I need to
restart it" objection without becoming a management tool.

## 3. Prerequisites

Phase 03 (`Engine`, endpoint discovery), Phase 07 (audit gates in CI).

## 4. Required skills

Podman compatible API differences, rootless semantics, confirmation-flow UX,
security review discipline.

## 5. Dependencies

None new.

## 6. Files to create

```text
src/engine/podman.rs          # PodmanEngine: discovery + compat differences
src/engine/discovery.rs       # candidate socket probe with ordered fallbacks
src/actions/mod.rs            # ActionRequest, ActionGuard, execute()
src/actions/confirm.rs        # dialog state machine (no UI types)
src/ui/overlays/actions.rs    # menu + confirmation rendering
tests/podman_engine.rs        # fixtures: list/stats/health/restart fields
tests/actions_guard.rs        # availability, re-validation, no-retry
tests/fixtures/podman/*.json
```

## 7. Files to modify

| File | Change |
|------|--------|
| `src/engine/mod.rs` | optional mutating methods on the trait, gated by a capability flag |
| `src/engine/docker.rs` | implement start/stop/restart (used by both engines) |
| `src/cli.rs` | `--allow-actions` (conflicts with `--read-only`), `--engine <auto|docker|podman>` |
| `src/ui/keys.rs` | `a` action menu only when enabled; actions keys in dialog |
| `src/app/update.rs` | action result events, notice text |
| `src/error.rs` | remediation strings for rootless/permission cases |
| `docs/planning/COMPATIBILITY-MATRIX.md` | update verified rows only |
| `README.md` | prominent security section for actions |

## 8. Tasks

### Task 1: Podman discovery

**Files:** Create `src/engine/discovery.rs`; Test inline.
- [ ] Step 1: Tests `prefers_explicit_host`, `finds_rootless_socket_from_xdg`,
      `falls_back_to_run_podman`, `reports_all_candidates_when_none_work`,
      `validates_socket_file_type` (rejects a regular file).
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement ordered probing with per-candidate error collection.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 2: `PodmanEngine` over fixtures

**Files:** Create `src/engine/podman.rs`; Test `tests/podman_engine.rs`.
- [ ] Step 1: Tests `lists_rootless_containers`, `maps_compat_health_status`,
      `podman_missing_block_io_is_none_not_zero`, `podman_restart_policy_differs_but_no_spike`,
      `rootless_permission_maps_to_remediation`, `cpu_math_is_identical_to_docker`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement using the Docker transport; override only where compat differs.
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 3: Action guard (pure)

**Files:** Create `src/actions/mod.rs`; Test `tests/actions_guard.rs`.
**Interfaces:**
```rust
pub enum ActionKind { Start, Stop, Restart }
pub struct ActionRequest { pub kind: ActionKind, pub id: ContainerId, pub observed_state: ContainerState }
pub struct ActionGuard { pub request: ActionRequest, pub expires_at: TickMs }
pub fn plan(kind: ActionKind, row: &ContainerRow) -> Result<ActionRequest, ActionError>;
pub async fn execute(engine: &dyn Engine, g: &ActionGuard, now: TickMs) -> Result<ActionDone, ActionError>;
```
- [ ] Step 1: Tests `plan_rejects_invalid_transition` (start on running),
      `aborts_on_id_mismatch`, `aborts_when_state_changed_between_dialog_and_call`,
      `expired_confirmation_aborts`, `restart_is_not_retried_on_timeout`, `no_retry_on_500`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement guard (re-inspect, compare, single attempt, 10 s timeout, 30 s expiry).
- [ ] Step 4: Run — expect pass.
- [ ] Step 5: Commit.

### Task 4: Action UI (gated)

**Files:** Create `src/actions/confirm.rs`, `src/ui/overlays/actions.rs`; Modify `src/ui/keys.rs`.
- [ ] Step 1: Tests `actions_are_unreachable_without_flag` (keymap + menu constructor),
      `cancel_is_default_focus`, `dialog_shows_exact_api_call`, `confirmation_requires_second_enter`,
      `read_only_flag_conflicts_with_allow_actions` (CLI exit 2).
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement the two-step flow; render the call as `POST /containers/{id}/restart`.
- [ ] Step 4: Run — expect pass; snapshot the dialog.
- [ ] Step 5: Commit.

### Task 5: Audit trail + docs + verification matrix

**Files:** Modify `src/record/schema.rs` (add `action` kind — additive, `/1` readers skip unknown kinds), `README.md`, `PROGRESS.md`, `docs/planning/COMPATIBILITY-MATRIX.md`.
- [ ] Step 1: Test `action_is_recorded_with_kind_action_and_is_skipped_by_old_readers`.
- [ ] Step 2: Run — expect failure.
- [ ] Step 3: Implement recording of actions (who/what/when/result).
- [ ] Step 4: Manual verification: rootful Podman, rootless Podman (Linux), Docker; record results in `PROGRESS.md`; update only rows actually exercised.
- [ ] Step 5: Commit.

## 9. Architecture decisions

- Mutating methods live behind a capability flag on the engine value, not a global.
- Actions are planned from a UI row snapshot, then re-validated server-side: the UI
  cannot construct a "stop id X because I said so" call.
- Additive `action` event kind instead of bumping the schema: `/1` readers already
  skip unknown kinds by design.
- No `exec`/`delete` ever, even behind a flag: the security story stays simple.

## 10. Data structures and interfaces

`ContainerState`, `ActionKind`, `ActionRequest`, `ActionGuard`, `ActionError { InvalidTransition, IdentityChanged, Expired, Engine(EngineError) }`, `ActionDone { kind, id, at }`.

## 11. Testing requirements

Discovery order, fixture parity with Docker math, guard tests (6), UI gating tests
(5), recording of actions, plus the manual platform matrix.

## 12. Performance requirements

No change to monitoring budgets. Action round trip is user-latency bound; a 10 s
timeout is enforced and reported.

## 13. Security considerations

The core of this phase. Unreachable-without-flag, confirmation, re-validation,
no-retry, no destructive verbs, audit trail, remediation text that never suggests
privilege escalation.

## 14. Validation commands

```console
cargo fmt --all -- --check && cargo check --locked --all-targets \
  && cargo clippy --locked --all-targets -- -D warnings \
  && cargo test --locked && cargo build --locked --release
./target/release/dockpulse monitor --allow-actions --read-only   # expect exit 2
./target/release/dockpulse monitor --host unix://$XDG_RUNTIME_DIR/podman/podman.sock
```

## 15. Acceptance criteria

- [ ] Podman rootless/rootful monitoring verified on Linux (documented)
- [ ] CPU/memory math identical to Docker (fixture-tested)
- [ ] Actions unreachable without the flag; confirmation and re-validation proven by tests
- [ ] No retry for state-changing calls; no destructive verbs in the binary
- [ ] Actions appear in recordings as `action` events

## 16. Definition of done

Tasks checked; manual matrix recorded; README security section reviewed; ADR-0012
updated to `accepted` for the implemented scope.

## 17. Risks and mitigation

| Risk | Mitigation |
|------|-----------|
| Podman compat gaps (M6) | phase is post-MVP; Docker path independent; differences isolated |
| Action feature erodes read-only story | gating tests + review rule + explicit docs |
| Rootless socket variance | ordered discovery + explicit error listing candidates |
| Accidental misuse in production | confirmation default-Cancel + audit event |

## 18. Estimated development effort

5 engineer-days (discovery 1, engine 1.5, guard 1.5, UI 0.5, verification 0.5).

## 19. Exit criteria

Podman monitoring works; actions are safe by construction and by test.

## 20. Next phase dependencies

Phase 09 benchmarks the image/engine-agnostic collector; Phase 10 documents the
verified engine matrix.
