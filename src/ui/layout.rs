//! Layout contract from TERMINAL-UI-DESIGN §2. `select` is pure: it returns
//! rectangles and never touches a terminal. Every panel is optional; absent
//! panels get a zero-size rectangle.

use ratatui::layout::{Constraint, Layout, Rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SizeClass {
    TooSmall,
    Compact,
    Standard,
    Wide,
    Large,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Areas {
    pub header: Rect,
    pub host: Rect,
    pub table: Rect,
    /// Details (Wide/Large), or the single lower panel (Standard).
    pub details: Rect,
    pub logs: Rect,
    pub diagnostics: Rect,
    pub footer: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutSpec {
    pub class: SizeClass,
    pub areas: Areas,
}

/// The class is the smaller of the width-based and height-based classes, so a
/// 160x30 terminal is `Wide`, not `Large`.
pub fn class_for(width: u16, height: u16) -> SizeClass {
    let by_width = match width {
        0..=59 => SizeClass::TooSmall,
        60..=79 => SizeClass::Compact,
        80..=119 => SizeClass::Standard,
        120..=159 => SizeClass::Wide,
        _ => SizeClass::Large,
    };
    let by_height = match height {
        0..=15 => SizeClass::TooSmall,
        16..=23 => SizeClass::Compact,
        24..=29 => SizeClass::Standard,
        30..=49 => SizeClass::Wide,
        _ => SizeClass::Large,
    };
    by_width.min(by_height)
}

pub fn select(width: u16, height: u16) -> LayoutSpec {
    let class = class_for(width, height);
    let full = Rect::new(0, 0, width, height);
    let areas = match class {
        SizeClass::TooSmall => Areas::default(),
        SizeClass::Compact => {
            let [header, host, table, footer] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(3),
                Constraint::Length(1),
            ])
            .areas(full);
            Areas {
                header,
                host,
                table,
                footer,
                ..Areas::default()
            }
        }
        SizeClass::Standard => {
            let [header, host, table, lower, footer] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(4),
                Constraint::Fill(3),
                Constraint::Fill(2),
                Constraint::Length(1),
            ])
            .areas(full);
            Areas {
                header,
                host,
                table,
                details: lower,
                footer,
                ..Areas::default()
            }
        }
        SizeClass::Wide => {
            let [header, host, table, lower, diagnostics, footer] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Fill(2),
                Constraint::Fill(5),
                Constraint::Fill(3),
                Constraint::Length(3),
                Constraint::Length(1),
            ])
            .areas(full);
            let [details, logs] =
                Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .areas(lower);
            Areas {
                header,
                host,
                table,
                details,
                logs,
                diagnostics,
                footer,
            }
        }
        SizeClass::Large => {
            let [header, body, diagnostics, footer] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Fill(1),
                Constraint::Length(4),
                Constraint::Length(1),
            ])
            .areas(full);
            let [left, right] =
                Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)])
                    .areas(body);
            let [host, table] =
                Layout::vertical([Constraint::Fill(1), Constraint::Fill(4)]).areas(left);
            let [details, logs] =
                Layout::vertical([Constraint::Fill(2), Constraint::Fill(3)]).areas(right);
            Areas {
                header,
                host,
                table,
                details,
                logs,
                diagnostics,
                footer,
            }
        }
    };
    LayoutSpec { class, areas }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_80x24_as_standard() {
        assert_eq!(select(80, 24).class, SizeClass::Standard);
    }

    #[test]
    fn classifies_120x30_as_wide() {
        assert_eq!(select(120, 30).class, SizeClass::Wide);
    }

    #[test]
    fn classifies_160x50_as_large() {
        assert_eq!(select(160, 50).class, SizeClass::Large);
    }

    #[test]
    fn classifies_40x12_as_too_small() {
        assert_eq!(select(40, 12).class, SizeClass::TooSmall);
    }

    #[test]
    fn class_uses_the_smaller_dimension() {
        assert_eq!(class_for(160, 30), SizeClass::Wide);
        assert_eq!(class_for(120, 50), SizeClass::Wide);
        assert_eq!(class_for(59, 50), SizeClass::TooSmall);
        assert_eq!(class_for(200, 15), SizeClass::TooSmall);
    }

    #[test]
    fn layout_never_panics_for_small_sizes() {
        // Boundary values around every breakpoint, rather than an exhaustive sweep.
        let widths = [0u16, 1, 2, 59, 60, 79, 80, 119, 120, 159, 160, 300];
        let heights = [0u16, 1, 15, 16, 23, 24, 29, 30, 49, 50, 100];
        for &width in &widths {
            for &height in &heights {
                let spec = select(width, height);
                if spec.class == SizeClass::TooSmall {
                    assert_eq!(spec.areas, Areas::default());
                }
            }
        }
    }

    #[test]
    fn panels_stay_inside_the_terminal() {
        for &(width, height) in &[(80u16, 24u16), (120, 30), (160, 50), (60, 16)] {
            let spec = select(width, height);
            let bounds = Rect::new(0, 0, width, height);
            for rect in [
                spec.areas.header,
                spec.areas.host,
                spec.areas.table,
                spec.areas.details,
                spec.areas.logs,
                spec.areas.diagnostics,
                spec.areas.footer,
            ] {
                if rect.width == 0 || rect.height == 0 {
                    continue;
                }
                assert!(
                    rect.x + rect.width <= bounds.width,
                    "{rect:?} in {bounds:?}"
                );
                assert!(
                    rect.y + rect.height <= bounds.height,
                    "{rect:?} in {bounds:?}"
                );
            }
        }
    }

    #[test]
    fn wide_layout_uses_the_documented_allocation() {
        let spec = select(120, 30);
        assert!(spec.areas.details.width > 0 && spec.areas.logs.width > 0);
        assert!(spec.areas.table.height > spec.areas.host.height);
        assert_eq!(spec.areas.diagnostics.height, 3);
    }
}
