# DockPulse — Terminal UI Design

Ratatui widgets rendered into the terminal, driven by a keyboard-first,
change-driven loop. This document fixes the layout contract, the complete keymap,
colour/accessibility behaviour, and the terminal-restoration guarantees.

---

## 1. Information hierarchy

1. **Am I connected, and how stale is the data?** (header, always visible)
2. **What is the host doing?** (host strip: CPU/mem/disk/net + sparklines)
3. **Which container is the problem?** (container table, the primary surface)
4. **Why?** (details + logs + diagnostics, contextual to the selection)
5. **What happened?** (incident timeline; live or replayed)
6. **How do I act?** (footer hints, help overlay, confirmation dialogs)

## 2. Layout contract

Default allocation (matches the product requirement: host 20 %, containers 50 %,
logs/details 30 %), applied vertically in the main column:

```text
┌ DockPulse  monitor  engine:docker ●  epoch:3  sampled 100/100 (1.0s)  ⏱ 14:22:31 ┐
│ CPU ▁▂▃▅▆▇ 42%    MEM ▃▃▄▄▄ 61% (9.8/16.0 GiB)   NET ↓1.2 MB/s ↑340 kB/s   DSK 88% │
├────────────────────────────────────────────────────────────────────────────────────┤
│ CONTAINERS (sort: cpu ▾)  filter: state=running                    showing 12/100   │
│   NAME             IMAGE            STATE    CPU%   MEM       MEM%  REST  UPTIME     │
│ ▸ api-gateway      nginx:1.27       running  12.4%  210 MiB   2.1%  0     4d 2h      │
│   postgres         postgres:16.3    running   3.1%  1.4 GiB   9.0%  0     4d 2h      │
│   worker-1         app:2.4.1        running  88.2%  512 MiB   5.0%  2     12m  ⚠      │
├────────────────────────────────────────────────────────────────────────────────────┤
│ DETAILS · worker-1                         │ LOGS · worker-1        [paused]        │
│ id 3f2a9c1b4d5e  health: none              │ 14:22:29 INFO  task batch 118 done     │
│ ports 8080→80  compose: shop               │ 14:22:30 WARN  retry 3/5 latency=812ms │
│ mem limit ∞  restarts 2  exit —            │ 14:22:31 ERROR upstream timeout        │
├────────────────────────────────────────────────────────────────────────────────────┤
│ DIAGNOSTICS (2)  ● D003 memory pressure worker-1   ○ D006 2 restarts in 10m          │
├────────────────────────────────────────────────────────────────────────────────────┤
│ q quit  ? help  / filter  s sort  l logs  d diag  i incidents  a actions  ↵ details   │
└────────────────────────────────────────────────────────────────────────────────────┘
```

### Breakpoints

`ui::layout::select(width, height) -> LayoutSpec` is a pure function with tests.

| Size | Class | Structure |
|------|-------|-----------|
| `< 60 × 16` | `TooSmall` | single centred message: `terminal 52×14 too small — resize to 80×24 or press ?` (never panics) |
| `60–79 × 16–23` | `Compact` | header (1) + host strip (1) + containers (rest) + footer (1). Details/logs reachable via `↵`/`l` full-screen views. |
| `80–119 × 24–29` | `Standard` | header, host strip (2: numbers + sparklines), containers 60 %, detail/logs 40 % (stacked, one at a time), footer |
| `120–159 × 30–49` | `Wide` | header, host 20 %, containers 50 %, detail+logs 30 % side-by-side, diagnostics 3 lines, footer |
| `≥ 160 × 50` | `Large` | left column (60 %): host 20 % + containers 80 %; right column (40 %): details 40 % + logs 60 %; diagnostics 4 lines; footer with shortcuts + counters |

Vertical split uses `Constraint::Percentage` with `Constraint::Min` floors so
panels degrade in a defined order: diagnostics → host sparklines → details →
logs. Minimum readable heights: table 5 rows, logs 4 rows, details 4 rows.

## 3. Panel inventory

