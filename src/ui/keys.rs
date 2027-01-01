//! Key to action mapping. `action_for` is pure: it takes a key and the UI context
//! and returns an [`Action`]. The reducer decides what an action means.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::app::state::Panel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    pub overlay: bool,
    pub filter_input: bool,
    pub focus: Panel,
    pub replay: bool,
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
    ToggleStopped,
    ClearFilters,
    TextInput(char),
    Backspace,
    SeekBy(i64),
    TogglePlayback,
    Faster,
    Slower,
    ResetSpeed,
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
    ("t", "cycle theme: dark, light, no-color"),
    ("j / Down, k / Up", "next / previous row (or scroll logs)"),
    ("PgDn / PgUp", "page down / up"),
    ("g / Home, G / End", "first / last row (demo: start / end)"),
    ("Enter", "focus details"),
    ("l", "focus logs"),
    ("d", "focus diagnostics"),
    ("s / S", "cycle sort column / reverse direction"),
    ("/", "filter by name or image (Enter keeps, Esc cancels)"),
    ("a", "show / hide stopped containers"),
    ("x", "clear all filters"),
    ("Space", "demo: play / pause"),
    ("Left / Right", "demo: seek -10s / +10s (Shift: 60s)"),
    (", / .", "demo: slower / faster"),
    ("0", "demo: speed 1x"),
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

    if ctx.filter_input {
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
            _ => None,
        };
    }

    if ctx.replay {
        match key.code {
            KeyCode::Char(' ') => return Some(Action::TogglePlayback),
            KeyCode::Left => return Some(Action::SeekBy(if shift { -60_000 } else { -10_000 })),
            KeyCode::Right => return Some(Action::SeekBy(if shift { 60_000 } else { 10_000 })),
            KeyCode::Char(',') => return Some(Action::Slower),
            KeyCode::Char('.') => return Some(Action::Faster),
            KeyCode::Char('0') => return Some(Action::ResetSpeed),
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
        KeyCode::Char('s') => Some(Action::CycleSort),
        KeyCode::Char('S') => Some(Action::ReverseSort),
        KeyCode::Char('/') => Some(Action::StartFilter),
        KeyCode::Char('a') => Some(Action::ToggleStopped),
        KeyCode::Char('x') => Some(Action::ClearFilters),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Context = Context {
        overlay: false,
        filter_input: false,
        focus: Panel::Containers,
        replay: false,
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
            (key(KeyCode::Char('x')), MAIN, Some(Action::ClearFilters)),
            (key(KeyCode::Char(' ')), MAIN, None),
            (key(KeyCode::Char(' ')), DEMO, Some(Action::TogglePlayback)),
            (key(KeyCode::Left), DEMO, Some(Action::SeekBy(-10_000))),
            (key(KeyCode::Right), DEMO, Some(Action::SeekBy(10_000))),
            (shifted(KeyCode::Left), DEMO, Some(Action::SeekBy(-60_000))),
            (shifted(KeyCode::Right), DEMO, Some(Action::SeekBy(60_000))),
            (key(KeyCode::Char(',')), DEMO, Some(Action::Slower)),
            (key(KeyCode::Char('.')), DEMO, Some(Action::Faster)),
            (key(KeyCode::Char('0')), DEMO, Some(Action::ResetSpeed)),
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
