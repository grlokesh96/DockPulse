use clap::{Parser, Subcommand};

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
}

#[derive(Clone, Copy, Debug, Subcommand)]
enum Commands {
    /// Monitor local host and container workloads (default).
    Monitor,
    /// Render a deterministic, offline demo screen.
    Demo,
}

impl Cli {
    pub fn mode(&self) -> Mode {
        match self.command {
            Some(Commands::Monitor) | None => Mode::Monitor,
            Some(Commands::Demo) => Mode::Demo,
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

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
}
