//! The reducer. `update` is the only place that mutates `AppState`, and it never
//! performs I/O or awaits. Producers only send `AppEvent`s.

pub mod actions;
pub mod containers;
pub mod engine;
pub mod logs;
pub mod overlays;
pub mod ui;

use std::sync::Arc;

use super::{
    event::{AppEvent, Changed, Effect},
    state::{
        AppState, ContainerId, ContainerRow, ContainerState, Health, NOTICE_TTL_MS, Overlay,
        Severity,
    },
};
use crate::{
    cli::Mode,
    diag::{ContainerFeed, ContainerSample, DiagInputs, HealthObs, HostFeed, MountSample},
    engine::{
        ContainerInfo, ContainerStatUpdate, LifecycleAction, LifecycleEvent, LogStreamKind,
    },
    logs::LogLine,
    metrics::{HostSample, history::HostHistory, source::HostError},
    record::{
        schema::{
            ContainerStatBody, FindingBody, HostMetricBody, LifecycleBody, RecordEnvelope,
            RecordEvent,
        },
        FinaliseReason,
    },
    replay::Player,
    sanitize,
    ui::keys::{self, Action, Context},
};

/// Host values older than this (by app clock) are marked stale.
pub const HOST_STALE_MS: u64 = 3_000;
/// Engine values older than this (by app clock) are marked stale.
pub const ENGINE_STALE_MS: u64 = 3_000;

pub fn update(state: &mut AppState, event: AppEvent) -> Changed {
    let mut changed = match event {
        AppEvent::Tick(now) => tick(state, now),
        AppEvent::Input(key) => match keys::action_for(key, context(state)) {
            Some(action) => dispatch(state, action),
            None => Changed::NONE,
        },
        AppEvent::Resize(width, height) => {
            state.ui.width = width;
            state.ui.height = height;
            Changed::REDRAW
        }
        AppEvent::Mouse(event) => ui::mouse(state, event),
        AppEvent::HostSample(sample) => apply_host_sample(state, sample),
        AppEvent::HostError(error) => apply_host_error(state, error),
        AppEvent::EngineHealth(health) => engine::apply_engine_health(state, health),
        AppEvent::EngineInventory {
            epoch,
            containers,
            now_unix_ms,
        } => engine::apply_engine_inventory(state, epoch, containers, now_unix_ms),
        AppEvent::EngineStats {
            epoch,
            at_ms,
            updates,
        } => engine::apply_engine_stats(state, epoch, at_ms, updates),
        AppEvent::EngineEvents { epoch, events } => {
            engine::apply_engine_events(state, epoch, events)
        }
        AppEvent::LogBatch(batch) => logs::apply_log_batch(state, batch),
        AppEvent::LogStreamEnded { key, reason } => logs::apply_log_ended(state, key, reason),
        AppEvent::Finding(finding) => {
            // Offline replay only: recorded findings ingest as display
            // evidence alongside reducer-derived ones.
            state.diag.ingest_recorded(finding);
            Changed::REDRAW
        }
        AppEvent::ActionResult(outcome) => actions::apply_action_result(state, outcome),
        AppEvent::Shutdown => {
            state.quit = true;
            Changed::NONE
        }
    };
    // Stream-target sync runs after every event: selection, pin, focus, or
    // engine-epoch changes queue start/stop effects for the runtime.
    let mut effects = std::mem::take(&mut changed.effects);
    if logs::sync_log_target(state, &mut effects) {
        changed.redraw = true;
    }
    changed.effects = effects;
    changed
}

pub(crate) fn context(state: &AppState) -> Context {
    Context {
        overlay: state.ui.overlay.is_some(),
        filter_input: state.ui.filter_input.is_some(),
        log_input: state.ui.log_search_input.is_some(),
        focus: state.ui.focus,
        replay: state.replay.is_some(),
        scrubber: matches!(state.ui.overlay, Some(Overlay::Scrubber { .. })),
        allow_actions: actions::actions_allowed(state),
        confirm_action: matches!(state.ui.overlay, Some(Overlay::ConfirmAction { .. })),
    }
}

