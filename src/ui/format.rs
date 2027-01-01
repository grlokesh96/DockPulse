//! Number formatting. Locale-independent: `.` decimals, binary units with an
//! explicit `iB`, and `-` (or the theme's infinity symbol) for unknown values.

pub const KIB: u64 = 1024;
pub const MIB: u64 = KIB * 1024;
pub const GIB: u64 = MIB * 1024;

pub fn bytes(value: u64) -> String {
    if value >= GIB {
        format!("{:.1} GiB", value as f64 / GIB as f64)
    } else if value >= MIB {
        format!("{:.1} MiB", value as f64 / MIB as f64)
    } else if value >= KIB {
        format!("{:.1} KiB", value as f64 / KIB as f64)
    } else {
        format!("{value} B")
    }
}

/// Optional byte count; `-` when unavailable (never a fake zero).
pub fn opt_bytes(value: Option<u64>) -> String {
    value.map(bytes).unwrap_or_else(|| "-".to_owned())
}

pub fn percent(value: Option<f32>) -> String {
    match value {
        Some(v) if v.is_finite() => format!("{v:.1}%"),
        _ => "-".to_owned(),
    }
}

/// Bytes per second, shown as `kB/s` or `MB/s` with binary-free decimal units.
pub fn rate(value: Option<f32>) -> String {
    match value {
        Some(v) if v.is_finite() && v >= 1_000_000.0 => format!("{:.1} MB/s", v / 1_000_000.0),
        Some(v) if v.is_finite() => format!("{:.0} kB/s", v / 1_000.0),
        _ => "-".to_owned(),
    }
}

/// Compact uptime: `45s`, `12m`, `2h 5m`, `4d 2h`.
pub fn duration_ms(ms: Option<u64>) -> String {
    let Some(ms) = ms else {
        return "-".to_owned();
    };
    let seconds = ms / 1_000;
    let (minutes, hours, days) = (seconds / 60, seconds / 3_600, seconds / 86_400);
    if days > 0 {
        format!("{days}d {}h", (seconds % 86_400) / 3_600)
    } else if hours > 0 {
        format!("{hours}h {}m", (seconds % 3_600) / 60)
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{seconds}s")
    }
}

/// Simulated or session time as `mm:ss`; hours roll into minutes.
pub fn clock_mmss(ms: u64) -> String {
    let seconds = ms / 1_000;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_use_binary_units_with_explicit_suffix() {
        assert_eq!(bytes(210 * MIB), "210.0 MiB");
        assert_eq!(bytes(GIB + GIB / 2), "1.5 GiB");
        assert_eq!(bytes(512), "512 B");
    }

    #[test]
    fn unknown_values_never_render_as_zero() {
        assert_eq!(percent(None), "-");
        assert_eq!(percent(Some(f32::NAN)), "-");
        assert_eq!(rate(None), "-");
        assert_eq!(duration_ms(None), "-");
    }

    #[test]
    fn durations_pick_the_largest_sensible_unit() {
        assert_eq!(duration_ms(Some(45_000)), "45s");
        assert_eq!(duration_ms(Some(12 * 60_000)), "12m");
        assert_eq!(duration_ms(Some(2 * 3_600_000 + 5 * 60_000)), "2h 5m");
        assert_eq!(duration_ms(Some(4 * 86_400_000 + 2 * 3_600_000)), "4d 2h");
    }

    #[test]
    fn clock_is_minutes_and_seconds() {
        assert_eq!(clock_mmss(0), "00:00");
        assert_eq!(clock_mmss(252_000), "04:12");
        assert_eq!(clock_mmss(720_000), "12:00");
    }
}
