//! Runtime: terminal session, input thread, and the frame-throttled event loop.
//! All state changes go through `app::update::update`; this module only moves events
//! and draws frames.

pub mod event;
pub mod shutdown;
pub mod state;
pub mod update;

use std::{
    any::Any,
    io,
    panic::{self, AssertUnwindSafe},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use crossterm::event::{self as ct, Event};
use ratatui::{Terminal, backend::CrosstermBackend};
use tokio::{
    sync::mpsc,
    time::{Interval, MissedTickBehavior, interval},
};

use crate::{
    actions::{ActionGuard, ActionOutcome, ActionRequest},
    cli::{Mode, Settings},
    clock::{Clock, RealClock},
    collect::{CollectorConfig, ENGINE_QUEUE, run_engine_collector},
    engine::{
        LifecycleAction, LifecycleEvent,
        discovery::{EngineSource, connect_source},
        short_id,
    },
    error::AppError,
    logs::{LOG_QUEUE, LogStreamManager},
    metrics::{
        collector::{HOST_QUEUE, run_host_collector},
        host::SysinfoSource,
    },
    record::{
        FinaliseReason, RecordStats,
        schema::{
            ActionBody, ContainerStatBody, DroppedBody, FindingBody, HostMetricBody, InventoryBody,
            InventoryContainer, LifecycleBody, LogBody, RecordEvent,
        },
    },
    terminal::{CrosstermTerminal, TerminalGuard},
    ui,
};
use event::{AppEvent, Effect};
use shutdown::Interrupt;
use state::AppState;

/// Minimum time between frames (about 30 fps).
pub const FRAME_BUDGET: Duration = Duration::from_millis(33);
/// Maximum events applied before a draw, so a flood of input cannot starve rendering.
pub const DRAIN_LIMIT: usize = 256;
/// Clock tick period. Drives replay playback and notice expiry.
pub const TICK_INTERVAL: Duration = Duration::from_millis(100);
/// Bounded input queue. The input thread blocks when it is full (back-pressure).
pub const INPUT_QUEUE: usize = 256;
const INPUT_POLL: Duration = Duration::from_millis(100);

/// Startup-timing marks for `--print-startup-timing` (stderr only,
/// PERFORMANCE-BUDGET §3). Set once from `main`; read at first frame.
static PROCESS_START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
static TERMINAL_READY: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
static ENGINE_READY: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
static FIRST_FRAME: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
static STARTUP_TIMING_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Records process start (called first thing in `main`).
pub fn note_process_start() {
    let _ = PROCESS_START.set(std::time::Instant::now());
}

/// Enables/disables the stderr startup-timing lines.
pub fn set_startup_timing(on: bool) {
    STARTUP_TIMING_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn note_terminal_ready() {
    let _ = TERMINAL_READY.set(std::time::Instant::now());
}

fn note_engine_ready(event: &AppEvent) {
    if !matches!(event, AppEvent::EngineInventory { .. }) {
        return;
    }
    if ENGINE_READY.set(std::time::Instant::now()).is_err() {
        return;
    }
    // Usual live case: the first inventory lands *after* the
    // first-frame line already printed (collector round-trip beats
    // the first draw), so the engine-ready leg would show as `-`.
    // Emit it as a second line instead (issue #25) — still one-shot,
    // still stderr-only, only when timing output is enabled.
    if !STARTUP_TIMING_ON.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if !STARTUP_PRINTED.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if let Some(start) = PROCESS_START.get() {
        let ready_ms = ENGINE_READY.get().map_or(0, |t| t.duration_since(*start).as_millis());
        eprintln!(
            "startup_timing engine_ready_ms={ready_ms} total_ms={}",
            start.elapsed().as_millis()
        );
    }
}

static STARTUP_PRINTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called after each successful draw; the first one prints the
/// breakdown (when enabled) and consumes the one-shot marks.
fn note_first_frame() {
    let _ = FIRST_FRAME.set(std::time::Instant::now());
    if STARTUP_PRINTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if !STARTUP_TIMING_ON.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some(start) = PROCESS_START.get() else {
        return;
    };
    let ms = |mark: Option<&std::time::Instant>| -> String {
        mark.map_or_else(
            || "-".to_owned(),
            |t| t.duration_since(*start).as_millis().to_string(),
        )
    };
    eprintln!(
        "startup_timing total_ms={} terminal_ms={} engine_ready_ms={}",
        FIRST_FRAME
            .get()
            .map_or(0, |t| t.duration_since(*start).as_millis()),
        ms(TERMINAL_READY.get()),
        ms(ENGINE_READY.get())
    );
}

pub fn run(settings: Settings) -> Result<(), AppError> {
    // Panic output is held until the terminal guard has restored the screen.
    let previous_hook = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));
    let result = panic::catch_unwind(AssertUnwindSafe(|| run_inner(settings)));
    panic::set_hook(previous_hook);

    match result {
        Ok(result) => result,
        Err(payload) => Err(AppError::new(format!(
            "terminal session panicked during setup or cleanup: {}",
            panic_message(payload)
        ))),
    }
}

