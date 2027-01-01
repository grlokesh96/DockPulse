//! Phase 07 `check`: headless policy evaluation with CI exit codes.
//!
//! Live mode runs the production collector (`EngineCollector` +
//! host collector) for a bounded window into a terminal-less
//! `AppState`; `--from` mode streams a recording through the shared
//! reducer exactly like replay. Both feed the same finding groups the
//! report builder produces — one rule implementation, shared with the
//! TUI — and `policy_outcome` maps them to the exit-code contract
//! (`error::Outcome`): passed 0, violated 1, insufficient evidence or
//! execution error 2. Execution errors are `Err` here (stderr + exit 2,
//! no stdout document); insufficient evidence is a rendered outcome.

pub mod window;

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::{Map, Value};
use tokio::sync::mpsc;

use crate::{
    app::{
        event::AppEvent,
        state::{AppState, ContainerState, Health},
    },
    cli::{CheckFormat, FailOn, Mode, Settings},
    clock::{Clock, RealClock},
    diag::Severity,
    engine::Engine,
    error::Outcome,
    metrics::host::SysinfoSource,
    replay::Reader,
    report::{Completeness, FindingGroups, FindingSummary},
};

/// Default live sampling window when `--window` is absent.
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(30);
/// Grace added to the computed hard deadline (Phase 07: window + 2 s).
const DEADLINE_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct CheckOptions {
    pub fail_on: FailOn,
    pub format: CheckFormat,
    pub window: Duration,
    pub samples: Option<u64>,
    pub from: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CheckSource {
    Live {
        window_ms: u64,
        samples_requested: usize,
        rounds_completed: usize,
    },
    Recording {
        duration_ms: u64,
        events: u64,
        completeness: Completeness,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckOutcome {
    pub findings: Vec<FindingSummary>,
    pub containers: usize,
    pub evaluated: usize,
    pub evidence_sufficient: bool,
    /// Any running container `unhealthy` at evaluation end.
    pub unhealthy: bool,
    pub source: CheckSource,
}

/// Maps evaluated evidence to the exit-code outcome. Insufficient
/// evidence is Invalid (exit 2) — never Passed, never Violated.
pub fn policy_outcome(fail_on: FailOn, outcome: &CheckOutcome) -> Outcome {
    if !outcome.evidence_sufficient {
        return Outcome::Invalid(
            "insufficient evidence: no containers produced samples".to_owned(),
        );
    }
    let violated = match fail_on {
        FailOn::Any => outcome
            .findings
            .iter()
            .any(|f| f.severity >= Severity::Warn),
        FailOn::Critical => outcome
            .findings
            .iter()
            .any(|f| f.severity == Severity::Crit),
        FailOn::Unhealthy => outcome.unhealthy,
    };
    if violated {
        Outcome::Violated
    } else {
        Outcome::Passed
    }
}

/// Runs a check (live window or `--from` recording). `Err` is an
/// execution error: the caller prints it to stderr and exits 2 without
/// a stdout document.
pub fn run_check(opts: &CheckOptions, settings: &Settings) -> Result<CheckOutcome, String> {
    if let Some(path) = &opts.from {
        return run_check_recording(path, settings);
    }
    let interval_ms = settings.refresh_ms.max(250);
    let interval = Duration::from_millis(interval_ms);
    let rounds = opts.samples.map_or_else(
        || ((opts.window.as_millis() as u64) / interval_ms).max(1) as usize,
        |n| n as usize,
    );
    let window_span = interval.checked_mul(rounds as u32).unwrap_or(Duration::MAX);
    let deadline = opts.window.max(window_span) + DEADLINE_GRACE;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|e| format!("could not start runtime: {e}"))?;
    runtime.block_on(run_live(opts, settings, interval, rounds, deadline))
}

fn run_check_recording(path: &Path, settings: &Settings) -> Result<CheckOutcome, String> {
    let reader = Reader::open(path).map_err(|e| e.to_string())?;
    let pass = crate::report::summarize_recording(reader, settings).map_err(|e| e.to_string())?;
    let summary = pass.summary;
    let containers = summary.containers.len();
    let evaluated = summary.containers.iter().filter(|c| c.samples > 0).count();
    Ok(CheckOutcome {
        findings: summary.findings,
        containers,
        evaluated,
        evidence_sufficient: containers > 0 && evaluated > 0,
        unhealthy: pass.unhealthy_running,
        source: CheckSource::Recording {
            duration_ms: summary.recording.duration_ms,
            events: summary.recording.events,
            completeness: summary.completeness,
        },
    })
}

async fn run_live(
    opts: &CheckOptions,
    settings: &Settings,
    interval: Duration,
    rounds: usize,
    deadline: Duration,
) -> Result<CheckOutcome, String> {
    let source = crate::engine::discovery::EngineSource::Discover {
        kind: settings.engine,
        explicit: settings.docker_host.clone(),
    };
    let (engine, _endpoint) = tokio::time::timeout(
        Duration::from_secs(5),
        crate::engine::discovery::connect_source(&source),
    )
    .await
    .map_err(|_| "timed out connecting to container engine".to_owned())?
    .map_err(|e| crate::engine::discovery::remediate(e).to_string())?;
    evaluate_live_engine(engine.as_ref(), opts, settings, interval, rounds, deadline).await
}

/// The headless live evaluation over any [`Engine`] (production wiring
/// connects first; tests and Phase 09 benchmarks inject their own).
/// Spawns the production host collector alongside the engine window.
pub async fn evaluate_live_engine(
    engine: &dyn Engine,
    opts: &CheckOptions,
    settings: &Settings,
    interval: Duration,
    rounds: usize,
    deadline: Duration,
) -> Result<CheckOutcome, String> {
    let mut state = AppState::new(headless_settings(settings));
    let (tx, mut rx) = mpsc::channel::<AppEvent>(256);

    let cancel = Arc::new(AtomicBool::new(false));
    let host_handle = {
        let tx = tx.clone();
        let cancel = Arc::clone(&cancel);
        let clock: Arc<dyn Clock> = Arc::new(RealClock::new());
        tokio::spawn(async move {
            let source = tokio::task::spawn_blocking(SysinfoSource::new).await;
            if let Ok(source) = source {
                crate::metrics::collector::run_host_collector(source, interval, clock, tx, cancel)
                    .await;
            }
        })
    };

    // Host memory total for limit-less container percentages (mirrors
    // the TUI wiring in app.rs; failure just means percentages skip).
    let host_mem_total = tokio::task::spawn_blocking(|| {
        let Ok(mut system) = sysinfo::System::new() else {
            return None;
        };
        system.refresh_memory();
        let total = system.total_memory();
        (total > 0).then_some(total)
    })
    .await
    .ok()
    .flatten();

    let config = window::WindowConfig {
        interval,
        rounds,
        deadline,
        host_mem_total,
    };
    let result = window::sample_window(engine, &mut state, &tx, &mut rx, &config).await;

    cancel.store(true, Ordering::Relaxed);
    host_handle.abort();

    let samples = result?;
    // Flush one diagnostics evaluation boundary (evaluations run every
    // fifth tick): five ticks always cross a multiple of five, so a
    // window cut short by the deadline still evaluates its final round.
    let flush_now = state.now;
    for _ in 0..5 {
        crate::app::update::update(&mut state, AppEvent::Tick(flush_now));
    }
    let mut groups = FindingGroups::new();
    groups.observe(&state.diag);
    let findings = groups.into_sorted();
    let unhealthy = state
        .containers
        .all_rows()
        .any(|row| row.state == ContainerState::Running && row.health == Health::Unhealthy);
    let containers = samples.containers_seen.len();
    let evaluated = samples.evaluated.len();
    Ok(CheckOutcome {
        findings,
        containers,
        evaluated,
        evidence_sufficient: containers > 0 && evaluated > 0,
        unhealthy,
        source: CheckSource::Live {
            window_ms: u64::try_from(opts.window.as_millis()).unwrap_or(u64::MAX),
            samples_requested: rounds,
            rounds_completed: samples.rounds_completed,
        },
    })
}

fn headless_settings(settings: &Settings) -> Settings {
    Settings {
        mode: Mode::Monitor,
        theme: settings.theme,
        ascii: settings.ascii,
        alt_screen: true,
        refresh_ms: settings.refresh_ms,
        docker_host: None,
        mouse: false,
        history_samples: settings.history_samples,
        log_tail: 0,
        log_limits: settings.log_limits,
        diag: settings.diag.clone(),
        record: settings.record.clone(),
        record_runtime: None,
        replay_runtime: None,
        demo_speed: None,
        allow_actions: false,
        engine: crate::engine::discovery::EngineKind::Auto,
    }
}

/// The outcome word used in rendered documents.
pub fn outcome_word(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Passed => "passed",
        Outcome::Violated => "violated",
        Outcome::Invalid(_) => "insufficient_evidence",
    }
}

fn source_value(source: &CheckSource) -> Value {
    let mut obj = Map::new();
    match source {
        CheckSource::Live {
            window_ms,
            samples_requested,
            rounds_completed,
        } => {
            obj.insert("kind".into(), Value::String("live".into()));
            obj.insert("window_ms".into(), Value::from(*window_ms));
            obj.insert(
                "samples_requested".into(),
                Value::from(*samples_requested as u64),
            );
            obj.insert(
                "rounds_completed".into(),
                Value::from(*rounds_completed as u64),
            );
        }
        CheckSource::Recording {
            duration_ms,
            events,
            completeness,
        } => {
            obj.insert("kind".into(), Value::String("recording".into()));
            obj.insert("duration_ms".into(), Value::from(*duration_ms));
            obj.insert("events".into(), Value::from(*events));
            obj.insert(
                "completeness".into(),
                Value::String(completeness.as_str().to_owned()),
            );
        }
    }
    Value::Object(obj)
}

/// Renders the `dockpulse.check/1` JSON document.
pub fn render_check_json(
    opts: &CheckOptions,
    outcome_data: &CheckOutcome,
    outcome: &Outcome,
) -> String {
    let mut root = Map::new();
    root.insert("schema".into(), Value::String("dockpulse.check/1".into()));
    root.insert(
        "tool_version".into(),
        Value::String(env!("CARGO_PKG_VERSION").to_owned()),
    );
    root.insert(
        "fail_on".into(),
        Value::String(opts.fail_on.label().to_owned()),
    );
    root.insert(
        "outcome".into(),
        Value::String(outcome_word(outcome).to_owned()),
    );
    root.insert("source".into(), source_value(&outcome_data.source));
    root.insert(
        "containers".into(),
        Value::from(outcome_data.containers as u64),
    );
    root.insert(
        "evaluated".into(),
        Value::from(outcome_data.evaluated as u64),
    );
    root.insert(
        "evidence_sufficient".into(),
        Value::Bool(outcome_data.evidence_sufficient),
    );
    let findings: Vec<Value> = outcome_data
        .findings
        .iter()
        .map(crate::report::json::finding_value)
        .collect();
    root.insert("findings".into(), Value::Array(findings));

    let mut out = serde_json::to_string_pretty(&Value::Object(root))
        .expect("check value is always serialisable");
    out.push('\n');
    out
}

/// Renders the human `check` text document.
pub fn render_check_text(
    opts: &CheckOptions,
    outcome_data: &CheckOutcome,
    outcome: &Outcome,
) -> String {
    let verdict = match outcome {
        Outcome::Passed => "PASSED",
        Outcome::Violated => "VIOLATED",
        Outcome::Invalid(_) => "INSUFFICIENT EVIDENCE",
    };
    let mut out = format!(
        "dockpulse check: {verdict} (fail-on={})\n",
        opts.fail_on.label()
    );
    match &outcome_data.source {
        CheckSource::Live {
            window_ms,
            samples_requested,
            rounds_completed,
        } => {
            out.push_str(&format!(
                "source: live window {window_ms} ms, {samples_requested} samples requested, {rounds_completed} completed\n"
            ));
        }
        CheckSource::Recording {
            duration_ms,
            events,
            completeness,
        } => {
            out.push_str(&format!(
                "source: recording {duration_ms} ms, {events} events, completeness {}\n",
                completeness.as_str()
            ));
        }
    }
    out.push_str(&format!(
        "containers: {} (evaluated {}, evidence {})\n",
        outcome_data.containers,
        outcome_data.evaluated,
        if outcome_data.evidence_sufficient {
            "sufficient"
        } else {
            "insufficient"
        },
    ));
    out.push_str(&format!("findings: {}\n", outcome_data.findings.len()));
    for f in &outcome_data.findings {
        out.push_str(&format!(
            "  {} {} {} first_seen {} ms, last_seen {} ms\n",
            f.severity.label(),
            f.rule,
            f.subject,
            f.first_seen_ms,
            f.last_seen_ms,
        ));
    }
    out
}

/// Convenience: renders in the requested format.
pub fn render_check(opts: &CheckOptions, outcome_data: &CheckOutcome, outcome: &Outcome) -> String {
    match opts.format {
        CheckFormat::Json => render_check_json(opts, outcome_data, outcome),
        CheckFormat::Text => render_check_text(opts, outcome_data, outcome),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(findings: Vec<FindingSummary>, sufficient: bool) -> CheckOutcome {
        CheckOutcome {
            findings,
            containers: 1,
            evaluated: 1,
            evidence_sufficient: sufficient,
            unhealthy: false,
            source: CheckSource::Live {
                window_ms: 30_000,
                samples_requested: 30,
                rounds_completed: 30,
            },
        }
    }

    fn finding(severity: Severity) -> FindingSummary {
        FindingSummary {
            rule: "D003".into(),
            severity,
            subject: "5b1e0c3a9d21".into(),
            first_seen_ms: 1_000,
            last_seen_ms: 2_000,
            evidence: Vec::new(),
        }
    }

    #[test]
    fn no_findings_is_exit_0() {
        assert_eq!(
            crate::error::exit_status(&policy_outcome(FailOn::Critical, &outcome(vec![], true))),
            0
        );
    }

    #[test]
    fn warn_with_fail_on_any_is_exit_1() {
        assert_eq!(
            crate::error::exit_status(&policy_outcome(
                FailOn::Any,
                &outcome(vec![finding(Severity::Warn)], true)
            )),
            1
        );
    }

    #[test]
    fn crit_with_fail_on_critical_is_exit_1() {
        assert_eq!(
            crate::error::exit_status(&policy_outcome(
                FailOn::Critical,
                &outcome(vec![finding(Severity::Crit)], true)
            )),
            1
        );
    }

    #[test]
    fn warn_with_fail_on_critical_is_exit_0() {
        assert_eq!(
            crate::error::exit_status(&policy_outcome(
                FailOn::Critical,
                &outcome(vec![finding(Severity::Warn)], true)
            )),
            0
        );
    }

    #[test]
    fn zero_containers_is_exit_2() {
        let mut data = outcome(vec![], false);
        data.containers = 0;
        data.evaluated = 0;
        assert_eq!(
            crate::error::exit_status(&policy_outcome(FailOn::Any, &data)),
            2
        );
        // Even with a critical finding present, missing evidence is 2:
        // insufficient data must never masquerade as a violation fold.
        let mut data = outcome(vec![finding(Severity::Crit)], false);
        data.containers = 0;
        assert_eq!(
            crate::error::exit_status(&policy_outcome(FailOn::Critical, &data)),
            2
        );
    }

    #[test]
    fn unhealthy_with_fail_on_unhealthy_is_exit_1() {
        let mut data = outcome(vec![], true);
        data.unhealthy = true;
        assert_eq!(
            crate::error::exit_status(&policy_outcome(FailOn::Unhealthy, &data)),
            1
        );
        assert_eq!(
            crate::error::exit_status(&policy_outcome(FailOn::Critical, &data)),
            0
        );
    }
}
