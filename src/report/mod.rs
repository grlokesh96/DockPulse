//! Phase 07 report: stream one recording through the shared reducer
//! and reduce it to a [`Summary`] (schema `dockpulse.report/1`).
//!
//! The pass is deliberately the *same* machinery replay uses —
//! `Player` + `apply_record_event` into one `AppState` — so report
//! findings cannot disagree with the TUI (pinned by
//! `report_findings_match_replay_findings`). Peak/mean accumulators are
//! folded from the same envelopes in the same single streaming pass;
//! nothing loads the whole file.

pub mod csv;
pub mod json;
pub mod text;

use std::{
    collections::{BTreeMap, HashMap},
    io,
    path::PathBuf,
};

use crate::{
    app::{
        state::{AppState, ContainerState, Health},
        update::apply_record_event,
    },
    cli::{Mode, ReplayRuntime, Settings},
    diag::{DiagEngine, Severity, TimelineKind},
    record::schema::RecordEvent,
    replay::{PlayState, Reader, ReplayError, Speed},
    sanitize::sanitize_text,
};

/// JSON schema name emitted by `dockpulse report --format json`.
pub const SCHEMA: &str = "dockpulse.report/1";

/// Recording completeness, derived from the reader's end-of-file facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completeness {
    /// An `end` record was present.
    Complete,
    /// The file ends mid-line (partial final line).
    Truncated,
    /// Lines are clean but no `end` record exists (crash/kill).
    MissingEnd,
}

impl Completeness {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Truncated => "truncated",
            Self::MissingEnd => "missing_end",
        }
    }

    fn from_reader(reader: &Reader) -> Self {
        if reader.end_reason().is_some() {
            Self::Complete
        } else if reader.tail_truncated() {
            Self::Truncated
        } else {
            Self::MissingEnd
        }
    }
}

/// Header-derived recording facts (source data, never generated here).
#[derive(Debug, Clone, PartialEq)]
pub struct RecordingMeta {
    pub schema: String,
    pub tool_version: String,
    pub recorded_at_ms: u64,
    pub tick_ms: u64,
    pub duration_ms: u64,
    pub events: u64,
    pub first_seq: u64,
    pub last_seq: u64,
}

/// Host-level aggregates over `host_metric` samples.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HostSummary {
    pub samples: u64,
    pub peak_cpu_pct: Option<f32>,
    pub mean_cpu_pct: Option<f64>,
    pub peak_mem_pct: Option<f32>,
    pub mean_mem_pct: Option<f64>,
    pub peak_load1: Option<f32>,
}

/// Per-container aggregates (identity is the 12-char id).
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerSummary {
    pub id: String,
    pub name: String,
    pub image: String,
    pub samples: u64,
    pub peak_cpu_pct: Option<f32>,
    pub mean_cpu_pct: Option<f64>,
    pub peak_mem_pct: Option<f32>,
    pub mean_mem_pct: Option<f64>,
    /// `restart` lifecycle events observed in the recording.
    pub restarts: u64,
    /// OOM-kill episodes: `die{oom_killed}` and `oom` lines for one
    /// kill within 2 s count once.
    pub oom_kills: u64,
}

/// One finding group: every activation of a (rule, subject) pair in the
/// recording, with its peak severity over the whole period.
#[derive(Debug, Clone, PartialEq)]
pub struct FindingSummary {
    pub rule: String,
    pub severity: Severity,
    /// `host`, a container id12, or a mount point.
    pub subject: String,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    /// Evidence from the finding's last observed state.
    pub evidence: Vec<(String, String)>,
}

/// A sequence-number gap in the recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    /// Last seq before the gap.
    pub after_seq: u64,
    /// First seq after the gap.
    pub before_seq: u64,
    /// Missing sequence numbers.
    pub missing: u64,
}

/// The `dockpulse.report/1` document model.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub schema: &'static str,
    pub tool_version: &'static str,
    pub recording: RecordingMeta,
    pub host: HostSummary,
    pub containers: Vec<ContainerSummary>,
    pub findings: Vec<FindingSummary>,
    pub gaps: Vec<Gap>,
    pub completeness: Completeness,
}