fn dispatch(state: &mut AppState, action: Action) -> Changed {
    use super::state::Panel;
    match action {
        Action::Interrupt | Action::ForceQuit => {
            state.quit = true;
            Changed::NONE
        }
        Action::Quit => {
            if matches!(state.ui.overlay, Some(Overlay::ConfirmAction { .. })) {
                actions::cancel_pending(state, "cancelled", "action cancelled")
            } else if state.ui.overlay.is_some() {
                state.ui.overlay = None;
                Changed::REDRAW
            } else {
                state.quit = true;
                Changed::NONE
            }
        }
        Action::Escape => {
            if matches!(state.ui.overlay, Some(Overlay::ConfirmAction { .. })) {
                actions::cancel_pending(state, "cancelled", "action cancelled")
            } else {
                escape(state)
            }
        }
        Action::Help => overlays::toggle_help(state),
        Action::FocusNext => {
            if matches!(state.ui.overlay, Some(Overlay::ConfirmAction { .. })) {
                actions::confirm_nav(state, Action::Down)
            } else {
                ui::focus(state, state.ui.focus.next())
            }
        }
        Action::FocusPrev => {
            if matches!(state.ui.overlay, Some(Overlay::ConfirmAction { .. })) {
                actions::confirm_nav(state, Action::Down)
            } else {
                ui::focus(state, state.ui.focus.prev())
            }
        }
        Action::OpenActions => actions::open_actions(state),
        Action::FocusDetails => ui::focus(state, Panel::Details),
        Action::FocusLogs => ui::focus(state, Panel::Logs),
        Action::FocusDiagnostics => ui::focus(state, Panel::Diagnostics),
        Action::FocusIncidents => ui::focus(state, Panel::Incidents),
        Action::ToggleDiagExpanded => {
            state.ui.diag_expanded = !state.ui.diag_expanded;
            Changed::REDRAW
        }
        Action::Enter => {
            if state.ui.log_search_input.is_some() {
                logs::submit_search(state)
            } else if matches!(state.ui.overlay, Some(Overlay::Filter { .. })) {
                containers::apply_filter_menu(state)
            } else if matches!(state.ui.overlay, Some(Overlay::Actions { .. })) {
                actions::choose_action(state)
            } else if matches!(state.ui.overlay, Some(Overlay::ConfirmAction { .. })) {
                actions::confirm_activate(state)
            } else if state.ui.overlay.is_some() {
                Changed::NONE
            } else if state.ui.filter_input.is_some() {
                containers::submit_filter(state)
            } else {
                ui::focus(state, Panel::Details)
            }
        }
        Action::Redraw => Changed::REDRAW,
        Action::TogglePause => ui::toggle_pause(state),
        Action::CycleTheme => ui::cycle_theme(state),
        Action::Down
        | Action::Up
        | Action::PageDown
        | Action::PageUp
        | Action::Top
        | Action::Bottom => navigate(state, action),
        Action::CycleSort => containers::cycle_sort(state),
        Action::ReverseSort => containers::reverse_sort(state),
        Action::StartFilter => containers::start_filter(state),
        Action::TextInput(c) => {
            if state.ui.log_search_input.is_some() {
                logs::search_text_input(state, c)
            } else {
                containers::text_input(state, c)
            }
        }
        Action::Backspace => {
            if state.ui.log_search_input.is_some() {
                logs::search_backspace(state)
            } else {
                containers::backspace(state)
            }
        }
        Action::StartLogSearch => logs::start_search(state),
        Action::LogNextMatch => logs::step_match(state, true),
        Action::LogPrevMatch => logs::step_match(state, false),
        Action::ToggleLogPin => logs::toggle_pin(state),
        Action::ToggleLogWrap => logs::toggle_wrap(state),
        Action::ToggleLogTimestamps => logs::toggle_timestamps(state),
        Action::ToggleLogFreeze => logs::toggle_frozen(state),
        Action::ToggleLogStdout => logs::toggle_stream(state, crate::engine::LogStreamKind::Stdout),
        Action::ToggleLogStderr => logs::toggle_stream(state, crate::engine::LogStreamKind::Stderr),
        Action::ToggleStopped => containers::toggle_stopped(state),
        Action::ClearFilters => containers::clear_filters(state),
        Action::OpenFilterMenu => containers::open_filter_menu(state),
        Action::ToggleGroupCollapse => containers::toggle_group_collapse(state),
        Action::PrevGroup => containers::prev_group(state),
        Action::NextGroup => containers::next_group(state),
        Action::FilterCycle(forward) => {
            if matches!(state.ui.overlay, Some(Overlay::ConfirmAction { .. })) {
                actions::confirm_nav(state, Action::Down)
            } else {
                containers::filter_menu_cycle(state, forward)
            }
        }
        Action::SeekBy(ms) => ui::seek_by(state, ms),
        Action::SeekStart => ui::seek_edge(state, false),
        Action::SeekEnd => ui::seek_edge(state, true),
        Action::TogglePlayback => ui::toggle_playback(state),
        Action::Faster => ui::speed(state, true),
        Action::Slower => ui::speed(state, false),
        Action::ResetSpeed => ui::reset_speed(state),
        Action::ToggleScrubber => ui::toggle_scrubber(state),
        Action::ScrubBy(ms) => ui::scrub_by(state, ms),
        Action::ScrubJump => ui::scrub_jump(state),
        Action::NextFinding => ui::next_finding(state),
    }
}

