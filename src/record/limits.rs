//! Recording bounds and validation (INCIDENT-REPLAY §3, ADR-0009).
//!
//! Every limit here is enforced, never advisory: the writer stops at
//! `max_bytes`, the reader rejects lines over 1 MiB, and the producer
//! drops (and counts) rather than ever blocking on a full queue.

use std::{
    path::{Component, Path},
    time::{SystemTime, UNIX_EPOCH},
};

/// Schema identifier written into the header and checked on open.
pub const SCHEMA: &str = "dockpulse.record/1";
/// Envelope version (`dockpulse.record/1`).
pub const SCHEMA_VERSION: u64 = 1;
/// Default recording size cap: 64 MiB.
pub const DEFAULT_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Smallest accepted `--max-bytes` (room for header + end lines).
pub const MIN_MAX_BYTES: u64 = 4 * 1024;
/// Largest accepted `--max-bytes`: 1 GiB.
pub const MAX_MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// Producer-to-writer queue capacity. `try_send` past this drops + counts.
pub const QUEUE_CAPACITY: usize = 256;
/// Writer buffer size.
pub const BUFFER_BYTES: usize = 64 * 1024;
/// Flush when at least this many bytes are buffered...
pub const FLUSH_BYTES: usize = 32 * 1024;
/// ...or when this much time passed since the last flush.
pub const FLUSH_INTERVAL_MS: u64 = 1_000;
/// Serialized events larger than this are refused by the producer.
pub const MAX_EVENT_BYTES: usize = 64 * 1024;
/// Reserve kept for the final `end` line when approaching `max_bytes`.
pub const END_RESERVE_BYTES: u64 = 512;
/// Reader: absolute line size cap (longer lines are corrupt).
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
/// Seek index cadence: one entry per interval or per event count.
pub const INDEX_INTERVAL_MS: u64 = 500;
pub const INDEX_EVENTS: u64 = 200;
/// Seek index cap (entries are small; 50k entries stay well under 1 MiB).
pub const INDEX_CAP: usize = 50_000;
/// Playback window: at most ~4 MiB of parsed events held by the player.
pub const PLAYBACK_WINDOW_BYTES: usize = 4 * 1024 * 1024;
/// Inventory is re-emitted at least this often even without changes.
pub const INVENTORY_INTERVAL_MS: u64 = 30_000;
/// Dropped-counter reports are emitted at most this often.
pub const DROPPED_REPORT_MS: u64 = 30_000;

/// Validates a `--max-bytes` value. `Err` is a user-facing message.
pub fn validate_max_bytes(value: u64) -> Result<u64, String> {
    if value < MIN_MAX_BYTES {
        Err(format!(
            "--max-bytes {value} is below the minimum {MIN_MAX_BYTES} (room for header and end lines)"
        ))
    } else if value > MAX_MAX_BYTES {
        Err(format!(
            "--max-bytes {value} exceeds the maximum {MAX_MAX_BYTES}"
        ))
    } else {
        Ok(value)
    }
}

/// Validates a recording duration in seconds. Zero/negative never starts
/// a recording that would end before its header is useful.
pub fn validate_duration_secs(value: u64) -> Result<u64, String> {
    if value == 0 {
        Err("--duration must be at least 1 second".to_owned())
    } else {
        Ok(value)
    }
}

/// Refuses recordings under system pseudo-filesystems. The check runs on
/// the path as given (the parent-directory check separately requires the
/// parent to exist), so symlinked spellings inside the tree are caught
/// only when absolute; this is defence in depth, not a sandbox.
pub fn is_forbidden_path(path: &Path) -> bool {
    let mut components = path.components();
    let first_root = matches!(components.next(), Some(Component::RootDir));
    if first_root {
        if let Some(Component::Normal(name)) = components.next() {
            return matches!(name.to_str(), Some("proc" | "sys" | "dev"));
        }
    }
    false
}