/// Result of the shared recording pass (report + `check --from`).
#[derive(Debug, Clone, PartialEq)]
pub struct RecordingPass {
    pub summary: Summary,
    /// Any running container was `unhealthy` at the end of the pass.
    pub unhealthy_running: bool,
}

/// Incremental finding grouper over a [`DiagEngine`]: call
/// [`FindingGroups::observe`] after each applied batch. Merging is
/// idempotent (min first-seen, max last-seen/severity), so timeline
/// eviction inside the engine can lose nothing already captured.
#[derive(Debug, Default)]
pub(crate) struct FindingGroups {
    map: BTreeMap<(String, String), FindingSummary>,
}

impl FindingGroups {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn observe(&mut self, diag: &DiagEngine) {
        for finding in diag.open_findings() {
            let key = (
                finding.rule.code().to_owned(),
                finding.subject.label(),
            );
            let entry = self.map.entry(key).or_insert_with(|| FindingSummary {
                rule: finding.rule.code().to_owned(),
                severity: finding.severity,
                subject: finding.subject.label(),
                first_seen_ms: finding.first_seen_ms,
                last_seen_ms: finding.last_seen_ms,
                evidence: Vec::new(),
            });
            entry.severity = entry.severity.max(finding.severity);
            entry.first_seen_ms = entry.first_seen_ms.min(finding.first_seen_ms);
            entry.last_seen_ms = entry.last_seen_ms.max(finding.last_seen_ms);
            entry.evidence = finding
                .evidence
                .pairs()
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
        }
        for entry in diag.timeline() {
            let key = (
                entry.rule.code().to_owned(),
                entry.subject_label.to_string(),
            );
            let group = self.map.entry(key).or_insert_with(|| FindingSummary {
                rule: entry.rule.code().to_owned(),
                severity: Severity::Info,
                subject: entry.subject_label.to_string(),
                first_seen_ms: entry.at_ms,
                last_seen_ms: entry.at_ms,
                evidence: Vec::new(),
            });
            if entry.kind == TimelineKind::Opened {
                group.first_seen_ms = group.first_seen_ms.min(entry.at_ms);
            }
            group.last_seen_ms = group.last_seen_ms.max(entry.at_ms);
            if let Some(severity) = entry.severity {
                group.severity = group.severity.max(severity);
            }
        }
    }

    /// Groups sorted by (first_seen_ms, rule, subject) — the stable
    /// report/check ordering.
    pub fn into_sorted(self) -> Vec<FindingSummary> {
        let mut findings: Vec<FindingSummary> = self.map.into_values().collect();
        findings.sort_by(|a, b| {
            (a.first_seen_ms, &a.rule, &a.subject).cmp(&(
                b.first_seen_ms,
                &b.rule,
                &b.subject,
            ))
        });
        findings
    }
}

#[derive(Debug, Default)]
struct ContainerAcc {
    name: String,
    image: String,
    samples: u64,
    cpu_sum: f64,
    cpu_count: u64,
    cpu_peak: Option<f32>,
    mem_sum: f64,
    mem_count: u64,
    mem_peak: Option<f32>,
    restarts: u64,
    oom_kills: u64,
    last_oom_t_ms: Option<u64>,
}

impl ContainerAcc {
    fn fold_cpu(&mut self, value: Option<f32>) {
        if let Some(cpu) = value {
            self.cpu_sum += f64::from(cpu);
            self.cpu_count += 1;
            self.cpu_peak = Some(self.cpu_peak.map_or(cpu, |p| p.max(cpu)));
        }
    }

    fn fold_mem(&mut self, pct: Option<f32>) {
        if let Some(mem) = pct {
            self.mem_sum += f64::from(mem);
            self.mem_count += 1;
            self.mem_peak = Some(self.mem_peak.map_or(mem, |p| p.max(mem)));
        }
    }