fn run_inner(settings: Settings) -> Result<(), AppError> {
    let interrupt = Interrupt::new()?;
    // `--output -` puts recording JSONL on stdout; the terminal (guard
    // escapes and ratatui backend) must then draw to stderr instead.
    let ui_to_stderr = settings
        .record_runtime
        .as_ref()
        .is_some_and(crate::cli::RecordRuntime::sink_is_stdout);
    let ops = if ui_to_stderr {
        CrosstermTerminal::to_stderr()
    } else {
        CrosstermTerminal::default()
    };
    let mut guard = TerminalGuard::with_options(ops, settings.alt_screen, settings.mouse)
        .map_err(|error| error.context("could not initialise terminal"))?;

    // Catch UI panics while the guard is still alive so cleanup errors are not lost.
    let result = panic::catch_unwind(AssertUnwindSafe(|| run_ui(settings, &interrupt)));
    let cleanup = guard.cleanup();

    // The screen is restored now: the recording summary can be printed.
    let (outcome, record_summary) = match result {
        Ok((outcome, summary)) => (outcome, summary),
        Err(payload) => (
            Err(AppError::new(format!(
                "terminal session panicked: {}; terminal cleanup was attempted",
                panic_message(payload)
            ))),
            None,
        ),
    };
    let mut record_error: Option<AppError> = None;
    if let Some((stats, path)) = &record_summary {
        match &stats.error {
            Some(error) => {
                eprintln!("dockpulse: recording failed: {error}");
                record_error = Some(AppError::new(format!("recording failed: {error}")));
            }
            None => {
                let where_ = path
                    .as_ref()
                    .map_or_else(|| "stdout".to_owned(), |p| p.display().to_string());
                eprintln!(
                    "dockpulse: recording saved to {where_}: {} events, {} bytes, {} dropped, reason {}",
                    stats.events,
                    stats.bytes,
                    stats.dropped_total(),
                    stats.reason.as_deref().unwrap_or("signal")
                );
            }
        }
    }

    match outcome {
        Ok(()) => match cleanup {
            Ok(()) => match record_error {
                Some(error) => Err(error),
                None => Ok(()),
            },
            Err(error) => Err(error),
        },
        Err(error) => Err(error.with_cleanup(cleanup)),
    }
}

