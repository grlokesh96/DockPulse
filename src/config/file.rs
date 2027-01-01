//! Configuration file discovery and TOML parsing.
//!
//! Discovery, lowest precedence first: user config
//! (`$XDG_CONFIG_HOME/dockpulse/config.toml`, `%APPDATA%\dockpulse\config.toml`
//! on Windows, `~/Library/Application Support/dockpulse/config.toml` on
//! macOS, else `~/.config/dockpulse/config.toml`), then `./dockpulse.toml`
//! in the working directory. An explicit `--config` path replaces discovery
//! and must exist. Missing discovered files are fine; malformed or
//! oversized ones are errors — never silently ignored.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{redact_message, ConfigError, MAX_CONFIG_BYTES};

/// One TOML layer as written on disk. Every field optional; unknown keys
/// are rejected at every level.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FileConfig {
    pub refresh_ms: Option<u64>,
    pub history_samples: Option<usize>,
    pub theme: Option<String>,
    pub ascii: Option<bool>,
    pub alt_screen: Option<bool>,
    pub mouse: Option<bool>,
    pub host: Option<String>,
    pub log_tail: Option<usize>,
    pub logs: Option<LogsFile>,
    pub diag: Option<DiagFile>,
    pub record: Option<RecordFile>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LogsFile {
    pub max_lines: Option<usize>,
    pub max_bytes: Option<usize>,
    pub max_line_bytes: Option<usize>,
    pub tail: Option<usize>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DiagFile {
    pub enabled: Option<bool>,
    pub enabled_rules: Option<Vec<String>>,
    pub eval_interval_ms: Option<u64>,
    pub cpu_saturation_pct: Option<f32>,
    pub cpu_recovery_pct: Option<f32>,
    pub leak_growth_pct: Option<f32>,
    pub underutilized_cpu_pct: Option<f32>,
    pub underutilized_mem_pct: Option<f32>,
    pub trackers_max: Option<usize>,
    pub timeline_max: Option<usize>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RecordFile {
    pub default_duration_secs: Option<u64>,
    pub max_bytes: Option<u64>,
    pub stats_every_ms: Option<u64>,
    pub include_logs: Option<bool>,
}

fn path_string(path: &Path) -> String {
    path.display().to_string()
}

/// The user-level config path for this platform, if a base directory is
/// available through the environment.
pub fn user_config_path(env: &dyn Fn(&str) -> Option<String>, home: Option<&Path>) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(appdata) = env("APPDATA").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(appdata).join("dockpulse").join("config.toml"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = home {
            return Some(
                home.join("Library")
                    .join("Application Support")
                    .join("dockpulse")
                    .join("config.toml"),
            );
        }
    }
    if let Some(xdg) = env("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(
            PathBuf::from(xdg).join("dockpulse").join("config.toml"),
        );
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        home.map(|h| h.join(".config").join("dockpulse").join("config.toml"))
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        let _ = home;
        None
    }
}

/// Project-level config path for a working directory.
pub fn project_config_path(cwd: &Path) -> PathBuf {
    cwd.join("dockpulse.toml")
}

/// Loads one file if present. `required` turns a missing file into an error
/// (explicit `--config`). Size-capped and parsed with unknown fields denied.
pub fn load_file(path: &Path, required: bool) -> Result<Option<FileConfig>, ConfigError> {
    let metadata = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if required {
                return Err(ConfigError::MissingFile {
                    path: path_string(path),
                });
            }
            return Ok(None);
        }
        Err(_) => {
            return Err(ConfigError::Io {
                path: path_string(path),
            })
        }
    };
    if metadata.len() > MAX_CONFIG_BYTES {
        return Err(ConfigError::TooLarge {
            path: path_string(path),
        });
    }
    let text = std::fs::read_to_string(path).map_err(|_| ConfigError::Io {
        path: path_string(path),
    })?;
    if text.len() as u64 > MAX_CONFIG_BYTES {
        return Err(ConfigError::TooLarge {
            path: path_string(path),
        });
    }
    parse_toml(&text).map(Some).map_err(|(line, reason)| ConfigError::Parse {
        path: path_string(path),
        line,
        reason,
    })
}

/// Parses TOML text into a [`FileConfig`], returning a value-free
/// `(line, reason)` pair on failure. Field names from serde's
/// unknown-field errors are preserved; quoted value text is redacted.
pub fn parse_toml(text: &str) -> Result<FileConfig, (Option<usize>, String)> {
    toml::from_str::<FileConfig>(text).map_err(|e| {
        let line = e
            .span()
            .map(|span| text[..span.start.min(text.len())].matches('\n').count() + 1);
        let reason = redact_message(e.message());
        (line, reason)
    })
}

/// Discovers and loads config layers in ascending precedence order (user,
/// then project). An explicit path short-circuits discovery.
pub fn discover_layers(
    explicit: Option<&Path>,
    cwd: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> Result<Vec<FileConfig>, ConfigError> {
    if let Some(path) = explicit {
        return Ok(load_file(path, true)?.into_iter().collect());
    }
    let mut layers = Vec::new();
    if let Some(user_path) = user_config_path(env, home) {
        if let Some(cfg) = load_file(&user_path, false)? {
            layers.push(cfg);
        }
    }
    let project_path = project_config_path(cwd);
    if let Some(cfg) = load_file(&project_path, false)? {
        layers.push(cfg);
    }
    Ok(layers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_toml_layer() {
        let cfg = parse_toml(
            "refresh_ms = 2000\ntheme = \"light\"\nhost = \"tcp://127.0.0.1:2375\"\n[logs]\nmax_lines = 250\n",
        )
        .expect("valid");
        assert_eq!(cfg.refresh_ms, Some(2000));
        assert_eq!(cfg.theme.as_deref(), Some("light"));
        assert_eq!(cfg.logs.expect("logs").max_lines, Some(250));
    }

    #[test]
    fn unknown_config_key_is_an_error() {
        let (line, reason) = parse_toml("bogus_key = 1\n").expect_err("unknown key denied");
        assert_eq!(line, Some(1));
        assert!(reason.contains("bogus_key"), "{reason}");
    }

    #[test]
    fn unknown_nested_key_is_an_error() {
        let (_, reason) =
            parse_toml("[logs]\nnope = 3\n").expect_err("nested unknown key denied");
        assert!(reason.contains("nope"), "{reason}");
    }

    #[test]
    fn malformed_toml_reports_line_without_values() {
        let (line, reason) = parse_toml("host = \"s3cret-value\n").expect_err("malformed");
        assert!(line.is_some());
        assert!(!reason.contains("s3cret-value"), "{reason}");
    }

    #[test]
    fn user_path_prefers_xdg() {
        let env = |key: &str| match key {
            "XDG_CONFIG_HOME" => Some("/xdg".to_owned()),
            _ => None,
        };
        let path = user_config_path(&env, Some(Path::new("/home/u"))).expect("path");
        #[cfg(not(any(windows, target_os = "macos")))]
        assert_eq!(path, Path::new("/xdg/dockpulse/config.toml"));
        #[cfg(any(windows, target_os = "macos"))]
        let _ = path;
    }

    #[test]
    fn missing_discovered_file_is_none_not_error() {
        let missing = Path::new("/nonexistent-dir-xyz/dockpulse.toml");
        assert!(load_file(missing, false).expect("none").is_none());
        assert!(matches!(
            load_file(missing, true),
            Err(ConfigError::MissingFile { .. })
        ));
    }
}