    fn into_summary(self, id: String) -> ContainerSummary {
        ContainerSummary {
            id,
            name: self.name,
            image: self.image,
            samples: self.samples,
            peak_cpu_pct: self.cpu_peak,
            mean_cpu_pct: (self.cpu_count > 0)
                .then(|| self.cpu_sum / self.cpu_count as f64),
            peak_mem_pct: self.mem_peak,
            mean_mem_pct: (self.mem_count > 0)
                .then(|| self.mem_sum / self.mem_count as f64),
            restarts: self.restarts,
            oom_kills: self.oom_kills,
        }
    }
}

#[derive(Debug, Default)]
struct HostAcc {
    samples: u64,
    cpu_sum: f64,
    cpu_count: u64,
    cpu_peak: Option<f32>,
    mem_sum: f64,
    mem_count: u64,
    mem_peak: Option<f32>,
    load1_peak: Option<f32>,
}

impl HostAcc {
    fn into_summary(self) -> HostSummary {
        HostSummary {
            samples: self.samples,
            peak_cpu_pct: self.cpu_peak,
            mean_cpu_pct: (self.cpu_count > 0)
                .then(|| self.cpu_sum / self.cpu_count as f64),
            peak_mem_pct: self.mem_peak,
            mean_mem_pct: (self.mem_count > 0)
                .then(|| self.mem_sum / self.mem_count as f64),
            peak_load1: self.load1_peak,
        }
    }
}

fn mem_pct(used: Option<u64>, total: Option<u64>) -> Option<f32> {
    match (used, total) {
        (Some(used), Some(total)) if total > 0 => {
            Some((used as f64 / total as f64 * 100.0) as f32)
        }
        _ => None,
    }
}

/// Builds the headless replay settings for a pass: the caller's diag
/// configuration (so report rules match the TUI), everything else inert.
fn replay_settings(base: &Settings, reader: Reader, path: PathBuf) -> Settings {
    Settings {
        mode: Mode::Replay,
        theme: base.theme,
        ascii: base.ascii,
        alt_screen: true,
        refresh_ms: base.refresh_ms,
        docker_host: None,
        mouse: false,
        history_samples: base.history_samples,
        log_tail: base.log_tail,
        log_limits: base.log_limits.clone(),
        diag: base.diag.clone(),
        record: base.record.clone(),
        record_runtime: None,
        replay_runtime: Some(ReplayRuntime {
            reader,
            path,
            // Speed One: the pass drives the head in fixed 100 ms steps
            // (see summarize_recording), independent of playback speed.
            speed: Speed::One,
        }),
        demo_speed: None,
        allow_actions: false,
        engine: crate::engine::discovery::EngineKind::Auto,
    }
}

