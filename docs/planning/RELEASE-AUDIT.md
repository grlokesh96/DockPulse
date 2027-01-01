# DockPulse v1.0.0 — release-readiness audit (Phase 10)

Source of truth: `docs/phases/PHASE-*.md` acceptance criteria, re-checked
against the code and tests on the release branch. Repo phase numbering is
used (Phase 00 foundation … Phase 09 performance); the release brief's
"Phase 01–09" maps onto repo Phases 00–09 with Phase 00 folded into
foundation. Statuses use PROGRESS.md vocabulary; "verified" means
executed in this audit (Linux x86_64 sandbox), not merely present.

| Brief phase | Repo phase | Status | Evidence / gap |
|---|---|---|---|
| 01 Foundation | 00 | Verified (Linux) | CLI exit codes, terminal restore, panic unwind pinned by tests; Windows/macOS terminal behaviour unverified at phase time |
| 01/02 Dashboard + host metrics | 01, 02 | Verified (Linux) | 96→144 tests at phase time; re-run in full suite this audit. Disk% on real mounts via mocked source (sandbox root is filtered `overlay`) |
| 03 Docker integration | 03 | Implemented, not fully verified | Fixture/MockEngine pipeline verified; **no live daemon in sandbox** — `docker stats` spot-check, daemon-stop/restart recovery and 100-container live cadence remain unverified. Opt-in ignored test: `tests/live_engine.rs` |
| 04 Logs + configuration | 04 | Implemented, live log path not fully verified | Sanitizer/stream/config suites pass; live-daemon log streaming unverified (no socket). Multi-container pinning (FR-L-09) deferred by design |
| 05 Diagnostics | 05 | Verified | D001–D010 rule/UI/scenario suites (`tests/diag_*.rs`, 51 tests) pass; golden demo timeline pinned |
| 06 Record/replay | 06 | Verified | R-1…R-15 suites `tests/record_replay.rs` + `tests/replay_offline.rs` pass. D009 mount findings are not recorded/re-derived on replay (documented limitation) |
| 07 Automation | 07 | Verified | `check`/`report` exit-code matrix, JSON/CSV golden + escaping suites pass. Live-window `report` is not implemented (documented; `report` is scoped to recordings) |
| 08 Podman + guarded actions | 08 | Implemented, live matrix not verified | Fixture mapping + guard matrix pass (49 tests at phase time). **Rootless/rootful/Podman-machine live verification outstanding** — no Podman daemon in sandbox. Revalidation is not atomic with the mutation (engine API limitation, documented) |
| 09 Performance | 09 | Partially verified | Sandbox budgets measured (`PERFORMANCE-RESULTS.md`); profile decision adopted. **2 h soak incomplete** and live-daemon legs unmeasured — recorded as re-budget/open items, not waived |
| — Release (10) | 10 | This audit | CI/audit/SBOM/packaging added on `release/phase-10-v1.0.0`; production publish is approval-gated and has **not** occurred |

## Findings that blocked a naive "all green" claim

1. **fmt/clippy had never been run on this tree** (sandbox lacked the
   binaries in Phases 03–09). First Phase 10 run: `cargo fmt --check`
   failed (389 hunks) and Clippy reported 20+ errors on the current
   toolchain. Both are fixed mechanically on this branch (formatting plus
   lint fixes; three targeted `#[allow]`s where signatures predate the
   lint). Full suite still 511 passed / 1 ignored after the fixes.
2. **Effective MSRV is 1.95, not 1.85.** Pinned `sysinfo 0.40.5` declares
   `rust-version = 1.95` (verified via `cargo metadata`). The planned
   1.85 MSRV job cannot build this lockfile, so `Cargo.toml` now declares
   1.95 and CI pins the MSRV job to 1.95. Downgrading sysinfo was rejected
   as out-of-scope dependency churn for a release-freeze phase.
3. **`docs/phases/PHASE-03/06/07/08/09` acceptance boxes were unchecked**
   in the docs despite PROGRESS.md claiming implementation. Phase 10
   verified the underlying tests pass; the live-daemon/manual items above
   remain genuinely open and are listed here rather than ticked.
4. **No `.github/` workflows, `CHANGELOG.md`, or `deny.toml` existed.**
   All three are added by Phase 10.
5. **Licence allowlist must include `Unicode-3.0`** (18 packages in the
   tree) and `Apache-2.0 WITH LLVM-exception`, neither of which appears
   in the Phase 10 spec's licence list. `deny.toml` records the evidence
   and deliberately does not allowlist `Unlicense`/`BSL-1.0` (present only
   as unchosen OR alternatives).
6. **Duplicate crate versions exist** (`syn`, `unicode-width`,
   `windows-link`, `windows-sys` — verified by `cargo deny check`).
   `cargo-deny` is configured `multiple-versions = warn` with the
   rationale in `deny.toml`; deny-on-duplicates would fail the current
   reviewed lockfile.
7. **`cargo audit --deny warnings` initially failed on 4 warnings, no
   vulnerabilities.** Remediation split by reachability:
   - `tokio 1.50.0` unsound `AsyncFd` (RUSTSEC-2026-0386): **fixed** by
     bumping the exact pin to tokio 1.55.1 (direct dep; lockfile delta
     is tokio + tokio-macros only). Full suite re-run green.
   - `lru 0.12.5` unsound ×2 and `paste 1.0.15` unmaintained (both via
     pinned ratatui 0.29): documented exceptions in `.cargo/audit.toml`
     and `deny.toml`. Rationale verified against ratatui 0.29 sources:
     the layout cache uses only `get_or_insert`/`resize`/`cap` (never
     `iter_mut`/`pop`), and `paste` is a compile-time proc-macro. The
     real fix is the ratatui 0.30 migration, a post-1.0 spike — not
     release-freeze work. Any *new* advisory still fails CI.
8. **Correcting MSRV to 1.95 surfaced 28 `collapsible_if` lints**
   (let-chain collapses are only suggested when the declared MSRV
   supports them). Clippy's machine-applicable rewrites were applied
   and the full suite re-run green; no crate-level allow was added.
9. **Version-bump fixture drift:** the report golden and the demo
   recording fixture embed `tool_version`; both are updated to 1.0.0
   (the recorded header of older user recordings is unaffected).

## Release blockers for calling v1.0.0 "verified everywhere"

- Live Docker daemon end-to-end (stats spot-check, log streaming,
  daemon stop/restart) — needs a machine with Docker.
- Live Podman rootless/rootful/Podman-machine matrix.
- Windows 11 / macOS manual terminal checklist on real hardware
  (CI build+test evidence pending the release PR's CI run).
- Phase 09 two-hour soak completion on target hardware.
- Signing: no long-lived signing certificate is configured; the publish
  workflow attempts optional keyless cosign signing of `SHA256SUMS` and
  the release notes must state the outcome truthfully.

None of these block publishing a correctly-labelled v1.0.0 whose notes
and compatibility matrix state them; they block any stronger claim.
