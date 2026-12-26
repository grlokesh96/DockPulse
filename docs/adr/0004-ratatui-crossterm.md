# ADR-0004: Ratatui and Crossterm for the terminal UI

Requested identifier: ADR-003 · Status: **provisional** (re-validate at Phase 01)

## Context

Phase 00 pins `ratatui = 0.29.0` (default features off, `crossterm` backend) and
`crossterm = 0.28.1` `[verified: Cargo.toml]`. Upstream has since published
Ratatui 0.30.x, where the backend lives in a separate `ratatui-crossterm` crate
that supports Crossterm 0.29 by default and 0.28 via a feature `[verified:
upstream Cargo.toml, 2026-12-26]`. crates.io was not reachable from the planning
sandbox, so exact resolved versions must be confirmed by `cargo update --dry-run`
in Phase 01.

## Problem

Which TUI stack gives immediate-mode rendering with a diffing buffer, a stable
cross-platform backend, and a small dependency footprint — and on which versions?

## Decision

Use **Ratatui** for widgets/layout/buffer diffing and **Crossterm** for terminal
control, with default features disabled. Phase 01 includes a **spike task** that
attempts the 0.30 upgrade; if it resolves cleanly on MSRV 1.85 with Crossterm
0.29 and passes the existing terminal tests, adopt it; otherwise stay on the
verified 0.29.0/0.28.1 pair. Either outcome is acceptable — the code touches only
`ratatui::{Terminal, Frame, backend::CrosstermBackend}` and a handful of widgets.

## Alternatives

| Alternative | Why not |
|-------------|---------|
| `tui-rs` (predecessor) | Unmaintained; Ratatui is its successor with the same model. |
| `cursive` / retained-mode | Retained widget trees keep per-widget state and allocate; worse fit for a 30 fps diffing loop and harder to snapshot-test. |
| `termion` backend | Not cross-platform (no Windows). |
| Raw ANSI + hand-rolled buffer | Total control over size, but re-implementing diffing, wide-char handling, and layout is weeks of work for no user-visible gain. |
| `termwiz` | Heavier; terminal-capability database is overkill. |

## Advantages

- Immediate mode: `render(&UiState)` is a pure function → deterministic
  `TestBackend` snapshots and no UI state machine.
- Buffer diffing means an idle UI writes nothing; a 1-cell change writes a few
  bytes.
- Crossterm covers Windows console, ANSI terminals, and key/modifier events
  uniformly.

## Disadvantages

- Two crates to track for CVEs and version compatibility (Ratatui's backend
  feature pins Crossterm's major).
- Wide-character/emoji handling has known rough edges; we avoid ambiguous-width
  glyphs and provide `--ascii`.
- Version churn (0.29 → 0.30 restructure) is real; pinning mitigates it.

## Consequences

- `Cargo.lock` is committed; upgrades are deliberate PRs with snapshot diffs.
- UI code must never construct `Terminal` directly (Phase 00's `TerminalOps` seam
  stays), so backend changes remain testable.
- No `ratatui` features beyond the backend: no `serde`, no `palette`, no
  `layout-cache` unless Phase 09 shows layout cost (it typically does not at this
  widget count).

## Validation

- Phase 00 `[verified]`: `Terminal::new`, `Terminal::draw`, `Frame::area`,
  `CrosstermBackend`, `event::poll/read` all used and tested.
- Phase 01: upgrade spike + snapshot tests at four breakpoints + pty smoke test.
