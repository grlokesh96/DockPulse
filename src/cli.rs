use clap::{Parser, Subcommand, ValueEnum};

use crate::ui::theme::ThemeKind;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Monitor,
    Demo,
}

impl Mode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Monitor => "monitor",
            Self::Demo => "demo",
        }
    }

    pub const fn command(self) -> &'static str {
        match self {
            Self::Monitor => "dockpulse monitor",
            Self::Demo => "dockpulse demo",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, ValueEnum)]
pub enum ThemeArg {
    #[default]
    Auto,
    Dark,
    Light,
    NoColor,
}

#[derive(Debug, Parser)]
#[command(
    name = "dockpulse",
    version,
    about = "Lightweight local terminal monitoring",
    disable_help_subcommand = true
)]
pub struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Colour theme. `auto` uses dark unless the terminal advertises a light background.
    #[arg(long, global = true, value_enum, default_value_t = ThemeArg::Auto)]
    pub theme: ThemeArg,

    /// Use ASCII glyphs and borders. Also automatic when the locale is not UTF-8.
    #[arg(long, global = true)]
    pub ascii: bool,

    /// Keep the normal screen (no alternate screen buffer).
    #[arg(long, global = true)]
    pub no_alt_screen: bool,

    /// Accepted for forward compatibility; no effect until mouse support lands.
    #[arg(long, global = true)]
    pub mouse: bool,

    /// Reserved for plain-text output; no effect yet.
    #[arg(long, global = true)]
    pub plain: bool,

    /// Host sampling interval in milliseconds (monitor mode; minimum 250).
    #[arg(long, global = true, value_parser = clap::value_parser!(u64).range(250..=60_000), default_value_t = 1_000)]
    pub refresh_ms: u64,

    /// Container engine endpoint, e.g. unix:///run/user/1000/docker.sock or tcp://127.0.0.1:2375.
    /// Defaults to $DOCKER_HOST, then the platform socket.
    #[arg(long, global = true)]
    pub docker_host: Option<String>,
}

#[derive(Clone, Copy, Debug, Subcommand)]
enum Commands {
    /// Monitor local host and container workloads (default).
    Monitor,
    /// Play the deterministic, offline demo scenario.
    Demo,
}

/// Resolved runtime settings. Built from the CLI plus an environment lookup, so
/// resolution is testable without touching the process environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub mode: Mode,
    pub theme: ThemeKind,
    pub ascii: bool,
    pub alt_screen: bool,
    /// Host sampling interval in milliseconds, already clamped to >= 250.
    pub refresh_ms: u64,
    /// Explicit engine endpoint; `None` falls back to $DOCKER_HOST/platform.
    pub docker_host: Option<String>,
}

pub type EnvLookup<'a> = &'a dyn Fn(&str) -> Option<String>;

impl Cli {
    pub fn mode(&self) -> Mode {
        match self.command {
            Some(Commands::Monitor) | None => Mode::Monitor,
            Some(Commands::Demo) => Mode::Demo,
        }
    }

    pub fn settings(&self, env: EnvLookup<'_>) -> Settings {
        Settings {
            mode: self.mode(),
            theme: resolve_theme(self.theme, env),
            ascii: self.ascii || !locale_is_utf8(env),
            alt_screen: !self.no_alt_screen,
            refresh_ms: self.refresh_ms.max(250),
            docker_host: self.docker_host.clone(),
        }
    }
}

fn non_empty(env: EnvLookup<'_>, key: &str) -> Option<String> {
    env(key).filter(|value| !value.is_empty())
}

/// `NO_COLOR` and `TERM=dumb` win over everything else; an explicit theme beats
/// `DOCKPULSE_THEME`; `auto` consults `COLORFGBG` and otherwise picks dark.
pub fn resolve_theme(arg: ThemeArg, env: EnvLookup<'_>) -> ThemeKind {
    if non_empty(env, "NO_COLOR").is_some() || env("TERM").as_deref() == Some("dumb") {
        return ThemeKind::NoColor;
    }

    match arg {
        ThemeArg::Dark => ThemeKind::Dark,
        ThemeArg::Light => ThemeKind::Light,
        ThemeArg::NoColor => ThemeKind::NoColor,
        ThemeArg::Auto => match non_empty(env, "DOCKPULSE_THEME").as_deref() {
            Some("dark") => ThemeKind::Dark,
            Some("light") => ThemeKind::Light,
            Some("no-color") => ThemeKind::NoColor,
            _ if colorfgbg_is_light(env) => ThemeKind::Light,
            _ => ThemeKind::Dark,
        },
    }
}