#[allow(clippy::type_complexity)]
fn run_ui(
    settings: Settings,
    interrupt: &Interrupt,
) -> (
    Result<(), AppError>,
    Option<(RecordStats, Option<std::path::PathBuf>)>,
) {
    let mode = settings.mode;
    let docker_host = settings.docker_host.clone();
    let engine_kind = settings.engine;
    let refresh_ms = settings.refresh_ms;
    let mouse = settings.mouse;
    let record_ui_to_stderr = settings
        .record_runtime
        .as_ref()
        .is_some_and(crate::cli::RecordRuntime::sink_is_stdout);
    let live = matches!(mode, Mode::Monitor | Mode::Record);
    let mut state = AppState::new(settings);
    update::initial_replay_load(&mut state);

    let writer: Box<dyn io::Write + Send> = if record_ui_to_stderr {
        Box::new(io::stderr())
    } else {
        Box::new(io::stdout())
    };
    let backend = CrosstermBackend::new(writer);
    let mut terminal = match Terminal::new(backend)
        .map_err(AppError::from)
        .map_err(|error| error.context("could not create terminal renderer"))
    {
        Ok(t) => t,
        Err(e) => return (Err(e), None),
    };
    note_terminal_ready();

    let (tx, mut rx) = mpsc::channel(INPUT_QUEUE);
    let stop_input = Arc::new(AtomicBool::new(false));
    let _input = spawn_input_thread(tx.clone(), Arc::clone(&stop_input), mouse);
    drop(tx);

    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(AppError::from)
        .map_err(|error| error.context("could not start runtime"))
    {
        Ok(r) => r,
        Err(e) => return (Err(e), None),
    };

    let clock = Arc::new(RealClock::new());
    let (host_tx, host_rx) = mpsc::channel(HOST_QUEUE);
    let mut host_tx = Some(host_tx);
    let (engine_tx, engine_rx) = mpsc::channel(ENGINE_QUEUE);
    let mut engine_tx = Some(engine_tx);
    let cancel = Arc::new(AtomicBool::new(false));
    // Log streaming runs on its own bounded channel into the same reducer.
    // Demo mode gets a disabled manager; monitor mode connects lazily on
    // the first StartLogs effect (never contacts Docker at startup here).
    let (log_tx, log_rx) = mpsc::channel(LOG_QUEUE);
    // One selection source for collector, log manager, and the action
    // executor: they can never silently talk to different engines.
    let engine_source = EngineSource::Discover {
        kind: engine_kind,
        explicit: docker_host.clone(),
    };
    let engine_tx_for_actions = engine_tx
        .as_ref()
        .expect("engine sender present before collector spawn")
        .clone();
    let mut log_manager = if live {
        LogStreamManager::with_source(engine_source.clone())
    } else {
        LogStreamManager::disabled()
    };
    let mut record_summary: Option<(RecordStats, Option<std::path::PathBuf>)> = None;
    let result = runtime.block_on(async {
        // Monitor/record mode collects real host metrics on a background
        // task (refreshes run in the blocking pool). Demo/replay modes
        // are offline playback and must not touch the real machine, so
        // they get no collector; the channel simply never receives.
        let collector = live.then(|| {
            let cancel = Arc::clone(&cancel);
            let clock: Arc<dyn Clock> = clock.clone();
            let host_tx = host_tx.take().expect("host sender present once");
            tokio::spawn(async move {
                // Constructing the source does its own baseline refreshes;
                // keep even that off the event-loop path.
                let Some(source) = tokio::task::spawn_blocking(SysinfoSource::new).await.ok()
                else {
                    return;
                };
                run_host_collector(
                    source,
                    Duration::from_millis(refresh_ms),
                    clock,
                    host_tx,
                    cancel,
                )
                .await;
            })
        });
        if !live {
            drop(host_tx.take());
        }

        // Monitor/record mode also polls the container engine on a
        // background task. Endpoint resolution happens here; the
        // collector owns connect retries and backoff from then on.
        let engine_collector = live.then(|| {
            let cancel = Arc::clone(&cancel);
            let clock: Arc<dyn Clock> = clock.clone();
            let engine_tx = engine_tx.take().expect("engine sender present once");
            let source = engine_source.clone();
            let interval = Duration::from_millis(refresh_ms.max(250));
            tokio::spawn(async move {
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
                run_engine_collector(
                    source,
                    CollectorConfig::new(interval, host_mem_total),
                    clock,
                    engine_tx,
                    cancel,
                )
                .await;
            })
        });
        if !live {
            drop(engine_tx.take());
        }

        let loop_result = run_loop(
            &mut state,
            &mut rx,
            host_rx,
            engine_rx,
            log_rx,
            log_tx,
            &mut log_manager,
            engine_tx_for_actions,
            live.then(|| engine_source.clone()),
            clock.clone(),
            &interrupt.flag(),
            |state| {
                terminal
                    .draw(|frame| ui::render(frame, state))
                    .map(|_| note_first_frame())
                    .map_err(AppError::from)
                    .map_err(|error| error.context("could not draw terminal UI"))
            },
        )
        .await;

        // Recording finalise: flush + sync + end line, joined on the
        // blocking pool so the loop never stalls on disk. Runs for every
        // exit path that reached the loop (q, Ctrl+C, duration, size
        // limit, or a draw error).
        if let Some(recorder) = state.recorder.take() {
            let reason = state.record_finalise.unwrap_or(FinaliseReason::Signal);
            let path = state.record_path.clone();
            record_summary = Some(
                match tokio::task::spawn_blocking(move || recorder.finalise(reason)).await {
                    Ok(stats) => (stats, path),
                    Err(_) => (
                        RecordStats {
                            error: Some("recording writer thread panicked".to_owned()),
                            ..RecordStats::default()
                        },
                        path,
                    ),
                },
            );
        }

        log_manager.shutdown().await;
        cancel.store(true, Ordering::Relaxed);
        if let Some(collector) = collector {
            let _ = tokio::time::timeout(Duration::from_millis(250), collector).await;
        }
        if let Some(engine_collector) = engine_collector {
            let _ = tokio::time::timeout(Duration::from_millis(250), engine_collector).await;
        }
        loop_result
    });

    stop_input.store(true, Ordering::Relaxed);
    // Dropping the runtime here abandons any pending work; the input thread exits on its next poll.
    drop(runtime);
    (result, record_summary)
}