fn escape(state: &mut AppState) -> Changed {
    if state.ui.log_search_input.is_some() {
        logs::cancel_search(state)
    } else if state.ui.overlay.is_some() {
        state.ui.overlay = None;
        Changed::REDRAW
    } else if state.ui.filter_input.is_some() {
        containers::cancel_filter(state)
    } else if state.containers.filter().is_active() {
        containers::clear_filters(state)
    } else {
        state.quit = true;
        Changed::NONE
    }
}

fn navigate(state: &mut AppState, action: Action) -> Changed {
    if let Some(Overlay::Help { .. }) = state.ui.overlay {
        return overlays::scroll_help(state, action);
    }
    if matches!(state.ui.overlay, Some(Overlay::Filter { .. })) {
        return containers::filter_menu_nav(state, action);
    }
    if matches!(state.ui.overlay, Some(Overlay::Actions { .. })) {
        return actions::actions_nav(state, action);
    }
    if matches!(state.ui.overlay, Some(Overlay::ConfirmAction { .. })) {
        return actions::confirm_nav(state, action);
    }
    if matches!(action, Action::Top | Action::Bottom) && state.replay.is_some() {
        return ui::seek_edge(state, action == Action::Bottom);
    }
    if state.ui.focus == super::state::Panel::Logs {
        return ui::scroll_logs(state, action);
    }
    containers::navigate(state, action)
}

fn tick(state: &mut AppState, now: u64) -> Changed {
    let dt = state
        .last_tick
        .map_or(0, |previous| now.saturating_sub(previous));
    state.last_tick = Some(now);
    state.now = now;

    let before = state.notices.len();
    state
        .notices
        .retain(|notice| now.saturating_sub(notice.born) < NOTICE_TTL_MS);
    let mut redraw = before != state.notices.len();

    redraw |= stale_host_notice(state, now);
    redraw |= stale_engine_notice(state, now);
    let (played, mut effects) = playback_tick(state, dt);
    redraw |= played;
    // An open action confirmation whose window has passed expires
    // here (and is audited) even without further key input.
    let expired_effects = actions::expire_stale_confirmation(state);
    if !expired_effects.is_empty() {
        effects.extend(expired_effects);
        redraw = true;
    }
    redraw |= recording_tick(state);
    // Diagnostics evaluate every fifth tick (and immediately on lifecycle
    // events, in `apply_engine_events`).
    state.diag_tick_count += 1;
    if state.diag_tick_count % 5 == 0 {
        redraw |= run_diag_eval(state);
    }
    Changed { redraw, effects }
}

