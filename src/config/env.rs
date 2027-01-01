//! `DOCKPULSE_*` environment layer. Documented variables only:
//! `DOCKPULSE_HOST`, `DOCKPULSE_REFRESH` (milliseconds), `DOCKPULSE_THEME`,
//! `DOCKPULSE_LOG` (recording log opt-in), `DOCKPULSE_DIAG_ENABLED`,
//! `DOCKPULSE_DIAG_RULES` (comma-separated rule ids, e.g. `D001,D004`).
//! (`NO_COLOR`/`TERM`/`COLORFGBG`
//! influence theme auto-detection in `config::merge`, and `DOCKER_HOST` is
//! consumed by endpoint resolution, not by this layer.)
//!
//! Invalid values are hard errors naming the variable — never the value.

use super::{ConfigError, ThemeChoice, merge::Layer};

fn non_empty(env: &dyn Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    env(key).filter(|v| !v.trim().is_empty())
}

fn parse_bool(raw: &str, field: &str) -> Result<bool, ConfigError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(ConfigError::Validation {
            field: field.to_owned(),
            reason: "expected a boolean (1/0, true/false, yes/no)".to_owned(),
        }),
    }
}

/// Builds the environment layer. Empty values count as unset.
pub fn env_layer(env: &dyn Fn(&str) -> Option<String>) -> Result<Layer, ConfigError> {
    let mut layer = Layer::default();

    if let Some(host) = non_empty(env, "DOCKPULSE_HOST") {
        layer.host = Some(host.trim().to_owned());
    }
    if let Some(raw) = non_empty(env, "DOCKPULSE_REFRESH") {
        let value: u64 = raw.trim().parse().map_err(|_| ConfigError::Validation {
            field: "DOCKPULSE_REFRESH".to_owned(),
            reason: "expected an integer number of milliseconds".to_owned(),
        })?;
        layer.refresh_ms = Some(value);
    }
    if let Some(raw) = non_empty(env, "DOCKPULSE_THEME") {
        layer.theme = Some(
            ThemeChoice::parse(&raw).map_err(|_| ConfigError::Validation {
                field: "DOCKPULSE_THEME".to_owned(),
                reason: "expected one of auto, dark, light, no-color".to_owned(),
            })?,
        );
    }
    if let Some(raw) = non_empty(env, "DOCKPULSE_LOG") {
        layer.record_include_logs = Some(parse_bool(&raw, "DOCKPULSE_LOG")?);
    }
    if let Some(raw) = non_empty(env, "DOCKPULSE_DIAG_ENABLED") {
        layer.diag_enabled = Some(parse_bool(&raw, "DOCKPULSE_DIAG_ENABLED")?);
    }
    if let Some(raw) = non_empty(env, "DOCKPULSE_DIAG_RULES") {
        let rules: Vec<String> = raw
            .split(',')
            .map(|r| r.trim().to_owned())
            .filter(|r| !r.is_empty())
            .collect();
        if !rules.is_empty() {
            layer.diag_enabled_rules = Some(rules);
        }
    }
    Ok(layer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_with(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn env_layer_reads_documented_variables() {
        let env = env_with(&[
            ("DOCKPULSE_HOST", "tcp://127.0.0.1:2375"),
            ("DOCKPULSE_REFRESH", "2000"),
            ("DOCKPULSE_THEME", "light"),
            ("DOCKPULSE_LOG", "true"),
        ]);
        let layer = env_layer(&env).expect("valid env");
        assert_eq!(layer.host.as_deref(), Some("tcp://127.0.0.1:2375"));
        assert_eq!(layer.refresh_ms, Some(2000));
        assert_eq!(layer.theme, Some(ThemeChoice::Light));
        assert_eq!(layer.record_include_logs, Some(true));
    }

    #[test]
    fn env_invalid_value_is_an_error_without_the_value() {
        let env = env_with(&[("DOCKPULSE_REFRESH", "banana-secret")]);
        let err = env_layer(&env).expect_err("invalid refresh");
        assert!(err.to_string().contains("DOCKPULSE_REFRESH"));
        assert!(!err.to_string().contains("banana-secret"), "{err}");
    }

    #[test]
    fn empty_env_values_are_unset() {
        let env = env_with(&[("DOCKPULSE_HOST", "  "), ("DOCKPULSE_THEME", "")]);
        let layer = env_layer(&env).expect("empty is fine");
        assert_eq!(layer, Layer::default());
    }
}
