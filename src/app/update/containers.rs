//! Table navigation, sort and filter reducers.

use crate::{
    app::{
        event::Changed,
        state::{AppState, ContainerState, FILTER_INPUT_CAP, Filter, Overlay, Severity},
    },
    ui::keys::Action,
};

/// Rows moved by PgUp/PgDn.
pub const PAGE: usize = 10;

pub fn navigate(state: &mut AppState, action: Action) -> Changed {
    let table = &mut state.containers;
    match action {
        Action::Down => table.select_next(),
        Action::Up => table.select_prev(),
        Action::PageDown => table.page_down(PAGE),
        Action::PageUp => table.page_up(PAGE),
        Action::Top => table.select_first(),
        Action::Bottom => table.select_last(),
        _ => return Changed::NONE,
    }
    Changed::REDRAW
}

pub fn cycle_sort(state: &mut AppState) -> Changed {
    state.containers.cycle_sort();
    Changed::REDRAW
}

pub fn reverse_sort(state: &mut AppState) -> Changed {
    state.containers.reverse_sort();
    Changed::REDRAW
}

pub fn toggle_stopped(state: &mut AppState) -> Changed {
    let mut filter = state.containers.filter().clone();
    filter.hide_stopped = !filter.hide_stopped;
    let message = if filter.hide_stopped {
        "hiding stopped containers"
    } else {
        "showing stopped containers"
    };
    state.containers.set_filter(filter);
    state.notify(message, Severity::Info);
    Changed::REDRAW
}

pub fn clear_filters(state: &mut AppState) -> Changed {
    state.containers.set_filter(Filter::default());
    state.ui.filter_input = None;
    state.ui.filter_previous.clear();
    state.notify("filters cleared", Severity::Info);
    Changed::REDRAW
}

/// Opens the `/` prompt. The current filter text is kept so Esc can restore it.
pub fn start_filter(state: &mut AppState) -> Changed {
    let current = state.containers.filter().text.clone();
    state.ui.filter_previous = current.clone();
    state.ui.filter_input = Some(current);
    Changed::REDRAW
}

/// Incremental: every keystroke re-filters the table.
pub fn text_input(state: &mut AppState, c: char) -> Changed {
    let Some(input) = state.ui.filter_input.as_mut() else {
        return Changed::NONE;
    };
    if input.chars().count() >= FILTER_INPUT_CAP {
        return Changed::NONE;
    }
    input.push(c);
    apply_input(state)
}

pub fn backspace(state: &mut AppState) -> Changed {
    let Some(input) = state.ui.filter_input.as_mut() else {
        return Changed::NONE;
    };
    input.pop();
    apply_input(state)
}

fn apply_input(state: &mut AppState) -> Changed {
    let text = state.ui.filter_input.clone().unwrap_or_default();
    let mut filter = state.containers.filter().clone();
    filter.text = text;
    state.containers.set_filter(filter);
    Changed::REDRAW
}

pub fn submit_filter(state: &mut AppState) -> Changed {
    state.ui.filter_input = None;
    state.ui.filter_previous.clear();
    let text = state.containers.filter().text.clone();
    if !text.is_empty() {
        state.notify(format!("filter: {text}"), Severity::Info);
    }
    Changed::REDRAW
}

pub fn cancel_filter(state: &mut AppState) -> Changed {
    let previous = std::mem::take(&mut state.ui.filter_previous);
    state.ui.filter_input = None;
    let mut filter = state.containers.filter().clone();
    filter.text = previous;
    state.containers.set_filter(filter);
    Changed::REDRAW
}

/// Rows in the filter menu (`f`): hide-stopped toggle, lifecycle state cycle.
pub const FILTER_MENU_ROWS: u8 = 2;

/// `]` / `[`: jump between compose groups.
pub fn next_group(state: &mut AppState) -> Changed {
    state.containers.select_next_group();
    Changed::REDRAW
}

pub fn prev_group(state: &mut AppState) -> Changed {
    state.containers.select_prev_group();
    Changed::REDRAW
}

/// `z`: collapse/expand the selected row's compose group.
pub fn toggle_group_collapse(state: &mut AppState) -> Changed {
    match state.containers.toggle_group_collapse() {
        Some((project, collapsed)) => {
            state.notify(
                if collapsed {
                    format!("collapsed group {project}")
                } else {
                    format!("expanded group {project}")
                },
                Severity::Info,
            );
            Changed::REDRAW
        }
        None => Changed::NONE,
    }
}

/// Opens the `f` filter menu seeded from the applied filter. Edits are a
/// draft on the overlay until Enter applies them.
pub fn open_filter_menu(state: &mut AppState) -> Changed {
    let filter = state.containers.filter();
    state.ui.overlay = Some(Overlay::Filter {
        cursor: 0,
        hide_stopped: filter.hide_stopped,
        state: filter.state,
    });
    Changed::REDRAW
}