/// `COLORFGBG` is `fg;bg` with ANSI indices; 7 and 15 are light backgrounds.
fn colorfgbg_is_light(env: EnvLookup<'_>) -> bool {
    env("COLORFGBG")
        .and_then(|value| value.rsplit(';').next().map(str::to_owned))
        .is_some_and(|background| matches!(background.as_str(), "7" | "15"))
}

fn locale_is_utf8(env: EnvLookup<'_>) -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|key| non_empty(env, key))
        .is_some_and(|value| {
            let lower = value.to_ascii_lowercase();
            lower.contains("utf-8") || lower.contains("utf8")
        })
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn env_with(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn no_command_defaults_to_monitor() {
        let cli = Cli::try_parse_from(["dockpulse"]).expect("the default command should parse");
        assert_eq!(cli.mode(), Mode::Monitor);
    }

    #[test]
    fn explicit_modes_are_supported() {
        let monitor = Cli::try_parse_from(["dockpulse", "monitor"]).expect("monitor should parse");
        let demo = Cli::try_parse_from(["dockpulse", "demo"]).expect("demo should parse");

        assert_eq!(monitor.mode(), Mode::Monitor);
        assert_eq!(demo.mode(), Mode::Demo);
    }

    #[test]
    fn unsupported_commands_are_rejected() {
        assert!(Cli::try_parse_from(["dockpulse", "help"]).is_err());
        assert!(Cli::try_parse_from(["dockpulse", "unknown"]).is_err());
    }

    #[test]
    fn global_flags_work_after_subcommands() {
        let cli = Cli::try_parse_from([
            "dockpulse",
            "demo",
            "--theme",
            "light",
            "--ascii",
            "--no-alt-screen",
            "--mouse",
            "--plain",
        ])
        .expect("flags should parse");
        assert_eq!(cli.theme, ThemeArg::Light);
        assert!(cli.ascii && cli.no_alt_screen && cli.mouse && cli.plain);
    }

    #[test]
    fn unknown_theme_is_rejected() {
        assert!(Cli::try_parse_from(["dockpulse", "--theme", "neon"]).is_err());
    }

    #[test]
    fn no_color_env_forces_no_color() {
        let env = env_with(&[("NO_COLOR", "1")]);
        assert_eq!(resolve_theme(ThemeArg::Dark, &env), ThemeKind::NoColor);
    }

    #[test]
    fn dumb_terminal_forces_no_color() {
        let env = env_with(&[("TERM", "dumb")]);
        assert_eq!(resolve_theme(ThemeArg::Auto, &env), ThemeKind::NoColor);
    }

    #[test]
    fn explicit_theme_beats_dockpulse_theme_env() {
        let env = env_with(&[("DOCKPULSE_THEME", "light")]);
        assert_eq!(resolve_theme(ThemeArg::Dark, &env), ThemeKind::Dark);
        assert_eq!(resolve_theme(ThemeArg::Auto, &env), ThemeKind::Light);
    }

    #[test]
    fn auto_uses_colorfgbg_then_defaults_to_dark() {
        assert_eq!(resolve_theme(ThemeArg::Auto, &no_env), ThemeKind::Dark);
        let light = env_with(&[("COLORFGBG", "0;15")]);
        assert_eq!(resolve_theme(ThemeArg::Auto, &light), ThemeKind::Light);
        let dark = env_with(&[("COLORFGBG", "15;0")]);
        assert_eq!(resolve_theme(ThemeArg::Auto, &dark), ThemeKind::Dark);
    }

    #[test]
    fn non_utf8_locale_selects_ascii() {
        let cli = Cli::try_parse_from(["dockpulse", "demo"]).expect("demo should parse");
        assert!(cli.settings(&env_with(&[("LANG", "C")])).ascii);
        assert!(!cli.settings(&env_with(&[("LANG", "en_US.UTF-8")])).ascii);
        assert!(cli.settings(&no_env).ascii);
    }

    #[test]
    fn refresh_ms_defaults_and_is_range_checked() {
        let default = Cli::try_parse_from(["dockpulse"]).expect("parse");
        assert_eq!(default.settings(&no_env).refresh_ms, 1_000);
        let fast = Cli::try_parse_from(["dockpulse", "--refresh-ms", "250"]).expect("parse");
        assert_eq!(fast.settings(&no_env).refresh_ms, 250);
        assert!(Cli::try_parse_from(["dockpulse", "--refresh-ms", "100"]).is_err());
        assert!(Cli::try_parse_from(["dockpulse", "--refresh-ms", "999999"]).is_err());
    }

    #[test]
    fn no_alt_screen_flag_disables_alternate_screen() {
        let cli = Cli::try_parse_from(["dockpulse", "--no-alt-screen"]).expect("should parse");
        assert!(!cli.settings(&no_env).alt_screen);
        let default = Cli::try_parse_from(["dockpulse"]).expect("should parse");
        assert!(default.settings(&no_env).alt_screen);
    }
}
