#![forbid(unsafe_code)]

use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
    process::ExitCode,
};

use clap::Parser;

use dockpulse::cli::Cli;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let mode = cli.mode();

    // Configuration resolves before any terminal setup: invalid TOML, an
    // unreadable explicit file, or a bad DOCKPULSE_* value exits 2 with a
    // value-free message (see config::*). Clamped-value warnings go to
    // stderr so stdout stays clean.
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let lookup = |key: &str| env::var(key).ok();
    let settings = match cli.resolved(&lookup, &cwd, home.as_deref()) {
        Ok((settings, warnings)) => {
            for warning in &warnings {
                eprintln!("dockpulse: {warning}");
            }
            settings
        }
        Err(error) => {
            eprintln!("dockpulse: {error}");
            return ExitCode::from(2);
        }
    };

    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        eprintln!(
            "dockpulse: `{}` requires an interactive terminal (stdin and stdout). Run it in a terminal; --help and --version also work with redirected output.",
            mode.command()
        );
        return ExitCode::from(2);
    }

    match dockpulse::app::run(settings) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("dockpulse: {error}");
            ExitCode::FAILURE
        }
    }
}
