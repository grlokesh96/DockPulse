# Phase 10 — CI/CD, Documentation and Release Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** ship v1.0.0 as a verifiable single binary per platform, with CI that
enforces every gate, documentation that matches reality, and an honest platform
matrix.

**Architecture:** no code architecture changes. This phase is automation,
packaging, and truth maintenance.

**Tech Stack:** GitHub Actions, `cargo-audit`, `cargo-deny`, `cargo-cyclonedx`,
`cargo-bloat`, `hyperfine`, optional `cosign`; `AGENTS.md` for agent instructions.

**Spec:** [ADR-0013](../adr/0013-cross-platform-distribution.md) ·
[SECURITY §8](../architecture/SECURITY-ARCHITECTURE.md#8-supply-chain-and-release-integrity) ·
[COMPATIBILITY-MATRIX](../planning/COMPATIBILITY-MATRIX.md) ·
[TESTING-STRATEGY §4](../planning/TESTING-STRATEGY.md#4-mandatory-quality-gates-every-pr-then-ci)

## Global Constraints

- Every workflow uses `--locked`; no `--all-features` surprises; MSRV job on 1.85.
- Release artefacts: `dockpulse-<ver>-<target>.tar.gz|.zip`, `SHA256SUMS`, SBOM,
  optional signature. No installers, no daemons, no service files.
- No release may claim a platform capability that the matrix marks `planned`.
- All five gates green on `main` before a tag.

## Review Focus

1. **A gate that can be skipped** — workflows must fail closed; pinned by
   `ci_matrix_covers_all_gates` (script check) and a deliberate failing PR test.
2. **Docs drift from behaviour** — README claims must cite a measured number or say
   "unverified"; pinned by a docs checklist in the release PR template.
3. **Supply chain gap** — pinned by `sbom_and_checksums_are_published` and
   `audit_job_fails_on_advisory`.
4. **Windows/macOS silently untested** — pinned by `matrix_marks_unverified_platforms`
   (the status table is generated from the actual run).
5. **Irreversible release mistakes** — checklist: tag only after artefacts verified,
   `SHA256SUMS` regenerated after any rebuild.

---

## 1. Objective

A reproducible release process and documentation set for v1.0.0.

## 2. Business and technical value

Distribution is the difference between "interesting repo" and "tool people use";
supply-chain artefacts make it installable in regulated environments.

## 3. Prerequisites

Phases 00–09 complete; measured budgets published.

## 4. Required skills

GitHub Actions, cross-platform builds, signing/SBOM basics, release management.

## 5. Dependencies

CI tools only. No runtime dependencies added. `AGENTS.md` and project skill
documents are written here.

## 6. Files to create

```text
.github/workflows/ci.yml           # fmt/check/clippy/test per OS, MSRV job
.github/workflows/audit.yml        # cargo audit + deny (weekly + on lockfile change)
.github/workflows/bench.yml        # benches on main + release PRs
.github/workflows/release.yml      # tag -> 4 targets -> artefacts + SBOM + sums
.github/ISSUE_TEMPLATE/{bug,feature}.md
.github/pull_request_template.md   # docs checklist + gate checklist
AGENTS.md                          # agent guardrails and pointers
docs/skills/dockpulse-implementation/SKILL.md  # project-specific agent skill
CHANGELOG.md                       # keep-a-changelog format
docs/planning/RELEASE-CHECKLIST.md
```

## 7. Files to modify

| File | Change |
|------|--------|
| `README.md` | final feature list, measured numbers, install matrix, security posture |
| `PROGRESS.md` | final per-phase status + verified platforms |
| `Cargo.toml` | `version = "1.0.0"`, `repository`, `keywords`, `categories` |
| `MASTER-PLAN.md`, `ROADMAP.md` | mark phases complete; record deferred items |
| `docs/planning/COMPATIBILITY-MATRIX.md` | statuses updated only from executed checks |

## 8. Tasks

### Task 1: CI workflow

**Files:** Create `.github/workflows/ci.yml`.
- [ ] Step 1: Matrix `ubuntu-latest`, `windows-latest`, `macos-latest` × the five gates
      (release build only on `main`/tags to keep PR time reasonable).
- [ ] Step 2: Separate `msrv` job pinned to 1.85.
- [ ] Step 3: Cache with `Swatinem/rust-cache`; `--locked` everywhere.
- [ ] Step 4: Prove failure behaviour by pushing a deliberately failing branch in a
      scratch clone (do not merge) and confirming a red check.
- [ ] Step 5: Commit.

### Task 2: Audit and policy workflows

**Files:** Create `.github/workflows/audit.yml`; add `deny.toml`.
- [ ] Step 1: `cargo audit --deny warnings`.
- [ ] Step 2: `cargo deny check` with licences (MIT/Apache-2.0/BSD/ISC/Zlib),
      duplicates denied, sources limited to crates.io.
- [ ] Step 3: Schedule weekly + run on `Cargo.lock` changes.
- [ ] Step 4: Verify the job fails on an intentionally outdated scratch dependency.
- [ ] Step 5: Commit.

### Task 3: Release workflow

**Files:** Create `.github/workflows/release.yml`, `docs/planning/RELEASE-CHECKLIST.md`.
- [ ] Step 1: Build `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`
      (cross or native runner), `x86_64-pc-windows-msvc`, `aarch64-apple-darwin`,
      `x86_64-apple-darwin`.
- [ ] Step 2: Archive with `tar.gz`/`zip`, generate `SHA256SUMS`, run `cargo cyclonedx`.
- [ ] Step 3: Optional `cosign sign-blob` keyless step, gated on availability.
- [ ] Step 4: Draft release; attach artefacts; publish only after the checklist is complete.
- [ ] Step 5: Commit.

### Task 4: Documentation truth pass

**Files:** Modify `README.md`, `PROGRESS.md`, `MASTER-PLAN.md`, `ROADMAP.md`,
`COMPATIBILITY-MATRIX.md`, `CHANGELOG.md`.
- [ ] Step 1: Replace every "target" performance claim with a measured value +
      environment, or mark `unverified`.
- [ ] Step 2: Update the platform matrix from the actual CI runs and manual checklist.
- [ ] Step 3: Write `CHANGELOG.md` 1.0.0 entry from the phase docs.
- [ ] Step 4: Remove stale TODOs; verify all relative links resolve (script).
- [ ] Step 5: Commit.

### Task 5: Agent instructions and project skill

**Files:** Create `AGENTS.md`, `docs/skills/dockpulse-implementation/SKILL.md`.
- [ ] Step 1: `AGENTS.md`: build/test commands, module invariants (single owner, no
      locks, sanitize at boundary, caps have tests), phase workflow, and rules
      (no new deps without evaluation, no destructive verbs, no `unsafe`).
- [ ] Step 2: Project skill: how to implement a phase (plan → tests → code → gates →
      `PROGRESS.md`), with a checklist.
- [ ] Step 3: Verify every link in both files resolves.
- [ ] Step 4: Commit.

### Task 6: Release rehearsal

**Files:** none (process).
- [ ] Step 1: Cut `v1.0.0-rc.1` from a branch; run the full pipeline.
- [ ] Step 2: Download artefacts on a clean machine/VM per platform; run the
      [manual checklist](../planning/COMPATIBILITY-MATRIX.md#6-manual-verification-checklist).
- [ ] Step 3: Verify `SHA256SUMS` and SBOM; record results.
- [ ] Step 4: Fix or document gaps; re-tag `v1.0.0` only when the checklist is green.
- [ ] Step 5: Announce in the repository only (no external publishing without explicit instruction).

## 9. Architecture decisions

None new; this phase *records* decisions. Two process decisions: fail-closed CI, and
"docs may not outrun measurements".

## 10. Data structures and interfaces

Workflow YAML, `deny.toml`, release artefact naming, `CHANGELOG.md` sections,
`AGENTS.md` invariants.

## 11. Testing requirements

The workflows themselves are the tests. Additionally: link checker script, artefact
verification script, and the manual platform checklist executed at least once per
Tier-1 platform.

## 12. Performance requirements

None new; the release must include the Phase 09 measured numbers and the
`cargo bloat` summary.

## 13. Security considerations

SBOM, checksums, optional signing, provenance attestation, `--locked`, audit gate,
no secrets in workflows, minimal `permissions:` per job.

## 14. Validation commands

```console
cargo fmt --all -- --check && cargo check --locked --all-targets \
  && cargo clippy --locked --all-targets -- -D warnings \
  && cargo test --locked && cargo build --locked --release
cargo audit --deny warnings && cargo deny check
cargo cyclonedx --format json --output-file dockpulse.cdx.json
sha256sum target/release/dockpulse >> SHA256SUMS
```

## 15. Acceptance criteria

- [ ] CI enforces all five gates on three OSes + MSRV
- [ ] Audit/policy jobs fail closed
- [ ] Release artefacts built, checksummed, SBOM'd, optionally signed
- [ ] Documentation contains no unmeasured claim
- [ ] Manual checklist executed on Linux; Windows/macOS status recorded honestly
- [ ] `AGENTS.md` and the project skill exist and are accurate

## 16. Definition of done

v1.0.0 tagged with verified artefacts; `PROGRESS.md` reflects reality; deferred work
listed in `ROADMAP.md`.

## 17. Risks and mitigation

| Risk | Mitigation |
|------|-----------|
| Cross-compilation surprises (aarch64 Linux) | native arm runner or documented `planned` status |
| Signing infrastructure unavailable | optional step; checksums are the baseline |
| Docs drift at the last minute | link checker + PR template checklist |
| Release tagged prematurely | rc rehearsal + checklist gate |

## 18. Estimated development effort

4 engineer-days (CI 1.5, release 1, docs 1, rehearsal 0.5).

## 19. Exit criteria

v1.0.0 published with verifiable artefacts and honest documentation.

## 20. Next phase dependencies

None — this is the last planned phase. Post-1.0 items live in
[ROADMAP.md §Deferred](../../ROADMAP.md).
