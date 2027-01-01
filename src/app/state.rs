//! The single owned application state. Only the reducer (`update`) mutates it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use crate::{
    cli::{Mode, Settings},
    clock::{ManualClock, TickMs, UnixMs},
    engine::EngineHealth,
    logs::{LogFilter, LogLimits, LogStreamStatus, StreamKey},
    metrics::{HostSample, history::HostHistory},
    record::{FinaliseReason, Recorder},
    replay::{Player, Speed},
    ui::theme::ThemeKind,
};

/// Log types live in `crate::logs`; re-exported here so existing paths
/// (`state::LogLine`, `state::LogStore`) keep working.
pub use crate::logs::{LogLine, LogStore};

pub const NOTICE_CAP: usize = 8;
pub const NOTICE_TTL_MS: TickMs = 8_000;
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
    Incidents,
}

impl Panel {
    pub const fn next(self) -> Self {
        match self {
            Self::Containers => Self::Details,
            Self::Details => Self::Logs,
            Self::Logs => Self::Diagnostics,
            Self::Diagnostics => Self::Incidents,
            Self::Incidents => Self::Containers,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Containers => Self::Incidents,
            Self::Details => Self::Containers,
            Self::Logs => Self::Details,
            Self::Diagnostics => Self::Logs,
            Self::Incidents => Self::Diagnostics,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    Help {
        scroll: u16,
    },
    /// Filter menu (`f`): hide-stopped/state edits stay a draft until
    /// Enter applies them (Esc discards).
    Filter {
        cursor: u8,
        hide_stopped: bool,
        state: Option<ContainerState>,
    },
    /// Replay scrubber (`t` in replay modes): `pos_ms` is the draft
    /// playhead; Enter jumps, Esc cancels.
    Scrubber {
        pos_ms: u64,
    },
    /// Guarded-actions menu (`A`, only with `--allow-actions` in live
    /// monitor/record): pick start/stop/restart for the selected
    /// container. `cursor` indexes `ActionKind::ALL`.
    Actions {
        cursor: u8,
    },
    /// Action confirmation dialog. The planned request itself lives
    /// in `AppState::pending_action` (keeping `Overlay: Copy`); this
    /// variant only carries which button is focused — Cancel by
    /// default, always.
    ConfirmAction {
        focus_confirm: bool,
    },
}

/// Live recording status for the header (refreshed from the writer
/// stats on every tick while recording).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingStatus {
    pub path_display: String,
    pub started_unix_ms: u64,
    pub elapsed_ms: u64,
    pub events: u64,
    pub bytes: u64,
    pub dropped: u64,
}

/// Producer-side bookkeeping for the recording hook (runtime only;
/// never rendered). Lives in state so the hook in `app.rs` can borrow
/// both the recorder and this bookkeeping across `apply_changed`.
#[derive(Debug)]
pub struct RecordHookState {
    pub last_host_sent: std::time::Instant,
    pub last_inventory_at: std::time::Instant,
    pub last_inventory_sig: Vec<String>,
    pub last_report_at: std::time::Instant,
    pub reported_app_dropped: u64,
    pub reported_log_dropped: u64,
    pub reported_record_dropped: u64,
    /// (rule, subject, first_seen_tick) -> emitted signature.
    pub finding_sigs: HashMap<(String, String, u64), String>,
    /// App tick when the hook first ran; finding stamps convert
    /// tick -> recording-relative with this origin.
    pub start_tick: Option<u64>,
}

impl RecordHookState {
    pub fn new() -> Self {
        let now = std::time::Instant::now();
        Self {
            last_host_sent: now,
            last_inventory_at: now,
            last_inventory_sig: Vec::new(),
            last_report_at: now,
            reported_app_dropped: 0,
            reported_log_dropped: 0,
            reported_record_dropped: 0,
            finding_sigs: HashMap::new(),
            start_tick: None,
        }
    }
}

impl Default for RecordHookState {
    fn default() -> Self {
        Self::new()
    }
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
    /// Log search text being typed (`/` in the logs panel), if open.
    pub log_search_input: Option<String>,
    /// Query to restore if the search prompt is cancelled with Esc.
    pub log_query_before_input: String,
    /// Wrap long log lines in the panel.
    pub log_wrap: bool,
    /// Show daemon timestamps (vs receive times) in the log gutter.
    pub log_show_ts: bool,
    /// Freeze the log view (stream keeps buffering into the bounded ring).
    pub log_frozen: bool,
    /// Visible-line count captured when the log view froze; the panel
    /// renders at most this many lines while frozen.
    pub log_frozen_len: usize,
    /// Position within the matched-lines list for n/N navigation.
    pub log_match_pos: usize,
    /// Diagnostics panel: expanded evidence (`E`) and scroll offset.
    pub diag_expanded: bool,
    pub diag_scroll: usize,
    /// Incident timeline: lines scrolled up from the newest entry.
    pub incident_scroll: usize,
    /// Last known terminal size (set by Resize); mouse hit-testing and
    /// layout-sensitive behaviour need it.
    pub width: u16,
    pub height: u16,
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
            log_search_input: None,
            log_query_before_input: String::new(),
            log_wrap: false,
            log_show_ts: true,
            log_frozen: false,
            log_frozen_len: 0,
            log_match_pos: 0,
            diag_expanded: false,
            diag_scroll: 0,
            incident_scroll: 0,
            width: 80,
            height: 24,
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
    /// Compose project label (`com.docker.compose.project`), sanitized;
    /// `None` for containers outside any compose project.
    pub project: Option<Arc<str>>,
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
    /// Restrict to one lifecycle state (the `f` filter menu).
    pub state: Option<ContainerState>,
}

impl Filter {
    pub fn is_active(&self) -> bool {
        !self.text.is_empty() || self.hide_stopped || self.state.is_some()
    }

