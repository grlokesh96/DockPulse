#![forbid(unsafe_code)]

use std::{
    env,
    io::{self, IsTerminal},
    process::ExitCode,
};

use clap::Parser;

use dockpulse::cli::Cli;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let mode = cli.mode();

    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        eprintln!(
            "dockpulse: `{}` requires an interactive terminal (stdin and stdout). Run it in a terminal; --help and --version also work with redirected output.",
            mode.command()
        );
        return ExitCode::from(2);
    }

    let settings = cli.settings(&|key| env::var(key).ok());
    match dockpulse::app::run(settings) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("dockpulse: {error}");
            ExitCode::FAILURE
        }
    }
}