/// Refreshes the header recording status and asks for a graceful stop
/// when the writer finalised (size limit / error) or the requested
/// duration elapsed. Finalising itself is the runtime's job after the
/// loop, so the reducer never blocks on the writer thread.
fn recording_tick(state: &mut AppState) -> bool {
    let Some(recorder) = &state.recorder else {
        return false;
    };
    let snap = recorder.snapshot();
    if let Some(status) = &mut state.recording {
        status.elapsed_ms = recorder.elapsed_ms();
        status.events = snap.events;
        status.bytes = snap.bytes;
        status.dropped = snap.dropped_total();
    }
    if snap.is_finalised() {
        state.quit = true;
    } else if recorder.is_expired() {
        state.record_finalise = Some(FinaliseReason::Duration);
        state.quit = true;
    }
    true
}

/// Builds [`DiagInputs`] from buffered samples/events plus current rows,
/// runs the pure engine once, and reports whether anything changed.
pub(crate) fn run_diag_eval(state: &mut AppState) -> bool {
    let now = state.now;
    let mut inputs = DiagInputs {
        host: std::mem::take(&mut state.diag_host_pending),
        events: std::mem::take(&mut state.diag_pending_events),
        containers: Vec::new(),
    };
    for row in state.containers.all_rows() {
        inputs.containers.push(ContainerFeed {
            id: row.id.clone(),
            name: row.name.clone(),
            samples: Vec::new(),
            present_running: row.state == ContainerState::Running,
        });
    }
    let pending = std::mem::take(&mut state.diag_container_pending);
    for (id, sample) in pending {
        if let Some(feed) = inputs.containers.iter_mut().find(|f| f.id == id) {
            feed.samples.push(sample);
        }
    }
    let deltas = state.diag.evaluate(&inputs, &state.diag_config, now);
    state.diag_evals += 1;
    !deltas.is_empty()
}

/// Buffers one container sample (built from the post-merge row) for the
/// next diagnostics evaluation. Bounded: oldest samples drop first.
pub(crate) fn buffer_container_sample(state: &mut AppState, row: &ContainerRow, at_ms: u64) {
    const CAP: usize = 16_384;
    if state.diag_container_pending.len() >= CAP {
        state.diag_container_pending.drain(..1_024);
    }
    state.diag_container_pending.push((
        row.id.clone(),
        ContainerSample {
            at_ms,
            cpu_pct: row.cpu_pct,
            mem_pct: row.mem_pct(),
            mem_used: row.mem_used,
            mem_limit: row.mem_limit,
            restarts: Some(u64::from(row.restarts)),
            health: match row.health {
                Health::Healthy => HealthObs::Healthy,
                Health::Unhealthy => HealthObs::Unhealthy,
                Health::Starting => HealthObs::Starting,
                _ => HealthObs::Unknown,
            },
            running: matches!(
                row.state,
                ContainerState::Running | ContainerState::Restarting
            ),
            exited: matches!(row.state, ContainerState::Exited | ContainerState::Dead),
            exit_code: row.exit_code,
            oom_killed: row.oom_killed,
            stale: row.stale,
        },
    ));
}

/// Buffers one host sample (CPU + per-mount usage) for diagnostics.
/// A mount with no total reports `used_pct: None` (unknown, not zero).
pub(crate) fn buffer_host_feed(state: &mut AppState, host: &HostSample, at_ms: u64) {
    const CAP: usize = 4_096;
    if state.diag_host_pending.len() >= CAP {
        state.diag_host_pending.drain(..256);
    }
    state.diag_host_pending.push(HostFeed {
        at_ms,
        cpu_pct: host.cpu_pct,
        mounts: host
            .mounts
            .iter()
            .map(|m| MountSample {
                mount_point: m.mount_point.clone(),
                name: m.name.clone(),
                used_pct: (m.total > 0).then_some(m.used_pct),
            })
            .collect(),
        stale: false,
    });
}

