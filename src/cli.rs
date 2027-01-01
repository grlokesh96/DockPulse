use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand, ValueEnum};

use crate::{
    config::{merge::FlagOverrides, ConfigError, DiagConfig, RecordConfig, ThemeChoice, Warning},
    logs::LogLimits,
    record::{RecordStart, Recorder},
    replay::{Reader, Speed},
    ui::theme::ThemeKind,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Monitor,
    Demo,
    Record,
    Replay,
}

impl Mode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Monitor => "monitor",
            Self::Demo => "demo",
            Self::Record => "record",
            Self::Replay => "replay",
        }
    }

    pub const fn command(self) -> &'static str {
        match self {
            Self::Monitor => "dockpulse monitor",
            Self::Demo => "dockpulse demo",
            Self::Record => "dockpulse record",
            Self::Replay => "dockpulse replay",
        }
    }
}

/// Where a recording's bytes go. Opened during CLI pre-flight (in
/// `main`) so path/permission errors exit 2 before any UI starts.
#[derive(Debug)]
pub enum RecordSink {
    File(std::fs::File),
    /// `--output -`: JSONL to stdout; the UI draws to stderr.
    Stdout,
}

/// A validated recording session, ready for `Recorder::start`.
#[derive(Debug)]
pub struct RecordRuntime {
    pub start: RecordStart,
    pub sink: RecordSink,
    /// Display path for status/final messages (`None` for stdout).
    pub path: Option<PathBuf>,
}

impl RecordRuntime {
    pub const fn sink_is_stdout(&self) -> bool {
        matches!(self.sink, RecordSink::Stdout)
    }

    pub fn into_recorder(self) -> Recorder {
        use crate::record::{FileSink, StdoutSink};
        match self.sink {
            RecordSink::File(file) => Recorder::start(FileSink::new(file), self.start),
            RecordSink::Stdout => Recorder::start(StdoutSink::new(), self.start),
        }
    }
}

/// An opened recording ready for deterministic playback.
#[derive(Debug)]
pub struct ReplayRuntime {
    pub reader: Reader,
    pub path: PathBuf,
    pub speed: Speed,
}

/// Arguments of the `record` subcommand (values still to be validated
/// against config defaults in `main`'s pre-flight).
#[derive(Clone, Debug, Default)]
pub struct RecordArgs {
    pub duration: Option<u64>,
    pub output: Option<PathBuf>,
    pub max_bytes: Option<u64>,
    pub include_logs: bool,
    pub include_host: bool,
    pub force: bool,
    pub format: Option<String>,
    pub stats_every_ms: Option<u64>,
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
    #[arg(long, global = true, value_enum)]
    pub theme: Option<ThemeArg>,

    /// Use ASCII glyphs and borders. Also automatic when the locale is not UTF-8.
    #[arg(long, global = true)]
    pub ascii: bool,

    /// Keep the normal screen (no alternate screen buffer).
    #[arg(long, global = true)]
    pub no_alt_screen: bool,

    /// Enable mouse input: click a container row to select it, wheel to
    /// move/scroll. Keyboard remains primary; mouse is never required.
    #[arg(long, global = true)]
    pub mouse: bool,

    /// Reserved for plain-text output; no effect yet.
    #[arg(long, global = true)]
    pub plain: bool,

    /// Host sampling interval in milliseconds (monitor mode; minimum 250).
    #[arg(long, global = true, value_parser = clap::value_parser!(u64).range(250..=60_000))]
    pub refresh_ms: Option<u64>,

    /// Container engine endpoint, e.g. unix:///run/user/1000/docker.sock or tcp://127.0.0.1:2375.
    /// Defaults to $DOCKER_HOST, then the platform socket.
    #[arg(long, global = true)]
    pub docker_host: Option<String>,

    /// Configuration file to load instead of discovery (must exist).
    #[arg(long, global = true)]
    pub config: Option<String>,

    /// Backlog lines requested when a container log stream starts (0 = live only).
    #[arg(long, global = true, value_parser = clap::value_parser!(u64).range(0..=10_000))]
    pub log_tail: Option<u64>,
}

