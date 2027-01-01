//! Evidence-based diagnostics (Phase 05).
//!
//! A deterministic, pure-function-of-inputs rule engine implementing
//! exactly the documented rules D001–D010 (PRD §5). The engine observes
//! metrics and lifecycle evidence only: it never mutates containers or the
//! host, never executes anything, and never claims a cause as fact —
//! suspected causes are labelled [`Observedness::Suspected`] and every
//! rule carries the PRD §5.1 investigation hint for display.
//!
//! Missing, stale, or unavailable metrics are *unknown*: they are never
//! fed to a tracker as zero and never trigger a finding.
//!
//! Identity: findings attach to a full [`ContainerId`] (displayed as the
//! 12-char `id12`), never to a container name. A recreated container that
//! reuses a name is a different subject with isolated findings.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt::Write as _,
    sync::Arc,
};

use crate::{
    app::state::ContainerId,
    config::DiagConfig,
    engine::{LifecycleAction, LifecycleEvent},
};

/// The ten documented rules. No others exist in Phase 05.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RuleId {
    D001,
    D002,
    D003,
    D004,
    D005,
    D006,
    D007,
    D008,
    D009,
    D010,
}

impl RuleId {
    pub const ALL: [RuleId; 10] = [
        RuleId::D001,
        RuleId::D002,
        RuleId::D003,
        RuleId::D004,
        RuleId::D005,
        RuleId::D006,
        RuleId::D007,
        RuleId::D008,
        RuleId::D009,
        RuleId::D010,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            RuleId::D001 => "D001",
            RuleId::D002 => "D002",
            RuleId::D003 => "D003",
            RuleId::D004 => "D004",
            RuleId::D005 => "D005",
            RuleId::D006 => "D006",
            RuleId::D007 => "D007",
            RuleId::D008 => "D008",
            RuleId::D009 => "D009",
            RuleId::D010 => "D010",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            RuleId::D001 => "Container CPU saturation",
            RuleId::D002 => "Host CPU saturation",
            RuleId::D003 => "Container memory pressure",
            RuleId::D004 => "Possible memory leak",
            RuleId::D005 => "OOM termination",
            RuleId::D006 => "Frequent restarts",
            RuleId::D007 => "Container unhealthy",
            RuleId::D008 => "Unexpected exit",
            RuleId::D009 => "Disk capacity pressure",
            RuleId::D010 => "Persistently underutilised",
        }
    }

    /// Investigation hint (PRD §5.1). Shown to the user, never executed.
    pub const fn hint(self) -> &'static str {
        match self {
            RuleId::D001 => {
                "Compare with sibling replicas; check for a busy loop or a cold-started instance"
            }
            RuleId::D002 => "Identify the top containers by CPU; check for a runaway batch job",
            RuleId::D003 => {
                "Compare mem_used against the limit; check heap settings and request concurrency"
            }
            RuleId::D004 => {
                "Plot the trend; correlate with traffic; look for unbounded caches or retained buffers"
            }
            RuleId::D005 => {
                "Read the die event evidence; confirm the limit; check for a leak (D004) or a burst"
            }
            RuleId::D006 => {
                "Read exit codes across restarts; check liveness/readiness probes and dependencies"
            }
            RuleId::D007 => {
                "Read the healthcheck output in the container logs; check start period and timeouts"
            }
            RuleId::D008 => {
                "Read the last log lines before exit; check the entrypoint and config mounts"
            }
            RuleId::D009 => {
                "Identify the mount and the largest consumers; check log rotation and volume growth"
            }
            RuleId::D010 => {
                "Confirm it is intentional (idle replica, sidecar); consider scaling down"
            }
        }
    }
}

/// Finding severity, ordered `Info < Warn < Crit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Info,
    Warn,
    Crit,
}

impl Severity {
    pub const fn label(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warn => "warn",
            Severity::Crit => "crit",
        }
    }
}

/// Whether the finding states an observed fact or a suspected cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Observedness {
    Observed,
    Suspected,
}

impl Observedness {
    pub const fn label(self) -> &'static str {
        match self {
            Observedness::Observed => "observed",
            Observedness::Suspected => "suspected",
        }
    }
}

/// What a finding is about. Container identity is the full engine id;
/// names are display labels only.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Subject {
    Host,
    Container(ContainerId),
    /// Keyed by mount point.
    Mount(Arc<str>),
}

impl Subject {
    /// Stable display label: `host`, the container `id12`, or the mount point.
    pub fn label(&self) -> String {
        match self {
            Subject::Host => "host".to_owned(),
            Subject::Container(id) => crate::engine::short_id(id),
            Subject::Mount(point) => point.to_string(),
        }
    }
}

/// Bounded finding evidence: at most 8 key/value pairs, values truncated
/// to 64 characters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Evidence {
    pairs: Vec<(Arc<str>, Arc<str>)>,
}

impl Evidence {
    pub const MAX_PAIRS: usize = 8;
    pub const MAX_VALUE_CHARS: usize = 64;

    pub fn new() -> Self {
        Self { pairs: Vec::new() }
    }

    /// Appends one pair (ignored past the cap); the value is truncated to
    /// 64 chars on a char boundary.
    pub fn push(&mut self, key: &str, value: impl std::fmt::Display) {
        if self.pairs.len() >= Self::MAX_PAIRS {
            return;
        }
        let raw = value.to_string();
        let truncated: String = raw.chars().take(Self::MAX_VALUE_CHARS).collect();
        self.pairs
            .push((Arc::from(key), Arc::from(truncated.as_str())));
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(k, _)| &**k == key)
            .map(|(_, v)| &**v)
    }

    pub fn pairs(&self) -> &[(Arc<str>, Arc<str>)] {
        &self.pairs
    }

    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// Single-line `key=value key=value` rendering for panels.
    pub fn snippet(&self) -> String {
        let mut out = String::new();
        for (k, v) in &self.pairs {
            if !out.is_empty() {
                out.push(' ');
            }
            let _ = write!(out, "{k}={v}");
        }
        out
    }
}

/// One open diagnostic finding.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub rule: RuleId,
    pub subject: Subject,
    pub severity: Severity,
    pub observedness: Observedness,
    pub title: Arc<str>,
    pub evidence: Evidence,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub occurrences: u64,
}

/// What changed in one evaluation. The reducer/UI consume these deltas;
/// the engine has already applied them to its open-findings set.
#[derive(Debug, Clone, PartialEq)]
pub enum FindingDelta {
    Opened(Finding),
    /// Severity (or evidence) changed on an already-open finding.
    Updated(Finding),
    Resolved(RuleId, Subject),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineKind {
    Opened,
    Escalated,
    Resolved,
}

/// One immutable incident-timeline entry (bounded retention).
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineEntry {
    pub at_ms: u64,
    pub rule: RuleId,
    pub subject: Subject,
    /// Display label captured when the entry was written.
    pub subject_label: Arc<str>,
    pub kind: TimelineKind,
    pub severity: Option<Severity>,
    pub title: Arc<str>,
}

/// Health observation fed to the engine. `Unknown` covers no-healthcheck
/// and unavailable evidence alike: it neither breaches nor clears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthObs {
    Starting,
    Healthy,
    Unhealthy,
    Unknown,
}