/// A live host that stopped delivering (collector alive but channel quiet)
/// gets one stale notice per streak. Error events raise their own notice,
/// so silence is only flagged when no failure was reported.
fn stale_host_notice(state: &mut AppState, now: u64) -> bool {
    if state.mode != Mode::Monitor || state.host_stale_notice_shown {
        return false;
    }
    let Some(last_ok) = state.host_last_ok else {
        return false;
    };
    if state.host_counters.consecutive_failures > 0 {
        return false;
    }
    if now.saturating_sub(last_ok) <= HOST_STALE_MS {
        return false;
    }
    state.host_stale_notice_shown = true;
    state.notify("host metrics stale (no fresh samples)", Severity::Warn);
    true
}

/// A connected engine that stopped delivering (collector alive but channel
/// quiet) gets one stale marking + notice per streak; rows stay visible.
fn stale_engine_notice(state: &mut AppState, now: u64) -> bool {
    if state.mode != Mode::Monitor || state.engine_stale_notice_shown {
        return false;
    }
    if !state.engine_health.state.is_connected() {
        return false;
    }
    let Some(last_ok) = state.engine_last_ok else {
        return false;
    };
    if now.saturating_sub(last_ok) <= ENGINE_STALE_MS {
        return false;
    }
    state.engine_stale_notice_shown = true;
    state.containers.mark_all_stale();
    state.notify("engine data stale (no fresh samples)", Severity::Warn);
    true
}

/// Accepts one collector sample. Display pause freezes the visible values
/// (counters still account); platform strings are sanitized here.
fn apply_host_sample(state: &mut AppState, sample: Arc<HostSample>) -> Changed {
    state.host_counters.dropped_samples = state
        .host_counters
        .dropped_samples
        .saturating_add(u64::from(sample.dropped_since_last));
    if state.ui.paused {
        return Changed::NONE;
    }
    let clean = sanitize::sanitize_host(&sample);
    let stamp = if clean.at_ms > 0 {
        clean.at_ms
    } else {
        state.now
    };
    state.history.push(&clean);
    state.host_last_ok = Some(stamp);
    state.host_counters.consecutive_failures = 0;
    state.host_error_notice_shown = false;
    state.host_stale_notice_shown = false;
    state.host = clean;
    let host = state.host.clone();
    buffer_host_feed(state, &host, stamp);
    Changed::REDRAW
}

/// A failed refresh keeps the previous values on screen. Only the first
/// failure of a streak raises a notice.
fn apply_host_error(state: &mut AppState, error: HostError) -> Changed {
    state.host_counters.failed_samples = state.host_counters.failed_samples.saturating_add(1);
    state.host_counters.consecutive_failures =
        state.host_counters.consecutive_failures.saturating_add(1);
    if !state.host_error_notice_shown {
        state.host_error_notice_shown = true;
        state.notify(sanitize::sanitize_text(&error.to_string()), Severity::Warn);
        Changed::REDRAW
    } else {
        Changed::NONE
    }
}

/// Runs `f` with the replay player temporarily moved out of the state, so the
/// player and the rest of the state can be borrowed at the same time.
pub(crate) fn with_replay<R>(
    state: &mut AppState,
    f: impl FnOnce(&mut Player, &mut AppState) -> R,
) -> Option<R> {
    let mut player = state.replay.take()?;
    let result = f(&mut player, state);
    state.replay = Some(player);
    Some(result)
}

