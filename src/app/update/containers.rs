//! Table navigation, sort and filter reducers.

use crate::{
    app::{
        event::Changed,
        state::{AppState, FILTER_INPUT_CAP, Filter, Severity},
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