/// The event loop. `draw` is injected so tests can run it without a terminal.
///
/// Each iteration: interrupt check, then a biased select over input, the tick, and
/// the frame timer. Input is drained up to [`DRAIN_LIMIT`] before one draw, and draws
/// are spaced at least [`FRAME_BUDGET`] apart.
#[allow(clippy::too_many_arguments)]
pub async fn run_loop<D>(
    state: &mut AppState,
    rx: &mut mpsc::Receiver<AppEvent>,
    mut host_rx: mpsc::Receiver<AppEvent>,
    mut engine_rx: mpsc::Receiver<AppEvent>,
    mut log_rx: mpsc::Receiver<AppEvent>,
    log_tx: mpsc::Sender<AppEvent>,
    log_manager: &mut LogStreamManager,
    engine_tx: mpsc::Sender<AppEvent>,
    action_source: Option<EngineSource>,
    clock: Arc<dyn Clock>,
    interrupt: &AtomicBool,
    mut draw: D,
) -> Result<(), AppError>
where
    D: FnMut(&AppState) -> Result<(), AppError>,
{
    let mut ticks = interval(TICK_INTERVAL);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut frames: Interval = interval(FRAME_BUDGET);
    frames.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut dirty = true;
    // A closed host channel (collector finished) must not quit the session:
    // the dashboard stays up with stale/empty host values.
    let mut host_open = true;
    let mut engine_open = true;
    let mut log_open = true;
    // Reducer effects (log stream start/stop) collected from this
    // iteration's events; applied to the log manager once per iteration.
    let mut pending_effects: Vec<Effect> = Vec::new();

    loop {
        if state.quit {
            return Ok(());
        }
        tokio::select! {
            biased;
            received = rx.recv() => {
                let Some(first) = received else {
                    // Input thread is gone; keep ticking so the screen stays honest.
                    state.quit = true;
                    continue;
                };
                apply_changed(state, first, &mut dirty, &mut pending_effects);
                for _ in 1..DRAIN_LIMIT {
                    match rx.try_recv() {
                        Ok(event) => apply_changed(state, event, &mut dirty, &mut pending_effects),
                        Err(_) => break,
                    }
                }
            }
            received = log_rx.recv(), if log_open => {
                match received {
                    Some(event) => {
                        apply_changed(state, event, &mut dirty, &mut pending_effects);
                        // Drain queued batches too, capped like the other
                        // producers so a log flood cannot starve input.
                        for _ in 1..DRAIN_LIMIT {
                            match log_rx.try_recv() {
                                Ok(event) => {
                                    apply_changed(
                                        state,
                                        event,
                                        &mut dirty,
                                        &mut pending_effects,
                                    );
                                }
                                Err(mpsc::error::TryRecvError::Empty) => break,
                                Err(mpsc::error::TryRecvError::Disconnected) => {
                                    log_open = false;
                                    break;
                                }
                            }
                        }
                    }
                    None => {
                        log_open = false;
                    }
                }
            }
            received = host_rx.recv(), if host_open => {
                match received {
                    Some(event) => {
                        apply_changed(state, event, &mut dirty, &mut pending_effects);
                        // Drain queued samples too, but cap the batch so a
                        // collector burst cannot starve input or frames.
                        for _ in 1..DRAIN_LIMIT {
                            match host_rx.try_recv() {
                                Ok(event) => apply_changed(state, event, &mut dirty, &mut pending_effects),
                                Err(mpsc::error::TryRecvError::Empty) => break,
                                Err(mpsc::error::TryRecvError::Disconnected) => {
                                    host_open = false;
                                    break;
                                }
                            }
                        }
                    }
                    None => {
                        host_open = false;
                    }
                }
            }
            received = engine_rx.recv(), if engine_open => {
                match received {
                    Some(event) => {
                        note_engine_ready(&event);
                        apply_changed(state, event, &mut dirty, &mut pending_effects);
                        for _ in 1..DRAIN_LIMIT {
                            match engine_rx.try_recv() {
                                Ok(event) => {
                                    note_engine_ready(&event);
                                    apply_changed(state, event, &mut dirty, &mut pending_effects);
                                }
                                Err(mpsc::error::TryRecvError::Empty) => break,
                                Err(mpsc::error::TryRecvError::Disconnected) => {
                                    engine_open = false;
                                    break;
                                }
                            }
                        }
                    }
                    None => {
                        engine_open = false;
                    }
                }
            }
            _ = ticks.tick() => {
                if interrupt.load(Ordering::Relaxed) {
                    update::update(state, AppEvent::Shutdown);
                } else {
                    apply_changed(
                        state,
                        AppEvent::Tick(clock.now_tick()),
                        &mut dirty,
                        &mut pending_effects,
                    );
                }
            }
            _ = frames.tick(), if dirty => {
                draw(state)?;
                dirty = false;
            }
        }
        if !pending_effects.is_empty() && !state.quit {
            let effects = std::mem::take(&mut pending_effects);
            let mut log_effects: Vec<Effect> = Vec::new();
            for effect in effects {
                match effect {
                    Effect::ExecuteAction(request) => {
                        spawn_guarded_action(
                            action_source.clone(),
                            engine_tx.clone(),
                            clock.clone(),
                            request,
                        );
                    }
                    Effect::ActionAudit(outcome) => {
                        if let Some(recorder) = &state.recorder {
                            recorder.record_now(&RecordEvent::Action(action_body(&outcome)));
                        }
                    }
                    other => log_effects.push(other),
                }
            }
            if !log_effects.is_empty() {
                log_manager
                    .apply(&log_effects, &log_tx, state.log_tail, clock.clone())
                    .await;
            }
        }
    }
}