| Panel | Widget | Data source (read-only) | Notes |
|-------|--------|------------------------|-------|
| Header | `Paragraph` + 2 `Span`s | `EngineHealth`, `DropCounters`, `Clock` | right-aligned latency/staleness |
| Host strip | `Sparkline` (CPU, mem, net) + `LineGauge`/`Gauge` | `HostHistory` | degrades to numbers in `Compact` |
| Containers | `Table` with `TableState` | `ContainerTable` (filtered/sorted indices) | zebra rows, `▸` cursor, `⚠` severity glyph |
| Details | `Paragraph` with key/value `Line`s | selected `ContainerRow` + `ContainerInfo` | bounded key set (no raw inspect dump) |
| Logs | `Paragraph` + scroll offset | `LogStore` | `[paused] [filter:…] decode_errors:2 dropped:3` |
| Diagnostics | `List` | `DiagState` live findings | one line each: id, severity glyph, subject, one-line evidence |
| Incidents | `List`/`Table` (toggle) | `IncidentTimeline` | ordering by `t_ms`, replay shows playhead |
| Footer | `Paragraph` | `UiState` mode | context-sensitive hints (mode + overlay) |
| Help | centred `Clear` + `Paragraph` | static table | 2 columns, scrollable with `j`/`k` |
| Confirm | centred `Clear` + `Paragraph` | pending action | **Cancel is the default focus** |
| Notification | bottom-right `Paragraph`, ≤ 3 lines | `VecDeque<Notice>` (cap 8, TTL 8 s) | errors persist until acknowledged |

## 4. Rendering lifecycle

```mermaid
sequenceDiagram
  autonumber
  participant L as App loop
  participant S as UiState (&)
  participant F as ratatui::Frame
  participant B as CrosstermBackend (stdout)
  participant T as Terminal

  L->>L: needs_redraw? && frame budget elapsed
  L->>T: terminal.draw(|f| …)
  T->>F: Frame over two buffered grids
  F->>S: read selection/sort/filter/scroll (no mutation)
  F->>F: layout → widgets → cells (only dirty cells change)
  T->>B: diff vs previous buffer → ANSI writes (one flush)
  B->>T: cursor stays hidden; no cursor positioning beyond diff
  T-->>L: Result<(), io::Error>
  L->>L: on Err → fatal AppError (cleanup still runs)
```

Properties: no per-frame `Vec::new` for row data (indices precomputed on state
change, not on draw), no `unwrap` on any `Rect` arithmetic, and a forced draw on
`Resize` and on the first frame after a mode/overlay change.

## 5. Complete keymap

Global (all modes):

| Key | Action | Notes |
|-----|--------|-------|
| `q` | quit | in an overlay: closes the overlay first |
| `Q` | quit immediately (skip confirm) | never skips terminal cleanup |
| `Esc` | close overlay / clear filter / cancel confirm / quit | strict precedence order |
| `Ctrl+C` | request shutdown | same path as `q` but always flushes recording |
| `Ctrl+D` | quit (readline habit) | alias of `q` |
| `?`, `F1` | help overlay | |
| `Tab` / `Shift+Tab` | next/previous panel | cycles: containers → details → logs → diagnostics |
| `R` | force full redraw | recovery from a corrupted terminal |
| `P` | pause/resume all live updates | freezes values, keeps input live; header shows `PAUSED` |
| `Space` | pause/resume (logs panel: pause scrolling; replay: play/pause) | context-sensitive |

Monitor / container table:

| Key | Action |
|-----|--------|
| `j` `↓` | next row |
| `k` `↑` | previous row |
| `g` `Home` | first row |
| `G` `End` | last row |
| `Ctrl+D` / `Ctrl+U` | half page down / up |
| `PgDn` / `PgUp` | full page down / up |
| `↵` | open details for the selection (Compact/Large: focus details) |
| `l` | open/focus logs for the selection and start streaming |
| `[` / `]` | previous / next container while logs are open |
| `s` | cycle sort column: cpu → mem → net → blk → name → restarts → state → uptime |
| `S` | reverse sort direction |
| `f` | filter menu (state / health / compose project / text) |
| `/` | incremental text filter (activate in table or logs per focus) |
| `n` / `N` | next / previous match |
| `a` | show all containers (toggle stopped/exited) |
| `x` | clear all filters |
| `d` | toggle diagnostics panel focus |
| `i` | toggle incident timeline |
| `c` | copy-free "compose group" collapse/expand for the selected project |
| `a` (with `--allow-actions`) | open actions menu — see below |
| `t` | cycle theme: auto → dark → light → no-colour |

Logs panel:

| Key | Action |
|-----|--------|
| `j`/`k`, `PgUp`/`PgDn`, `g`/`G` | scroll |
| `Space` | pause/resume streaming for this panel |
| `/` | search (case-insensitive substring) |
| `n`/`N` | next/previous match |
| `w` | toggle line wrap |
| `v` | toggle timestamps (source timestamps vs receive time) |
| `Esc` | clear search, then leave the panel |

Replay mode (`dockpulse replay <file>`):

| Key | Action |
|-----|--------|
| `Space` | play / pause |
| `←` / `→` | seek −10 s / +10 s |
| `Shift+←` / `Shift+→` | seek −60 s / +60 s |
| `,` / `.` | speed ÷2 / ×2 (0.25× … 8×) |
| `0` | speed 1× |
| `g`/`G`/`Home`/`End` | first event / last event |
| `t` | timeline scrubber overlay (seek with `←`/`→`, `↵` to jump) |
| `i`/`d` | incident timeline / diagnostics of the replay head |
| `E` | jump to next finding (evidence navigation) |
| `q` | exit replay |