/// The parent directory must exist (we never create directories implicitly).
pub fn parent_exists(path: &Path) -> bool {
    match path.parent() {
        Some(parent) if parent.as_os_str().is_empty() => true,
        Some(parent) => parent.is_dir(),
        None => true,
    }
}

/// `dockpulse-YYYYMMDD-HHMMSS.jsonl` (UTC) under the current directory.
pub fn default_output_path(now_unix_ms: u64) -> std::path::PathBuf {
    let secs = now_unix_ms / 1_000;
    let (year, month, day, hour, minute, second) = civil_from_unix(secs);
    std::path::PathBuf::from(format!(
        "dockpulse-{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}.jsonl"
    ))
}

/// Days-from-civil conversion (Howard Hinnant's algorithm), UTC.
fn civil_from_unix(secs: u64) -> (u64, u64, u64, u64, u64, u64) {
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let (hour, minute, second) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100 + yoe / 400);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    (
        year as u64, month as u64, day as u64, hour, minute, second,
    )
}

/// Current Unix epoch milliseconds (0 before the epoch, which cannot occur
/// on any real clock; saturating anyway so recording never panics).
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Host facts for the recording header. Hostname is included only when the
/// user explicitly asked (`--include-host`); OS/arch/CPU/mem are coarse
/// environment facts needed to interpret the file later.
pub struct HostInfo {
    pub os: Option<String>,
    pub arch: Option<String>,
    pub logical_cpus: Option<u64>,
    pub mem_total: Option<u64>,
    pub hostname: Option<String>,
}

pub fn host_info(include_hostname: bool) -> HostInfo {
    HostInfo {
        os: Some(std::env::consts::OS.to_owned()),
        arch: Some(std::env::consts::ARCH.to_owned()),
        logical_cpus: std::thread::available_parallelism().ok().map(|n| n.get() as u64),
        mem_total: mem_total_bytes(),
        hostname: if include_hostname {
            hostname()
        } else {
            None
        },
    }
}

#[cfg(unix)]
fn mem_total_bytes() -> Option<u64> {
    // Linux: MemTotal in /proc/meminfo (kB). Other Unixes: unknown -> None.
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb: u64 = rest.trim().strip_suffix("kB")?.trim().parse().ok()?;
            return Some(kb * 1024);
        }
    }
    None
}

#[cfg(not(unix))]
fn mem_total_bytes() -> Option<u64> {
    None
}

#[cfg(unix)]
fn hostname() -> Option<String> {
    let text = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(not(unix))]
fn hostname() -> Option<String> {
    std::env::var("HOSTNAME").ok().filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_bytes_bounds_are_enforced() {
        assert!(validate_max_bytes(MIN_MAX_BYTES - 1).is_err());
        assert!(validate_max_bytes(MIN_MAX_BYTES).is_ok());
        assert!(validate_max_bytes(MAX_MAX_BYTES).is_ok());
        assert!(validate_max_bytes(MAX_MAX_BYTES + 1).is_err());
    }

    #[test]
    fn duration_zero_is_rejected() {
        assert!(validate_duration_secs(0).is_err());
        assert!(validate_duration_secs(1).is_ok());
    }

    #[test]
    fn system_paths_are_forbidden() {
        assert!(is_forbidden_path(Path::new("/proc/self/mem")));
        assert!(is_forbidden_path(Path::new("/sys/kernel/debug")));
        assert!(is_forbidden_path(Path::new("/dev/null")));
        assert!(!is_forbidden_path(Path::new("/home/user/rec.jsonl")));
        assert!(!is_forbidden_path(Path::new("relative/rec.jsonl")));
    }

    #[test]
    fn default_name_shape_is_stable() {
        // 2027-01-01T00:00:00Z == 1798761600
        let path = default_output_path(1_798_761_600_000);
        assert_eq!(path.to_string_lossy(), "dockpulse-20270101-000000.jsonl");
    }
}
