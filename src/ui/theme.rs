//! Colour themes and glyph tables. Severity is never conveyed by colour alone:
//! every severity has a glyph and a word.

use ratatui::{
    style::{Color, Modifier, Style},
    symbols,
    text::Line,
    widgets::Block,
};

use crate::app::state::Severity;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeKind {
    #[default]
    Dark,
    Light,
    NoColor,
}

impl ThemeKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::NoColor => "no-color",
        }
    }

    /// Cycle order for the `t` key: dark, light, no-color.
    pub const fn next(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::NoColor,
            Self::NoColor => Self::Dark,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyphs {
    pub cursor: &'static str,
    pub attention: &'static str,
    pub crit: &'static str,
    pub warn: &'static str,
    pub info: &'static str,
    pub ok: &'static str,
    pub gap: &'static str,
    pub arrow_up: &'static str,
    pub arrow_down: &'static str,
    /// Compose-group headers: expanded (members below) / collapsed.
    pub group_open: &'static str,
    pub group_closed: &'static str,
    pub infinity: &'static str,
    pub spark: [&'static str; 8],
}

pub const UNICODE_GLYPHS: Glyphs = Glyphs {
    cursor: "▸",
    attention: "⚠",
    crit: "●",
    warn: "▲",
    info: "○",
    ok: "✓",
    gap: "—",
    arrow_up: "↑",
    arrow_down: "↓",
    group_open: "▾",
    group_closed: "▸",
    infinity: "∞",
    spark: ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"],
};

pub const ASCII_GLYPHS: Glyphs = Glyphs {
    cursor: ">",
    attention: "!",
    crit: "*",
    warn: "^",
    info: "o",
    ok: "+",
    gap: "-",
    arrow_up: "^",
    arrow_down: "v",
    group_open: "v",
    group_closed: ">",
    infinity: "inf",
    spark: ["_", ".", "-", "=", "+", "*", "#", "@"],
};

const ASCII_BORDER: symbols::border::Set = symbols::border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub kind: ThemeKind,
    pub ascii: bool,
    pub glyphs: Glyphs,
    pub header: Style,
    pub accent: Style,
    pub dim: Style,
    pub selected: Style,
    pub border: Style,
    pub info: Style,
    pub warn: Style,
    pub crit: Style,
    pub ok: Style,
}

impl Theme {
    pub fn new(kind: ThemeKind, ascii: bool) -> Self {
        let glyphs = if ascii { ASCII_GLYPHS } else { UNICODE_GLYPHS };
        let plain = Style::new();
        // Selection is reverse video so it stays visible on any background.
        let selected = Style::new().add_modifier(Modifier::REVERSED);
        let bold = Style::new().add_modifier(Modifier::BOLD);
        let dim = Style::new().add_modifier(Modifier::DIM);
        match kind {
            ThemeKind::NoColor => Self {
                kind,
                ascii,
                glyphs,
                header: bold,
                accent: bold,
                dim,
                selected,
                border: plain,
                info: plain,
                warn: bold,
                crit: bold,
                ok: plain,
            },
            ThemeKind::Dark => Self {
                kind,
                ascii,
                glyphs,
                header: bold.fg(Color::Cyan),
                accent: Style::new().fg(Color::Cyan),
                dim: Style::new().fg(Color::DarkGray),
                selected,
                border: Style::new().fg(Color::Gray),
                info: Style::new().fg(Color::Blue),
                warn: Style::new().fg(Color::Yellow),
                crit: bold.fg(Color::LightRed),
                ok: Style::new().fg(Color::Green),
            },
            ThemeKind::Light => Self {
                kind,
                ascii,
                glyphs,
                header: bold.fg(Color::Blue),
                accent: Style::new().fg(Color::Blue),
                dim: Style::new().fg(Color::Gray),
                selected,
                border: Style::new().fg(Color::DarkGray),
                info: Style::new().fg(Color::Blue),
                warn: Style::new().fg(Color::Magenta),
                crit: bold.fg(Color::Red),
                ok: Style::new().fg(Color::Green),
            },
        }
    }

    pub fn has_color(&self) -> bool {
        self.kind != ThemeKind::NoColor
    }

    /// Panel block whose border is accented when the panel has focus.
    pub fn panel<'a>(&self, title: impl Into<Line<'a>>, focused: bool) -> Block<'a> {
        let style = if focused { self.accent } else { self.border };
        self.block(title).border_style(style)
    }

    /// Bordered block using ASCII borders when `--ascii` is active.
    pub fn block<'a>(&self, title: impl Into<Line<'a>>) -> Block<'a> {
        let block = Block::bordered().title(title).border_style(self.border);
        if self.ascii {
            block.border_set(ASCII_BORDER)
        } else {
            block
        }
    }

    /// Glyph, word and style for a severity.
    pub fn severity(&self, severity: Severity) -> (&'static str, &'static str, Style) {
        match severity {
            Severity::Crit => (self.glyphs.crit, "CRIT", self.crit),
            Severity::Warn => (self.glyphs.warn, "WARN", self.warn),
            Severity::Info => (self.glyphs.info, "INFO", self.info),
            Severity::Ok => (self.glyphs.ok, "OK", self.ok),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_glyph_table_is_pure_ascii() {
        let g = ASCII_GLYPHS;
        let all = [
            g.cursor,
            g.attention,
            g.crit,
            g.warn,
            g.info,
            g.ok,
            g.gap,
            g.arrow_up,
            g.arrow_down,
            g.infinity,
        ];
        for symbol in all.iter().chain(g.spark.iter()) {
            assert!(symbol.is_ascii(), "{symbol:?}");
        }
    }

    #[test]
    fn theme_cycle_visits_every_kind() {
        let mut kind = ThemeKind::Dark;
        let mut seen = Vec::new();
        for _ in 0..3 {
            seen.push(kind);
            kind = kind.next();
        }
        assert_eq!(kind, ThemeKind::Dark);
        assert_eq!(
            seen,
            vec![ThemeKind::Dark, ThemeKind::Light, ThemeKind::NoColor]
        );
    }

    #[test]
    fn severity_always_has_glyph_and_word() {
        let theme = Theme::new(ThemeKind::NoColor, false);
        for severity in [Severity::Ok, Severity::Info, Severity::Warn, Severity::Crit] {
            let (glyph, word, _) = theme.severity(severity);
            assert!(!glyph.is_empty() && !word.is_empty());
        }
    }
}