Actions (only reachable with `--allow-actions`):

| Key | Action |
|-----|--------|
| `a` | open actions menu for the selection |
| `s` | in menu: start |
| `x` | in menu: stop |
| `r` | in menu: restart |
| `↵` | confirm in dialog (Cancel focused by default; `Tab` to Confirm) |
| `Esc` | cancel |

Mouse (Phase 04, optional, behind `--mouse`): click row to select, wheel to
scroll focused panel, click panel to focus. Never required for any function.

## 6. Colour, glyphs, accessibility

- **Themes:** `Theme::dark()`, `Theme::light()`, `Theme::no_color()`, chosen by
  `--theme`, `DOCKPULSE_THEME`, config, or `auto` (auto = dark unless `COLORFGBG`
  suggests light; no terminal query is sent — that would require a round-trip and
  can hang).
- **Severity is never colour-only:** every severity has a glyph and a word —
  `● CRIT`, `▲ WARN`, `○ INFO`, `✓ OK`. `no_color` keeps glyphs and drops all
  `Modifier`/`Color` styling; this is also forced by `NO_COLOR` and
  `TERM=dumb`.
- **ASCII fallback** (`--ascii`, auto when `LANG`/`LC_ALL` is not UTF-8): replaces
  `▁▂▃▄▅▆▇█ ▸ ⚠ ● ○ ▲` with `_ . - = + * # > ! * o ^` and borders with `+-|`.
- **NaN/large-number safety:** `—` for unsupported, `∞` (ASCII `inf`) for
  unlimited, never `NaN` or `0.0%` for a missing metric.
- **Contrast:** no styling on unstyled background assumptions; the default never
  assumes the terminal background is black (important for light themes).
- **Screen-reader friendliness:** a `--no-alt-screen` flag is planned so inline
  terminals/`tmux` copy-back keep a scrollback record; `--plain` (Phase 02) emits
  one-shot text snapshots for non-interactive capture (`m` key saves a snapshot
  to stdout after exit).

## 7. States

| State | Rendering |
|-------|-----------|
| Loading (first engine probe) | table area shows `connecting to /var/run/docker.sock …` with a footer hint; host strip already live |
| Empty (no containers) | `no containers found — the daemon is reachable` + `c` compose hint |
| Empty (engine off) | `engine unavailable — monitoring host only` + remediation line |
| Degraded | header `● down (retrying 8s)`, table rows dimmed with `stale 6s` |
| Error | notification line with the error chain and a remediation sentence |
| Too small | single centred resize message |
| Paused | header `PAUSED`, footer `Space resume` |
| Replay | header shows `replay · 00:04:12 / 00:10:00 · 2×`, footer shows replay keys |

## 8. Terminal restoration (non-negotiable)

Phase 00 already implements and verifies this `[verified]`; later phases must
preserve it and extend it:

| Exit path | Mechanism | Guarantee |
|-----------|-----------|-----------|
| Normal quit (`q`) | explicit `guard.cleanup()` | reverse order: show cursor → leave alt screen → disable raw mode |
| Error mid-session | `Err` returned after `cleanup()`; error printed afterwards | no error text inside the alt screen |
| `Ctrl+C` / SIGINT | key event or signal-hook flag → quit path → cleanup | exit code 0 |
| Unwinding panic | `panic::catch_unwind` inside the guard scope; hook suppressed while alt screen is active | panic message printed after restoration |
| Partial setup failure | attempted-step tracking | every attempted step is reversed |
| Second Ctrl+C during drain | escalation flag → immediate cleanup | cleanup is never skipped, only shortened |
| `stdout` write error (e.g. pty closed) | fatal path, cleanup attempted, error to stderr | best effort; documented |

Additional rules for later phases: the alternate screen is entered **after** the
first successful layout computation (so a `TooSmall` message appears on the normal
screen and does not flash), and `--no-alt-screen` keeps the normal screen
throughout.

## 9. UI testing

- `TestBackend` renders against a fixed `Rect`; assertions read the buffer text.
- Snapshot set (per phase): `80×24`, `120×30`, `160×50`, plus `TooSmall`.
- State matrix: loading, empty, degraded, paused, replay, confirm dialog, help
  overlay, no-colour theme, ASCII mode.
- Determinism: fixed `ManualClock`, fixed mock data, no locale-dependent
  formatting (numbers use `.` decimals; bytes use binary units with an explicit
  `iB`).
- `insta` is **not** adopted initially (string assertions keep review diffs
  readable); revisit in Phase 09 if snapshot churn becomes a maintenance cost.