/// Streams `reader` through the shared reducer to the end, folding
/// aggregates and finding groups on the way. `base` supplies the diag
/// configuration (thresholds/rules) exactly as replay would use it.
pub fn summarize_recording(reader: Reader, base: &Settings) -> Result<RecordingPass, ReplayError> {
    let header = reader.header().clone();
    let meta = RecordingMeta {
        schema: header.schema.clone(),
        tool_version: header.tool_version.clone(),
        recorded_at_ms: header.recorded_at_ms,
        tick_ms: header.tick_ms,
        duration_ms: reader.duration_ms(),
        events: reader.total_events(),
        first_seq: header.first_seq,
        last_seq: reader.final_last_seq(),
    };
    let gaps: Vec<Gap> = reader
        .gaps()
        .iter()
        .map(|g| Gap {
            after_seq: g.expected.saturating_sub(1),
            before_seq: g.found,
            missing: g.found.saturating_sub(g.expected),
        })
        .collect();
    let completeness = Completeness::from_reader(&reader);
    let path = reader.path().to_path_buf();

    let mut state = AppState::new(replay_settings(base, reader, path));
    let mut player = state.replay.take().expect("replay player present");
    let base_unix_ms = player.base_unix_ms();

    let mut host = HostAcc::default();
    let mut containers: HashMap<String, ContainerAcc> = HashMap::new();
    let mut groups = FindingGroups::new();

    loop {
        let advance = player.advance(100);
        for envelope in &advance.applied {
            match &envelope.event {
                RecordEvent::HostMetric(m) => {
                    host.samples += 1;
                    if let Some(cpu) = m.cpu_pct {
                        host.cpu_sum += f64::from(cpu);
                        host.cpu_count += 1;
                        host.cpu_peak = Some(host.cpu_peak.map_or(cpu, |p| p.max(cpu)));
                    }
                    if let Some(pct) = mem_pct(m.mem_used, m.mem_total) {
                        host.mem_sum += f64::from(pct);
                        host.mem_count += 1;
                        host.mem_peak = Some(host.mem_peak.map_or(pct, |p| p.max(pct)));
                    }
                    if let Some(load1) = m.load1 {
                        host.load1_peak =
                            Some(host.load1_peak.map_or(load1, |p| p.max(load1)));
                    }
                }
                RecordEvent::Inventory(inv) => {
                    for c in &inv.containers {
                        let entry = containers.entry(c.id12.clone()).or_default();
                        entry.name = sanitize_text(&c.name);
                        entry.image = sanitize_text(&c.image);
                    }
                }
                RecordEvent::ContainerStat(s) => {
                    let entry = containers.entry(s.id12.clone()).or_default();
                    entry.samples += 1;
                    entry.fold_cpu(s.cpu_pct);
                    let pct = s.mem_pct.or_else(|| mem_pct(s.mem_used, s.mem_limit));
                    entry.fold_mem(pct);
                }
                RecordEvent::Lifecycle(l) => {
                    let entry = containers.entry(l.id12.clone()).or_default();
                    match l.event.as_str() {
                        "restart" => entry.restarts += 1,
                        "oom" => count_oom(entry, envelope.t_ms),
                        "die" if l.oom_killed == Some(true) => {
                            count_oom(entry, envelope.t_ms)
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            apply_record_event(&mut state, envelope, base_unix_ms);
        }
        if advance.moved || !advance.applied.is_empty() {
            // Diagnostics evaluate on Tick cadence in the reducer
            // (every fifth tick, plus lifecycle events). Replay the
            // same cadence at a fixed 100 ms of recorded time so the
            // derived findings match interactive replay exactly.
            crate::app::update::update(
                &mut state,
                crate::app::event::AppEvent::Tick(player.head_ms()),
            );
            groups.observe(&state.diag);
        }
        if let Some(error) = player.playback_error() {
            return Err(ReplayError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                error.to_owned(),
            )));
        }
        if player.state() == PlayState::Ended
            || (advance.applied.is_empty() && !advance.moved)
        {
            break;
        }
    }

    let unhealthy_running = state
        .containers
        .all_rows()
        .any(|row| row.state == ContainerState::Running && row.health == Health::Unhealthy);

    let mut summaries: Vec<ContainerSummary> = containers
        .into_iter()
        .map(|(id, acc)| acc.into_summary(id))
        .collect();
    summaries.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));

    Ok(RecordingPass {
        summary: Summary {
            schema: SCHEMA,
            tool_version: env!("CARGO_PKG_VERSION"),
            recording: meta,
            host: host.into_summary(),
            containers: summaries,
            findings: groups.into_sorted(),
            gaps,
            completeness,
        },
        unhealthy_running,
    })
}

/// Streaming summary of one recording (see [`summarize_recording`]).
pub fn summarize(reader: Reader, base: &Settings) -> Result<Summary, ReplayError> {
    Ok(summarize_recording(reader, base)?.summary)
}