/// Routes one event through the reducer, marks the frame dirty when asked,
/// collects any effects for the log-stream manager, and — in record
/// mode only — mirrors the applied event into the recording writer.
/// The hook runs after the reducer so findings observe post-update
/// state; it never blocks (the recorder queue is drop-counted).
fn apply_changed(
    state: &mut AppState,
    event: AppEvent,
    dirty: &mut bool,
    effects: &mut Vec<Effect>,
) {
    let hook_event = if state.recorder.is_some() {
        Some(event.clone())
    } else {
        None
    };
    let changed = update::update(state, event);
    *dirty |= changed.redraw;
    effects.extend(changed.effects);
    if let Some(event) = hook_event {
        record_hook(state, &event);
    }
}

/// Spawns one guarded-action execution on a background task. The
/// task connects through the session's engine source, re-validates
/// (expiry, identity, state) against a fresh inspection, and issues
/// exactly one mutation call — see `crate::actions::execute`. The
/// outcome returns as `AppEvent::ActionResult` on the engine channel.
fn spawn_guarded_action(
    source: Option<EngineSource>,
    tx: mpsc::Sender<AppEvent>,
    clock: Arc<dyn Clock>,
    request: ActionRequest,
) {
    tokio::spawn(async move {
        let outcome = run_guarded_action(source.as_ref(), &request, clock.as_ref()).await;
        let _ = tx.send(AppEvent::ActionResult(outcome)).await;
    });
}