fn playback_tick(state: &mut AppState, dt: u64) -> (bool, Vec<Effect>) {
    let paused = state.ui.paused;
    let mut effects: Vec<Effect> = Vec::new();
    let mut redraw = false;
    with_replay(state, |player, state| {
        let base = player.base_unix_ms();
        let adv = player.advance(dt);
        if adv.moved {
            redraw = true;
        }
        if let Some(err) = player.playback_error() {
            if !state.replay_error_notified {
                state.replay_error_notified = true;
                state.notify(
                    sanitize::sanitize_text(&format!("replay stopped: {err}")),
                    Severity::Crit,
                );
                redraw = true;
            }
        }
        if paused {
            // Display frozen (P key): the playhead moved but nothing is
            // applied; resuming rebuilds from the player source, and
            // seeking while paused rebuilds here too. (Space-pause stops
            // the player itself, so this path is display-freeze only.)
            return;
        }
        for env in &adv.applied {
            let changed = apply_record_event(state, env, base);
            redraw |= changed.redraw;
            effects.extend(changed.effects);
        }
        if !adv.applied.is_empty() {
            logs::recompute_visible(state);
        }
    });
    (redraw, effects)
}

/// Loads the t=0 frame before the first draw (demo and file replay).
/// Monitor/record modes have no player and skip this.
pub fn initial_replay_load(state: &mut AppState) {
    if state.replay.is_some() {
        rebuild_from_replay(state);
    }
}

/// Rebuilds host history, containers, logs and findings from the player
/// source up to the playhead: the visible state after any seek, by
/// construction identical to linear playback reaching the same point.
/// Diagnostics re-derive from the replayed samples (engine state
/// resets, then the same events feed it again up to the playhead).
pub(crate) fn rebuild_from_replay(state: &mut AppState) {
    // Apply functions skip display edits while paused; a rebuild must
    // land fully behind the freeze, so lift it for the duration.
    let was_paused = state.ui.paused;
    state.ui.paused = false;
    with_replay(state, |player, state| {
        let base = player.base_unix_ms();
        state.history = HostHistory::new();
        state.host = HostSample::default();
        state.host_last_ok = None;
        state.host_counters = super::state::DropCounters::default();
        state.logs.clear();
        state.diag.reset();
        state.diag_pending_events.clear();
        state.diag_host_pending.clear();
        state.diag_container_pending.clear();
        state.engine_now_unix = 0;
        state.engine_last_ok = None;
        state.containers.reconcile(Vec::new());
        if let Some(clock) = &state.replay_clock {
            clock.set(0, base);
        }
        player.for_each_rebuild(|env| {
            apply_record_event(state, env, base);
        });
        logs::recompute_visible(state);
        if let Some(err) = player.playback_error() {
            if !state.replay_error_notified {
                state.replay_error_notified = true;
                state.notify(
                    sanitize::sanitize_text(&format!("replay stopped: {err}")),
                    Severity::Crit,
                );
            }
        }
    });
    state.ui.paused = was_paused;
}

