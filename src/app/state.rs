//! The single owned application state. Only the reducer (`update`) mutates it.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crate::{
    cli::{Mode, Settings},
    clock::{TickMs, UnixMs},
    engine::EngineHealth,
    metrics::{HostSample, history::HostHistory, history::Ring},
    replay::Player,
    ui::theme::ThemeKind,
};

pub const NOTICE_CAP: usize = 8;
pub const NOTICE_TTL_MS: TickMs = 8_000;
pub const LOG_CAP: usize = 200;
pub const FINDING_CAP: usize = 32;
pub const FILTER_INPUT_CAP: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Ok,
    Info,
    Warn,
    Crit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub severity: Severity,
    pub born: TickMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Containers,
    Details,
    Logs,
    Diagnostics,
}

impl Panel {
    pub const fn next(self) -> Self {
        match self {
            Self::Containers => Self::Details,
            Self::Details => Self::Logs,
            Self::Logs => Self::Diagnostics,
            Self::Diagnostics => Self::Containers,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Containers => Self::Diagnostics,
            Self::Details => Self::Containers,
            Self::Logs => Self::Details,
            Self::Diagnostics => Self::Logs,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    Help { scroll: u16 },
}

/// Legacy source tag: demo rows are scripted; monitor rows arrive from the
/// engine collector (live truth is `engine_health`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineStatus {
    NotConnected,
    Scripted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiState {
    pub focus: Panel,
    pub overlay: Option<Overlay>,
    pub paused: bool,
    pub theme: ThemeKind,
    pub ascii: bool,
    /// Text being typed into the `/` filter, if the filter prompt is open.
    pub filter_input: Option<String>,
    /// Filter text to restore if the prompt is cancelled.
    pub filter_previous: String,
    /// Lines scrolled up from the bottom of the logs panel.
    pub log_scroll: usize,
}

impl UiState {
    pub fn new(theme: ThemeKind, ascii: bool) -> Self {
        Self {
            focus: Panel::Containers,
            overlay: None,
            paused: false,
            theme,
            ascii,
            filter_input: None,
            filter_previous: String::new(),
            log_scroll: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContainerId(pub Arc<str>);

impl ContainerId {
    pub fn new(value: &str) -> Self {
        Self(Arc::from(value))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ContainerState {
    Running,
    Restarting,
    Exited,
    Paused,
    Created,
    Dead,
    Starting,
    Stopping,
    Removing,
    #[default]
    Unknown,
}

impl ContainerState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Restarting => "restarting",
            Self::Exited => "exited",
            Self::Paused => "paused",
            Self::Created => "created",
            Self::Dead => "dead",
            Self::Starting => "starting",
            Self::Stopping => "stopping",
            Self::Removing => "removing",
            Self::Unknown => "unknown",
        }
    }

    pub const fn is_stopped(self) -> bool {
        matches!(self, Self::Exited | Self::Created | Self::Dead)
    }

    /// States where a stats sample is meaningful (paused containers report
    /// frozen counters; the collector does not poll them).
    pub const fn wants_stats(self) -> bool {
        matches!(self, Self::Running | Self::Restarting | Self::Starting)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    None,
    Starting,
    Healthy,
    Unhealthy,
    /// No healthcheck evidence reported by the engine. Distinct from
    /// `Unhealthy`: absence of signal is not a failing check.
    Unavailable,
}

impl Health {
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Starting => "starting",
            Self::Healthy => "healthy",
            Self::Unhealthy => "unhealthy",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trend {
    Flat,
    Up,
    Down,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContainerRow {
    pub id: ContainerId,
    pub name: Arc<str>,
    pub image: Arc<str>,
    pub state: ContainerState,
    pub health: Health,
    pub cpu_pct: Option<f32>,
    pub mem_used: Option<u64>,
    /// `None` means unlimited.
    pub mem_limit: Option<u64>,
    pub restarts: u32,
    pub uptime_ms: Option<u64>,
    pub exit_code: Option<i32>,
    pub oom_killed: bool,
    pub trend: Trend,
    /// Engine status text (`Up 2 hours (healthy)`), sanitized before display.
    pub status: Arc<str>,
    /// Limit minus used; `None` when unlimited or unknown.
    pub mem_available: Option<u64>,
    pub created_at_ms: Option<UnixMs>,
    pub started_at_ms: Option<UnixMs>,
    pub finished_at_ms: Option<UnixMs>,
    pub net_rx_bps: Option<f32>,
    pub net_tx_bps: Option<f32>,
    pub blk_read_bps: Option<f32>,
    pub blk_write_bps: Option<f32>,
    pub net_rx_bytes: Option<u64>,
    pub net_tx_bytes: Option<u64>,
    pub blk_read_bytes: Option<u64>,
    pub blk_write_bytes: Option<u64>,
    pub blk_read_ops: Option<u64>,
    pub blk_write_ops: Option<u64>,
    /// App-clock tick of the last accepted stats sample.
    pub stats_at_ms: Option<TickMs>,
    /// Connection epoch the last sample belongs to; older-epoch samples are
    /// dropped by the reducer.
    pub stats_epoch: u32,
    /// Engine unreachable: last-known values, explicitly aged.
    pub stale: bool,
}

impl ContainerRow {
    /// Memory as a share of the limit; `None` when either side is unknown or unlimited.
    pub fn mem_pct(&self) -> Option<f32> {
        match (self.mem_used, self.mem_limit) {
            (Some(used), Some(limit)) if limit > 0 => Some(used as f32 * 100.0 / limit as f32),
            _ => None,
        }
    }

    /// Attention is warranted for OOM kills, restarts, unhealthy or stopped containers.
    pub fn needs_attention(&self) -> bool {
        self.oom_killed
            || self.restarts > 0
            || self.health == Health::Unhealthy
            || self.state.is_stopped()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Cpu,
    Mem,
    Net,
    Blk,
    Name,
    Restarts,
    State,
    Uptime,
}

impl SortKey {
    pub const fn next(self) -> Self {
        match self {
            Self::Cpu => Self::Mem,
            Self::Mem => Self::Net,
            Self::Net => Self::Blk,
            Self::Blk => Self::Name,
            Self::Name => Self::Restarts,
            Self::Restarts => Self::State,
            Self::State => Self::Uptime,
            Self::Uptime => Self::Cpu,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Mem => "mem",
            Self::Net => "net",
            Self::Blk => "blk",
            Self::Name => "name",
            Self::Restarts => "restarts",
            Self::State => "state",
            Self::Uptime => "uptime",
        }
    }

    fn value(self, row: &ContainerRow) -> Option<SortValue<'_>> {
        match self {
            Self::Cpu => row.cpu_pct.map(|v| SortValue::Float(f64::from(v))),
            Self::Mem => row.mem_used.map(|v| SortValue::Int(v as i128)),
            Self::Net => sum_rates(row.net_rx_bps, row.net_tx_bps),
            Self::Blk => sum_rates(row.blk_read_bps, row.blk_write_bps),
            Self::Name => Some(SortValue::Text(&row.name)),
            Self::Restarts => Some(SortValue::Int(i128::from(row.restarts))),
            Self::State => Some(SortValue::Int(row.state as i128)),
            Self::Uptime => row.uptime_ms.map(|v| SortValue::Int(i128::from(v))),
        }
    }
}

fn sum_rates(a: Option<f32>, b: Option<f32>) -> Option<SortValue<'static>> {
    match (a, b) {
        (Some(x), Some(y)) => Some(SortValue::Float(f64::from(x) + f64::from(y))),
        (Some(x), None) => Some(SortValue::Float(f64::from(x))),
        (None, Some(y)) => Some(SortValue::Float(f64::from(y))),
        (None, None) => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SortValue<'a> {
    Float(f64),
    Int(i128),
    Text(&'a str),
}

impl SortValue<'_> {
    fn compare(self, other: Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self, other) {
            (Self::Float(a), Self::Float(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
            (Self::Int(a), Self::Int(b)) => a.cmp(&b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            _ => Ordering::Equal,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Filter {
    pub text: String,
    /// Hide exited, created and dead containers (`a` toggles).
    pub hide_stopped: bool,
}

impl Filter {
    pub fn is_active(&self) -> bool {
        !self.text.is_empty() || self.hide_stopped
    }

    pub fn matches(&self, row: &ContainerRow) -> bool {
        if self.hide_stopped && row.state.is_stopped() {
            return false;
        }
        if self.text.is_empty() {
            return true;
        }
        let needle = self.text.to_lowercase();
        row.name.to_lowercase().contains(&needle) || row.image.to_lowercase().contains(&needle)
    }
}

/// Container rows plus a derived, sorted and filtered index. Sorting and
/// filtering touch only `visible`, never `rows`, so row identity is stable.
#[derive(Debug, Clone)]
pub struct ContainerTable {
    rows: Vec<ContainerRow>,
    index: HashMap<ContainerId, usize>,
    visible: Vec<usize>,
    sort: SortKey,
    descending: bool,
    filter: Filter,
    cursor: usize,
}

impl Default for ContainerTable {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            index: HashMap::new(),
            visible: Vec::new(),
            sort: SortKey::Cpu,
            descending: true,
            filter: Filter::default(),
            cursor: 0,
        }
    }
}

impl ContainerTable {
    pub fn total(&self) -> usize {
        self.rows.len()
    }

    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    pub fn visible_rows(&self) -> impl Iterator<Item = &ContainerRow> + '_ {
        self.visible.iter().map(|&i| &self.rows[i])
    }

    pub fn selected(&self) -> Option<&ContainerRow> {
        self.visible.get(self.cursor).map(|&i| &self.rows[i])
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn sort_key(&self) -> SortKey {
        self.sort
    }

    pub fn is_descending(&self) -> bool {
        self.descending
    }

    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    /// Replaces the row set. The selection follows its `ContainerId` when the row
    /// survives; rows missing from `items` are removed.
    pub fn reconcile(&mut self, items: Vec<ContainerRow>) {
        let previous = self.selected().map(|row| row.id.clone());
        self.rows.clear();
        self.index.clear();
        for row in items {
            if self.index.contains_key(&row.id) {
                continue;
            }
            self.index.insert(row.id.clone(), self.rows.len());
            self.rows.push(row);
        }
        self.rebuild(previous);
    }

    pub fn get(&self, id: &ContainerId) -> Option<&ContainerRow> {
        self.index.get(id).map(|&i| &self.rows[i])
    }

    pub fn row_mut(&mut self, id: &ContainerId) -> Option<&mut ContainerRow> {
        let idx = *self.index.get(id)?;
        Some(&mut self.rows[idx])
    }

    /// Removes one row (e.g. a destroyed container learned from an event).
    /// Returns false when the id is unknown.
    pub fn remove(&mut self, id: &ContainerId) -> bool {
        let Some(&idx) = self.index.get(id) else {
            return false;
        };
        // Capture the selection BEFORE mutating: `visible` indexes into
        // `rows`, so reading it after removal would use stale indices.
        let keep = self.selected().map(|row| row.id.clone());
        self.index.remove(id);
        self.rows.remove(idx);
        // Indices after `idx` shifted; rebuild the map. Cheap at the sizes
        // a single engine produces, and keeps the invariant obvious.
        self.index = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| (row.id.clone(), i))
            .collect();
        self.rebuild(keep);
        true
    }

    /// Marks every row stale (engine unreachable): last-known values stay
    /// visible, explicitly aged, instead of vanishing.
    pub fn mark_all_stale(&mut self) {
        for row in &mut self.rows {
            row.stale = true;
        }
    }

    pub fn select_next(&mut self) {
        self.move_cursor(1);
    }

    pub fn select_prev(&mut self) {
        self.move_cursor(-1);
    }

    pub fn select_first(&mut self) {
        self.cursor = 0;
    }

    pub fn select_last(&mut self) {
        self.cursor = self.visible.len().saturating_sub(1);
    }

    pub fn page_down(&mut self, page: usize) {
        self.move_cursor(page.max(1) as isize);
    }

    pub fn page_up(&mut self, page: usize) {
        self.move_cursor(-(page.max(1) as isize));
    }

    pub fn cycle_sort(&mut self) {
        self.sort = self.sort.next();
        let keep = self.selected().map(|row| row.id.clone());
        self.rebuild(keep);
    }

    pub fn reverse_sort(&mut self) {
        self.descending = !self.descending;
        let keep = self.selected().map(|row| row.id.clone());
        self.rebuild(keep);
    }

    pub fn set_filter(&mut self, filter: Filter) {
        self.filter = filter;
        let keep = self.selected().map(|row| row.id.clone());
        self.rebuild(keep);
    }

    fn move_cursor(&mut self, delta: isize) {
        if self.visible.is_empty() {
            self.cursor = 0;
            return;
        }
        let last = (self.visible.len() - 1) as isize;
        self.cursor = (self.cursor as isize + delta).clamp(0, last) as usize;
    }

    fn rebuild(&mut self, keep: Option<ContainerId>) {
        let rows = &self.rows;
        let filter = &self.filter;
        let mut visible: Vec<usize> = (0..rows.len())
            .filter(|&i| filter.matches(&rows[i]))
            .collect();
        let sort = self.sort;
        let descending = self.descending;
        // `sort_by` is stable, so equal keys keep insertion order.
        visible.sort_by(|&a, &b| compare_rows(sort, descending, &rows[a], &rows[b]));
        self.visible = visible;

        self.cursor = keep
            .and_then(|id| self.visible.iter().position(|&i| self.rows[i].id == id))
            .unwrap_or_else(|| self.cursor.min(self.visible.len().saturating_sub(1)));
    }
}

fn compare_rows(
    sort: SortKey,
    descending: bool,
    a: &ContainerRow,
    b: &ContainerRow,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (sort.value(a), sort.value(b)) {
        (Some(x), Some(y)) => {
            let ordering = x.compare(y);
            if descending {
                ordering.reverse()
            } else {
                ordering
            }
        }
        // Unknown values always sort last, whatever the direction.
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub t_ms: TickMs,
    pub container: ContainerId,
    pub severity: Severity,
    pub text: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub id: &'static str,
    pub severity: Severity,
    pub subject: Arc<str>,
    pub evidence: Arc<str>,
}

/// Host collector accounting, mutated only by the reducer when collector
/// events arrive. Drops are counted by the collector and folded into the
/// next delivered sample; failures arrive as their own events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DropCounters {
    pub dropped_samples: u64,
    pub failed_samples: u64,
    pub consecutive_failures: u32,
}

/// Bounded log history shared across containers; the logs panel filters by selection.
#[derive(Debug, Clone, PartialEq)]
pub struct LogStore {
    lines: Ring<LogLine>,
}

impl LogStore {
    pub fn new() -> Self {
        Self {
            lines: Ring::with_capacity(LOG_CAP),
        }
    }

    pub fn push(&mut self, line: LogLine) {
        self.lines.push(line);
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn for_container<'a>(
        &'a self,
        id: &'a ContainerId,
    ) -> impl Iterator<Item = &'a LogLine> + 'a {
        self.lines.iter().filter(move |line| &line.container == id)
    }
}

impl Default for LogStore {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
pub struct AppState {
    pub mode: Mode,
    pub engine: EngineStatus,
    pub epoch: u32,
    pub ui: UiState,
    pub containers: ContainerTable,
    pub logs: LogStore,
    pub findings: Vec<Finding>,
    pub host: HostSample,
    pub history: HostHistory,
    pub host_counters: DropCounters,
    /// App-clock tick of the last accepted host sample; drives stale marking.
    pub host_last_ok: Option<TickMs>,
    /// One-shot guards so a failure streak raises exactly one notice.
    pub host_error_notice_shown: bool,
    pub host_stale_notice_shown: bool,
    /// Engine connection snapshot in monitor mode; `Disabled` in demo.
    pub engine_health: EngineHealth,
    /// App-clock tick of the last successful engine round-trip.
    pub engine_last_ok: Option<TickMs>,
    /// One-shot guards for engine failure/stale notices.
    pub engine_error_notice_shown: bool,
    pub engine_stale_notice_shown: bool,
    /// Latest engine wall-clock stamp (Unix ms); drives uptime math.
    pub engine_now_unix: UnixMs,
    pub notices: VecDeque<Notice>,
    pub replay: Option<Player>,
    pub now: TickMs,
    pub last_tick: Option<TickMs>,
    pub quit: bool,
}

impl AppState {
    /// Builds the state for a mode. Demo mode loads the scripted replay;
    /// monitor mode starts at `EngineHealth::connecting` and fills from the
    /// engine collector's first poll.
    pub fn new(settings: Settings) -> Self {
        let (engine, replay) = match settings.mode {
            Mode::Monitor => (EngineStatus::NotConnected, None),
            Mode::Demo => (
                EngineStatus::Scripted,
                Some(Player::new(crate::demo::scenario())),
            ),
        };
        let engine_health = match settings.mode {
            Mode::Monitor => EngineHealth::connecting(),
            Mode::Demo => EngineHealth::disabled(),
        };
        Self {
            mode: settings.mode,
            engine,
            epoch: 0,
            ui: UiState::new(settings.theme, settings.ascii),
            containers: ContainerTable::default(),
            logs: LogStore::new(),
            findings: Vec::new(),
            host: HostSample::default(),
            history: HostHistory::new(),
            host_counters: DropCounters::default(),
            host_last_ok: None,
            host_error_notice_shown: false,
            host_stale_notice_shown: false,
            engine_health,
            engine_last_ok: None,
            engine_error_notice_shown: false,
            engine_stale_notice_shown: false,
            engine_now_unix: 0,
            notices: VecDeque::with_capacity(NOTICE_CAP),
            replay,
            now: 0,
            last_tick: None,
            quit: false,
        }
    }

    pub fn notify(&mut self, text: impl Into<String>, severity: Severity) {
        if self.notices.len() == NOTICE_CAP {
            self.notices.pop_front();
        }
        self.notices.push_back(Notice {
            text: text.into(),
            severity,
            born: self.now,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn row(id: &str, name: &str, cpu: Option<f32>) -> ContainerRow {
        ContainerRow {
            id: ContainerId::new(id),
            name: Arc::from(name),
            image: Arc::from("img:1"),
            state: ContainerState::Running,
            health: Health::None,
            status: Arc::from(""),
            cpu_pct: cpu,
            mem_used: None,
            mem_limit: None,
            mem_available: None,
            restarts: 0,
            uptime_ms: Some(1_000),
            exit_code: None,
            oom_killed: false,
            trend: Trend::Flat,
            created_at_ms: None,
            started_at_ms: None,
            finished_at_ms: None,
            net_rx_bps: None,
            net_tx_bps: None,
            blk_read_bps: None,
            blk_write_bps: None,
            net_rx_bytes: None,
            net_tx_bytes: None,
            blk_read_bytes: None,
            blk_write_bytes: None,
            blk_read_ops: None,
            blk_write_ops: None,
            stats_at_ms: None,
            stats_epoch: 0,
            stale: false,
        }
    }

    fn names(table: &ContainerTable) -> Vec<String> {
        table.visible_rows().map(|r| r.name.to_string()).collect()
    }

    #[test]
    fn sort_is_stable_for_equal_keys() {
        let mut table = ContainerTable::default();
        table.reconcile(vec![
            row("1", "zeta", Some(5.0)),
            row("2", "alpha", Some(5.0)),
            row("3", "mid", Some(9.0)),
        ]);
        // CPU descending: mid first, then the two equal rows in insertion order.
        assert_eq!(names(&table), ["mid", "zeta", "alpha"]);
    }

    #[test]
    fn unknown_values_sort_last_in_both_directions() {
        let mut table = ContainerTable::default();
        table.reconcile(vec![row("1", "a", None), row("2", "b", Some(1.0))]);
        assert_eq!(names(&table), ["b", "a"]);
        table.reverse_sort();
        assert_eq!(names(&table), ["b", "a"]);
    }

    #[test]
    fn filter_resets_visible_indices() {
        let mut table = ContainerTable::default();
        table.reconcile(vec![
            row("1", "api", Some(1.0)),
            row("2", "db", Some(2.0)),
            row("3", "proxy", Some(3.0)),
        ]);
        // "api" also contains a p, so the needle must be specific.
        table.set_filter(Filter {
            text: "PRO".into(),
            hide_stopped: false,
        });
        assert_eq!(table.visible_len(), 1);
        assert_eq!(names(&table), ["proxy"]);
        assert_eq!(table.total(), 3);
    }

    #[test]
    fn selection_is_clamped_after_filter_change() {
        let mut table = ContainerTable::default();
        table.reconcile(vec![
            row("1", "api", Some(1.0)),
            row("2", "db", Some(2.0)),
            row("3", "proxy", Some(3.0)),
        ]);
        table.select_last();
        assert_eq!(
            table.selected().map(|r| r.name.to_string()).as_deref(),
            Some("api")
        );
        table.set_filter(Filter {
            text: "db".into(),
            hide_stopped: false,
        });
        assert_eq!(table.cursor(), 0);
        assert_eq!(
            table.selected().map(|r| r.name.to_string()).as_deref(),
            Some("db")
        );
    }

    #[test]
    fn selection_survives_reconcile_by_id() {
        let mut table = ContainerTable::default();
        table.reconcile(vec![row("1", "api", Some(1.0)), row("2", "db", Some(2.0))]);
        table.select_next();
        assert_eq!(
            table.selected().map(|r| r.name.to_string()).as_deref(),
            Some("api")
        );
        // Reorder and add a row: the selection must follow the id, not the index.
        table.reconcile(vec![
            row("3", "new", Some(50.0)),
            row("2", "db", Some(2.0)),
            row("1", "api", Some(1.0)),
        ]);
        assert_eq!(
            table.selected().map(|r| r.name.to_string()).as_deref(),
            Some("api")
        );
    }

    #[test]
    fn reconcile_removes_missing_rows() {
        let mut table = ContainerTable::default();
        table.reconcile(vec![row("1", "api", Some(1.0)), row("2", "db", Some(2.0))]);
        table.select_next();
        table.reconcile(vec![row("1", "api", Some(1.0))]);
        assert_eq!(table.total(), 1);
        assert_eq!(table.cursor(), 0);
        assert_eq!(names(&table), ["api"]);
    }

    #[test]
    fn duplicate_ids_are_ignored() {
        let mut table = ContainerTable::default();
        table.reconcile(vec![
            row("1", "api", Some(1.0)),
            row("1", "copy", Some(2.0)),
        ]);
        assert_eq!(table.total(), 1);
    }

    #[test]
    fn empty_table_has_no_selection_and_navigation_is_safe() {
        let mut table = ContainerTable::default();
        table.select_next();
        table.select_prev();
        table.page_down(10);
        table.select_last();
        assert!(table.selected().is_none());
        assert_eq!(table.cursor(), 0);
    }

    #[test]
    fn notices_are_capped() {
        let mut state = AppState::new(Settings {
            mode: Mode::Monitor,
            theme: ThemeKind::Dark,
            ascii: false,
            alt_screen: true,
            refresh_ms: 1_000,
        docker_host: None,
        });
        for i in 0..(NOTICE_CAP * 3) {
            state.notify(format!("n{i}"), Severity::Info);
        }
        assert_eq!(state.notices.len(), NOTICE_CAP);
        assert_eq!(state.notices.front().map(|n| n.text.as_str()), Some("n16"));
    }

    #[test]
    fn log_store_is_capped() {
        let mut logs = LogStore::new();
        for i in 0..(LOG_CAP * 2) {
            logs.push(LogLine {
                t_ms: i as u64,
                container: ContainerId::new("1"),
                severity: Severity::Info,
                text: Arc::from("line"),
            });
        }
        assert_eq!(logs.len(), LOG_CAP);
    }
}