async fn run_guarded_action(
    source: Option<&EngineSource>,
    request: &ActionRequest,
    clock: &dyn Clock,
) -> ActionOutcome {
    let fallback_label = match source {
        Some(EngineSource::Discover { kind, explicit }) => {
            crate::engine::discovery::selection_label(*kind, explicit.as_deref())
        }
        _ => "docker (unavailable)".to_owned(),
    };
    let Some(source) = source else {
        return ActionOutcome::from_result(
            request,
            fallback_label,
            Err(crate::actions::ActionError::Engine(
                crate::engine::EngineError::Unavailable("no engine configured".into()),
            )),
            clock.now_tick(),
        );
    };
    let connected =
        tokio::time::timeout(crate::collect::REQUEST_TIMEOUT, connect_source(source)).await;
    let (engine, endpoint) = match connected {
        Ok(Ok(pair)) => pair,
        Ok(Err(error)) => {
            return ActionOutcome::from_result(
                request,
                fallback_label,
                Err(crate::actions::ActionError::Engine(error)),
                clock.now_tick(),
            );
        }
        Err(_) => {
            return ActionOutcome::from_result(
                request,
                fallback_label,
                Err(crate::actions::ActionError::Engine(
                    crate::engine::EngineError::Timeout,
                )),
                clock.now_tick(),
            );
        }
    };
    let label = match source {
        EngineSource::Discover { kind, .. } => {
            format!("{} {}", kind.as_str(), endpoint.describe())
        }
        EngineSource::Fixed(_) => format!("docker {}", endpoint.describe()),
    };
    let result = match ActionGuard::confirm(request.clone(), clock.now_tick()) {
        Ok(guard) => crate::actions::execute(engine.as_ref(), &guard, clock.now_tick()).await,
        Err(error) => Err(error),
    };
    ActionOutcome::from_result(request, label, result, clock.now_tick())
}

/// Maps a terminal action outcome onto its recording audit body.
fn action_body(outcome: &ActionOutcome) -> ActionBody {
    ActionBody {
        action: outcome.kind.label().to_owned(),
        id12: short_id(&outcome.id),
        state_before: outcome.state_before.label().to_owned(),
        endpoint: outcome.endpoint.clone(),
        result: outcome.result.label().to_owned(),
        reason: outcome.reason.clone(),
    }
}

