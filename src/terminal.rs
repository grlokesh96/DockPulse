use std::io;

use crossterm::{
    cursor::{Hide, Show},
    event::{DisableMouseCapture, EnableMouseCapture},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};

use crate::error::AppError;

pub trait TerminalOps {
    fn enable_raw_mode(&mut self) -> Result<(), AppError>;
    fn disable_raw_mode(&mut self) -> Result<(), AppError>;
    fn enter_alternate_screen(&mut self) -> Result<(), AppError>;
    fn leave_alternate_screen(&mut self) -> Result<(), AppError>;
    fn hide_cursor(&mut self) -> Result<(), AppError>;
    fn show_cursor(&mut self) -> Result<(), AppError>;
    fn enable_mouse_capture(&mut self) -> Result<(), AppError>;
    fn disable_mouse_capture(&mut self) -> Result<(), AppError>;
}

/// Crossterm-backed terminal ops. Escape sequences go to stdout,
/// except in `to_stderr` mode where stdout carries payload data
/// (recording `--output -`) and the UI must not pollute it.
#[derive(Debug, Default)]
pub struct CrosstermTerminal {
    to_stderr: bool,
}

impl CrosstermTerminal {
    /// Escape sequences to stderr (stdout is payload).
    pub const fn to_stderr() -> Self {
        Self { to_stderr: true }
    }

    fn out(&self) -> Box<dyn io::Write> {
        if self.to_stderr {
            Box::new(io::stderr())
        } else {
            Box::new(io::stdout())
        }
    }
}

impl TerminalOps for CrosstermTerminal {
    fn enable_raw_mode(&mut self) -> Result<(), AppError> {
        enable_raw_mode().map_err(AppError::from)
    }

    fn disable_raw_mode(&mut self) -> Result<(), AppError> {
        disable_raw_mode().map_err(AppError::from)
    }

    fn enter_alternate_screen(&mut self) -> Result<(), AppError> {
        let mut out = self.out();
        execute!(out, EnterAlternateScreen).map_err(AppError::from)
    }

    fn leave_alternate_screen(&mut self) -> Result<(), AppError> {
        let mut out = self.out();
        execute!(out, LeaveAlternateScreen).map_err(AppError::from)
    }

    fn hide_cursor(&mut self) -> Result<(), AppError> {
        let mut out = self.out();
        execute!(out, Hide).map_err(AppError::from)
    }

    fn show_cursor(&mut self) -> Result<(), AppError> {
        let mut out = self.out();
        execute!(out, Show).map_err(AppError::from)
    }

    fn enable_mouse_capture(&mut self) -> Result<(), AppError> {
        let mut out = self.out();
        execute!(out, EnableMouseCapture).map_err(AppError::from)
    }

    fn disable_mouse_capture(&mut self) -> Result<(), AppError> {
        let mut out = self.out();
        execute!(out, DisableMouseCapture).map_err(AppError::from)
    }
}

#[derive(Debug)]
pub struct TerminalGuard<T: TerminalOps> {
    ops: T,
    // Attempted steps are tracked because an operation can fail after changing state.
    raw_mode: bool,
    alternate_screen: bool,
    cursor_hidden: bool,
    mouse_capture: bool,
    cleaned_up: bool,
    use_alternate_screen: bool,
    use_mouse: bool,
}

impl<T: TerminalOps> TerminalGuard<T> {
    pub fn new(ops: T) -> Result<Self, AppError> {
        Self::with_options(ops, true, false)
    }

    /// `alternate_screen = false` skips only the screen switch (`--no-alt-screen`);
    /// raw mode and cursor restoration still run. `mouse = true` enables
    /// terminal mouse capture (`--mouse`, opt-in; cleaned up symmetrically).
    pub fn with_options(ops: T, alternate_screen: bool, mouse: bool) -> Result<Self, AppError> {
        let mut guard = Self {
            ops,
            raw_mode: false,
            alternate_screen: false,
            cursor_hidden: false,
            mouse_capture: false,
            cleaned_up: false,
            use_alternate_screen: alternate_screen,
            use_mouse: mouse,
        };

        if let Err(error) = guard.initialize() {
            return Err(error.with_cleanup(guard.cleanup()));
        }

        Ok(guard)
    }

