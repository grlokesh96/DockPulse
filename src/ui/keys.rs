//! Key to action mapping. `action_for` is pure: it takes a key and the UI context
//! and returns an [`Action`]. The reducer decides what an action means.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::app::state::Panel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    pub overlay: bool,
    pub filter_input: bool,
    /// Log search prompt open (logs panel `/` search).
    pub log_input: bool,
    pub focus: Panel,
    pub replay: bool,
    /// Replay scrubber overlay open (`t` in replay modes).
    pub scrubber: bool,
    /// Guarded lifecycle actions permitted this session
    /// (`--allow-actions` in live monitor/record; never in replay).
    /// The `A` key maps to nothing without it.
    pub allow_actions: bool,
    /// Action confirmation dialog open: keys route to its two
    /// buttons (Cancel focused by default) instead of the app.
    pub confirm_action: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `q`, `Ctrl+D`: closes an overlay first, otherwise quits.
    Quit,
    /// `Q`: quits without the overlay check.
    ForceQuit,
    /// `Ctrl+C`: always quits.
    Interrupt,
    /// `Esc`: overlay, then filter prompt, then filter, then quit.
    Escape,
    Help,
    FocusNext,
    FocusPrev,
    FocusDetails,
    FocusLogs,
    FocusDiagnostics,
    FocusIncidents,
    /// `E`: expand/collapse evidence detail in the diagnostics panel.
    ToggleDiagExpanded,
    Enter,
    Redraw,
    TogglePause,
    CycleTheme,
    Down,
    Up,
    PageDown,
    PageUp,
    Top,
    Bottom,
    CycleSort,
    ReverseSort,
    StartFilter,
    StartLogSearch,
    LogNextMatch,
    LogPrevMatch,
    ToggleLogPin,
    ToggleLogWrap,
    ToggleLogTimestamps,
    ToggleLogFreeze,
    ToggleLogStdout,
    ToggleLogStderr,
    ToggleStopped,
    ClearFilters,
    OpenFilterMenu,
    ToggleGroupCollapse,
    /// `A` (only when actions are permitted): open the guarded
    /// actions menu for the selected container.
    OpenActions,
    PrevGroup,
    NextGroup,
    /// Space/Right (forward) or Left (backward) in the filter menu.
    FilterCycle(bool),
    TextInput(char),
    Backspace,
    SeekBy(i64),
    SeekStart,
    SeekEnd,
    TogglePlayback,
    Faster,
    Slower,
    ResetSpeed,
    /// `t` in replay modes: open/close the scrubber overlay.
    ToggleScrubber,
    /// Scrubber: move the draft position.
    ScrubBy(i64),
    /// Scrubber: jump the playhead to the draft position.
    ScrubJump,
    /// `E` in replay modes: jump to the next finding.
    NextFinding,
}

/// Help overlay rows: `(keys, description)`. This list is maintained by hand beside
/// `action_for`; when a binding changes, update both. `keymap_table` pins the bindings.
pub const HELP_ROWS: &[(&str, &str)] = &[
    ("q / Ctrl+D", "quit (closes help first)"),
    ("Q / Ctrl+C", "quit immediately"),
    (
        "Esc",
        "close help, cancel filter prompt, clear filters, quit",
    ),
    ("? / F1", "toggle this help"),
    ("Tab / Shift+Tab", "next / previous panel"),
    ("R", "force a full redraw"),
    ("P", "pause / resume display updates (input stays live)"),
    ("t", "cycle theme (in replay: scrubber overlay)"),
    ("j / Down, k / Up", "next / previous row (or scroll logs)"),
    ("PgDn / PgUp", "page down / up"),
    ("g / Home, G / End", "first / last row (demo: start / end)"),
    ("Enter", "focus details"),
    ("l", "focus logs"),
    ("d", "focus diagnostics"),
    ("i", "focus incident timeline"),
    ("E", "expand evidence (in replay: next finding)"),
    ("s / S", "cycle sort column / reverse direction"),
    ("/", "filter by name or image (Enter keeps, Esc cancels)"),
    (
        "f",
        "filter menu: hide-stopped and lifecycle state (Enter applies)",
    ),
    ("z", "collapse/expand the selected compose group"),
    ("[ / ]", "previous / next compose group"),
    (
        "/ in logs",
        "search log text (case-insensitive); n/N next/prev match",
    ),
    ("p in logs", "pin/unpin the viewed log container"),
    ("w in logs", "toggle log line wrapping"),
    ("T in logs", "toggle daemon timestamps in the gutter"),
    ("o / e in logs", "toggle stdout / stderr visibility"),
    ("Space in logs", "freeze/unfreeze the log view"),
    ("a", "show / hide stopped containers"),
    (
        "A",
        "actions for selected container (start/stop/restart; needs --allow-actions)",
    ),
    ("x", "clear all filters"),
    ("Space", "replay: play / pause"),
    ("Left / Right", "replay: seek -10s / +10s (Shift: 60s)"),
    (", / .", "replay: slower / faster"),
    ("0", "replay: speed 1x"),
    ("g / Home, G / End", "replay: first / last frame"),
    ("t", "replay: scrubber (arrows move, Enter jumps)"),
    ("E", "replay: next finding"),
];

