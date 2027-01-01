//! Application configuration: resolved once at startup into an immutable
//! [`Config`], never read again in the event loop.
//!
//! Precedence (highest first): CLI flags > `DOCKPULSE_*` environment >
//! `./dockpulse.toml` (project) > user config > built-in defaults.
//! Unknown keys in TOML are errors (`deny_unknown_fields`), files are
//! capped at 1 MiB, and no error or diagnostic ever echoes a config value
//! that could be a credential (the engine host is redacted by userinfo).

pub mod env;
pub mod file;
pub mod merge;

use std::fmt;

use crate::{logs::LogLimits, ui::theme::ThemeKind};

/// Hard size cap for any single configuration file (1 MiB).
pub const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// Theme selection before `auto` detection resolves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeChoice {
    #[default]
    Auto,
    Dark,
    Light,
    NoColor,
}

impl ThemeChoice {
    /// Parses a config/env theme word. The error never echoes the input.
    pub fn parse(raw: &str) -> Result<Self, ConfigError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "dark" => Ok(Self::Dark),
            "light" => Ok(Self::Light),
            "no-color" | "nocolor" | "no_color" => Ok(Self::NoColor),
            _ => Err(ConfigError::Validation {
                field: "theme".to_owned(),
                reason: "expected one of auto, dark, light, no-color".to_owned(),
            }),
        }
    }

    /// Resolves `auto` via `COLORFGBG`; `NO_COLOR`/`TERM=dumb` always win,
    /// matching the Phase 01 theme semantics.
    pub fn resolve(self, env: &dyn Fn(&str) -> Option<String>) -> ThemeKind {
        if env("NO_COLOR").is_some_and(|v| !v.is_empty()) || env("TERM").as_deref() == Some("dumb")
        {
            return ThemeKind::NoColor;
        }
        match self {
            Self::Dark => ThemeKind::Dark,
            Self::Light => ThemeKind::Light,
            Self::NoColor => ThemeKind::NoColor,
            Self::Auto => {
                let light_bg = env("COLORFGBG").is_some_and(|value| {
                    matches!(
                        value.rsplit(';').next().map(str::trim),
                        Some("7") | Some("15")
                    )
                });
                if light_bg {
                    ThemeKind::Light
                } else {
                    ThemeKind::Dark
                }
            }
        }
    }
}

/// Diagnostics configuration (Phase 05). Rule enablement: when
/// `enabled_rules` is empty every rule is enabled except D010, which is
/// opt-in (it must be listed explicitly); a non-empty list enables exactly
/// the listed rules. Threshold defaults mirror PRD §5.
#[derive(Debug, Clone, PartialEq)]
pub struct DiagConfig {
    pub enabled: bool,
    /// Empty means all rules enabled (except opt-in D010).
    pub enabled_rules: Vec<String>,
    /// Reducer evaluation cadence in ticks is fixed at 5; this is the
    /// wall-clock floor used to pace evaluations in live mode.
    pub eval_interval_ms: u64,
    /// D001/D002 breach threshold, percent of one core / host CPU.
    pub cpu_saturation_pct: f32,
    /// D001/D002 recovery threshold ("10 consecutive < 70 %").
    pub cpu_recovery_pct: f32,
    /// D004 least-squares growth over the window, percent.
    pub leak_growth_pct: f32,
    /// D010 ceilings: both must stay below these to count as underutilised.
    pub underutilized_cpu_pct: f32,
    pub underutilized_mem_pct: f32,
    /// Hard cap on diagnostic trackers (LRU eviction beyond this).
    pub trackers_max: usize,
    /// Bounded incident-timeline retention.
    pub timeline_max: usize,
}

impl Default for DiagConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            enabled_rules: Vec::new(),
            eval_interval_ms: 5_000,
            cpu_saturation_pct: 90.0,
            cpu_recovery_pct: 70.0,
            leak_growth_pct: 25.0,
            underutilized_cpu_pct: 5.0,
            underutilized_mem_pct: 10.0,
            trackers_max: 512,
            timeline_max: 500,
        }
    }
}

impl DiagConfig {
    /// Whether the named rule (`"D001"`..`"D010"`) is enabled. Matching is
    /// case-insensitive and ignores surrounding whitespace.
    pub fn rule_enabled(&self, rule: &str) -> bool {
        if !self.enabled {
            return false;
        }
        let wanted = rule.trim().to_ascii_uppercase();
        if self.enabled_rules.is_empty() {
            // D010 is opt-in only.
            return wanted != "D010";
        }
        self.enabled_rules
            .iter()
            .any(|r| r.trim().eq_ignore_ascii_case(&wanted))
    }
}

