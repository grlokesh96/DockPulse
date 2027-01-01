//! Configuration precedence and error contract (Phase 04 Task 5):
//! flags > DOCKPULSE_* env > ./dockpulse.toml > user config > defaults.
//! Unknown keys are errors; out-of-range values clamp with a warning;
//! invalid env values are errors that never echo the value.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use clap::Parser;
use dockpulse::cli::Cli;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "dockpulse-cfgtest-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write config");
}

struct Fixture {
    cwd: PathBuf,
    home: PathBuf,
    xdg: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let base = temp_dir(label);
        let fixture = Self {
            cwd: base.join("work"),
            home: base.join("home"),
            xdg: base.join("xdg"),
        };
        fs::create_dir_all(&fixture.cwd).expect("cwd");
        fs::create_dir_all(&fixture.home).expect("home");
        fixture
    }

    fn user_config(&self) -> PathBuf {
        self.xdg.join("dockpulse").join("config.toml")
    }

    fn project_config(&self) -> PathBuf {
        self.cwd.join("dockpulse.toml")
    }

    #[allow(clippy::type_complexity)]
    fn env(&self, extra: &[(&str, String)]) -> Box<dyn Fn(&str) -> Option<String>> {
        // XDG_CONFIG_HOME points the user layer at our temp tree on every
        // platform that consults it; HOME is the fallback base. Extra
        // pairs are copied so the closure owns everything it captures.
        let xdg = self.xdg.to_string_lossy().into_owned();
        let home = self.home.to_string_lossy().into_owned();
        let extra: Vec<(String, String)> = extra
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        Box::new(move |key| match key {
            "XDG_CONFIG_HOME" => Some(xdg.clone()),
            "HOME" => Some(home.clone()),
            _ => extra
                .iter()
                .find(|(k, _)| k.as_str() == key)
                .map(|(_, v)| v.clone()),
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(parent) = self.cwd.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }
}

#[test]
fn missing_config_is_not_an_error() {
    let fx = Fixture::new("missing");
    let cli = Cli::try_parse_from(["dockpulse"]).expect("parse");
    let (settings, warnings) = cli
        .resolved(&fx.env(&[]), &fx.cwd, Some(&fx.home))
        .expect("defaults resolve cleanly");
    assert_eq!(settings.refresh_ms, 1_000);
    assert_eq!(settings.history_samples, 60);
    assert_eq!(settings.log_tail, 200);
    assert!(
        warnings.is_empty(),
        "no warnings for defaults: {warnings:?}"
    );
}

#[test]
fn precedence_flags_beat_env_beat_project_beat_user() {
    let fx = Fixture::new("precedence");
    write(&fx.user_config(), "refresh_ms = 2000\n");
    write(&fx.project_config(), "refresh_ms = 3000\n");

    // All four layers present: the flag wins.
    let cli = Cli::try_parse_from(["dockpulse", "--refresh-ms", "5000"]).expect("parse");
    let (settings, _) = cli
        .resolved(
            &fx.env(&[("DOCKPULSE_REFRESH", "4000".into())]),
            &fx.cwd,
            Some(&fx.home),
        )
        .expect("resolve");
    assert_eq!(settings.refresh_ms, 5_000, "flag beats env/project/user");

    // No flag: env wins.
    let cli = Cli::try_parse_from(["dockpulse"]).expect("parse");
    let (settings, _) = cli
        .resolved(
            &fx.env(&[("DOCKPULSE_REFRESH", "4000".into())]),
            &fx.cwd,
            Some(&fx.home),
        )
        .expect("resolve");
    assert_eq!(settings.refresh_ms, 4_000, "env beats project/user");

    // No env: project file wins over user file.
    let (settings, _) = cli
        .resolved(&fx.env(&[]), &fx.cwd, Some(&fx.home))
        .expect("resolve");
    assert_eq!(settings.refresh_ms, 3_000, "project beats user");

    // No project file: user file remains.
    let empty_cwd = temp_dir("precedence-empty");
    let (settings, _) = cli
        .resolved(&fx.env(&[]), &empty_cwd, Some(&fx.home))
        .expect("resolve");
    assert_eq!(settings.refresh_ms, 2_000, "user beats defaults");
}

#[test]
fn unknown_config_key_is_an_error() {
    let fx = Fixture::new("unknown");
    write(&fx.project_config(), "bogus_key = 1\n");
    let cli = Cli::try_parse_from(["dockpulse"]).expect("parse");
    let err = cli
        .resolved(&fx.env(&[]), &fx.cwd, Some(&fx.home))
        .expect_err("unknown key must fail");
    let message = err.to_string();
    assert!(
        message.contains("bogus_key"),
        "error names the offending key: {message}"
    );
}

#[test]
fn oversized_config_is_rejected_at_1mib() {
    let fx = Fixture::new("oversized");
    let path = fx.cwd.join("big.toml");
    let mut content = String::from("#");
    content.push_str(&"x".repeat(1024 * 1024));
    write(&path, &content);
    let cli = Cli::try_parse_from(["dockpulse", "--config", path.to_str().expect("utf8")])
        .expect("parse");
    let err = cli
        .resolved(&fx.env(&[]), &fx.cwd, Some(&fx.home))
        .expect_err("oversized file must fail");
    assert!(
        err.to_string().contains("1 MiB"),
        "cap named in error: {err}"
    );
}

#[test]
fn out_of_range_is_clamped_with_warning() {
    let fx = Fixture::new("clamp");
    write(
        &fx.project_config(),
        "refresh_ms = 10\nhistory_samples = 99999\n",
    );
    let cli = Cli::try_parse_from(["dockpulse"]).expect("parse");
    let (settings, warnings) = cli
        .resolved(&fx.env(&[]), &fx.cwd, Some(&fx.home))
        .expect("clamps instead of failing");
    assert_eq!(settings.refresh_ms, 250, "refresh clamped to minimum");
    assert_eq!(settings.history_samples, 600, "history clamped to maximum");
    assert!(
        warnings
            .iter()
            .any(|w| w.field.contains("refresh") || w.message.contains("refresh")),
        "warning names the field: {warnings:?}"
    );
}

#[test]
fn env_invalid_value_is_exit_2() {
    // Resolution errors are what main() maps to exit code 2.
    let fx = Fixture::new("enverr");
    let cli = Cli::try_parse_from(["dockpulse"]).expect("parse");
    let err = cli
        .resolved(
            &fx.env(&[("DOCKPULSE_REFRESH", "not-a-number".into())]),
            &fx.cwd,
            Some(&fx.home),
        )
        .expect_err("invalid env value must fail resolution");
    let message = err.to_string();
    assert!(
        message.contains("DOCKPULSE_REFRESH"),
        "error names the variable: {message}"
    );
    assert!(
        !message.contains("not-a-number"),
        "error never echoes the value: {message}"
    );
}

#[test]
fn env_and_user_values_reach_settings() {
    let fx = Fixture::new("values");
    write(&fx.user_config(), "history_samples = 120\nmouse = true\n");
    let cli = Cli::try_parse_from(["dockpulse"]).expect("parse");
    let (settings, _) = cli
        .resolved(
            &fx.env(&[("DOCKPULSE_HOST", "unix:///tmp/dp-test.sock".into())]),
            &fx.cwd,
            Some(&fx.home),
        )
        .expect("resolve");
    assert_eq!(settings.history_samples, 120, "user layer applied");
    assert!(settings.mouse, "user layer mouse applied");
    assert_eq!(
        settings.docker_host.as_deref(),
        Some("unix:///tmp/dp-test.sock"),
        "env host applied"
    );
}

#[test]
fn diag_thresholds_from_toml_and_env() {
    let fx = Fixture::new("diag");
    write(
        &fx.project_config(),
        "[diag]\ncpu_saturation_pct = 80.0\nleak_growth_pct = 40.0\ntrackers_max = 9999\nenabled_rules = [\"d001\", \"D004\"]\n",
    );
    let cli = Cli::try_parse_from(["dockpulse"]).expect("parse");
    let (settings, warnings) = cli
        .resolved(&fx.env(&[]), &fx.cwd, Some(&fx.home))
        .expect("resolve");
    assert_eq!(settings.diag.cpu_saturation_pct, 80.0);
    assert_eq!(settings.diag.leak_growth_pct, 40.0);
    assert_eq!(
        settings.diag.cpu_recovery_pct, 70.0,
        "default recovery kept"
    );
    assert_eq!(settings.diag.trackers_max, 512, "clamped to the hard cap");
    assert!(
        warnings.iter().any(|w| w.field == "diag.trackers_max"),
        "clamp warns: {warnings:?}"
    );
    assert!(settings.diag.rule_enabled("D001"));
    assert!(settings.diag.rule_enabled("D004"));
    assert!(!settings.diag.rule_enabled("D003"));

    // Env rules beat the file layer (comma-separated, case-insensitive).
    let (settings2, _) = cli
        .resolved(
            &fx.env(&[("DOCKPULSE_DIAG_RULES", "d010,d002".into())]),
            &fx.cwd,
            Some(&fx.home),
        )
        .expect("resolve");
    assert!(settings2.diag.rule_enabled("D010"));
    assert!(settings2.diag.rule_enabled("D002"));
    assert!(!settings2.diag.rule_enabled("D001"));
    // File thresholds still apply under the env layer.
    assert_eq!(settings2.diag.cpu_saturation_pct, 80.0);
}

#[test]
fn diag_can_be_disabled_via_env() {
    let fx = Fixture::new("diag-off");
    let cli = Cli::try_parse_from(["dockpulse"]).expect("parse");
    let (settings, _) = cli
        .resolved(
            &fx.env(&[("DOCKPULSE_DIAG_ENABLED", "false".into())]),
            &fx.cwd,
            Some(&fx.home),
        )
        .expect("resolve");
    assert!(!settings.diag.enabled);
    assert!(!settings.diag.rule_enabled("D001"));
}
