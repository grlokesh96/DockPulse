use std::{
    any::Any,
    io,
    panic::{self, AssertUnwindSafe},
    time::Duration,
};

#[cfg(unix)]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[cfg(unix)]
use signal_hook::{consts::SIGINT, flag};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    widgets::{Block, Borders, Paragraph},
};

use crate::{
    cli::Mode,
    error::AppError,
    terminal::{CrosstermTerminal, TerminalGuard},
};

const INPUT_POLL_INTERVAL: Duration = Duration::from_millis(100);

struct Interrupt {
    #[cfg(unix)]
    requested: Arc<AtomicBool>,
    // Keep the registration for the process lifetime. signal-hook does not
    // restore the previous OS handler when an action is unregistered.
    #[cfg(unix)]
    _registration: signal_hook::SigId,
}

#[cfg(unix)]
impl Interrupt {
    fn new() -> Result<Self, AppError> {
        let requested = Arc::new(AtomicBool::new(false));
        let registration = flag::register(SIGINT, Arc::clone(&requested))
            .map_err(AppError::from)
            .map_err(|error| error.context("could not register SIGINT handler"))?;

        Ok(Self {
            requested,
            _registration: registration,
        })
    }

    fn requested(&self) -> bool {
        self.requested.load(Ordering::Relaxed)
    }
}

#[cfg(not(unix))]
impl Interrupt {
    fn new() -> Result<Self, AppError> {
        Ok(Self {})
    }

    fn requested(&self) -> bool {
        false
    }
}

pub fn run(mode: Mode) -> Result<(), AppError> {
    // Panic output is held until the terminal guard has restored the screen.
    let previous_hook = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));
    let result = panic::catch_unwind(AssertUnwindSafe(|| run_inner(mode)));
    panic::set_hook(previous_hook);

    match result {
        Ok(result) => result,
        Err(payload) => Err(AppError::new(format!(
            "terminal session panicked during setup or cleanup: {}",
            panic_message(payload)
        ))),
    }
}

fn run_inner(mode: Mode) -> Result<(), AppError> {
    let interrupt = Interrupt::new()?;
    let mut guard = TerminalGuard::new(CrosstermTerminal)
        .map_err(|error| error.context("could not initialise terminal"))?;

    // Catch UI panics while the guard is still alive so cleanup errors are not lost.
    let result = panic::catch_unwind(AssertUnwindSafe(|| run_ui(mode, &interrupt)));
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

fn run_ui(mode: Mode, interrupt: &Interrupt) -> Result<(), AppError> {
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)
        .map_err(AppError::from)
        .map_err(|error| error.context("could not create terminal renderer"))?;
    let mut needs_draw = true;

    loop {
        if interrupt.requested() {
            return Ok(());
        }

        if needs_draw {
            terminal
                .draw(|frame| render(frame, mode))
                .map_err(AppError::from)
                .map_err(|error| error.context("could not draw terminal UI"))?;
            needs_draw = false;
        }

        if let Some(event) = poll_events(interrupt)? {
            match event {
                Event::Key(key) => {
                    if should_quit(key) {
                        return Ok(());
                    }
                }
                Event::Resize(_, _) => needs_draw = true,
                _ => {}
            }
        }
    }
}

fn poll_events(interrupt: &Interrupt) -> Result<Option<Event>, AppError> {
    let ready = match event::poll(INPUT_POLL_INTERVAL) {
        Ok(ready) => ready,
        Err(_) if interrupt.requested() => return Ok(None),
        Err(error) => {
            return Err(AppError::from(error).context("could not poll terminal input"));
        }
    };

    if !ready {
        return Ok(None);
    }

    match event::read() {
        Ok(event) => Ok(Some(event)),
        Err(_) if interrupt.requested() => Ok(None),
        Err(error) => Err(AppError::from(error).context("could not read terminal input")),
    }
}

fn screen_text(mode: Mode) -> String {
    let label = mode.label();
    let description = match mode {
        Mode::Monitor => "Local workload collection is not connected in Phase 00.",
        Mode::Demo => "Offline demo only; no workloads were inspected.",
    };
    format!("Active mode: {label}\n{description}\n\nPress q, Esc, or Ctrl+C to quit.")
}

fn render(frame: &mut Frame<'_>, mode: Mode) {
    let label = mode.label();
    let widget = Paragraph::new(screen_text(mode)).block(
        Block::default()
            .title(format!("DockPulse - {label} mode"))
            .borders(Borders::ALL),
    );

    frame.render_widget(widget, frame.area());
}

fn should_quit(key: KeyEvent) -> bool {
    if key.kind == KeyEventKind::Release {
        return false;
    }

    match key.code {
        KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => true,
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => true,
        _ => false,
    }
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
mod tests {
    use super::*;

    #[test]
    fn quit_keys_are_recognised() {
        assert!(should_quit(KeyEvent::new(
            KeyCode::Char('q'),
            KeyModifiers::NONE
        )));
        assert!(should_quit(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(should_quit(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        )));
    }

    #[test]
    fn release_and_plain_c_do_not_quit() {
        assert!(!should_quit(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::NONE
        )));
        assert!(!should_quit(KeyEvent::new_with_kind(
            KeyCode::Char('q'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        )));
    }

    #[test]
    fn screen_identifies_the_active_mode() {
        let monitor = screen_text(Mode::Monitor);
        let demo = screen_text(Mode::Demo);

        assert!(monitor.contains("Active mode: monitor"));
        assert!(demo.contains("Active mode: demo"));
        assert!(demo.contains("Offline demo"));
    }
}