/// One container metric sample. Every metric is optional; `None` means
/// unavailable and is never treated as zero. `stale` samples are presence
/// only and are not fed to any tracker.
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerSample {
    pub at_ms: u64,
    pub cpu_pct: Option<f32>,
    pub mem_pct: Option<f32>,
    pub mem_used: Option<u64>,
    pub mem_limit: Option<u64>,
    pub restarts: Option<u64>,
    pub health: HealthObs,
    /// Currently running (from inventory state at sample time).
    pub running: bool,
    /// Currently in an exited state.
    pub exited: bool,
    pub exit_code: Option<i32>,
    pub oom_killed: bool,
    pub stale: bool,
}

impl Default for ContainerSample {
    fn default() -> Self {
        Self {
            at_ms: 0,
            cpu_pct: None,
            mem_pct: None,
            mem_used: None,
            mem_limit: None,
            restarts: None,
            health: HealthObs::Unknown,
            running: false,
            exited: false,
            exit_code: None,
            oom_killed: false,
            stale: false,
        }
    }
}

/// All samples buffered for one container since the last evaluation, plus
/// its current presence. A feed with no samples still marks the container
/// as known (findings for unknown containers resolve).
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerFeed {
    pub id: ContainerId,
    /// Display label only; never used as identity.
    pub name: Arc<str>,
    pub samples: Vec<ContainerSample>,
    /// Current running state (for sample-free recovery checks).
    pub present_running: bool,
}

/// One filesystem sample within a host sample.
#[derive(Debug, Clone, PartialEq)]
pub struct MountSample {
    pub mount_point: Arc<str>,
    pub name: Arc<str>,
    pub used_pct: Option<f32>,
}

/// One host metric sample buffered since the last evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct HostFeed {
    pub at_ms: u64,
    pub cpu_pct: Option<f32>,
    pub mounts: Vec<MountSample>,
    pub stale: bool,
}

/// Everything one evaluation consumes. Built by the reducer from current
/// rows/samples; the engine itself performs no I/O.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiagInputs {
    pub host: Vec<HostFeed>,
    pub containers: Vec<ContainerFeed>,
    /// Lifecycle events observed since the last evaluation.
    pub events: Vec<LifecycleEvent>,
}

// ---------------------------------------------------------------------------
// Engine state
// ---------------------------------------------------------------------------

type Series = VecDeque<(u64, f64)>;

struct Tracker {
    series: Series,
    /// Secondary series (D010 memory %; D001/D002/D003 leave it empty).
    series2: Series,
    restarts_at: VecDeque<u64>,
    last_restart_count: Option<u64>,
    unhealthy_streak: u32,
    healthy_streak: u32,
    running_since: Option<u64>,
    peak_mem: f64,
    last_cpu_pct: Option<f32>,
    last_mem_pct: Option<f32>,
    last_mem_used: Option<u64>,
    /// Dedupe key for exit handling (sample `at_ms`, or eval `now` for
    /// engine events). The same exit handled twice is ignored.
    last_exit_key: Option<u64>,
    open: Option<Finding>,
    cooldown_until: u64,
    last_seen_ms: u64,
    last_sample_at: Option<u64>,
}

impl Tracker {
    fn new(now: u64) -> Self {
        Self {
            series: VecDeque::new(),
            series2: VecDeque::new(),
            restarts_at: VecDeque::new(),
            last_restart_count: None,
            unhealthy_streak: 0,
            healthy_streak: 0,
            running_since: None,
            peak_mem: 0.0,
            last_cpu_pct: None,
            last_mem_pct: None,
            last_mem_used: None,
            last_exit_key: None,
            open: None,
            cooldown_until: 0,
            last_seen_ms: now,
            last_sample_at: None,
        }
    }
}

/// The stateful diagnostics engine: trackers + open findings + timeline.
/// [`DiagEngine::evaluate`] is a pure function of (engine state, inputs,
/// config, now) — no clock, RNG, or I/O — so identical input sequences
/// produce identical delta sequences.
#[derive(Default)]
pub struct DiagEngine {
    trackers: HashMap<(RuleId, Subject), Tracker>,
    timeline: VecDeque<TimelineEntry>,
    last_eval_ms: Option<u64>,
}

impl std::fmt::Debug for DiagEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiagEngine")
            .field("trackers", &self.trackers.len())
            .field("timeline", &self.timeline.len())
            .field("last_eval_ms", &self.last_eval_ms)
            .finish()
    }
}

