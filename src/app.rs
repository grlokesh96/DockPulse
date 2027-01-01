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
    cli::{Mode, Settings},
    clock::{Clock, RealClock},
    collect::{ENGINE_QUEUE, run_engine_collector, CollectorConfig},
    engine::endpoint,
    error::AppError,
    logs::{LOG_QUEUE, LogStreamManager},
    metrics::{
        collector::{HOST_QUEUE, run_host_collector},
        host::SysinfoSource,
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
    let mut guard =
        TerminalGuard::with_options(CrosstermTerminal, settings.alt_screen, settings.mouse)
        .map_err(|error| error.context("could not initialise terminal"))?;

    // Catch UI panics while the guard is still alive so cleanup errors are not lost.
    let result = panic::catch_unwind(AssertUnwindSafe(|| run_ui(settings, &interrupt)));
    let cleanup = guard.cleanup();

    match result {
        Ok(result) => match result {
            Ok(()) => cleanup,
            Err(error) => Err(error.with_cleanup(cleanup)),
        },
        Err(payload) => Err(AppError::new(format!(
            "terminal session panicked: {}; terminal cleanup was attempted",
            panic_message(payload)
        ))
        .with_cleanup(cleanup)),
    }
}

fn run_ui(settings: Settings, interrupt: &Interrupt) -> Result<(), AppError> {
    let mode = settings.mode;
    let docker_host = settings.docker_host.clone();
    let refresh_ms = settings.refresh_ms;
    let mouse = settings.mouse;
    let mut state = AppState::new(settings);
    update::rebuild_from_replay_if_demo(&mut state);

    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)
        .map_err(AppError::from)
        .map_err(|error| error.context("could not create terminal renderer"))?;

    let (tx, mut rx) = mpsc::channel(INPUT_QUEUE);
    let stop_input = Arc::new(AtomicBool::new(false));
    let _input = spawn_input_thread(tx.clone(), Arc::clone(&stop_input), mouse);
    drop(tx);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(AppError::from)
        .map_err(|error| error.context("could not start runtime"))?;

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
    let mut log_manager = if mode == Mode::Monitor {
        LogStreamManager::with_endpoint(endpoint::resolve(docker_host.as_deref()))
    } else {
        LogStreamManager::disabled()
    };
    let result = runtime.block_on(async {
        // Monitor mode collects real host metrics on a background task
        // (refreshes run in the blocking pool). Demo mode is scripted
        // replay and must not touch the real machine, so it gets no
        // collector; its channel simply never receives.
        let collector = (mode == Mode::Monitor).then(|| {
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
        if mode != Mode::Monitor {
            drop(host_tx.take());
        }

        // Monitor mode also polls the container engine on a background task.
        // Endpoint resolution happens here; the collector owns connect
        // retries and backoff from then on.
        let engine_collector = (mode == Mode::Monitor).then(|| {
            let cancel = Arc::clone(&cancel);
            let clock: Arc<dyn Clock> = clock.clone();
            let engine_tx = engine_tx.take().expect("engine sender present once");
            let resolved = endpoint::resolve(docker_host.as_deref());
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
                    resolved,
                    CollectorConfig::new(interval, host_mem_total),
                    clock,
                    engine_tx,
                    cancel,
                )
                .await;
            })
        });
        if mode != Mode::Monitor {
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
            clock.clone(),
            &interrupt.flag(),
            |state| {
                terminal
                    .draw(|frame| ui::render(frame, state))
                    .map(|_| ())
                    .map_err(AppError::from)
                    .map_err(|error| error.context("could not draw terminal UI"))
            },
        )
        .await;

        log_manager.shutdown().await;
        cancel.store(true, Ordering::Relaxed);
        if let Some(collector) = collector {
            let _ = tokio::time::timeout(Duration::from_millis(250), collector).await;
        }
        if let Some(engine_collector) = engine_collector {
            let _ =
                tokio::time::timeout(Duration::from_millis(250), engine_collector).await;
        }
        loop_result
    });

    stop_input.store(true, Ordering::Relaxed);
    // Dropping the runtime here abandons any pending work; the input thread exits on its next poll.
    drop(runtime);
    result
}

/// The event loop. `draw` is injected so tests can run it without a terminal.
///
/// Each iteration: interrupt check, then a biased select over input, the tick, and
/// the frame timer. Input is drained up to [`DRAIN_LIMIT`] before one draw, and draws
/// are spaced at least [`FRAME_BUDGET`] apart.
pub async fn run_loop<D>(
    state: &mut AppState,
    rx: &mut mpsc::Receiver<AppEvent>,
    mut host_rx: mpsc::Receiver<AppEvent>,
    mut engine_rx: mpsc::Receiver<AppEvent>,
    mut log_rx: mpsc::Receiver<AppEvent>,
    log_tx: mpsc::Sender<AppEvent>,
    log_manager: &mut LogStreamManager,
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
                        apply_changed(state, event, &mut dirty, &mut pending_effects);
                        for _ in 1..DRAIN_LIMIT {
                            match engine_rx.try_recv() {
                                Ok(event) => apply_changed(state, event, &mut dirty, &mut pending_effects),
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
            log_manager
                .apply(&effects, &log_tx, state.log_tail, clock.clone())
                .await;
        }
    }
}

/// Routes one event through the reducer, marks the frame dirty when asked,
/// and collects any effects for the log-stream manager.
fn apply_changed(
    state: &mut AppState,
    event: AppEvent,
    dirty: &mut bool,
    effects: &mut Vec<Effect>,
) {
    let changed = update::update(state, event);
    *dirty |= changed.redraw;
    effects.extend(changed.effects);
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
