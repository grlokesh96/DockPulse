#![forbid(unsafe_code)]

use std::{
    env,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};

use clap::Parser;

use dockpulse::{
    cli::{
        CheckArgs, Cli, Mode, RecordArgs, RecordRuntime, RecordSink, ReportArgs, ReportFormat,
        ReplayRuntime, Settings,
    },
    error::{exit_code, Outcome},
    record::{limits, writer::RecordStart},
    replay::{Reader, Speed},
};

fn main() -> ExitCode {
    // Startup-timing marks (PERFORMANCE-BUDGET §1/§3): process start is
    // the earliest honest origin available to us.
    dockpulse::app::note_process_start();
    let cli = Cli::parse();
    dockpulse::app::set_startup_timing(cli.print_startup_timing);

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
            return exit_code(&Outcome::Invalid(error.to_string()));
        }
    };

    // Phase 07 automation: `check` and `report` are headless — no TTY
    // guard, no alternate screen, no frame. Stdout carries only the
    // requested document; warnings (above) already went to stderr.
    if let Some(args) = cli.check_args() {
        return run_check_cli(&settings, &args);
    }
    if let Some(args) = cli.report_args() {
        return run_report_cli(&settings, &args);
    }

    // Mode pre-flight: validate and open recording/replay inputs before
    // the TTY guard, so bad inputs exit 2 with a precise message.
    let mut record_to_stdout = false;
    if mode == Mode::Record {
        let args = cli.record_args().unwrap_or_default();
        match prepare_record(&mut settings, &args) {
            Ok(to_stdout) => record_to_stdout = to_stdout,
            Err(message) => {
                eprintln!("dockpulse: {message}");
                return exit_code(&Outcome::Invalid(message));
            }
        }
    }
    if mode == Mode::Replay {
        let Some(file) = cli.replay_file() else {
            eprintln!("dockpulse: replay requires a recording file");
            return exit_code(&Outcome::Invalid(
                "replay requires a recording file".into(),
            ));
        };
        let speed = match cli.replay_speed_value() {
            Some(v) => match Speed::from_value(v) {
                Some(s) => s,
                None => {
                    let message = format!(
                        "--speed {v} is not supported (allowed: 0.25, 0.5, 1, 2, 4, 8)"
                    );
                    eprintln!("dockpulse: {message}");
                    return exit_code(&Outcome::Invalid(message));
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
                return exit_code(&Outcome::Invalid(error.to_string()));
            }
        }
    }
    if mode == Mode::Demo {
        if let Some(v) = cli.demo_speed_value() {
            match Speed::from_value(v) {
                Some(s) => settings.demo_speed = Some(s),
                None => {
                    let message = format!(
                        "--speed {v} is not supported (allowed: 0.25, 0.5, 1, 2, 4, 8)"
                    );
                    eprintln!("dockpulse: {message}");
                    return exit_code(&Outcome::Invalid(message));
                }
            }
        }
    }

    // Interactive modes need a TTY on stdin. Stdout must be a TTY too,
    // except when stdout itself is the recording stream (`--output -`):
    // then the UI draws to stderr (already validated above).
    if !io::stdin().is_terminal() || (!io::stdout().is_terminal() && !record_to_stdout) {
        let message = format!(
            "`{}` requires an interactive terminal (stdin and stdout). Run it in a terminal; --help and --version also work with redirected output.",
            mode.command()
        );
        eprintln!("dockpulse: {message}");
        return exit_code(&Outcome::Invalid(message));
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

/// Writes one machine-readable document to stdout (nothing else).
fn write_stdout_document(document: &str) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(document.as_bytes())?;
    stdout.flush()
}

/// `check` dispatch (Phase 07): evaluate, render one document to
/// stdout, exit via the shared Outcome mapping. Execution errors go
/// to stderr and exit 2 with no stdout document.
fn run_check_cli(settings: &Settings, args: &CheckArgs) -> ExitCode {
    let window = match &args.window {
        Some(text) => match dockpulse::cli::parse_window(text) {
            Ok(w) => w,
            Err(message) => {
                eprintln!("dockpulse: check: {message}");
                return exit_code(&Outcome::Invalid(message));
            }
        },
        None => dockpulse::check::DEFAULT_WINDOW,
    };
    let opts = dockpulse::check::CheckOptions {
        fail_on: args.fail_on.unwrap_or_default(),
        format: args.format.unwrap_or_default(),
        window,
        samples: args.samples,
        from: args.from.clone(),
    };
    match dockpulse::check::run_check(&opts, settings) {
        Err(message) => {
            eprintln!("dockpulse: check: {message}");
            exit_code(&Outcome::Invalid(message))
        }
        Ok(outcome_data) => {
            let outcome = dockpulse::check::policy_outcome(opts.fail_on, &outcome_data);
            let document = dockpulse::check::render_check(&opts, &outcome_data, &outcome);
            match write_stdout_document(&document) {
                Ok(()) => exit_code(&outcome),
                Err(error) => {
                    eprintln!("dockpulse: check: cannot write output: {error}");
                    exit_code(&Outcome::Invalid("output write failed".into()))
                }
            }
        }
    }
}

/// `report` dispatch (Phase 07): summarise one recording; stdout (or
/// `--output`) carries only the document, errors exit 2 on stderr.
fn run_report_cli(settings: &Settings, args: &ReportArgs) -> ExitCode {
    let path = match (&args.file, &args.from) {
        (Some(p), None) => p.clone(),
        (None, Some(p)) => p.clone(),
        (Some(_), Some(_)) => {
            let message =
                "report takes the recording positionally or with --from, not both".to_owned();
            eprintln!("dockpulse: report: {message}");
            return exit_code(&Outcome::Invalid(message));
        }
        (None, None) => {
            let message =
                "report requires a recording file (positional argument or --from)".to_owned();
            eprintln!("dockpulse: report: {message}");
            return exit_code(&Outcome::Invalid(message));
        }
    };
    let reader = match Reader::open(&path) {
        Ok(reader) => reader,
        Err(error) => {
            eprintln!("dockpulse: report: {error}");
            return exit_code(&Outcome::Invalid(error.to_string()));
        }
    };
    let summary = match dockpulse::report::summarize(reader, settings) {
        Ok(summary) => summary,
        Err(error) => {
            eprintln!("dockpulse: report: {error}");
            return exit_code(&Outcome::Invalid(error.to_string()));
        }
    };
    let document = match args.format.unwrap_or_default() {
        ReportFormat::Json => dockpulse::report::json::render_json(&summary),
        ReportFormat::Csv => dockpulse::report::csv::render_csv(&summary),
        ReportFormat::Text => dockpulse::report::text::render_text(&summary),
    };
    match &args.output {
        Some(out_path) => match std::fs::write(out_path, &document) {
            Ok(()) => {
                eprintln!("dockpulse: wrote report to {}", out_path.display());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("dockpulse: report: cannot write {}: {error}", out_path.display());
                exit_code(&Outcome::Invalid("output write failed".into()))
            }
        },
        None => match write_stdout_document(&document) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("dockpulse: report: cannot write output: {error}");
                exit_code(&Outcome::Invalid("output write failed".into()))
            }
        },
    }
}

/// `demo --record`: writes the scenario dump (0600, parent must exist,
/// system paths refused) and reports on stderr.
fn dump_demo(path: &std::path::Path) -> ExitCode {
    if let Err(e) = dockpulse::record::validate_output_path(path) {
        eprintln!("dockpulse: {}", e.message(path));
        return exit_code(&Outcome::Invalid(e.message(path)));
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
            return exit_code(&Outcome::Invalid(format!(
                "cannot write {}: {e}",
                path.display()
            )));
        }
    };
    if let Err(e) = file.write_all(dump.as_bytes()) {
        eprintln!("dockpulse: cannot write {}: {e}", path.display());
        return exit_code(&Outcome::Invalid(format!(
            "cannot write {}: {e}",
            path.display()
        )));
    }
    eprintln!(
        "dockpulse: wrote {events} events ({} bytes) to {}",
        dump.len(),
        path.display()
    );
    ExitCode::SUCCESS
}