/// Producer tap for `Mode::Record`: translates applied live events into
/// schema events. Sensitive data is excluded by construction — only the
/// allow-listed fields of each schema kind are read (no env, argv,
/// digests, process lists, or log text unless `--include-logs`).
///
/// `pub` (not `pub(crate)`) so integration tests can drive the exact
/// production tap without a TTY runtime.
pub fn record_hook(state: &mut AppState, event: &AppEvent) {
    let start_tick = *state.record_hook.start_tick.get_or_insert(state.now);
    let now_rel = state.now.saturating_sub(start_tick);
    let rec_start_unix = state
        .recorder
        .as_ref()
        .map_or(0, crate::record::Recorder::start_unix_ms);

    let mut bodies: Vec<RecordEvent> = Vec::new();
    match event {
        AppEvent::HostSample(sample) => {
            let hook = &mut state.record_hook;
            let stats_every = state
                .recorder
                .as_ref()
                .map_or(1_000, crate::record::Recorder::stats_every_ms);
            if hook.last_host_sent.elapsed().as_millis() as u64 >= stats_every.max(1) {
                hook.last_host_sent = std::time::Instant::now();
                bodies.push(RecordEvent::HostMetric(HostMetricBody {
                    cpu_pct: sample.cpu_pct,
                    mem_used: sample.mem_used,
                    mem_total: sample.mem_total,
                    swap_used: sample.swap_used,
                    net_rx_bps: sample.net_rx_bps,
                    net_tx_bps: sample.net_tx_bps,
                    disk_read_bps: sample.disk_read_bps,
                    disk_write_bps: sample.disk_write_bps,
                    load1: sample.load1,
                    per_core: (!sample.per_core_pct.is_empty())
                        .then(|| sample.per_core_pct.clone()),
                }));
            }
        }
        AppEvent::EngineInventory { containers, .. } => {
            let sig: Vec<String> = containers
                .iter()
                .map(|c| {
                    format!(
                        "{}:{}:{}:{}:{}:{:?}:{:?}",
                        short_id(&c.id),
                        c.state.label(),
                        c.health.label(),
                        c.restart_count,
                        c.started_at_ms.unwrap_or(0),
                        c.mem_limit,
                        c.exit_code
                    )
                })
                .collect();
            let due = {
                let hook = &state.record_hook;
                sig != hook.last_inventory_sig
                    || hook.last_inventory_at.elapsed().as_millis() as u64
                        >= crate::record::limits::INVENTORY_INTERVAL_MS
            };
            if due {
                let mut containers_out: Vec<InventoryContainer> =
                    Vec::with_capacity(containers.len());
                for c in containers {
                    containers_out.push(InventoryContainer {
                        id12: short_id(&c.id),
                        name: c.name.to_string(),
                        image: c.image.to_string(),
                        state: c.state.label().to_owned(),
                        health: Some(c.health.label().to_owned()),
                        compose_project: c.compose_project.clone(),
                        ports: c.ports.iter().take(8).cloned().collect(),
                        started_at_ms: c.started_at_ms.map(|u| u.saturating_sub(rec_start_unix)),
                        mem_limit: c.mem_limit,
                        restart_count: u64::from(c.restart_count),
                        exit_code: c.exit_code,
                        oom_killed: c.oom_killed,
                    });
                }
                bodies.push(RecordEvent::Inventory(InventoryBody {
                    containers: containers_out,
                }));
                let hook = &mut state.record_hook;
                hook.last_inventory_sig = sig;
                hook.last_inventory_at = std::time::Instant::now();
            }
        }
        AppEvent::EngineStats { updates, .. } => {
            for update_item in updates {
                let restart_count = state
                    .containers
                    .get(&update_item.id)
                    .map_or(0, |row| row.restarts as u64);
                let m = &update_item.metrics;
                bodies.push(RecordEvent::ContainerStat(ContainerStatBody {
                    id12: short_id(&update_item.id),
                    cpu_pct: m.cpu_pct,
                    mem_used: m.mem_used,
                    mem_limit: m.mem_limit,
                    mem_pct: m.mem_pct,
                    net_rx_bps: m.net_rx_bps,
                    net_tx_bps: m.net_tx_bps,
                    blk_read_bps: m.blk_read_bps,
                    blk_write_bps: m.blk_write_bps,
                    restart_count,
                    reset: m.reset,
                }));
            }
        }
        AppEvent::EngineEvents { events, .. } => {
            for ev in events {
                if let Some(body) = lifecycle_body(ev, rec_start_unix, now_rel) {
                    bodies.push(RecordEvent::Lifecycle(body));
                }
            }
        }
        AppEvent::LogBatch(batch) => {
            let include = state
                .recorder
                .as_ref()
                .is_some_and(crate::record::Recorder::include_logs);
            if include {
                for line in &batch.lines {
                    bodies.push(RecordEvent::Log(LogBody {
                        container: Some(short_id(&line.container)),
                        stream: match line.stream {
                            crate::engine::LogStreamKind::Stdout => "stdout".to_owned(),
                            crate::engine::LogStreamKind::Stderr => "stderr".to_owned(),
                        },
                        text: line.text.to_string(),
                    }));
                }
            }
        }
        _ => {}
    }

    // Findings: emit whenever an open finding's signature changes.
    // (Mount subjects have no schema representation — host|id12 only —
    // so D009 findings are derived again on replay from host samples
    // whenever mounts are present in the recording's host metrics.)
    {
        let open = state.diag.open_findings();
        let mut fresh: Vec<RecordEvent> = Vec::new();
        for f in &open {
            use crate::diag::Subject;
            let subject = match &f.subject {
                Subject::Host => "host".to_owned(),
                Subject::Container(id) => short_id(id),
                Subject::Mount(_) => continue,
            };
            let first_rel = f.first_seen_ms.saturating_sub(start_tick);
            let sig = format!(
                "{}|{}|{}|{}",
                f.severity.label(),
                f.observedness.label(),
                f.last_seen_ms.saturating_sub(start_tick),
                f.occurrences
            );
            let key = (f.rule.code().to_owned(), subject.clone(), first_rel);
            let hook = &mut state.record_hook;
            if hook.finding_sigs.get(&key).is_some_and(|cur| *cur == sig) {
                continue;
            }
            if hook.finding_sigs.len() > 4_096 {
                hook.finding_sigs.clear();
            }
            hook.finding_sigs.insert(key, sig);
            fresh.push(RecordEvent::Finding(FindingBody {
                rule: f.rule.code().to_owned(),
                subject,
                severity: f.severity.label().to_owned(),
                state: f.observedness.label().to_owned(),
                title: crate::sanitize::sanitize_text(&f.title),
                evidence: f
                    .evidence
                    .pairs()
                    .iter()
                    .map(|(k, v)| {
                        (
                            crate::sanitize::sanitize_text(k),
                            crate::sanitize::sanitize_text(v),
                        )
                    })
                    .collect(),
                first_seen_ms: first_rel,
                last_seen_ms: f.last_seen_ms.saturating_sub(start_tick),
                occurrences: f.occurrences,
            }));
        }
        bodies.extend(fresh);
    }

    // Dropped counters, at most every 30 s, only when non-zero.
    {
        let report_due = state.record_hook.last_report_at.elapsed().as_millis() as u64
            >= crate::record::limits::DROPPED_REPORT_MS;
        if report_due {
            let app_dropped = state.host_counters.dropped_samples;
            let log_dropped = state.logs.dropped();
            let rec_dropped = state
                .recorder
                .as_ref()
                .map_or(0, |r| r.snapshot().dropped_record_events);
            let hook = &mut state.record_hook;
            let window_ms = crate::record::limits::DROPPED_REPORT_MS;
            let mut any = false;
            if app_dropped > hook.reported_app_dropped {
                bodies.push(RecordEvent::Dropped(DroppedBody {
                    channel: "app_event".to_owned(),
                    count: app_dropped - hook.reported_app_dropped,
                    window_ms,
                }));
                any = true;
            }
            if log_dropped > hook.reported_log_dropped {
                bodies.push(RecordEvent::Dropped(DroppedBody {
                    channel: "log_batch".to_owned(),
                    count: log_dropped - hook.reported_log_dropped,
                    window_ms,
                }));
                any = true;
            }
            if rec_dropped > hook.reported_record_dropped {
                bodies.push(RecordEvent::Dropped(DroppedBody {
                    channel: "record_event".to_owned(),
                    count: rec_dropped - hook.reported_record_dropped,
                    window_ms,
                }));
                any = true;
            }
            if any {
                hook.reported_app_dropped = app_dropped;
                hook.reported_log_dropped = log_dropped;
                hook.reported_record_dropped = rec_dropped;
                hook.last_report_at = std::time::Instant::now();
            }
        }
    }

    if let Some(recorder) = &state.recorder {
        for body in &bodies {
            recorder.record_now(body);
        }
    }
}