/// Incident-recording configuration (consumed by Phase 06; parsed now).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordConfig {
    pub default_duration_secs: u64,
    pub max_bytes: u64,
    pub stats_every_ms: u64,
    pub include_logs: bool,
}

impl Default for RecordConfig {
    fn default() -> Self {
        Self {
            default_duration_secs: 300,
            max_bytes: 64 * 1024 * 1024,
            stats_every_ms: 1_000,
            include_logs: false,
        }
    }
}

/// Fully resolved application configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Host/container sampling interval (already clamped to 250..=60_000).
    pub refresh_ms: u64,
    pub history_samples: usize,
    pub theme: ThemeKind,
    pub ascii: bool,
    pub alt_screen: bool,
    pub mouse: bool,
    /// Engine endpoint override (`None` = $DOCKER_HOST / platform socket).
    pub host: Option<String>,
    /// Backlog lines requested when a log stream starts.
    pub log_tail: usize,
    pub log_limits: LogLimits,
    pub diag: DiagConfig,
    pub record: RecordConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            refresh_ms: 1_000,
            history_samples: 60,
            theme: ThemeKind::Dark,
            ascii: false,
            alt_screen: true,
            mouse: false,
            host: None,
            log_tail: 200,
            log_limits: LogLimits::default(),
            diag: DiagConfig::default(),
            record: RecordConfig::default(),
        }
    }
}

impl Config {
    /// Operator-safe summary for diagnostics: field names and sane context,
    /// with the engine host redacted (userinfo never shown).
    pub fn describe(&self) -> String {
        let host = match &self.host {
            Some(raw) => match crate::engine::endpoint::Endpoint::parse(raw) {
                Ok(endpoint) => endpoint.describe(),
                Err(_) => "<redacted>".to_owned(),
            },
            None => "<default>".to_owned(),
        };
        format!(
            "refresh_ms={} history_samples={} theme={} ascii={} alt_screen={} mouse={} host={} log_tail={} log_limits={{max_lines={},max_bytes={},max_line_bytes={}}} diag.enabled={} record.include_logs={}",
            self.refresh_ms,
            self.history_samples,
            self.theme.label(),
            self.ascii,
            self.alt_screen,
            self.mouse,
            host,
            self.log_tail,
            self.log_limits.max_lines,
            self.log_limits.max_bytes,
            self.log_limits.max_line_bytes,
            self.diag.enabled,
            self.record.include_logs,
        )
    }
}

/// A non-fatal configuration problem (clamped value): shown to the operator
/// at startup, never silently swallowed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub field: String,
    pub message: String,
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "config warning: {}: {}", self.field, self.message)
    }
}

/// Configuration failure. Messages name the field/file but never contain
/// configuration values (which may include credentials).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// A file that must exist (explicit `--config`) does not.
    MissingFile { path: String },
    /// A file exceeded the 1 MiB cap.
    TooLarge { path: String },
    /// I/O failure reading a config file.
    Io { path: String },
    /// TOML syntax/schema failure at a line (reason is value-free).
    Parse {
        path: String,
        line: Option<usize>,
        reason: String,
    },
    /// A field value failed validation.
    Validation { field: String, reason: String },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingFile { path } => write!(f, "config file not found: {path}"),
            Self::TooLarge { path } => {
                write!(f, "config file too large (1 MiB cap): {path}")
            }
            Self::Io { path } => write!(f, "could not read config file: {path}"),
            Self::Parse { path, line, reason } => match line {
                Some(line) => write!(f, "invalid config {path} (line {line}): {reason}"),
                None => write!(f, "invalid config {path}: {reason}"),
            },
            Self::Validation { field, reason } => {
                write!(f, "invalid configuration: {field}: {reason}")
            }
        }
    }
}

impl std::error::Error for ConfigError {}

/// Strips double-quoted substrings from a parser message (they may contain
/// offending values); backticked field names are preserved.
pub(crate) fn redact_message(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '"' {
            out.push_str("\"…\"");
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_redacts_host_credentials() {
        let config = Config {
            host: Some("tcp://user:s3cret@127.0.0.1:2375".to_owned()),
            ..Config::default()
        };
        let shown = config.describe();
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(shown.contains("127.0.0.1:2375"), "{shown}");
    }

    #[test]
    fn parse_errors_never_echo_values() {
        let err = ThemeChoice::parse("hunter2-secret-value").expect_err("invalid theme");
        assert!(!err.to_string().contains("hunter2"));
    }
}
