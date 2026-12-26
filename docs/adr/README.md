# Architecture Decision Records

Status legend: **accepted** (verified or decided), **provisional** (decision
made, assumption unverified — must be re-checked at the stated gate),
**superseded**.

| File | Title | Status | Gate |
|------|-------|--------|------|
| [0001](0001-phase-00-cli-terminal.md) | Phase 00 CLI and terminal lifecycle | accepted `[verified]` | — |
| [0002](0002-rust-primary-language.md) | Rust as the primary language (requested ADR-001) | accepted | — |
| [0003](0003-single-binary-architecture.md) | Single-binary architecture (requested ADR-002) | accepted | Phase 09 size measurement |
| [0004](0004-ratatui-crossterm.md) | Ratatui + Crossterm for the TUI (requested ADR-003) | provisional | Phase 01 version spike |
| [0005](0005-async-runtime-selection.md) | Tokio `current_thread` runtime (requested ADR-004) | provisional | Phase 09 measurement |
| [0006](0006-docker-podman-integration.md) | Docker first, Podman via the same adapter (requested ADR-005) | provisional | Phase 03 / Phase 08 |
| [0007](0007-state-ownership.md) | Single-owner state + message passing (requested ADR-006) | accepted | — |
| [0008](0008-bounded-memory.md) | Bounded memory via rings and caps (requested ADR-007) | accepted | Phase 09 soak |
| [0009](0009-incident-storage-format.md) | JSON Lines incident format (requested ADR-008) | provisional | Phase 06 freeze |
| [0010](0010-offline-replay.md) | Offline replay architecture (requested ADR-009) | accepted | Phase 06 |
| [0011](0011-performance-optimization.md) | Performance and release-optimisation strategy (requested ADR-010) | provisional | Phase 09 |
| [0012](0012-read-only-security-model.md) | Read-only by default (requested ADR-011) | accepted | Phase 08 actions |
| [0013](0013-cross-platform-distribution.md) | Cross-platform distribution (requested ADR-012) | provisional | Phase 10 |

## Why the numbering starts at 0002

`docs/adr/0001-phase-00-cli-terminal.md` was written and merged with Phase 00 and
is referenced from `README.md` and `PROGRESS.md`. Renumbering it would break those
links and rewrite recorded history. The planning request therefore maps its
`ADR-001 … ADR-012` onto files `0002 … 0013`; each new record states the requested
identifier it satisfies.

## Template used by every record

Context → Problem → Decision → Alternatives → Advantages → Disadvantages →
Consequences → Validation → Status.