/// One OOM episode counts once even when the engine reports both a
/// `die{oom_killed:true}` and an `oom` line for the same kill.
fn count_oom(acc: &mut ContainerAcc, t_ms: u64) {
    let duplicate = acc
        .last_oom_t_ms
        .is_some_and(|last| t_ms.abs_diff(last) <= 2_000);
    if !duplicate {
        acc.oom_kills += 1;
        acc.last_oom_t_ms = Some(t_ms);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::{
        cli::{Mode, Settings},
        logs::LogLimits,
        ui::theme::ThemeKind,
    };

    use super::*;

    fn base_settings() -> Settings {
        Settings {
            mode: Mode::Monitor,
            theme: ThemeKind::Dark,
            ascii: false,
            alt_screen: true,
            refresh_ms: 1_000,
            docker_host: None,
            mouse: false,
            history_samples: 60,
            log_tail: 200,
            log_limits: LogLimits::default(),
            diag: crate::config::DiagConfig::default(),
            record: crate::config::RecordConfig::default(),
            record_runtime: None,
            replay_runtime: None,
            demo_speed: None,
            allow_actions: false,
            engine: crate::engine::discovery::EngineKind::Auto,
        }
    }

    fn open_fixture(name: &str) -> Reader {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/recordings")
            .join(name);
        Reader::open(&path).unwrap_or_else(|e| panic!("open {name}: {e}"))
    }

    fn summarize_fixture(name: &str) -> Summary {
        summarize(open_fixture(name), &base_settings()).expect("summarize")
    }

    #[test]
    fn summarises_peak_and_mean_cpu() {
        let summary = summarize_fixture("lifecycle.jsonl");
        let api = summary
            .containers
            .iter()
            .find(|c| c.id == "5b1e0c3a9d21")
            .expect("api container");
        // Fixture stats: cpu 10/20/30, mem_pct 50/60/70.
        assert_eq!(api.peak_cpu_pct, Some(30.0));
        assert_eq!(api.mean_cpu_pct, Some(20.0));
        assert_eq!(api.peak_mem_pct, Some(70.0));
        assert_eq!(api.mean_mem_pct, Some(60.0));
        assert_eq!(api.samples, 3);
        assert!(summary.host.samples >= 1);
    }

    #[test]
    fn counts_restarts_and_oom_events() {
        let summary = summarize_fixture("lifecycle.jsonl");
        let api = summary
            .containers
            .iter()
            .find(|c| c.id == "5b1e0c3a9d21")
            .expect("api container");
        assert_eq!(api.restarts, 2);
        // die{oom_killed} + oom at the same t_ms count as one episode.
        assert_eq!(api.oom_kills, 1);
    }

    #[test]
    fn records_gaps_from_seq_jumps() {
        let summary = summarize_fixture("seq_gap.jsonl");
        assert_eq!(summary.gaps.len(), 1);
        let gap = summary.gaps[0];
        assert!(gap.missing >= 1, "missing={gap:?}");
        assert_eq!(gap.before_seq, gap.after_seq + gap.missing + 1);
    }

    #[test]
    fn truncated_recording_is_flagged() {
        let summary = summarize_fixture("truncated.jsonl");
        assert_eq!(summary.completeness, Completeness::Truncated);
        assert_ne!(summary.completeness.as_str(), "complete");
    }

    #[test]
    fn minimal_recording_summarises_to_empty_sections() {
        let summary = summarize_fixture("minimal.jsonl");
        assert_eq!(summary.completeness, Completeness::Complete);
        // The fixture carries one inventory container + one stat sample.
        assert_eq!(summary.containers.len(), 1);
        assert_eq!(summary.containers[0].id, "5b1e0c3a9d21");
        assert_eq!(summary.containers[0].samples, 1);
        assert!(summary.gaps.is_empty());
        assert_eq!(summary.host.samples, 2);
        // The recorded finding line is ingested by the reducer pass.
        assert!(
            summary.findings.iter().any(|f| f.rule == "D003"),
            "findings: {:?}",
            summary.findings
        );
    }

    #[test]
    fn groups_findings_by_rule_and_subject() {
        let summary = summarize_fixture("demo_dump.jsonl");
        assert!(!summary.findings.is_empty());
        let mut keys: Vec<(&str, &str)> = summary
            .findings
            .iter()
            .map(|f| (f.rule.as_str(), f.subject.as_str()))
            .collect();
        let total = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), total, "finding groups must be unique");
        assert!(summary.findings.iter().any(|f| f.rule == "D004"));
    }
}