fn plain(key: &KeyEvent) -> bool {
    !key.modifiers.contains(KeyModifiers::CONTROL)
}

/// Maps a key press to an action for the given context. Releases map to nothing.
pub fn action_for(key: KeyEvent, ctx: Context) -> Option<Action> {
    if key.kind == KeyEventKind::Release {
        return None;
    }

    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    if ctrl {
        return match key.code {
            KeyCode::Char('c') => Some(Action::Interrupt),
            KeyCode::Char('d') => Some(Action::Quit),
            _ => None,
        };
    }

    if ctx.filter_input || ctx.log_input {
        return match key.code {
            KeyCode::Char(c) if plain(&key) => Some(Action::TextInput(c)),
            KeyCode::Backspace => Some(Action::Backspace),
            KeyCode::Enter => Some(Action::Enter),
            KeyCode::Esc => Some(Action::Escape),
            _ => None,
        };
    }

    match key.code {
        KeyCode::Esc => return Some(Action::Escape),
        KeyCode::F(1) => return Some(Action::Help),
        KeyCode::Tab => return Some(Action::FocusNext),
        KeyCode::BackTab => return Some(Action::FocusPrev),
        _ => {}
    }

    if ctx.scrubber {
        return match key.code {
            KeyCode::Left => Some(Action::ScrubBy(if shift { -60_000 } else { -10_000 })),
            KeyCode::Right => Some(Action::ScrubBy(if shift { 60_000 } else { 10_000 })),
            KeyCode::Char('j') | KeyCode::Down => Some(Action::ScrubBy(-10_000)),
            KeyCode::Char('k') | KeyCode::Up => Some(Action::ScrubBy(10_000)),
            KeyCode::Enter => Some(Action::ScrubJump),
            KeyCode::Char('t') => Some(Action::ToggleScrubber),
            KeyCode::Char('q') => Some(Action::Quit),
            _ => None,
        };
    }

    // Confirmation dialog: only its two buttons are reachable, and
    // Enter activates whichever is focused — Cancel by default, so a
    // stray Enter cancels instead of executing.
    if ctx.confirm_action {
        return match key.code {
            KeyCode::Enter => Some(Action::Enter),
            KeyCode::Right
            | KeyCode::Down
            | KeyCode::Char('l')
            | KeyCode::Char('j')
            | KeyCode::Char('y') => Some(Action::FilterCycle(true)),
            KeyCode::Left
            | KeyCode::Up
            | KeyCode::Char('h')
            | KeyCode::Char('k')
            | KeyCode::Char('n') => Some(Action::FilterCycle(false)),
            KeyCode::Char('q') => Some(Action::Escape),
            _ => None,
        };
    }

    if ctx.overlay {
        return match key.code {
            KeyCode::Char('q') => Some(Action::Quit),
            KeyCode::Char('?') => Some(Action::Help),
            KeyCode::Char('j') | KeyCode::Down => Some(Action::Down),
            KeyCode::Char('k') | KeyCode::Up => Some(Action::Up),
            KeyCode::PageDown => Some(Action::PageDown),
            KeyCode::PageUp => Some(Action::PageUp),
            KeyCode::Char('g') | KeyCode::Home => Some(Action::Top),
            KeyCode::Char('G') | KeyCode::End => Some(Action::Bottom),
            KeyCode::Enter => Some(Action::Enter),
            KeyCode::Char(' ') | KeyCode::Right => Some(Action::FilterCycle(true)),
            KeyCode::Left => Some(Action::FilterCycle(false)),
            _ => None,
        };
    }

    // Logs-panel keys (also active in demo replay over scripted lines).
    // Space stays with replay playback in demo mode.
    if ctx.focus == Panel::Logs {
        match key.code {
            KeyCode::Char('/') => return Some(Action::StartLogSearch),
            KeyCode::Char('n') => return Some(Action::LogNextMatch),
            KeyCode::Char('N') => return Some(Action::LogPrevMatch),
            KeyCode::Char('p') => return Some(Action::ToggleLogPin),
            KeyCode::Char('w') => return Some(Action::ToggleLogWrap),
            KeyCode::Char('T') => return Some(Action::ToggleLogTimestamps),
            KeyCode::Char('o') => return Some(Action::ToggleLogStdout),
            KeyCode::Char('e') => return Some(Action::ToggleLogStderr),
            KeyCode::Char(' ') if !ctx.replay => return Some(Action::ToggleLogFreeze),
            _ => {}
        }
    }

    if ctx.replay {
        match key.code {
            KeyCode::Char(' ') => return Some(Action::TogglePlayback),
            KeyCode::Left => return Some(Action::SeekBy(if shift { -60_000 } else { -10_000 })),
            KeyCode::Right => return Some(Action::SeekBy(if shift { 60_000 } else { 10_000 })),
            KeyCode::Char(',') => return Some(Action::Slower),
            KeyCode::Char('.') => return Some(Action::Faster),
            KeyCode::Char('0') => return Some(Action::ResetSpeed),
            KeyCode::Char('g') | KeyCode::Home => return Some(Action::SeekStart),
            KeyCode::Char('G') | KeyCode::End => return Some(Action::SeekEnd),
            KeyCode::Char('t') => return Some(Action::ToggleScrubber),
            KeyCode::Char('E') => return Some(Action::NextFinding),
            _ => {}
        }
    }

    match key.code {
        KeyCode::Char('q') => Some(Action::Quit),
        KeyCode::Char('Q') => Some(Action::ForceQuit),
        KeyCode::Char('?') => Some(Action::Help),
        KeyCode::Char('R') => Some(Action::Redraw),
        KeyCode::Char('P') => Some(Action::TogglePause),
        KeyCode::Char('t') => Some(Action::CycleTheme),
        KeyCode::Char('j') | KeyCode::Down => Some(Action::Down),
        KeyCode::Char('k') | KeyCode::Up => Some(Action::Up),
        KeyCode::PageDown => Some(Action::PageDown),
        KeyCode::PageUp => Some(Action::PageUp),
        KeyCode::Char('g') | KeyCode::Home => Some(Action::Top),
        KeyCode::Char('G') | KeyCode::End => Some(Action::Bottom),
        KeyCode::Enter => Some(Action::Enter),
        KeyCode::Char('l') => Some(Action::FocusLogs),
        KeyCode::Char('d') => Some(Action::FocusDiagnostics),
        KeyCode::Char('i') => Some(Action::FocusIncidents),
        KeyCode::Char('E') => Some(Action::ToggleDiagExpanded),
        KeyCode::Char('s') => Some(Action::CycleSort),
        KeyCode::Char('S') => Some(Action::ReverseSort),
        KeyCode::Char('/') => Some(Action::StartFilter),
        KeyCode::Char('a') => Some(Action::ToggleStopped),
        KeyCode::Char('x') => Some(Action::ClearFilters),
        KeyCode::Char('f') => Some(Action::OpenFilterMenu),
        KeyCode::Char('z') => Some(Action::ToggleGroupCollapse),
        KeyCode::Char('[') => Some(Action::PrevGroup),
        KeyCode::Char(']') => Some(Action::NextGroup),
        // Guarded actions: the key simply does not exist without
        // --allow-actions in a live session.
        KeyCode::Char('A') if ctx.allow_actions => Some(Action::OpenActions),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Context = Context {
        overlay: false,
        filter_input: false,
        log_input: false,
        focus: Panel::Containers,
        replay: false,
        scrubber: false,
        allow_actions: false,
        confirm_action: false,
    };
    const LOGS: Context = Context {
        focus: Panel::Logs,
        ..MAIN
    };
    const DEMO: Context = Context {
        replay: true,
        ..MAIN
    };
    const OVERLAY: Context = Context {
        overlay: true,
        ..MAIN
    };
    const FILTER: Context = Context {
        filter_input: true,
        ..MAIN
    };
    const SCRUBBER: Context = Context {
        overlay: true,
        replay: true,
        scrubber: true,
        ..MAIN
    };

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn shifted(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::SHIFT)
    }

    /// One assertion per documented binding (Phase 01 keymap table test).
    #[test]
    fn keymap_table() {
        let cases: Vec<(KeyEvent, Context, Option<Action>)> = vec![
            (key(KeyCode::Char('q')), MAIN, Some(Action::Quit)),
            (key(KeyCode::Char('Q')), MAIN, Some(Action::ForceQuit)),
            (ctrl('c'), MAIN, Some(Action::Interrupt)),
            (ctrl('d'), MAIN, Some(Action::Quit)),
            (key(KeyCode::Esc), MAIN, Some(Action::Escape)),
            (key(KeyCode::Char('?')), MAIN, Some(Action::Help)),
            (key(KeyCode::F(1)), MAIN, Some(Action::Help)),
            (key(KeyCode::Tab), MAIN, Some(Action::FocusNext)),
            (key(KeyCode::BackTab), MAIN, Some(Action::FocusPrev)),
            (key(KeyCode::Char('R')), MAIN, Some(Action::Redraw)),
            (key(KeyCode::Char('P')), MAIN, Some(Action::TogglePause)),
            (key(KeyCode::Char('t')), MAIN, Some(Action::CycleTheme)),
            (key(KeyCode::Char('j')), MAIN, Some(Action::Down)),
            (key(KeyCode::Down), MAIN, Some(Action::Down)),
            (key(KeyCode::Char('k')), MAIN, Some(Action::Up)),
            (key(KeyCode::Up), MAIN, Some(Action::Up)),
            (key(KeyCode::PageDown), MAIN, Some(Action::PageDown)),
            (key(KeyCode::PageUp), MAIN, Some(Action::PageUp)),
            (key(KeyCode::Char('g')), MAIN, Some(Action::Top)),
            (key(KeyCode::Home), MAIN, Some(Action::Top)),
            (key(KeyCode::Char('G')), MAIN, Some(Action::Bottom)),
            (key(KeyCode::End), MAIN, Some(Action::Bottom)),
            (key(KeyCode::Enter), MAIN, Some(Action::Enter)),
            (key(KeyCode::Char('l')), MAIN, Some(Action::FocusLogs)),
            (
                key(KeyCode::Char('d')),
                MAIN,
                Some(Action::FocusDiagnostics),
            ),
            (key(KeyCode::Char('s')), MAIN, Some(Action::CycleSort)),
            (key(KeyCode::Char('S')), MAIN, Some(Action::ReverseSort)),
            (key(KeyCode::Char('/')), MAIN, Some(Action::StartFilter)),
            (key(KeyCode::Char('a')), MAIN, Some(Action::ToggleStopped)),
            (key(KeyCode::Char('f')), MAIN, Some(Action::OpenFilterMenu)),
            (
                key(KeyCode::Char('z')),
                MAIN,
                Some(Action::ToggleGroupCollapse),
            ),
            (key(KeyCode::Char('[')), MAIN, Some(Action::PrevGroup)),
            (key(KeyCode::Char(']')), MAIN, Some(Action::NextGroup)),
            (key(KeyCode::Enter), OVERLAY, Some(Action::Enter)),
            (
                key(KeyCode::Char(' ')),
                OVERLAY,
                Some(Action::FilterCycle(true)),
            ),
            (
                key(KeyCode::Right),
                OVERLAY,
                Some(Action::FilterCycle(true)),
            ),
            (
                key(KeyCode::Left),
                OVERLAY,
                Some(Action::FilterCycle(false)),
            ),
            (key(KeyCode::Char('x')), MAIN, Some(Action::ClearFilters)),
            (key(KeyCode::Char(' ')), MAIN, None),
            (key(KeyCode::Char(' ')), DEMO, Some(Action::TogglePlayback)),
            // Logs-panel bindings (Phase 04): only while Logs is focused.
            (key(KeyCode::Char('/')), LOGS, Some(Action::StartLogSearch)),
            (key(KeyCode::Char('n')), LOGS, Some(Action::LogNextMatch)),
            (key(KeyCode::Char('N')), LOGS, Some(Action::LogPrevMatch)),
            (key(KeyCode::Char('p')), LOGS, Some(Action::ToggleLogPin)),
            (key(KeyCode::Char('w')), LOGS, Some(Action::ToggleLogWrap)),
            (
                key(KeyCode::Char('T')),
                LOGS,
                Some(Action::ToggleLogTimestamps),
            ),
            (key(KeyCode::Char('o')), LOGS, Some(Action::ToggleLogStdout)),
            (key(KeyCode::Char('e')), LOGS, Some(Action::ToggleLogStderr)),
            (key(KeyCode::Char(' ')), LOGS, Some(Action::ToggleLogFreeze)),
            // Same keys outside the logs panel keep their old meanings.
            (key(KeyCode::Char('p')), MAIN, None),
            (key(KeyCode::Char('w')), MAIN, None),
            (key(KeyCode::Char('n')), MAIN, None),
            (key(KeyCode::Left), DEMO, Some(Action::SeekBy(-10_000))),
            (key(KeyCode::Right), DEMO, Some(Action::SeekBy(10_000))),
            (shifted(KeyCode::Left), DEMO, Some(Action::SeekBy(-60_000))),
            (shifted(KeyCode::Right), DEMO, Some(Action::SeekBy(60_000))),
            (key(KeyCode::Char(',')), DEMO, Some(Action::Slower)),
            (key(KeyCode::Char('.')), DEMO, Some(Action::Faster)),
            (key(KeyCode::Char('0')), DEMO, Some(Action::ResetSpeed)),
            (key(KeyCode::Char('g')), DEMO, Some(Action::SeekStart)),
            (key(KeyCode::Home), DEMO, Some(Action::SeekStart)),
            (key(KeyCode::Char('G')), DEMO, Some(Action::SeekEnd)),
            (key(KeyCode::End), DEMO, Some(Action::SeekEnd)),
            (key(KeyCode::Char('t')), DEMO, Some(Action::ToggleScrubber)),
            (key(KeyCode::Char('E')), DEMO, Some(Action::NextFinding)),
            // Scrubber overlay bindings (Phase 06).
            (key(KeyCode::Left), SCRUBBER, Some(Action::ScrubBy(-10_000))),
            (
                shifted(KeyCode::Right),
                SCRUBBER,
                Some(Action::ScrubBy(60_000)),
            ),
            (key(KeyCode::Enter), SCRUBBER, Some(Action::ScrubJump)),
            (
                key(KeyCode::Char('t')),
                SCRUBBER,
                Some(Action::ToggleScrubber),
            ),
            (key(KeyCode::Left), MAIN, None),
            (key(KeyCode::Char('q')), OVERLAY, Some(Action::Quit)),
            (key(KeyCode::Char('j')), OVERLAY, Some(Action::Down)),
            (key(KeyCode::Char('x')), OVERLAY, None),
            (
                key(KeyCode::Char('a')),
                FILTER,
                Some(Action::TextInput('a')),
            ),
            (
                key(KeyCode::Char('q')),
                FILTER,
                Some(Action::TextInput('q')),
            ),
            (key(KeyCode::Backspace), FILTER, Some(Action::Backspace)),
            (key(KeyCode::Enter), FILTER, Some(Action::Enter)),
            (key(KeyCode::Esc), FILTER, Some(Action::Escape)),
            (ctrl('c'), FILTER, Some(Action::Interrupt)),
        ];
        for (event, ctx, expected) in cases {
            assert_eq!(action_for(event, ctx), expected, "{event:?} in {ctx:?}");
        }
    }

    #[test]
    fn release_events_are_ignored() {
        let release = KeyEvent::new_with_kind(
            KeyCode::Char('q'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        );
        assert_eq!(action_for(release, MAIN), None);
    }

    #[test]
    fn help_rows_are_documented_and_non_empty() {
        assert!(HELP_ROWS.len() >= 20);
        assert!(
            HELP_ROWS
                .iter()
                .all(|(keys, text)| !keys.is_empty() && !text.is_empty())
        );
    }
}