#[derive(Clone, Debug, Subcommand)]
enum Commands {
    /// Monitor local host and container workloads (default).
    Monitor,
    /// Play the deterministic, offline demo scenario.
    Demo {
        /// Write the demo scenario to this file as dockpulse.record/1 and exit.
        #[arg(long)]
        record: Option<PathBuf>,
        /// Playback speed: 0.25, 0.5, 1, 2, 4, or 8 (default 4).
        #[arg(long)]
        speed: Option<f64>,
    },
    /// Record host/container activity to a local incident file (monitor UI).
    Record {
        /// Recording length in seconds (default 300; 0 is rejected).
        #[arg(long)]
        duration: Option<u64>,
        /// Output file (default ./dockpulse-<timestamp>.jsonl). "-" writes JSONL
        /// to stdout and requires --format jsonl with stdout redirected.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Maximum recording size in bytes (default 67108864).
        #[arg(long)]
        max_bytes: Option<u64>,
        /// Include container log lines in the recording.
        #[arg(long)]
        include_logs: bool,
        /// Include the machine hostname in the recording header.
        #[arg(long)]
        include_host: bool,
        /// Overwrite the output file if it already exists.
        #[arg(long)]
        force: bool,
        /// Output format (only "jsonl" exists; required for --output -).
        #[arg(long)]
        format: Option<String>,
        /// Host-metric sampling cadence in milliseconds.
        #[arg(long)]
        stats_every_ms: Option<u64>,
    },
    /// Play back a recorded incident file offline (no engine, no network).
    Replay {
        /// Recording file in dockpulse.record/1 format.
        file: PathBuf,
        /// Playback speed: 0.25, 0.5, 1, 2, 4, or 8 (default 1).
        #[arg(long)]
        speed: Option<f64>,
    },
}

/// Resolved runtime settings. Built from the CLI plus an environment lookup, so
/// resolution is testable without touching the process environment.
///
/// The `*_runtime` fields carry pre-flight-opened handles (recording
/// file, replay reader) built by `main` after resolution; they are
/// `None` in tests and for other modes.
#[derive(Debug)]
pub struct Settings {
    pub mode: Mode,
    pub theme: ThemeKind,
    pub ascii: bool,
    pub alt_screen: bool,
    /// Host sampling interval in milliseconds, already clamped to >= 250.
    pub refresh_ms: u64,
    /// Explicit engine endpoint; `None` falls back to $DOCKER_HOST/platform.
    pub docker_host: Option<String>,
    pub mouse: bool,
    pub history_samples: usize,
    pub log_tail: usize,
    pub log_limits: LogLimits,
    pub diag: DiagConfig,
    pub record: RecordConfig,
    /// Validated recording session (`Mode::Record` only).
    pub record_runtime: Option<RecordRuntime>,
    /// Opened recording (`Mode::Replay` only).
    pub replay_runtime: Option<ReplayRuntime>,
    /// Demo playback speed override (`demo --speed`).
    pub demo_speed: Option<Speed>,
}

pub type EnvLookup<'a> = &'a dyn Fn(&str) -> Option<String>;

impl Cli {
    pub fn mode(&self) -> Mode {
        match &self.command {
            Some(Commands::Demo { .. }) => Mode::Demo,
            Some(Commands::Record { .. }) => Mode::Record,
            Some(Commands::Replay { .. }) => Mode::Replay,
            Some(Commands::Monitor) | None => Mode::Monitor,
        }
    }

    /// `record` subcommand arguments, when invoked.
    pub fn record_args(&self) -> Option<RecordArgs> {
        match &self.command {
            Some(Commands::Record {
                duration,
                output,
                max_bytes,
                include_logs,
                include_host,
                force,
                format,
                stats_every_ms,
            }) => Some(RecordArgs {
                duration: *duration,
                output: output.clone(),
                max_bytes: *max_bytes,
                include_logs: *include_logs,
                include_host: *include_host,
                force: *force,
                format: format.clone(),
                stats_every_ms: *stats_every_ms,
            }),
            _ => None,
        }
    }

