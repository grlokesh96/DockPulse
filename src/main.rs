#![forbid(unsafe_code)]

use std::{
    env,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};

use clap::Parser;

use dockpulse::{
    cli::{Cli, Mode, RecordArgs, RecordRuntime, RecordSink, ReplayRuntime, Settings},
    record::{
        limits,
        writer::RecordStart,
    },
    replay::{Reader, Speed},
};

fn main() -> ExitCode {
    let cli = Cli::parse();

    // `demo --record <file>` dumps the deterministic scenario and exits:
    // no config, no TTY, no UI. Path problems exit 2.
    if let Some(path) = cli.demo_record_path() {
        return dump_demo(path);
    }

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
    let mut settings = match cli.resolved(&lookup, &cwd, home.as_deref()) {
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

    // Mode pre-flight: validate and open recording/replay inputs before
    // the TTY guard, so bad inputs exit 2 with a precise message.
    let mut record_to_stdout = false;
    if mode == Mode::Record {
        let args = cli.record_args().unwrap_or_default();
        match prepare_record(&mut settings, &args) {
            Ok(to_stdout) => record_to_stdout = to_stdout,
            Err(message) => {
                eprintln!("dockpulse: {message}");
                return ExitCode::from(2);
            }
        }
    }
    if mode == Mode::Replay {
        let Some(file) = cli.replay_file() else {
            eprintln!("dockpulse: replay requires a recording file");
            return ExitCode::from(2);
        };
        let speed = match cli.replay_speed_value() {
            Some(v) => match Speed::from_value(v) {
                Some(s) => s,
                None => {
                    eprintln!(
                        "dockpulse: --speed {v} is not supported (allowed: 0.25, 0.5, 1, 2, 4, 8)"
                    );
                    return ExitCode::from(2);
                }
            },
            None => Speed::FILE_DEFAULT,
        };
        match Reader::open(file) {
            Ok(reader) => {
                settings.replay_runtime = Some(ReplayRuntime {
                    reader,
                    path: file.to_path_buf(),
                    speed,
                });
            }
            Err(error) => {
                eprintln!("dockpulse: {error}");
                return ExitCode::from(2);
            }
        }
    }
    if mode == Mode::Demo {
        if let Some(v) = cli.demo_speed_value() {
            match Speed::from_value(v) {
                Some(s) => settings.demo_speed = Some(s),
                None => {
                    eprintln!(
                        "dockpulse: --speed {v} is not supported (allowed: 0.25, 0.5, 1, 2, 4, 8)"
                    );
                    return ExitCode::from(2);
                }
            }
        }
    }

    // Interactive modes need a TTY on stdin. Stdout must be a TTY too,
    // except when stdout itself is the recording stream (`--output -`):
    // then the UI draws to stderr (already validated above).
    if !io::stdin().is_terminal() || (!io::stdout().is_terminal() && !record_to_stdout) {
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

/// Validates `record` arguments against resolved config and opens the
/// output. Returns whether stdout is the recording stream.
fn prepare_record(settings: &mut Settings, args: &RecordArgs) -> Result<bool, String> {
    let duration_secs = limits::validate_duration_secs(
        args.duration
            .unwrap_or(settings.record.default_duration_secs),
    )?;
    let max_bytes = limits::validate_max_bytes(
        args.max_bytes.unwrap_or(settings.record.max_bytes),
    )?;
    if let Some(format) = &args.format {
        if format != "jsonl" {
            return Err(format!(
                "--format {format} is not supported (only \"jsonl\" exists)"
            ));
        }
    }
    let stats_every = args
        .stats_every_ms
        .unwrap_or(settings.record.stats_every_ms)
        .max(1);

    let start = RecordStart {
        duration_ms: duration_secs.saturating_mul(1_000),
        max_bytes,
        stats_every,
        tick_ms: settings.refresh_ms,
        include_logs: args.include_logs || settings.record.include_logs,
        include_host: args.include_host,
        tool_version: env!("CARGO_PKG_VERSION").to_owned(),
    };

    let to_stdout = args.output.as_deref().is_some_and(|p| p == std::path::Path::new("-"));
    if to_stdout {
        if args.format.as_deref() != Some("jsonl") {
            return Err(
                "--output - requires --format jsonl (stdout carries the recording)".to_owned(),
            );
        }
        if io::stdout().is_terminal() {
            return Err(
                "--output - requires stdout redirected to a file or pipe (the terminal UI would corrupt the recording)"
                    .to_owned(),
            );
        }
        settings.record_runtime = Some(RecordRuntime {
            start,
            sink: RecordSink::Stdout,
            path: None,
        });
        return Ok(true);
    }

    let path = args
        .output
        .clone()
        .unwrap_or_else(|| limits::default_output_path(limits::now_unix_ms()));
    let file = dockpulse::record::open_output(&path, args.force)
        .map_err(|e| e.message(&path))?;
    settings.record_runtime = Some(RecordRuntime {
        start,
        sink: RecordSink::File(file),
        path: Some(path),
    });
    Ok(false)
}

/// `demo --record`: writes the scenario dump (0600, parent must exist,
/// system paths refused) and reports on stderr.
fn dump_demo(path: &std::path::Path) -> ExitCode {
    if let Err(e) = dockpulse::record::validate_output_path(path) {
        eprintln!("dockpulse: {}", e.message(path));
        return ExitCode::from(2);
    }
    let dump = dockpulse::demo::scenario_dump();
    let events = dump.lines().count();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("dockpulse: cannot write {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = file.write_all(dump.as_bytes()) {
        eprintln!("dockpulse: cannot write {}: {e}", path.display());
        return ExitCode::FAILURE;
    }
    eprintln!(
        "dockpulse: wrote {events} events ({} bytes) to {}",
        dump.len(),
        path.display()
    );
    ExitCode::SUCCESS
}