    fn initialize(&mut self) -> Result<(), AppError> {
        self.raw_mode = true;
        self.ops
            .enable_raw_mode()
            .map_err(|error| error.context("could not enable raw mode"))?;

        if self.use_alternate_screen {
            self.alternate_screen = true;
            self.ops
                .enter_alternate_screen()
                .map_err(|error| error.context("could not enter alternate screen"))?;
        }

        if self.use_mouse {
            self.mouse_capture = true;
            self.ops
                .enable_mouse_capture()
                .map_err(|error| error.context("could not enable mouse capture"))?;
        }

        self.cursor_hidden = true;
        self.ops
            .hide_cursor()
            .map_err(|error| error.context("could not hide cursor"))?;

        Ok(())
    }

    pub fn cleanup(&mut self) -> Result<(), AppError> {
        if self.cleaned_up {
            return Ok(());
        }
        self.cleaned_up = true;

        let mut errors = Vec::new();

        // Restore in reverse order, attempting every step even after a failure.
        if self.cursor_hidden {
            if let Err(error) = self.ops.show_cursor() {
                errors.push(error.context("could not restore cursor").to_string());
            }
        }
        if self.mouse_capture {
            if let Err(error) = self.ops.disable_mouse_capture() {
                errors.push(error.context("could not disable mouse capture").to_string());
            }
        }
        if self.alternate_screen {
            if let Err(error) = self.ops.leave_alternate_screen() {
                errors.push(
                    error
                        .context("could not leave alternate screen")
                        .to_string(),
                );
            }
        }
        if self.raw_mode {
            if let Err(error) = self.ops.disable_raw_mode() {
                errors.push(error.context("could not disable raw mode").to_string());
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(AppError::new(errors.join("; ")))
        }
    }
}

impl<T: TerminalOps> Drop for TerminalGuard<T> {
    fn drop(&mut self) {
        if !self.cleaned_up {
            let _cleanup_result = self.cleanup();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    use super::*;

    #[derive(Debug)]
    struct FakeTerminal {
        events: Rc<RefCell<Vec<&'static str>>>,
        fail_on: Option<&'static str>,
    }

    impl FakeTerminal {
        fn record(&mut self, event: &'static str) {
            self.events.borrow_mut().push(event);
        }

        fn result(&self, event: &'static str) -> Result<(), AppError> {
            if self.fail_on == Some(event) {
                Err(AppError::new(format!("injected {event} failure")))
            } else {
                Ok(())
            }
        }
    }

    impl TerminalOps for FakeTerminal {
        fn enable_raw_mode(&mut self) -> Result<(), AppError> {
            self.record("enable_raw_mode");
            self.result("enable_raw_mode")
        }

        fn disable_raw_mode(&mut self) -> Result<(), AppError> {
            self.record("disable_raw_mode");
            self.result("disable_raw_mode")
        }

        fn enter_alternate_screen(&mut self) -> Result<(), AppError> {
            self.record("enter_alternate_screen");
            self.result("enter_alternate_screen")
        }

        fn leave_alternate_screen(&mut self) -> Result<(), AppError> {
            self.record("leave_alternate_screen");
            self.result("leave_alternate_screen")
        }

        fn hide_cursor(&mut self) -> Result<(), AppError> {
            self.record("hide_cursor");
            self.result("hide_cursor")
        }

        fn show_cursor(&mut self) -> Result<(), AppError> {
            self.record("show_cursor");
            self.result("show_cursor")
        }

        fn enable_mouse_capture(&mut self) -> Result<(), AppError> {
            self.record("enable_mouse_capture");
            self.result("enable_mouse_capture")
        }

        fn disable_mouse_capture(&mut self) -> Result<(), AppError> {
            self.record("disable_mouse_capture");
            self.result("disable_mouse_capture")
        }
    }

    fn fake(fail_on: Option<&'static str>) -> (FakeTerminal, Rc<RefCell<Vec<&'static str>>>) {
        let events = Rc::new(RefCell::new(Vec::new()));
        let terminal = FakeTerminal {
            events: Rc::clone(&events),
            fail_on,
        };
        (terminal, events)
    }

    fn assert_events(events: &Rc<RefCell<Vec<&'static str>>>, expected: &[&str]) {
        assert_eq!(events.borrow().as_slice(), expected);
    }

    #[test]
    fn cleanup_order_is_reverse_of_setup() {
        let (terminal, events) = fake(None);
        let mut guard = TerminalGuard::new(terminal).expect("setup should succeed");

        guard.cleanup().expect("cleanup should succeed");

        assert_events(
            &events,
            &[
                "enable_raw_mode",
                "enter_alternate_screen",
                "hide_cursor",
                "show_cursor",
                "leave_alternate_screen",
                "disable_raw_mode",
            ],
        );
    }

    #[test]
    fn partial_initialization_failure_still_cleans_up() {
        let (terminal, events) = fake(Some("enter_alternate_screen"));

        let error = TerminalGuard::new(terminal).expect_err("setup should fail");

        assert!(
            error
                .to_string()
                .contains("injected enter_alternate_screen failure")
        );
        assert_events(
            &events,
            &[
                "enable_raw_mode",
                "enter_alternate_screen",
                "leave_alternate_screen",
                "disable_raw_mode",
            ],
        );
    }

    #[test]
    fn failed_cursor_setup_restores_all_attempted_state() {
        let (terminal, events) = fake(Some("hide_cursor"));

        let error = TerminalGuard::new(terminal).expect_err("setup should fail");

        assert!(error.to_string().contains("injected hide_cursor failure"));
        assert_events(
            &events,
            &[
                "enable_raw_mode",
                "enter_alternate_screen",
                "hide_cursor",
                "show_cursor",
                "leave_alternate_screen",
                "disable_raw_mode",
            ],
        );
    }

    #[test]
    fn cleanup_attempts_remaining_steps_after_an_error() {
        let (terminal, events) = fake(Some("show_cursor"));
        let mut guard = TerminalGuard::new(terminal).expect("setup should succeed");

        let error = guard.cleanup().expect_err("cleanup should fail");

        assert!(error.to_string().contains("injected show_cursor failure"));
        assert_events(
            &events,
            &[
                "enable_raw_mode",
                "enter_alternate_screen",
                "hide_cursor",
                "show_cursor",
                "leave_alternate_screen",
                "disable_raw_mode",
            ],
        );
    }

    #[test]
    fn no_alternate_screen_skips_screen_switch_but_keeps_raw_mode() {
        let (terminal, events) = fake(None);
        let mut guard =
            TerminalGuard::with_options(terminal, false, false).expect("setup should succeed");

        guard.cleanup().expect("cleanup should succeed");

        assert_events(
            &events,
            &[
                "enable_raw_mode",
                "hide_cursor",
                "show_cursor",
                "disable_raw_mode",
            ],
        );
    }

    #[test]
    fn drop_restores_terminal_during_unwind() {
        let (terminal, events) = fake(None);

        let result = catch_unwind(AssertUnwindSafe(|| {
            let _guard = TerminalGuard::new(terminal).expect("setup should succeed");
            panic!("injected UI panic");
        }));

        assert!(result.is_err());
        assert_events(
            &events,
            &[
                "enable_raw_mode",
                "enter_alternate_screen",
                "hide_cursor",
                "show_cursor",
                "leave_alternate_screen",
                "disable_raw_mode",
            ],
        );
    }
}
