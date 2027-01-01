//! Replay scrubber overlay (`t` in demo/replay modes): a timeline bar
//! with the playhead marker, incident and gap markers, and the draft
//! position Enter will jump to. Rendering only; the reducer owns the
//! draft position in `Overlay::Scrubber`.

use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

use super::{format, theme::Theme};
use crate::app::state::AppState;
use crate::replay::PlayState;

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, theme: &Theme, pos_ms: u64) {
    if !super::non_empty(area) {
        return;
    }
    let Some(player) = &state.replay else {
        return;
    };
    let height = 6_u16.min(area.height);
    let width = area.width.saturating_sub(2);
    if width < 12 || height < 4 {
        return;
    }
    let strip = Rect {
        x: area.x + 1,
        y: area.bottom().saturating_sub(height + 1),
        width,
        height,
    };
    frame.render_widget(Clear, strip);

    let inner_w = usize::from(width.saturating_sub(2));
    let duration = player.duration_ms();
    let col = |t: u64| -> usize {
        if duration == 0 || inner_w == 0 {
            0
        } else {
            ((t as usize).saturating_mul(inner_w) / duration as usize).min(inner_w - 1)
        }
    };

    // Timeline row: '-' empty, '#' up to the draft position, '!' at
    // recorded incidents, 'g' at time gaps, '▼' at the playhead.
    let mut cells = vec!['-'; inner_w];
    let pos_col = col(pos_ms);
    for cell in cells.iter_mut().take(pos_col + 1) {
        *cell = '#';
    }
    for (at, _) in player.gaps() {
        let c = col(*at);
        if cells[c] == '-' {
            cells[c] = 'g';
        }
    }
    for incident in player.incidents() {
        let c = col(incident.t_ms);
        if cells[c] != '▼' {
            cells[c] = '!';
        }
    }
    let head_col = col(player.head_ms());
    if inner_w > 0 {
        cells[head_col] = '▼';
    }
    let bar: String = cells.into_iter().collect();

    let state_label = match player.state() {
        PlayState::Playing => "playing",
        PlayState::Paused => "paused",
        PlayState::Ended => "ended",
    };
    let mut title = format!(
        " {} / {} · {} · {} ",
        format::clock_mmss(player.head_ms()),
        format::clock_mmss(duration),
        player.speed().label(),
        state_label
    );
    if player.truncated() {
        title.push_str("· truncated ");
    }
    if player.seq_gap_count() > 0 {
        title.push_str(&format!("· gaps: {} ", player.seq_gap_count()));
    }

    let hint = if theme.ascii {
        "Left/Right +-10s, Shift +-60s, Enter jump, Esc cancel"
    } else {
        "Left/Right ±10s · Shift ±60s · Enter jump · Esc cancel"
    };
    let lines = vec![
        Line::from(Span::styled(
            format!("draft {}", format::clock_mmss(pos_ms)),
            theme.accent,
        )),
        Line::from(Span::styled(bar, theme.accent)),
        Line::from(Span::styled(hint.to_owned(), theme.dim)),
    ];
    let block = theme.block(title);
    frame.render_widget(
        Paragraph::new(lines).block(block),
        strip,
    );
}