    pub fn matches(&self, row: &ContainerRow) -> bool {
        if self.hide_stopped && row.state.is_stopped() {
            return false;
        }
        if let Some(want) = self.state
            && row.state != want
        {
            return false;
        }
        if self.text.is_empty() {
            return true;
        }
        let needle = self.text.to_lowercase();
        row.name.to_lowercase().contains(&needle) || row.image.to_lowercase().contains(&needle)
    }
}

/// One rendered table line: a compose-group header (project, member
/// count, collapsed flag) or a container row (index into row storage).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableLine {
    Group(Arc<str>, usize, bool),
    Row(usize),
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
    /// Render lines: group headers interleaved with the same rows as
    /// `visible` (collapsed-group members appear only on their header).
    display: Vec<TableLine>,
    /// Projects whose groups are collapsed.
    collapsed: HashSet<Arc<str>>,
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
            display: Vec::new(),
            collapsed: HashSet::new(),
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

    /// Every tracked row, regardless of filter visibility (diagnostics
    /// presence, stale marking).
    pub fn all_rows(&self) -> impl Iterator<Item = &ContainerRow> + '_ {
        self.rows.iter()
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

    /// Row by storage index (rendering `TableLine::Row` entries).
    pub fn row_at(&self, idx: usize) -> Option<&ContainerRow> {
        self.rows.get(idx)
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

    /// Render lines (group headers + rows) in display order.
    pub fn display(&self) -> &[TableLine] {
        &self.display
    }

    /// True when the display contains at least one group header.
    pub fn has_groups(&self) -> bool {
        self.display
            .iter()
            .any(|line| matches!(line, TableLine::Group(..)))
    }

    pub fn collapsed_count(&self) -> usize {
        self.collapsed.len()
    }

    /// Position of `row_idx` (row-storage index) in the selectable visible
    /// list, when currently shown.
    pub fn visible_position_of_row(&self, row_idx: usize) -> Option<usize> {
        self.visible.iter().position(|&i| i == row_idx)
    }

    /// Display-line position of the current selection (rendering/mouse).
    pub fn display_cursor_pos(&self) -> Option<usize> {
        let row_idx = *self.visible.get(self.cursor)?;
        self.display
            .iter()
            .position(|line| *line == TableLine::Row(row_idx))
    }

    pub fn select_visible_index(&mut self, idx: usize) {
        if !self.visible.is_empty() {
            self.cursor = idx.min(self.visible.len() - 1);
        }
    }

    /// Toggles collapse of the selected row's project group. Returns the
    /// project and its new collapsed state, or `None` when the selection
    /// has no project.
    pub fn toggle_group_collapse(&mut self) -> Option<(Arc<str>, bool)> {
        // Selected row's group; when the selection is unprojected, expand
        // the first collapsed group (collapsed members cannot be reached
        // by cursor, so this keeps every group expandable by keyboard).
        let project = match self.selected().and_then(|row| row.project.clone()) {
            Some(project) => project,
            None => self.collapsed.iter().min()?.clone(),
        };
        let keep = self.selected().map(|row| row.id.clone());
        let now_collapsed = if self.collapsed.contains(project.as_ref()) {
            self.collapsed.remove(project.as_ref());
            false
        } else {
            self.collapsed.insert(project.clone());
            true
        };
        self.rebuild(keep);
        Some((project, now_collapsed))
    }

    /// Moves the selection to the first row of the next project group
    /// (the unprojected tail counts as a group).
    pub fn select_next_group(&mut self) {
        let Some(current) = self.selected().map(|row| row.project.clone()) else {
            return;
        };
        for idx in (self.cursor + 1)..self.visible.len() {
            if self.rows[self.visible[idx]].project != current {
                self.cursor = idx;
                return;
            }
        }
    }

    /// Moves the selection to the start of the current group, or of the
    /// previous group when already at a group start.
    pub fn select_prev_group(&mut self) {
        if self.visible.is_empty() || self.cursor == 0 {
            return;
        }
        let project_at = |idx: usize, rows: &[ContainerRow], visible: &[usize]| {
            rows[visible[idx]].project.clone()
        };
        let current = project_at(self.cursor, &self.rows, &self.visible);
        let mut start = self.cursor;
        while start > 0 && project_at(start - 1, &self.rows, &self.visible) == current {
            start -= 1;
        }
        if start < self.cursor {
            self.cursor = start;
            return;
        }
        let previous = project_at(start - 1, &self.rows, &self.visible);
        let mut prev_start = start - 1;
        while prev_start > 0 && project_at(prev_start - 1, &self.rows, &self.visible) == previous {
            prev_start -= 1;
        }
        self.cursor = prev_start;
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
        let mut matched: Vec<usize> = (0..rows.len())
            .filter(|&i| filter.matches(&rows[i]))
            .collect();
        let sort = self.sort;
        let descending = self.descending;
        let collapsed = &self.collapsed;
        // Compose grouping: project groups first (name order, unprojected
        // rows last); the active sort applies within each group. `sort_by`
        // is stable, so equal keys keep insertion order.
        use std::cmp::Ordering;
        matched.sort_by(
            |&a, &b| match (rows[a].project.as_deref(), rows[b].project.as_deref()) {
                (Some(x), Some(y)) => match x.cmp(y) {
                    Ordering::Equal => compare_rows(sort, descending, &rows[a], &rows[b]),
                    other => other,
                },
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => compare_rows(sort, descending, &rows[a], &rows[b]),
            },
        );
        // Display lines (group headers + rows) and the selectable index.
        // Collapsed groups contribute only their header line.
        let mut display: Vec<TableLine> = Vec::with_capacity(matched.len());
        let mut visible: Vec<usize> = Vec::with_capacity(matched.len());
        let mut i = 0;
        while i < matched.len() {
            let row_idx = matched[i];
            match rows[row_idx].project.clone() {
                Some(project) => {
                    let mut j = i + 1;
                    while j < matched.len()
                        && rows[matched[j]].project.as_deref() == Some(project.as_ref())
                    {
                        j += 1;
                    }
                    let is_collapsed = collapsed.contains(project.as_ref());
                    display.push(TableLine::Group(project, j - i, is_collapsed));
                    if !is_collapsed {
                        for &member in &matched[i..j] {
                            display.push(TableLine::Row(member));
                            visible.push(member);
                        }
                    }
                    i = j;
                }
                None => {
                    display.push(TableLine::Row(row_idx));
                    visible.push(row_idx);
                    i += 1;
                }
            }
        }
        self.display = display;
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
    /// Diagnostics configuration (Phase 05); copied from `Settings`.
    pub diag_config: crate::config::DiagConfig,
    /// The pure diagnostics engine (trackers + open findings + timeline).
    pub diag: crate::diag::DiagEngine,
    /// Samples/events buffered since the last diagnostics evaluation.
    pub diag_pending_events: Vec<crate::engine::LifecycleEvent>,
    pub diag_host_pending: Vec<crate::diag::HostFeed>,
    pub diag_container_pending: Vec<(ContainerId, crate::diag::ContainerSample)>,
    /// Reducer tick counter driving the every-5th-tick evaluation cadence,
    /// and the number of evaluations performed (test/observability).
    pub diag_tick_count: u64,
    pub diag_evals: u64,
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
    /// Selection label (`docker unix:///…` / `podman unix:///…`) for
    /// action dialogs and audit records; computed once at construction
    /// from Settings (credentials already redacted).
    pub engine_label: String,
    /// `--allow-actions` for this invocation (copied from Settings;
    /// already forced off outside live monitor/record modes).
    pub allow_actions: bool,
    /// The planned action awaiting confirmation (`Some` exactly while
    /// the `ConfirmAction` overlay is open). `None` in every other
    /// context — the reducer is the only writer.
    pub pending_action: Option<crate::actions::ActionRequest>,
    /// Log stream generation counter; bumps on every target switch so late
    /// batches from a previous stream are discarded by the reducer.
    pub stream_gen: u64,
    /// The stream the reducer currently wants (None = no log stream).
    pub log_key: Option<StreamKey>,
    pub log_status: LogStreamStatus,
    /// Pinned log container: stream follows it while set, ignoring the
    /// table selection (single-container pin; FR-L-09 multi-pin deferred).
    pub log_pinned: Option<ContainerId>,
    pub log_filter: LogFilter,
    /// Precomputed visible-line indices for the panel (recomputed on
    /// store/filter/target change; never per frame).
    pub log_visible: Vec<usize>,
    /// Retention limits from configuration.
    pub log_limits: LogLimits,
    /// Backlog lines requested when a stream starts (`--log-tail`).
    pub log_tail: usize,
    pub notices: VecDeque<Notice>,
    pub replay: Option<Player>,
    /// The one clock replay stamps events with (demo/replay modes):
    /// tick = playhead position, unix = recording base + playhead.
    pub replay_clock: Option<Arc<ManualClock>>,
    /// Recording file being played (`Mode::Replay` display only).
    pub replay_path: Option<std::path::PathBuf>,
    /// Live recorder (`Mode::Record` only), owned by the runtime.
    pub recorder: Option<Recorder>,
    /// Header-visible recording status, refreshed per tick.
    pub recording: Option<RecordingStatus>,
    /// Output path for the final recording summary (`None` = stdout).
    pub record_path: Option<std::path::PathBuf>,
    /// Producer bookkeeping for the recording hook.
    pub record_hook: RecordHookState,
    /// Set when duration expiry asked for a graceful stop; consumed by
    /// the runtime to finalise with `reason:"duration"`.
    pub record_finalise: Option<FinaliseReason>,
    /// A streaming playback error was already notified once.
    pub replay_error_notified: bool,
    pub now: TickMs,
    pub last_tick: Option<TickMs>,
    pub quit: bool,
}

/// A `ManualClock` parked at a Unix base with tick 0 (replay origin).
fn manual_clock_at(unix_ms: UnixMs) -> Arc<ManualClock> {
    let clock = ManualClock::new();
    clock.set_unix(unix_ms);
    Arc::new(clock)
}

impl AppState {
    /// Builds the state for a mode. Demo mode loads the scripted replay;
    /// monitor mode starts at `EngineHealth::connecting` and fills from the
    /// engine collector's first poll. Record mode attaches a live
    /// recorder; replay mode attaches the opened file's player. Both
    /// replay-bearing modes get the one `ManualClock` that stamps
    /// replayed events.
    pub fn new(mut settings: Settings) -> Self {
        let engine_label = crate::engine::discovery::selection_label(
            settings.engine,
            settings.docker_host.as_deref(),
        );
        let mut recorder: Option<Recorder> = None;
        let mut recording: Option<RecordingStatus> = None;
        let mut record_path: Option<std::path::PathBuf> = None;
        let mut replay_path: Option<std::path::PathBuf> = None;
        let (engine, replay, replay_clock) = match settings.mode {
            // Check/Report never construct AppState in these modes
            // (headless paths substitute Monitor/Replay settings).
            Mode::Monitor | Mode::Record | Mode::Check | Mode::Report => {
                (EngineStatus::NotConnected, None, None)
            }
            Mode::Demo => (
                EngineStatus::Scripted,
                Some(Player::new_memory(
                    crate::demo::scenario(),
                    1_000,
                    settings.demo_speed.unwrap_or(Speed::DEFAULT),
                )),
                Some(manual_clock_at(0)),
            ),
            Mode::Replay => {
                let runtime = settings
                    .replay_runtime
                    .take()
                    .expect("replay mode requires an opened recording");
                let base = runtime.reader.header().recorded_at_ms;
                replay_path = Some(runtime.path.clone());
                (
                    EngineStatus::Scripted,
                    Some(Player::new_file(runtime.reader, runtime.speed)),
                    Some(manual_clock_at(base)),
                )
            }
        };
        if settings.mode == Mode::Record
            && let Some(runtime) = settings.record_runtime.take()
        {
            record_path = runtime.path.clone();
            let path_display = runtime
                .path
                .as_ref()
                .map_or_else(|| "-".to_owned(), |p| p.display().to_string());
            let rec = runtime.into_recorder();
            let started_unix_ms = rec.start_unix_ms();
            recording = Some(RecordingStatus {
                path_display,
                started_unix_ms,
                elapsed_ms: 0,
                events: 0,
                bytes: 0,
                dropped: 0,
            });
            recorder = Some(rec);
        }
        let engine_health = match settings.mode {
            Mode::Monitor | Mode::Record | Mode::Check => EngineHealth::connecting(),
            Mode::Demo | Mode::Replay | Mode::Report => EngineHealth::disabled(),
        };
        Self {
            mode: settings.mode,
            engine,
            epoch: 0,
            ui: UiState::new(settings.theme, settings.ascii),
            containers: ContainerTable::default(),
            logs: LogStore::with_limits(settings.log_limits),
            diag_config: settings.diag.clone(),
            diag: crate::diag::DiagEngine::new(),
            diag_pending_events: Vec::new(),
            diag_host_pending: Vec::new(),
            diag_container_pending: Vec::new(),
            diag_tick_count: 0,
            diag_evals: 0,
            host: HostSample::default(),
            history: HostHistory::with_capacity(settings.history_samples),
            host_counters: DropCounters::default(),
            host_last_ok: None,
            host_error_notice_shown: false,
            host_stale_notice_shown: false,
            engine_health,
            engine_last_ok: None,
            engine_error_notice_shown: false,
            engine_stale_notice_shown: false,
            engine_now_unix: 0,
            engine_label,
            allow_actions: settings.allow_actions,
            pending_action: None,
            stream_gen: 0,
            log_key: None,
            log_status: LogStreamStatus::Idle,
            log_pinned: None,
            log_filter: LogFilter::new(),
            log_visible: Vec::new(),
            log_limits: settings.log_limits,
            log_tail: settings.log_tail,
            notices: VecDeque::with_capacity(NOTICE_CAP),
            replay,
            replay_clock,
            replay_path,
            recorder,
            recording,
            record_path,
            record_hook: RecordHookState::new(),
            record_finalise: None,
            replay_error_notified: false,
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
            project: None,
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
            state: None,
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
            state: None,
        });
        assert_eq!(table.cursor(), 0);
        assert_eq!(
            table.selected().map(|r| r.name.to_string()).as_deref(),
            Some("db")
        );
    }

    #[test]
    fn compose_project_groups_and_sorts_within_group() {
        let mut table = ContainerTable::default();
        let mut web = row("1", "web", Some(1.0));
        web.project = Some(Arc::from("shop"));
        let mut api = row("2", "api", Some(9.0));
        api.project = Some(Arc::from("shop"));
        let mut db = row("3", "db", Some(5.0));
        db.project = Some(Arc::from("data"));
        let solo = row("4", "solo", Some(7.0));
        table.reconcile(vec![web, api, db, solo]);
        // Groups in name order (data < shop), unprojected last; within
        // shop the CPU-descending sort puts api (9.0) before web (1.0).
        assert_eq!(names(&table), ["db", "api", "web", "solo"]);
        assert!(matches!(
            table.display()[0],
            TableLine::Group(ref project, 1, false) if &**project == "data"
        ));
        assert!(matches!(
            table.display()[2],
            TableLine::Group(ref project, 2, false) if &**project == "shop"
        ));
    }

    #[test]
    fn collapse_hides_group_members() {
        let mut table = ContainerTable::default();
        let mut web = row("1", "web", Some(1.0));
        web.project = Some(Arc::from("shop"));
        let mut api = row("2", "api", Some(9.0));
        api.project = Some(Arc::from("shop"));
        let solo = row("3", "solo", Some(5.0));
        table.reconcile(vec![web, api, solo]);
        table.select_first();
        assert_eq!(
            table
                .toggle_group_collapse()
                .map(|(p, c)| (p.to_string(), c)),
            Some(("shop".to_string(), true))
        );
        assert_eq!(names(&table), ["solo"], "members hidden, header remains");
        assert!(matches!(table.display()[0], TableLine::Group(_, 2, true)));
        // Selection is now the unprojected row; toggling again expands the
        // (only) collapsed group so it stays keyboard-reachable.
        assert_eq!(
            table
                .toggle_group_collapse()
                .map(|(p, c)| (p.to_string(), c)),
            Some(("shop".to_string(), false))
        );
        assert_eq!(names(&table), ["api", "web", "solo"]);
    }

    #[test]
    fn group_navigation_jumps_between_projects() {
        let mut table = ContainerTable::default();
        let mut web = row("1", "web", Some(1.0));
        web.project = Some(Arc::from("shop"));
        let mut api = row("2", "api", Some(9.0));
        api.project = Some(Arc::from("shop"));
        let mut db = row("3", "db", Some(5.0));
        db.project = Some(Arc::from("data"));
        let solo = row("4", "solo", Some(7.0));
        table.reconcile(vec![web, api, db, solo]);
        assert_eq!(table.cursor(), 0);
        table.select_next_group();
        assert_eq!(table.selected().map(|r| r.name.as_ref()), Some("api"));
        table.select_next_group();
        assert_eq!(table.selected().map(|r| r.name.as_ref()), Some("solo"));
        table.select_next_group();
        assert_eq!(
            table.selected().map(|r| r.name.as_ref()),
            Some("solo"),
            "clamped at end"
        );
        table.select_prev_group();
        assert_eq!(table.selected().map(|r| r.name.as_ref()), Some("api"));
        table.select_prev_group();
        assert_eq!(table.selected().map(|r| r.name.as_ref()), Some("db"));
        table.select_prev_group();
        assert_eq!(
            table.selected().map(|r| r.name.as_ref()),
            Some("db"),
            "clamped at start"
        );
    }

    #[test]
    fn filter_state_criterion_restricts_rows() {
        let mut table = ContainerTable::default();
        let mut exited = row("1", "old", Some(1.0));
        exited.state = ContainerState::Exited;
        table.reconcile(vec![exited, row("2", "web", Some(2.0))]);
        table.set_filter(Filter {
            text: String::new(),
            hide_stopped: false,
            state: Some(ContainerState::Running),
        });
        assert_eq!(names(&table), ["web"]);
        table.set_filter(Filter {
            text: String::new(),
            hide_stopped: false,
            state: Some(ContainerState::Exited),
        });
        assert_eq!(names(&table), ["old"]);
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
            mouse: false,
            history_samples: 60,
            log_tail: 200,
            log_limits: crate::logs::LogLimits::default(),
            diag: crate::config::DiagConfig::default(),
            record: crate::config::RecordConfig::default(),
            record_runtime: None,
            replay_runtime: None,
            demo_speed: None,
            allow_actions: false,
            engine: crate::engine::discovery::EngineKind::Auto,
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
        for i in 0..(crate::logs::DEFAULT_MAX_LINES * 2) {
            logs.push_line(LogLine::new(
                i as u64,
                ContainerId::new("1"),
                crate::engine::LogStreamKind::Stdout,
                Arc::from("line"),
            ));
        }
        assert_eq!(logs.len(), crate::logs::DEFAULT_MAX_LINES);
    }
}