/// Menu cursor movement (routed from `navigate` while the menu is open).
pub fn filter_menu_nav(state: &mut AppState, action: Action) -> Changed {
    let Some(Overlay::Filter {
        cursor,
        hide_stopped,
        state: want,
    }) = state.ui.overlay
    else {
        return Changed::NONE;
    };
    let next = match action {
        Action::Down | Action::PageDown | Action::Bottom => (cursor + 1).min(FILTER_MENU_ROWS - 1),
        Action::Up | Action::PageUp | Action::Top => cursor.saturating_sub(1),
        _ => cursor,
    };
    if next == cursor {
        return Changed::NONE;
    }
    state.ui.overlay = Some(Overlay::Filter {
        cursor: next,
        hide_stopped,
        state: want,
    });
    Changed::REDRAW
}

/// State choices in cycle order (`Any` first, then lifecycle states).
const MENU_STATES: [Option<ContainerState>; 11] = [
    None,
    Some(ContainerState::Running),
    Some(ContainerState::Restarting),
    Some(ContainerState::Paused),
    Some(ContainerState::Exited),
    Some(ContainerState::Created),
    Some(ContainerState::Dead),
    Some(ContainerState::Starting),
    Some(ContainerState::Stopping),
    Some(ContainerState::Removing),
    Some(ContainerState::Unknown),
];

/// Space/Right/Left in the filter menu: toggle the row or cycle its value.
pub fn filter_menu_cycle(state: &mut AppState, forward: bool) -> Changed {
    let Some(Overlay::Filter {
        cursor,
        hide_stopped,
        state: want,
    }) = state.ui.overlay
    else {
        return Changed::NONE;
    };
    let (hide_stopped, want) = match cursor {
        0 => (!hide_stopped, want),
        _ => {
            let pos = MENU_STATES.iter().position(|s| *s == want).unwrap_or(0);
            let len = MENU_STATES.len();
            let next = if forward {
                (pos + 1) % len
            } else {
                (pos + len - 1) % len
            };
            (hide_stopped, MENU_STATES[next])
        }
    };
    state.ui.overlay = Some(Overlay::Filter {
        cursor,
        hide_stopped,
        state: want,
    });
    Changed::REDRAW
}

/// Enter in the filter menu: apply the draft (text criterion preserved).
pub fn apply_filter_menu(state: &mut AppState) -> Changed {
    let Some(Overlay::Filter {
        hide_stopped,
        state: want,
        ..
    }) = state.ui.overlay
    else {
        return Changed::NONE;
    };
    let mut filter = state.containers.filter().clone();
    filter.hide_stopped = hide_stopped;
    filter.state = want;
    state.containers.set_filter(filter);
    state.ui.overlay = None;
    Changed::REDRAW
}

#[cfg(test)]
mod tests {
    use crate::{
        app::{
            event::AppEvent,
            state::{AppState, FILTER_INPUT_CAP, Filter},
            update::update,
        },
        cli::{Mode, Settings},
        ui::theme::ThemeKind,
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn monitor() -> AppState {
        AppState::new(Settings {
            mode: Mode::Monitor,
            theme: ThemeKind::Dark,
            ascii: false,
            alt_screen: true,
            refresh_ms: 1_000,
            docker_host: None,
            mouse: false,
            history_samples: 60,
            log_tail: 200,
            log_limits: crate::logs::LogLimits::default(),
            diag: crate::config::DiagConfig::default(),
            record: crate::config::RecordConfig::default(),
            record_runtime: None,
            replay_runtime: None,
            demo_speed: None,
            allow_actions: false,
            engine: crate::engine::discovery::EngineKind::Auto,
        })
    }

    fn press(state: &mut AppState, code: KeyCode) {
        update(
            state,
            AppEvent::Input(KeyEvent::new(code, KeyModifiers::NONE)),
        );
    }

    #[test]
    fn filter_prompt_is_incremental_and_cancel_restores() {
        let mut state = monitor();
        state.containers.set_filter(Filter {
            text: "keep".into(),
            hide_stopped: false,
            state: None,
        });
        press(&mut state, KeyCode::Char('/'));
        press(&mut state, KeyCode::Char('x'));
        assert_eq!(state.containers.filter().text, "keepx");
        press(&mut state, KeyCode::Esc);
        assert_eq!(state.containers.filter().text, "keep");
        assert!(state.ui.filter_input.is_none());
    }

    #[test]
    fn filter_prompt_input_is_capped() {
        let mut state = monitor();
        press(&mut state, KeyCode::Char('/'));
        for _ in 0..(FILTER_INPUT_CAP * 2) {
            press(&mut state, KeyCode::Char('z'));
        }
        assert_eq!(
            state.ui.filter_input.as_ref().map(String::len),
            Some(FILTER_INPUT_CAP)
        );
    }

    #[test]
    fn backspace_edits_the_prompt() {
        let mut state = monitor();
        press(&mut state, KeyCode::Char('/'));
        press(&mut state, KeyCode::Char('a'));
        press(&mut state, KeyCode::Char('b'));
        press(&mut state, KeyCode::Backspace);
        assert_eq!(state.ui.filter_input.as_deref(), Some("a"));
    }
}