/// Applies one recorded envelope through the same reducer paths as
/// live mode (`AppEvent::HostSample`, `EngineInventory`, `EngineStats`,
/// `EngineEvents`, `Finding`). Stamps the one replay clock first:
/// tick = envelope `t_ms`, unix = recording base + `t_ms`. Engine
/// effects are returned for the runtime (a no-op in replay modes,
/// where no log manager streams).
pub(crate) fn apply_record_event(
    state: &mut AppState,
    env: &RecordEnvelope,
    base_unix_ms: u64,
) -> Changed {
    if let Some(clock) = &state.replay_clock {
        clock.set(env.t_ms, base_unix_ms.saturating_add(env.t_ms));
    }
    match &env.event {
        // Action audit lines are historical facts about a live
        // session; replaying them never executes anything.
        RecordEvent::Header(_)
        | RecordEvent::Dropped(_)
        | RecordEvent::Action(_)
        | RecordEvent::End(_) => Changed::NONE,
        RecordEvent::HostMetric(body) => {
            let sample = host_sample_from(body, env.t_ms);
            update(state, AppEvent::HostSample(Arc::new(sample)))
        }
        RecordEvent::Inventory(body) => {
            let containers: Vec<ContainerInfo> = body
                .containers
                .iter()
                .map(|c| container_info_from(c, base_unix_ms))
                .collect();
            update(
                state,
                AppEvent::EngineInventory {
                    epoch: 1,
                    containers,
                    now_unix_ms: base_unix_ms.saturating_add(env.t_ms),
                },
            )
        }
        RecordEvent::ContainerStat(body) => update(
            state,
            AppEvent::EngineStats {
                epoch: 1,
                at_ms: env.t_ms,
                updates: vec![stat_update_from(body)],
            },
        ),
        RecordEvent::Lifecycle(body) => update(
            state,
            AppEvent::EngineEvents {
                epoch: 1,
                events: vec![lifecycle_from(body, base_unix_ms.saturating_add(env.t_ms))],
            },
        ),
        RecordEvent::Finding(body) => match finding_from(body) {
            Some(finding) => update(state, AppEvent::Finding(finding)),
            None => Changed::NONE,
        },
        RecordEvent::Log(body) => {
            // Ingestion boundary: the store sanitizes + truncates.
            // Visible-line recompute is deferred to the batch end by
            // the pump/rebuild caller (one recompute per batch).
            state.logs.push_line(LogLine {
                at: base_unix_ms.saturating_add(env.t_ms),
                source_ts: None,
                container: body
                    .container
                    .as_deref()
                    .map(ContainerId::new)
                    .unwrap_or_else(|| ContainerId::new("")),
                stream: if body.stream == "stderr" {
                    LogStreamKind::Stderr
                } else {
                    LogStreamKind::Stdout
                },
                text: Arc::from(body.text.as_str()),
                truncated: false,
            });
            Changed::REDRAW
        }
    }
}

fn host_sample_from(body: &HostMetricBody, at_ms: u64) -> HostSample {
    let mem_pct = match (body.mem_used, body.mem_total) {
        (Some(used), Some(total)) if total > 0 => {
            Some((((used as f64 / total as f64) * 1000.0).round() / 10.0) as f32)
        }
        _ => None,
    };
    HostSample {
        at_ms,
        cpu_pct: body.cpu_pct,
        per_core_pct: body.per_core.clone().unwrap_or_default(),
        mem_pct,
        mem_used: body.mem_used,
        mem_total: body.mem_total,
        mem_available: None,
        mem_free: None,
        swap_pct: None,
        swap_used: body.swap_used,
        swap_total: None,
        load1: body.load1,
        uptime_s: None,
        net_rx_bps: body.net_rx_bps,
        net_tx_bps: body.net_tx_bps,
        disk_read_bps: body.disk_read_bps,
        disk_write_bps: body.disk_write_bps,
        mounts: Vec::new(),
        networks: Vec::new(),
        os: None,
        kernel: None,
        dropped_since_last: 0,
    }
}

fn container_info_from(
    c: &crate::record::schema::InventoryContainer,
    base_unix_ms: u64,
) -> ContainerInfo {
    ContainerInfo {
        id: ContainerId::new(&c.id12),
        name: Arc::from(c.name.as_str()),
        image: Arc::from(c.image.as_str()),
        state: parse_container_state(&c.state),
        health: parse_health(c.health.as_deref()),
        status: Arc::from(""),
        created_at_ms: None,
        started_at_ms: c.started_at_ms.map(|t| base_unix_ms.saturating_add(t)),
        finished_at_ms: None,
        restart_count: u32::try_from(c.restart_count).unwrap_or(u32::MAX),
        exit_code: c.exit_code,
        oom_killed: c.oom_killed,
        mem_limit: c.mem_limit,
        ports: c.ports.clone(),
        compose_project: c.compose_project.clone(),
    }
}

fn parse_container_state(s: &str) -> ContainerState {
    match s {
        "running" => ContainerState::Running,
        "restarting" => ContainerState::Restarting,
        "exited" => ContainerState::Exited,
        "paused" => ContainerState::Paused,
        "created" => ContainerState::Created,
        "dead" => ContainerState::Dead,
        "starting" => ContainerState::Starting,
        "stopping" => ContainerState::Stopping,
        "removing" => ContainerState::Removing,
        _ => ContainerState::Unknown,
    }
}

