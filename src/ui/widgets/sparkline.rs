//! Sparkline adapter. Ratatui's `Sparkline` has no custom glyph set, so ASCII mode
//! needs its own. Missing samples render as a gap, never as zero.

use ratatui::{buffer::Buffer, layout::Rect, style::Style, widgets::Widget};

/// Maps `value / max` to a level `0..=7`. Out-of-range values are clamped.
pub fn level(value: f32, max: f32) -> usize {
    if !value.is_finite() || max <= 0.0 {
        return 0;
    }
    let ratio = (value / max).clamp(0.0, 1.0);
    (ratio * 7.0).round() as usize
}

pub struct Spark<'a> {
    pub values: &'a [Option<f32>],
    pub max: f32,
    pub glyphs: [&'static str; 8],
    pub gap: &'static str,
    pub style: Style,
}

impl Widget for Spark<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let width = usize::from(area.width);
        let start = self.values.len().saturating_sub(width);
        let visible = &self.values[start..];
        // Right-align so the newest sample sits at the edge.
        let first_column = area.x + area.width - visible.len() as u16;
        for (offset, value) in visible.iter().enumerate() {
            let symbol = match value {
                Some(v) => self.glyphs[level(*v, self.max)],
                None => self.gap,
            };
            buf.set_stringn(first_column + offset as u16, area.y, symbol, 1, self.style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparkline_values_are_clamped_0_100() {
        assert_eq!(level(150.0, 100.0), 7);
        assert_eq!(level(-5.0, 100.0), 0);
        assert_eq!(level(100.0, 100.0), 7);
        assert_eq!(level(f32::NAN, 100.0), 0);
        assert_eq!(level(50.0, 0.0), 0);
    }

    #[test]
    fn gaps_are_drawn_with_the_gap_symbol() {
        let values = [Some(0.0), None, Some(100.0)];
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 1));
        Spark {
            values: &values,
            max: 100.0,
            glyphs: ["_", ".", "-", "=", "+", "*", "#", "@"],
            gap: "-",
            style: Style::new(),
        }
        .render(Rect::new(0, 0, 3, 1), &mut buf);
        let row: String = (0..3).map(|x| buf[(x, 0)].symbol().to_owned()).collect();
        assert_eq!(row, "_-@");
    }
}
