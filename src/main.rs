mod app;
mod cli;
mod error;
mod terminal;

use std::{
    io::{self, IsTerminal},
    process::ExitCode,
};

use clap::Parser;

use crate::cli::Cli;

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

    match app::run(mode) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("dockpulse: {error}");
            ExitCode::FAILURE
        }
    }
}