    /// `replay` subcommand file argument, when invoked.
    pub fn replay_file(&self) -> Option<&Path> {
        match &self.command {
            Some(Commands::Replay { file, .. }) => Some(file.as_path()),
            _ => None,
        }
    }

    /// Raw `replay --speed` value, when invoked.
    pub fn replay_speed_value(&self) -> Option<f64> {
        match &self.command {
            Some(Commands::Replay { speed, .. }) => *speed,
            _ => None,
        }
    }

    /// `demo --record <file>` target, when invoked.
    pub fn demo_record_path(&self) -> Option<&Path> {
        match &self.command {
            Some(Commands::Demo { record, .. }) => record.as_deref(),
            _ => None,
        }
    }

    /// Raw `demo --speed` value, when invoked.
    pub fn demo_speed_value(&self) -> Option<f64> {
        match &self.command {
            Some(Commands::Demo { speed, .. }) => *speed,
            _ => None,
        }
    }

    /// Builds flag overrides for the config resolver. Only explicitly-set
    /// flags produce `Some`, so precedence against env/file layers is exact.
    pub fn flag_overrides(&self) -> FlagOverrides {
        FlagOverrides {
            config_path: self.config.as_ref().map(PathBuf::from),
            theme: self.theme.map(|arg| match arg {
                ThemeArg::Auto => ThemeChoice::Auto,
                ThemeArg::Dark => ThemeChoice::Dark,
                ThemeArg::Light => ThemeChoice::Light,
                ThemeArg::NoColor => ThemeChoice::NoColor,
            }),
            refresh_ms: self.refresh_ms,
            ascii: self.ascii.then_some(true),
            alt_screen: self.no_alt_screen.then_some(false),
            mouse: self.mouse.then_some(true),
            host: self.docker_host.clone(),
            log_tail: self.log_tail.map(|v| v as usize),
        }
    }

    /// Full resolution: flags > env > project file > user file > defaults.
    /// Warnings (clamped values) are returned for startup display.
    pub fn resolved(
        &self,
        env: EnvLookup<'_>,
        cwd: &Path,
        home: Option<&Path>,
    ) -> Result<(Settings, Vec<Warning>), ConfigError> {
        let (config, warnings) = crate::config::merge::resolve(
            &self.flag_overrides(),
            env,
            cwd,
            home,
        )?;
        Ok((
            Settings {
                mode: self.mode(),
                theme: config.theme,
                ascii: config.ascii,
                alt_screen: config.alt_screen,
                refresh_ms: config.refresh_ms,
                docker_host: config.host,
                mouse: config.mouse,
                history_samples: config.history_samples,
                log_tail: config.log_tail,
                log_limits: config.log_limits,
                diag: config.diag,
                record: config.record,
                record_runtime: None,
                replay_runtime: None,
                demo_speed: None,
            },
            warnings,
        ))
    }

    /// Compatibility wrapper (tests): resolves against `.` with no home
    /// base, falling back to built-in defaults on any config error — the
    /// production path in `main` uses `resolved` and surfaces errors.
    pub fn settings(&self, env: EnvLookup<'_>) -> Settings {
        match self.resolved(env, Path::new("."), None) {
            Ok((settings, _)) => settings,
            Err(_) => Settings {
                mode: self.mode(),
                theme: resolve_theme(self.theme.unwrap_or_default(), env),
                ascii: self.ascii || !locale_is_utf8(env),
                alt_screen: !self.no_alt_screen,
                refresh_ms: self.refresh_ms.unwrap_or(1_000).max(250),
                docker_host: self.docker_host.clone(),
                mouse: self.mouse,
                history_samples: 60,
                log_tail: 200,
                log_limits: LogLimits::default(),
                diag: DiagConfig::default(),
                record: RecordConfig::default(),
                record_runtime: None,
                replay_runtime: None,
                demo_speed: None,
            },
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
        assert_eq!(cli.theme, Some(ThemeArg::Light));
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