impl DiagEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.trackers.clear();
        self.timeline.clear();
        self.last_eval_ms = None;
    }

    pub fn tracker_count(&self) -> usize {
        self.trackers.len()
    }

    /// App-clock time of the most recent evaluation, if any.
    pub fn last_eval_ms(&self) -> Option<u64> {
        self.last_eval_ms
    }

    pub fn timeline(&self) -> &VecDeque<TimelineEntry> {
        &self.timeline
    }

    /// Currently open findings, worst severity first, then oldest first.
    pub fn open_findings(&self) -> Vec<Finding> {
        let mut open: Vec<Finding> = self
            .trackers
            .values()
            .filter_map(|t| t.open.clone())
            .collect();
        open.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then(a.first_seen_ms.cmp(&b.first_seen_ms))
                .then(a.rule.code().cmp(b.rule.code()))
                .then(a.subject.label().cmp(&b.subject.label()))
        });
        open
    }

    /// Ingests a finding carried by a recording (offline replay). The
    /// recorded finding opens (or refreshes) the tracker slot as display
    /// evidence without touching derivation state, so sample-derived
    /// findings still open/resolve on cadence while recorded-only
    /// findings (e.g. whose samples were dropped) remain visible.
    pub fn ingest_recorded(&mut self, finding: Finding) {
        let key = (finding.rule, finding.subject.clone());
        let first_seen = finding.first_seen_ms;
        let tr = self
            .trackers
            .entry(key)
            .or_insert_with(|| Tracker::new(first_seen));
        let replace = match &tr.open {
            None => true,
            Some(cur) => {
                finding.last_seen_ms > cur.last_seen_ms
                    || cur.first_seen_ms != finding.first_seen_ms
            }
        };
        if replace {
            tr.open = Some(finding);
        }
    }

    /// Worst open severity for one container, if any (drives row glyphs).
    pub fn worst_open_for(&self, id: &ContainerId) -> Option<Severity> {
        self.trackers
            .values()
            .filter(|t| matches!(&t.open, Some(f) if f.subject == Subject::Container(id.clone())))
            .filter_map(|t| t.open.as_ref().map(|f| f.severity))
            .max()
    }

    fn tracker(&mut self, rule: RuleId, subject: Subject, now: u64) -> &mut Tracker {
        let t = self
            .trackers
            .entry((rule, subject))
            .or_insert_with(|| Tracker::new(now));
        t.last_seen_ms = t.last_seen_ms.max(now);
        t
    }

    /// Evaluates all rules against `inputs` at app-clock `now`.
    pub fn evaluate(
        &mut self,
        inputs: &DiagInputs,
        cfg: &DiagConfig,
        now: u64,
    ) -> Vec<FindingDelta> {
        let mut out: Vec<FindingDelta> = Vec::new();
        if !cfg.enabled {
            return out;
        }
        self.last_eval_ms = Some(now);

        // 1. Lifecycle events first: D005/D008 react immediately.
        for event in &inputs.events {
            self.handle_event(cfg, event, now, &mut out);
        }

        // 2. Host feeds: D002 (CPU) and D009 (per-mount disk).
        for feed in &inputs.host {
            if feed.stale {
                continue;
            }
            if cfg.rule_enabled("D002")
                && let Some(cpu) = feed.cpu_pct
            {
                let tr = self.tracker(RuleId::D002, Subject::Host, now);
                push_sample(tr, feed.at_ms, f64::from(cpu));
                tr.last_cpu_pct = Some(cpu);
            }
            if cfg.rule_enabled("D009") {
                for mount in &feed.mounts {
                    let Some(pct) = mount.used_pct else { continue };
                    let subject = Subject::Mount(mount.mount_point.clone());
                    let tr = self.tracker(RuleId::D009, subject, now);
                    push_sample(tr, feed.at_ms, f64::from(pct));
                }
            }
        }
        if cfg.rule_enabled("D002") && self.trackers.contains_key(&(RuleId::D002, Subject::Host)) {
            self.eval_cpu_saturation(cfg, RuleId::D002, &Subject::Host, now, &mut out);
        }
        if cfg.rule_enabled("D009") {
            let mounts: Vec<Subject> = self
                .trackers
                .keys()
                .filter(|(r, _)| *r == RuleId::D009)
                .map(|(_, s)| s.clone())
                .collect();
            for subject in mounts {
                self.eval_disk(cfg, &subject, now, &mut out);
            }
        }

        // 3. Container feeds.
        let known: HashSet<ContainerId> = inputs.containers.iter().map(|f| f.id.clone()).collect();
        for feed in &inputs.containers {
            self.ingest_container(cfg, feed, now, &mut out);
        }

        // 4. Time-based recovery for containers without fresh samples:
        // D006 (restart window expiry) and D008 (60 s running) are checked
        // for every known container each evaluation.
        for feed in &inputs.containers {
            if cfg.rule_enabled("D006") {
                self.eval_restarts(cfg, &feed.id, now, &mut out);
            }
            if cfg.rule_enabled("D008") {
                self.eval_unexpected_exit_recovery(
                    cfg,
                    &feed.id,
                    feed.present_running,
                    now,
                    &mut out,
                );
            }
        }

        // 5. Disappearance: open findings for containers no longer known
        // resolve and their trackers are dropped (ids are unique, so a
        // recreated namesake starts with isolated state).
        let gone: Vec<(RuleId, Subject)> = self
            .trackers
            .keys()
            .filter(|(_, s)| matches!(s, Subject::Container(id) if !known.contains(id)))
            .cloned()
            .collect();
        for (rule, subject) in gone {
            if let Some(tr) = self.trackers.get_mut(&(rule, subject.clone())) {
                let cooldown = cooldown_ms(rule);
                resolve_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    rule,
                    &subject,
                    now,
                    cooldown,
                    &mut out,
                );
            }
            self.trackers.remove(&(rule, subject));
        }

        // 6. Tracker cap: evict least-recently-seen inactive trackers.
        self.enforce_cap(cfg, now, &mut out);

        out
    }

    fn handle_event(
        &mut self,
        cfg: &DiagConfig,
        event: &LifecycleEvent,
        now: u64,
        out: &mut Vec<FindingDelta>,
    ) {
        let subject = Subject::Container(event.id.clone());
        match event.action {
            LifecycleAction::Died | LifecycleAction::Killed => {
                let oom = event.oom_killed;
                self.handle_exit(
                    cfg,
                    &subject,
                    event.exit_code,
                    oom,
                    "engine-event",
                    now,
                    now,
                    out,
                );
            }
            LifecycleAction::OomKilled => {
                // The action itself is engine-reported OOM evidence.
                self.handle_exit(
                    cfg,
                    &subject,
                    event.exit_code,
                    true,
                    "engine-event",
                    now,
                    now,
                    out,
                );
            }
            LifecycleAction::Destroyed => {
                // Disappearance handling resolves open findings.
            }
            _ => {}
        }
    }

    /// Shared exit handling for engine `die` events and container-state
    /// samples. `dedupe_key` prevents the same exit counting twice when
    /// both paths observe it.
    #[allow(clippy::too_many_arguments)]
    fn handle_exit(
        &mut self,
        cfg: &DiagConfig,
        subject: &Subject,
        exit_code: Option<i32>,
        oom_killed: bool,
        source: &str,
        dedupe_key: u64,
        now: u64,
        out: &mut Vec<FindingDelta>,
    ) {
        if oom_killed {
            if !cfg.rule_enabled("D005") {
                return;
            }
            let tr = self
                .trackers
                .entry((RuleId::D005, subject.clone()))
                .or_insert_with(|| Tracker::new(now));
            tr.last_seen_ms = tr.last_seen_ms.max(now);
            if tr.last_exit_key == Some(dedupe_key) {
                return;
            }
            tr.last_exit_key = Some(dedupe_key);
            let mut ev = Evidence::new();
            ev.push("oom_killed", "true");
            ev.push(
                "exit_code",
                exit_code.map_or_else(|| "?".into(), |c| c.to_string()),
            );
            ev.push("source", source);
            open_finding(
                &mut self.timeline,
                cfg,
                tr,
                RuleId::D005,
                subject,
                Severity::Crit,
                Observedness::Observed,
                "Confirmed OOM termination",
                ev,
                now,
                60_000,
                out,
            );
            return;
        }
        let Some(code) = exit_code else { return };
        if code == 0 {
            return;
        }
        if code == 137 {
            // Exit 137 alone never confirms OOM (PRD §5 global constraint):
            // info-level "possible signal termination" only.
            if !cfg.rule_enabled("D005") {
                return;
            }
            let tr = self
                .trackers
                .entry((RuleId::D005, subject.clone()))
                .or_insert_with(|| Tracker::new(now));
            tr.last_seen_ms = tr.last_seen_ms.max(now);
            if tr.last_exit_key == Some(dedupe_key) {
                return;
            }
            tr.last_exit_key = Some(dedupe_key);
            let mut ev = Evidence::new();
            ev.push("exit_code", code);
            ev.push("oom_killed", "false");
            ev.push("note", "possible signal termination");
            open_finding(
                &mut self.timeline,
                cfg,
                tr,
                RuleId::D005,
                subject,
                Severity::Info,
                Observedness::Suspected,
                "Exit 137 — possible signal termination",
                ev,
                now,
                60_000,
                out,
            );
            return;
        }
        if !cfg.rule_enabled("D008") {
            return;
        }
        let tr = self
            .trackers
            .entry((RuleId::D008, subject.clone()))
            .or_insert_with(|| Tracker::new(now));
        tr.last_seen_ms = tr.last_seen_ms.max(now);
        if tr.last_exit_key == Some(dedupe_key) {
            return;
        }
        tr.last_exit_key = Some(dedupe_key);
        tr.running_since = None;
        let mut ev = Evidence::new();
        ev.push("exit_code", code);
        ev.push("oom_killed", "false");
        ev.push("source", source);
        open_finding(
            &mut self.timeline,
            cfg,
            tr,
            RuleId::D008,
            subject,
            Severity::Warn,
            Observedness::Observed,
            "Unexpected exit",
            ev,
            now,
            120_000,
            out,
        );
    }

    fn ingest_container(
        &mut self,
        cfg: &DiagConfig,
        feed: &ContainerFeed,
        now: u64,
        out: &mut Vec<FindingDelta>,
    ) {
        let subject = Subject::Container(feed.id.clone());
        let mut healthy_running_seen = false;
        let mut first_exit: Option<&ContainerSample> = None;

        // Flags pass (no tracker access): healthy-running recovery and
        // the first sample-observed exit, exactly as the old interleaved
        // loop computed them (stale samples skipped).
        for sample in &feed.samples {
            if sample.stale {
                continue;
            }
            if sample.running && sample.health == HealthObs::Healthy {
                healthy_running_seen = true;
            }
            if sample.exited && sample.exit_code.is_some() && first_exit.is_none() {
                first_exit = Some(sample);
            }
        }

        // Per-rule ingestion, rule-outer/sample-inner: each rule's
        // tracker is resolved once per container instead of once per
        // sample (Phase 09 bench: diag_eval). Rules touch disjoint
        // trackers, so the reordering is semantics-preserving.
        if cfg.rule_enabled("D001") {
            let mut touched = false;
            let mut tr = None;
            for sample in &feed.samples {
                if sample.stale {
                    continue;
                }
                if let Some(cpu) = sample.cpu_pct {
                    if !touched {
                        tr = Some(self.tracker(RuleId::D001, subject.clone(), now));
                        touched = true;
                    }
                    let tr = tr.as_mut().expect("tracker resolved above");
                    push_sample(tr, sample.at_ms, f64::from(cpu));
                    tr.last_cpu_pct = Some(cpu);
                }
            }
            let _ = tr;
        }
        if cfg.rule_enabled("D003") {
            let mut tr = None;
            for sample in &feed.samples {
                if sample.stale {
                    continue;
                }
                if let (Some(pct), Some(limit)) = (sample.mem_pct, sample.mem_limit)
                    && limit > 0
                {
                    if tr.is_none() {
                        tr = Some(self.tracker(RuleId::D003, subject.clone(), now));
                    }
                    let tr = tr.as_mut().expect("tracker resolved above");
                    push_sample(tr, sample.at_ms, f64::from(pct));
                    tr.last_mem_pct = Some(pct);
                    tr.last_mem_used = sample.mem_used;
                }
            }
        }
        if cfg.rule_enabled("D004") {
            let mut tr = None;
            for sample in &feed.samples {
                if sample.stale {
                    continue;
                }
                if let (Some(used), Some(limit)) = (sample.mem_used, sample.mem_limit)
                    && limit > 0
                {
                    if tr.is_none() {
                        tr = Some(self.tracker(RuleId::D004, subject.clone(), now));
                    }
                    let tr = tr.as_mut().expect("tracker resolved above");
                    push_sample(tr, sample.at_ms, used as f64);
                    tr.peak_mem = tr.peak_mem.max(used as f64);
                    tr.last_mem_used = Some(used);
                    tr.last_mem_pct = sample.mem_pct;
                }
            }
        }
        if cfg.rule_enabled("D006") {
            let mut tr = None;
            for sample in &feed.samples {
                if sample.stale {
                    continue;
                }
                if tr.is_none() {
                    tr = Some(self.tracker(RuleId::D006, subject.clone(), now));
                }
                // SAFETY of unwrap: tr was just created above when None.
                let tr = tr.as_mut().expect("tracker resolved above");
                ingest_restart_count(tr, sample);
            }
        }
        if cfg.rule_enabled("D007") {
            let mut tr = None;
            for sample in &feed.samples {
                if sample.stale {
                    continue;
                }
                if tr.is_none() {
                    tr = Some(self.tracker(RuleId::D007, subject.clone(), now));
                }
                let tr = tr.as_mut().expect("tracker resolved above");
                match sample.health {
                    HealthObs::Healthy => {
                        tr.healthy_streak += 1;
                        tr.unhealthy_streak = 0;
                    }
                    HealthObs::Unhealthy => {
                        tr.unhealthy_streak += 1;
                        tr.healthy_streak = 0;
                    }
                    HealthObs::Starting => {
                        tr.healthy_streak = 0;
                        tr.unhealthy_streak = 0;
                    }
                    HealthObs::Unknown => {}
                }
            }
        }
        if cfg.rule_enabled("D010") {
            let mut tr = None;
            for sample in &feed.samples {
                if sample.stale {
                    continue;
                }
                if let (Some(cpu), Some(mem)) = (sample.cpu_pct, sample.mem_pct) {
                    if tr.is_none() {
                        tr = Some(self.tracker(RuleId::D010, subject.clone(), now));
                    }
                    let tr = tr.as_mut().expect("tracker resolved above");
                    push_both(tr, sample.at_ms, f64::from(cpu), f64::from(mem));
                    tr.last_cpu_pct = Some(cpu);
                    tr.last_mem_pct = Some(mem);
                }
            }
        }
        // D008 recovery clock: consecutive fresh running samples.
        if cfg.rule_enabled("D008") {
            let mut tr = None;
            for sample in &feed.samples {
                if sample.stale {
                    continue;
                }
                if tr.is_none() {
                    tr = Some(
                        self.trackers
                            .entry((RuleId::D008, subject.clone()))
                            .or_insert_with(|| Tracker::new(now)),
                    );
                }
                let tr = tr.as_mut().expect("tracker resolved above");
                tr.last_seen_ms = tr.last_seen_ms.max(now);
                if sample.running {
                    if tr.running_since.is_none() {
                        tr.running_since = Some(sample.at_ms);
                    }
                } else if sample.exited {
                    tr.running_since = None;
                }
            }
        }

        // Sample-observed exit (demo/replay rows carry exit evidence in
        // state; live mode normally arrives via die events — dedupe and
        // the open-finding guard keep the two paths from double-firing).
        if let Some(sample) = first_exit {
            let subject = subject.clone();
            self.handle_exit(
                cfg,
                &subject,
                sample.exit_code,
                sample.oom_killed,
                "container-state",
                sample.at_ms,
                now,
                out,
            );
        }

        // D005 recovery: container restarted and healthy.
        if healthy_running_seen
            && cfg.rule_enabled("D005")
            && let Some(tr) = self.trackers.get_mut(&(RuleId::D005, subject.clone()))
        {
            resolve_finding(
                &mut self.timeline,
                cfg,
                tr,
                RuleId::D005,
                &subject,
                now,
                60_000,
                out,
            );
        }

        // Per-rule evaluations for this container.
        if cfg.rule_enabled("D001") {
            self.eval_cpu_saturation(cfg, RuleId::D001, &subject, now, out);
        }
        if cfg.rule_enabled("D003") {
            self.eval_memory_pressure(cfg, feed, &subject, now, out);
        }
        if cfg.rule_enabled("D004") {
            self.eval_leak(cfg, &subject, now, out);
        }
        if cfg.rule_enabled("D006") {
            self.eval_restarts(cfg, &feed.id, now, out);
        }
        if cfg.rule_enabled("D007") {
            self.eval_unhealthy(cfg, &subject, now, out);
        }
        if cfg.rule_enabled("D010") {
            self.eval_underutilized(cfg, &subject, now, out);
        }
    }

    fn eval_cpu_saturation(
        &mut self,
        cfg: &DiagConfig,
        rule: RuleId,
        subject: &Subject,
        now: u64,
        out: &mut Vec<FindingDelta>,
    ) {
        let key = (rule, subject.clone());
        let Some(tr) = self.trackers.get_mut(&key) else {
            return;
        };
        prune(&mut tr.series, now, 30_000);
        let breach = |v: f64| v >= f64::from(cfg.cpu_saturation_pct);
        let breach_n = tail_count(&tr.series, breach);
        if tr.open.is_none() {
            if breach_n >= 20 {
                let latest = tr.series.back().map_or(0.0, |(_, v)| *v);
                let mut ev = Evidence::new();
                ev.push("cpu_pct", format!("{latest:.1}"));
                ev.push("threshold_pct", format!("{:.0}", cfg.cpu_saturation_pct));
                ev.push("samples", breach_n);
                ev.push("window_s", 30);
                let title = rule.title();
                open_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    rule,
                    subject,
                    Severity::Warn,
                    Observedness::Observed,
                    title,
                    ev,
                    now,
                    120_000,
                    out,
                );
            }
            return;
        }
        let clear_n = tail_count(&tr.series, |v| v < f64::from(cfg.cpu_recovery_pct));
        if clear_n >= 10 {
            resolve_finding(
                &mut self.timeline,
                cfg,
                tr,
                rule,
                subject,
                now,
                120_000,
                out,
            );
        } else if breach_n > 0 {
            // Refresh evidence/occurrences silently while breaching.
            if let Some(f) = &mut tr.open {
                f.last_seen_ms = now;
                f.occurrences += 1;
            }
        }
    }

    fn eval_memory_pressure(
        &mut self,
        cfg: &DiagConfig,
        feed: &ContainerFeed,
        subject: &Subject,
        now: u64,
        out: &mut Vec<FindingDelta>,
    ) {
        let key = (RuleId::D003, subject.clone());
        // A fresh sample showing an unlimited limit removes the rule's
        // precondition: resolve any open D003 (the condition no longer
        // applies) rather than feeding zero-like data.
        let unlimited_now = feed
            .samples
            .iter()
            .rev()
            .find(|s| !s.stale)
            .is_some_and(|s| s.mem_limit.is_none());
        let Some(tr) = self.trackers.get_mut(&key) else {
            return;
        };
        if unlimited_now {
            tr.series.clear();
            resolve_finding(
                &mut self.timeline,
                cfg,
                tr,
                RuleId::D003,
                subject,
                now,
                120_000,
                out,
            );
            return;
        }
        prune(&mut tr.series, now, 15_000);
        let severity_of = |v: f64| -> Option<Severity> {
            if v >= 95.0 {
                Some(Severity::Crit)
            } else if v >= 85.0 {
                Some(Severity::Warn)
            } else {
                None
            }
        };
        let breach_n = tail_count(&tr.series, |v| severity_of(v).is_some());
        if tr.open.is_none() {
            if breach_n >= 10 {
                let latest = tr.series.back().map_or(0.0, |(_, v)| *v);
                let severity = severity_of(latest).unwrap_or(Severity::Warn);
                let mut ev = Evidence::new();
                ev.push("mem_pct", format!("{latest:.1}"));
                if let Some(used) = tr.last_mem_used {
                    ev.push("mem_used", used);
                }
                ev.push("warn_pct", 85);
                ev.push("crit_pct", 95);
                ev.push("samples", breach_n);
                open_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    RuleId::D003,
                    subject,
                    severity,
                    Observedness::Observed,
                    RuleId::D003.title(),
                    ev,
                    now,
                    120_000,
                    out,
                );
            }
            return;
        }
        let clear_n = tail_count(&tr.series, |v| v < 80.0);
        if clear_n >= 10 {
            resolve_finding(
                &mut self.timeline,
                cfg,
                tr,
                RuleId::D003,
                subject,
                now,
                120_000,
                out,
            );
            return;
        }
        // Escalation warn -> crit at >= 95 % while breaching.
        if breach_n > 0 {
            let latest = tr.series.back().map_or(0.0, |(_, v)| *v);
            if let Some(severity) = severity_of(latest) {
                let mut ev = Evidence::new();
                ev.push("mem_pct", format!("{latest:.1}"));
                if let Some(used) = tr.last_mem_used {
                    ev.push("mem_used", used);
                }
                ev.push("warn_pct", 85);
                ev.push("crit_pct", 95);
                ev.push("samples", breach_n);
                open_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    RuleId::D003,
                    subject,
                    severity,
                    Observedness::Observed,
                    RuleId::D003.title(),
                    ev,
                    now,
                    120_000,
                    out,
                );
            }
        }
    }

    fn eval_leak(
        &mut self,
        cfg: &DiagConfig,
        subject: &Subject,
        now: u64,
        out: &mut Vec<FindingDelta>,
    ) {
        let key = (RuleId::D004, subject.clone());
        let Some(tr) = self.trackers.get_mut(&key) else {
            return;
        };
        prune(&mut tr.series, now, 300_000);
        let is_open = tr.open.is_some();

        if is_open {
            // Recovery: growth stops (non-positive recent slope) and
            // usage has fallen >= 20 % from the peak since opening.
            let latest = tr.series.back().map_or(0.0, |(_, v)| *v);
            let dropped = tr.peak_mem > 0.0 && latest <= 0.8 * tr.peak_mem;
            let slope_ok = recent_slope_nonpositive(&tr.series, 10);
            if dropped && slope_ok {
                resolve_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    RuleId::D004,
                    subject,
                    now,
                    300_000,
                    out,
                );
                if let Some(tr) = self.trackers.get_mut(&key) {
                    tr.peak_mem = 0.0;
                }
                return;
            }
            // Escalation info -> warn when memory pressure corroborates.
            let pct = tr.last_mem_pct.unwrap_or(0.0);
            if pct >= 85.0 {
                let mut ev = leak_evidence(tr, 0.0);
                ev.push("mem_pct", format!("{pct:.1}"));
                open_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    RuleId::D004,
                    subject,
                    Severity::Warn,
                    Observedness::Suspected,
                    RuleId::D004.title(),
                    ev,
                    now,
                    300_000,
                    out,
                );
            } else if let Some(f) = &mut tr.open {
                f.last_seen_ms = now;
                f.occurrences += 1;
            }
            return;
        }

        // Opening: monotone growth over the 300 s window (least squares
        // over at most 30 evenly-spaced points). A step increase fails
        // the monotone/max-step tests and is not a leak.
        let Some(growth_pct) = leak_growth(&tr.series, f64::from(cfg.leak_growth_pct)) else {
            return;
        };
        let mut ev = leak_evidence(tr, tr.last_mem_pct.unwrap_or(0.0));
        ev.push("growth_pct", format!("{growth_pct:.1}"));
        open_finding(
            &mut self.timeline,
            cfg,
            tr,
            RuleId::D004,
            subject,
            Severity::Info,
            Observedness::Suspected,
            RuleId::D004.title(),
            ev,
            now,
            300_000,
            out,
        );
    }

    fn eval_restarts(
        &mut self,
        cfg: &DiagConfig,
        id: &ContainerId,
        now: u64,
        out: &mut Vec<FindingDelta>,
    ) {
        let subject = Subject::Container(id.clone());
        let key = (RuleId::D006, subject.clone());
        let Some(tr) = self.trackers.get_mut(&key) else {
            return;
        };
        while tr
            .restarts_at
            .front()
            .is_some_and(|at| now.saturating_sub(*at) > 600_000)
        {
            tr.restarts_at.pop_front();
        }
        let count = tr.restarts_at.len();
        if tr.open.is_none() {
            if count >= 3 {
                let mut ev = Evidence::new();
                ev.push("restarts_in_window", count);
                ev.push("window_s", 600);
                if let Some(restarts) = tr.last_restart_count {
                    ev.push("restart_count", restarts);
                }
                open_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    RuleId::D006,
                    &subject,
                    Severity::Warn,
                    Observedness::Observed,
                    RuleId::D006.title(),
                    ev,
                    now,
                    300_000,
                    out,
                );
            }
        } else if count < 3 {
            // Recovery: the trailing 600 s window no longer contains the
            // >= 3 restart pattern (PRD "none in 600 s" read with the
            // §5.1 scenario, where D006 closes after the burst passes).
            resolve_finding(
                &mut self.timeline,
                cfg,
                tr,
                RuleId::D006,
                &subject,
                now,
                300_000,
                out,
            );
        } else if let Some(f) = &mut tr.open {
            f.last_seen_ms = now;
            f.occurrences += 1;
        }
    }

    fn eval_unhealthy(
        &mut self,
        cfg: &DiagConfig,
        subject: &Subject,
        now: u64,
        out: &mut Vec<FindingDelta>,
    ) {
        let key = (RuleId::D007, subject.clone());
        let Some(tr) = self.trackers.get_mut(&key) else {
            return;
        };
        if tr.open.is_none() {
            if tr.unhealthy_streak >= 3 {
                let mut ev = Evidence::new();
                ev.push("health", "unhealthy");
                ev.push("consecutive", tr.unhealthy_streak);
                open_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    RuleId::D007,
                    subject,
                    Severity::Warn,
                    Observedness::Observed,
                    RuleId::D007.title(),
                    ev,
                    now,
                    120_000,
                    out,
                );
            }
            return;
        }
        if tr.healthy_streak >= 3 {
            resolve_finding(
                &mut self.timeline,
                cfg,
                tr,
                RuleId::D007,
                subject,
                now,
                120_000,
                out,
            );
        } else if let Some(f) = &mut tr.open {
            f.last_seen_ms = now;
            f.occurrences += 1;
        }
    }

    fn eval_unexpected_exit_recovery(
        &mut self,
        cfg: &DiagConfig,
        id: &ContainerId,
        present_running: bool,
        now: u64,
        out: &mut Vec<FindingDelta>,
    ) {
        let subject = Subject::Container(id.clone());
        let key = (RuleId::D008, subject.clone());
        let Some(tr) = self.trackers.get_mut(&key) else {
            return;
        };
        if tr.open.is_none() {
            return;
        }
        // With no fresh samples this eval, `present_running` plus the
        // running clock (seeded by samples) drives the 60 s recovery.
        let recovered = present_running
            && tr
                .running_since
                .is_some_and(|since| now.saturating_sub(since) >= 60_000);
        if recovered {
            resolve_finding(
                &mut self.timeline,
                cfg,
                tr,
                RuleId::D008,
                &subject,
                now,
                120_000,
                out,
            );
        }
    }

    fn eval_disk(
        &mut self,
        cfg: &DiagConfig,
        subject: &Subject,
        now: u64,
        out: &mut Vec<FindingDelta>,
    ) {
        let key = (RuleId::D009, subject.clone());
        let Some(tr) = self.trackers.get_mut(&key) else {
            return;
        };
        prune(&mut tr.series, now, 60_000);
        let severity_of = |v: f64| -> Option<Severity> {
            if v >= 95.0 {
                Some(Severity::Crit)
            } else if v >= 85.0 {
                Some(Severity::Warn)
            } else {
                None
            }
        };
        let breach_n = tail_count(&tr.series, |v| severity_of(v).is_some());
        let evidence = |tr: &Tracker| {
            let latest = tr.series.back().map_or(0.0, |(_, v)| *v);
            let mut ev = Evidence::new();
            ev.push("used_pct", format!("{latest:.1}"));
            if let Subject::Mount(point) = subject {
                ev.push("mount_point", point.to_string());
            }
            ev.push("samples", breach_n);
            ev.push("window_s", 60);
            ev
        };
        if tr.open.is_none() {
            if breach_n >= 5 {
                let latest = tr.series.back().map_or(0.0, |(_, v)| *v);
                let severity = severity_of(latest).unwrap_or(Severity::Warn);
                let ev = evidence(tr);
                open_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    RuleId::D009,
                    subject,
                    severity,
                    Observedness::Observed,
                    RuleId::D009.title(),
                    ev,
                    now,
                    600_000,
                    out,
                );
            }
            return;
        }
        let clear_n = tail_count(&tr.series, |v| v < 80.0);
        if clear_n >= 10 {
            resolve_finding(
                &mut self.timeline,
                cfg,
                tr,
                RuleId::D009,
                subject,
                now,
                600_000,
                out,
            );
            return;
        }
        if breach_n > 0 {
            let latest = tr.series.back().map_or(0.0, |(_, v)| *v);
            if let Some(severity) = severity_of(latest) {
                let ev = evidence(tr);
                open_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    RuleId::D009,
                    subject,
                    severity,
                    Observedness::Observed,
                    RuleId::D009.title(),
                    ev,
                    now,
                    600_000,
                    out,
                );
            }
        }
    }

    fn eval_underutilized(
        &mut self,
        cfg: &DiagConfig,
        subject: &Subject,
        now: u64,
        out: &mut Vec<FindingDelta>,
    ) {
        let key = (RuleId::D010, subject.clone());
        let Some(tr) = self.trackers.get_mut(&key) else {
            return;
        };
        prune(&mut tr.series, now, 3_600_000);
        prune(&mut tr.series2, now, 3_600_000);
        let cpu_cap = f64::from(cfg.underutilized_cpu_pct);
        let mem_cap = f64::from(cfg.underutilized_mem_pct);
        let low = |cpu: f64, mem: f64| cpu < cpu_cap && mem < mem_cap;
        let pairs: Vec<(f64, f64)> = tr
            .series
            .iter()
            .zip(tr.series2.iter())
            .map(|((_, c), (_, m))| (*c, *m))
            .collect();
        let breach_n = pairs.iter().rev().take_while(|(c, m)| low(*c, *m)).count();
        let evidence = |tr: &Tracker| {
            let mut ev = Evidence::new();
            if let Some(cpu) = tr.last_cpu_pct {
                ev.push("cpu_pct", format!("{cpu:.1}"));
            }
            if let Some(mem) = tr.last_mem_pct {
                ev.push("mem_pct", format!("{mem:.1}"));
            }
            ev.push("window_s", 3600);
            ev.push("samples", breach_n);
            ev
        };
        if tr.open.is_none() {
            if breach_n >= 60 {
                let ev = evidence(tr);
                open_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    RuleId::D010,
                    subject,
                    Severity::Info,
                    Observedness::Suspected,
                    RuleId::D010.title(),
                    ev,
                    now,
                    3_600_000,
                    out,
                );
            }
            return;
        }
        let clear_n = pairs.iter().rev().take_while(|(c, m)| !low(*c, *m)).count();
        if clear_n >= 10 {
            resolve_finding(
                &mut self.timeline,
                cfg,
                tr,
                RuleId::D010,
                subject,
                now,
                3_600_000,
                out,
            );
        } else if let Some(f) = &mut tr.open {
            f.last_seen_ms = now;
            f.occurrences += 1;
        }
    }

    fn enforce_cap(&mut self, cfg: &DiagConfig, now: u64, out: &mut Vec<FindingDelta>) {
        let cap = cfg.trackers_max.max(1);
        if self.trackers.len() <= cap {
            return;
        }
        // Prefer inactive (no open finding) trackers; least recently
        // seen first. Open findings are only evicted when every
        // tracker is open, and then they resolve loudly.
        //
        // Single pass: sort victim candidates once by the same key the
        // old repeated-min scan used, then evict the excess. At the
        // documented 100-container workload the tracker count exceeds
        // the default cap, so this runs on every evaluation; the old
        // O(n) scan per victim made that quadratic (Phase 09 diag_eval
        // bench: ~0.5 ms/eval of pure eviction churn).
        let excess = self.trackers.len() - cap;
        let mut candidates: Vec<(RuleId, Subject)> = self.trackers.keys().cloned().collect();
        candidates.sort_by_key(|key| {
            let t = &self.trackers[key];
            (t.open.is_some(), t.last_seen_ms)
        });
        for (rule, subject) in candidates.into_iter().take(excess) {
            if let Some(tr) = self.trackers.get_mut(&(rule, subject.clone()))
                && tr.open.is_some()
            {
                let cooldown = cooldown_ms(rule);
                resolve_finding(
                    &mut self.timeline,
                    cfg,
                    tr,
                    rule,
                    &subject,
                    now,
                    cooldown,
                    out,
                );
            }
            self.trackers.remove(&(rule, subject));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_timeline(
    timeline: &mut VecDeque<TimelineEntry>,
    cfg: &DiagConfig,
    at_ms: u64,
    rule: RuleId,
    subject: &Subject,
    kind: TimelineKind,
    severity: Option<Severity>,
    title: &str,
) {
    timeline.push_back(TimelineEntry {
        at_ms,
        rule,
        subject: subject.clone(),
        subject_label: Arc::from(subject.label().as_str()),
        kind,
        severity,
        title: Arc::from(title),
    });
    let cap = cfg.timeline_max.max(1);
    while timeline.len() > cap {
        timeline.pop_front();
    }
}

/// Opens (or refreshes/escalates) the finding on `tr`.
/// Returns true when a delta was emitted.
#[allow(clippy::too_many_arguments)]
fn open_finding(
    timeline: &mut VecDeque<TimelineEntry>,
    cfg: &DiagConfig,
    tr: &mut Tracker,
    rule: RuleId,
    subject: &Subject,
    severity: Severity,
    observedness: Observedness,
    title: &str,
    evidence: Evidence,
    now: u64,
    _cooldown_ms: u64,
    out: &mut Vec<FindingDelta>,
) -> bool {
    match &mut tr.open {
        None => {
            if now < tr.cooldown_until {
                return false;
            }
            let finding = Finding {
                rule,
                subject: subject.clone(),
                severity,
                observedness,
                title: Arc::from(title),
                evidence,
                first_seen_ms: now,
                last_seen_ms: now,
                occurrences: 1,
            };
            tr.open = Some(finding.clone());
            push_timeline(
                timeline,
                cfg,
                now,
                rule,
                subject,
                TimelineKind::Opened,
                Some(severity),
                title,
            );
            out.push(FindingDelta::Opened(finding));
            true
        }
        Some(existing) => {
            existing.last_seen_ms = now;
            existing.occurrences += 1;
            existing.evidence = evidence;
            if severity > existing.severity {
                existing.severity = severity;
                existing.observedness = observedness;
                let finding = existing.clone();
                push_timeline(
                    timeline,
                    cfg,
                    now,
                    rule,
                    subject,
                    TimelineKind::Escalated,
                    Some(severity),
                    title,
                );
                out.push(FindingDelta::Updated(finding));
                true
            } else {
                false
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_finding(
    timeline: &mut VecDeque<TimelineEntry>,
    cfg: &DiagConfig,
    tr: &mut Tracker,
    rule: RuleId,
    subject: &Subject,
    now: u64,
    cooldown_ms: u64,
    out: &mut Vec<FindingDelta>,
) -> bool {
    if let Some(finding) = tr.open.take() {
        tr.cooldown_until = now.saturating_add(cooldown_ms);
        push_timeline(
            timeline,
            cfg,
            now,
            rule,
            subject,
            TimelineKind::Resolved,
            Some(finding.severity),
            &finding.title,
        );
        out.push(FindingDelta::Resolved(rule, subject.clone()));
        true
    } else {
        false
    }
}

/// Post-resolution cooldown per rule (PRD §5).
fn cooldown_ms(rule: RuleId) -> u64 {
    match rule {
        RuleId::D001 | RuleId::D002 | RuleId::D003 | RuleId::D007 => 120_000,
        RuleId::D004 | RuleId::D006 => 300_000,
        RuleId::D005 => 60_000,
        RuleId::D008 => 120_000,
        RuleId::D009 => 600_000,
        RuleId::D010 => 3_600_000,
    }
}

/// Appends to a tracker's primary series with dedupe by timestamp.
/// (Duplicates also across series2 for D010 share `last_sample_at`.)
fn push_sample(tr: &mut Tracker, at_ms: u64, value: f64) {
    if tr.series.back().is_some_and(|(last, _)| at_ms <= *last) {
        return;
    }
    tr.series.push_back((at_ms, value));
    tr.last_sample_at = Some(at_ms);
}

fn push_both(tr: &mut Tracker, at_ms: u64, cpu: f64, mem: f64) {
    if tr.series.back().is_some_and(|(last, _)| at_ms <= *last) {
        return;
    }
    tr.series.push_back((at_ms, cpu));
    tr.series2.push_back((at_ms, mem));
    tr.last_sample_at = Some(at_ms);
}

fn prune(series: &mut Series, now: u64, window_ms: u64) {
    while series
        .front()
        .is_some_and(|(at, _)| now.saturating_sub(*at) > window_ms)
    {
        series.pop_front();
    }
}

/// Counts consecutive tail samples satisfying `pred`.
fn tail_count(series: &Series, pred: impl Fn(f64) -> bool) -> usize {
    series.iter().rev().take_while(|(_, v)| pred(*v)).count()
}

fn ingest_restart_count(tr: &mut Tracker, sample: &ContainerSample) {
    if let Some(current) = sample.restarts {
        if let Some(prev) = tr.last_restart_count
            && current > prev
        {
            // Cap burst inserts per sample (counters can't jump far
            // between stats polls; a huge jump is still a storm).
            let delta = (current - prev).min(16);
            for _ in 0..delta {
                tr.restarts_at.push_back(sample.at_ms);
            }
        }
        // First sighting is a baseline, not a burst.
        tr.last_restart_count = Some(current);
    }
}

/// Least-squares slope over the last `n` points; needs >= 2 points.
fn recent_slope_nonpositive(series: &Series, n: usize) -> bool {
    let points: Vec<&(u64, f64)> = series.iter().rev().take(n).collect();
    if points.len() < 5 {
        return false;
    }
    let vals: Vec<(f64, f64)> = points
        .iter()
        .map(|(at, v)| (*at as f64 / 1000.0, *v))
        .collect();
    least_squares_slope(&vals).is_some_and(|slope| slope <= 0.0)
}

fn least_squares_slope(points: &[(f64, f64)]) -> Option<f64> {
    let n = points.len() as f64;
    if n < 2.0 {
        return None;
    }
    let mean_x = points.iter().map(|(x, _)| *x).sum::<f64>() / n;
    let mean_y = points.iter().map(|(_, y)| *y).sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for (x, y) in points {
        num += (x - mean_x) * (y - mean_y);
        den += (x - mean_x) * (x - mean_x);
    }
    if den <= 0.0 {
        return None;
    }
    Some(num / den)
}

/// D004 opening test over the window series. Returns the fitted growth
/// percent when the growth is monotone (not a step) and clears the
/// configured growth threshold.
fn leak_growth(series: &Series, threshold_pct: f64) -> Option<f64> {
    if series.len() < 30 {
        return None;
    }
    let first_at = series.front()?.0;
    let last_at = series.back()?.0;
    if last_at.saturating_sub(first_at) < 150_000 {
        return None;
    }
    // Monotone character over raw consecutive diffs.
    let mut nonneg = 0usize;
    let mut diffs = 0usize;
    let mut max_step = 0.0f64;
    let mut prev: Option<f64> = None;
    for (_, v) in series.iter() {
        if let Some(p) = prev {
            let d = v - p;
            diffs += 1;
            if d >= 0.0 {
                nonneg += 1;
            }
            if d > max_step {
                max_step = d;
            }
        }
        prev = Some(*v);
    }
    if diffs == 0 || (nonneg as f64 / diffs as f64) < 0.8 {
        return None;
    }
    let total_rise = series.back()?.1 - series.front()?.1;
    if total_rise <= 0.0 || max_step > 0.5 * total_rise {
        return None;
    }
    // Least squares over at most 30 evenly spaced points.
    let points = downsample(series, 30);
    let pts: Vec<(f64, f64)> = points
        .iter()
        .map(|(at, v)| ((*at - first_at) as f64 / 1000.0, *v))
        .collect();
    let slope = least_squares_slope(&pts)?;
    if slope <= 0.0 {
        return None;
    }
    let n = pts.len() as f64;
    let mean_x = pts.iter().map(|(x, _)| *x).sum::<f64>() / n;
    let mean_y = pts.iter().map(|(_, y)| *y).sum::<f64>() / n;
    let intercept = mean_y - slope * mean_x;
    let fit_first = intercept;
    let fit_last = intercept + slope * pts.last()?.0;
    if fit_first <= 0.0 {
        return None;
    }
    let growth_pct = (fit_last - fit_first) / fit_first * 100.0;
    (growth_pct >= threshold_pct).then_some(growth_pct)
}

fn downsample(series: &Series, max_points: usize) -> Vec<(u64, f64)> {
    let n = series.len();
    if n <= max_points {
        return series.iter().copied().collect();
    }
    let mut out = Vec::with_capacity(max_points);
    for i in 0..max_points {
        let idx = i * (n - 1) / (max_points - 1);
        out.push(series[idx]);
    }
    out
}

fn leak_evidence(tr: &Tracker, mem_pct: f32) -> Evidence {
    let mut ev = Evidence::new();
    if let Some(used) = tr.last_mem_used {
        ev.push("mem_used", used);
    }
    if mem_pct > 0.0 {
        ev.push("mem_pct", format!("{mem_pct:.1}"));
    }
    ev.push("window_s", 300);
    ev.push("samples", tr.series.len());
    ev
}