fn parse_health(s: Option<&str>) -> Health {
    match s {
        Some("healthy") => Health::Healthy,
        Some("unhealthy") => Health::Unhealthy,
        Some("starting") => Health::Starting,
        Some("none") => Health::None,
        _ => Health::Unavailable,
    }
}

fn stat_update_from(b: &ContainerStatBody) -> ContainerStatUpdate {
    ContainerStatUpdate {
        id: ContainerId::new(&b.id12),
        metrics: crate::engine::stats::ContainerMetrics {
            cpu_pct: b.cpu_pct,
            mem_used: b.mem_used,
            mem_limit: b.mem_limit,
            mem_available: None,
            mem_pct: b.mem_pct,
            mem_partial: false,
            net_rx_bps: b.net_rx_bps,
            net_tx_bps: b.net_tx_bps,
            blk_read_bps: b.blk_read_bps,
            blk_write_bps: b.blk_write_bps,
            net_rx_bytes: None,
            net_tx_bytes: None,
            blk_read_bytes: None,
            blk_write_bytes: None,
            blk_read_ops: None,
            blk_write_ops: None,
            reset: b.reset,
        },
    }
}

fn lifecycle_from(b: &LifecycleBody, at_unix_ms: u64) -> LifecycleEvent {
    let action = match b.event.as_str() {
        "start" => LifecycleAction::Started,
        "stop" => LifecycleAction::Stopped,
        "die" => LifecycleAction::Died,
        "restart" => LifecycleAction::Restarting,
        "oom" => LifecycleAction::OomKilled,
        "health_status" => match b.health.as_deref() {
            Some("healthy") => LifecycleAction::HealthHealthy,
            Some("unhealthy") => LifecycleAction::HealthUnhealthy,
            Some("starting") => LifecycleAction::HealthStarting,
            _ => LifecycleAction::Other,
        },
        _ => LifecycleAction::Other,
    };
    LifecycleEvent {
        epoch: 1,
        id: ContainerId::new(&b.id12),
        action,
        exit_code: b.exit_code,
        oom_killed: b.oom_killed.unwrap_or(false),
        at_unix_ms: Some(at_unix_ms),
    }
}

fn finding_from(b: &FindingBody) -> Option<crate::diag::Finding> {
    use crate::diag::{Evidence, Finding, Observedness, RuleId, Severity as DiagSeverity, Subject};
    let rule = match b.rule.as_str() {
        "D001" => RuleId::D001,
        "D002" => RuleId::D002,
        "D003" => RuleId::D003,
        "D004" => RuleId::D004,
        "D005" => RuleId::D005,
        "D006" => RuleId::D006,
        "D007" => RuleId::D007,
        "D008" => RuleId::D008,
        "D009" => RuleId::D009,
        "D010" => RuleId::D010,
        _ => return None,
    };
    let subject = if b.subject == "host" {
        Subject::Host
    } else if crate::record::schema::is_id12(&b.subject) {
        Subject::Container(ContainerId::new(&b.subject))
    } else {
        return None;
    };
    let severity = match b.severity.as_str() {
        "warn" => DiagSeverity::Warn,
        "crit" => DiagSeverity::Crit,
        _ => DiagSeverity::Info,
    };
    let observedness = if b.state == "suspected" {
        Observedness::Suspected
    } else {
        Observedness::Observed
    };
    let mut evidence = Evidence::new();
    for (k, v) in &b.evidence {
        evidence.push(
            &sanitize::sanitize_text(k),
            sanitize::sanitize_text(v),
        );
    }
    Some(Finding {
        rule,
        subject,
        severity,
        observedness,
        title: Arc::from(sanitize::sanitize_text(&b.title).as_str()),
        evidence,
        first_seen_ms: b.first_seen_ms,
        last_seen_ms: b.last_seen_ms,
        occurrences: b.occurrences,
    })
}