fn lifecycle_body(ev: &LifecycleEvent, rec_start_unix: u64, now_rel: u64) -> Option<LifecycleBody> {
    let (event, health) = match ev.action {
        LifecycleAction::Started => ("start", None),
        LifecycleAction::Stopped => ("stop", None),
        LifecycleAction::Died => ("die", None),
        LifecycleAction::Restarting => ("restart", None),
        LifecycleAction::OomKilled => ("oom", None),
        LifecycleAction::HealthHealthy => ("health_status", Some("healthy")),
        LifecycleAction::HealthUnhealthy => ("health_status", Some("unhealthy")),
        LifecycleAction::HealthStarting => ("health_status", Some("starting")),
        LifecycleAction::Created
        | LifecycleAction::Paused
        | LifecycleAction::Unpaused
        | LifecycleAction::Killed
        | LifecycleAction::Destroyed
        | LifecycleAction::Other => return None,
    };
    Some(LifecycleBody {
        id12: short_id(&ev.id),
        event: event.to_owned(),
        exit_code: ev.exit_code,
        oom_killed: Some(ev.oom_killed),
        health: health.map(ToOwned::to_owned),
        at_ms: ev
            .at_unix_ms
            .map(|u| u.saturating_sub(rec_start_unix))
            .unwrap_or(now_rel),
    })
}

fn spawn_input_thread(
    tx: mpsc::Sender<AppEvent>,
    stop: Arc<AtomicBool>,
    mouse: bool,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match ct::poll(INPUT_POLL) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => return,
            }
            let event = match ct::read() {
                Ok(event) => event,
                Err(_) => return,
            };
            let mapped = match event {
                Event::Key(key) => AppEvent::Input(key),
                Event::Resize(width, height) => AppEvent::Resize(width, height),
                Event::Mouse(mouse_event) if mouse => AppEvent::Mouse(mouse_event),
                _ => continue,
            };
            if tx.blocking_send(mapped).is_err() {
                return;
            }
        }
    })
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

#[cfg(test)]
mod tests;
