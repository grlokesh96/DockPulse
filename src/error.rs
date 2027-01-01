use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppError(String);

impl AppError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn context(self, context: &str) -> Self {
        Self::new(format!("{context}: {self}"))
    }

    pub fn with_cleanup(self, cleanup: Result<(), Self>) -> Self {
        match cleanup {
            Ok(()) => self,
            Err(cleanup_error) => Self::new(format!(
                "{self}; terminal cleanup also failed: {cleanup_error}"
            )),
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for AppError {}

impl From<std::io::Error> for AppError {
    fn from(error: std::io::Error) -> Self {
        Self::new(error.to_string())
    }
}

/// Remediation for engine-socket permission failures (rootless Podman
/// and Docker alike). DockPulse runs unprivileged: it never suggests
/// `sudo`, never chmods anything, and never writes to the socket's
/// directory — the fix is group membership or the rootless socket path.
pub const PERMISSION_REMEDIATION: &str = "permission denied on the engine socket; \
check socket group membership, or use the rootless socket \
(unix://$XDG_RUNTIME_DIR/docker.sock or unix://$XDG_RUNTIME_DIR/podman/podman.sock); \
DockPulse runs unprivileged and never elevates privileges";

/// Automation outcome and the single exit-code mapping every command
/// shares (Phase 07 Task 1; see PRODUCT-REQUIREMENTS §6):
///
/// - `Passed` → 0 (check evaluated, policy satisfied)
/// - `Violated` → 1 (confirmed policy violation)
/// - `Invalid` → 2 (invalid usage/configuration, missing evidence, or
///   an execution failure — never a policy finding)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Violated,
    Invalid(String),
}

/// The numeric process exit status for an outcome.
pub fn exit_status(outcome: &Outcome) -> u8 {
    match outcome {
        Outcome::Passed => 0,
        Outcome::Violated => 1,
        Outcome::Invalid(_) => 2,
    }
}

/// Maps an outcome to the process exit code. This is the one mapping
/// used by the automation commands (`check`, `report`) and by `main`'s
/// usage-error paths; the interactive TUI keeps its historical
/// 0 (clean quit) / 1 (runtime error) behaviour around it.
pub fn exit_code(outcome: &Outcome) -> std::process::ExitCode {
    std::process::ExitCode::from(exit_status(outcome))
}

#[cfg(test)]
mod tests {
    use super::{Outcome, exit_status};

    #[test]
    fn passed_is_0() {
        assert_eq!(exit_status(&Outcome::Passed), 0);
    }

    #[test]
    fn violated_is_1() {
        assert_eq!(exit_status(&Outcome::Violated), 1);
    }

    #[test]
    fn invalid_is_2() {
        assert_eq!(exit_status(&Outcome::Invalid("bad usage".into())), 2);
    }

    #[test]
    fn engine_failure_is_2() {
        // Execution failures (engine unreachable, unreadable recording)
        // are Invalid — never Violated, so a broken environment can
        // never look like a policy finding.
        assert_eq!(
            exit_status(&Outcome::Invalid("engine unavailable".into())),
            2
        );
        assert_eq!(exit_status(&Outcome::Invalid("".into())), 2);
    }
}
