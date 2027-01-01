//! Interrupt (SIGINT) registration and the shutdown deadline.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use crate::error::AppError;

/// How long shutdown may wait for the input reader before the runtime is dropped.
pub const SHUTDOWN_DEADLINE: Duration = Duration::from_millis(250);

/// Process-lifetime SIGINT flag. The registration must outlive the session:
/// signal-hook does not restore the previous OS handler on drop.
pub struct Interrupt {
    requested: Arc<AtomicBool>,
    #[cfg(unix)]
    _registration: signal_hook::SigId,
}

#[cfg(unix)]
impl Interrupt {
    pub fn new() -> Result<Self, AppError> {
        use signal_hook::{consts::SIGINT, flag};

        let requested = Arc::new(AtomicBool::new(false));
        let registration = flag::register(SIGINT, Arc::clone(&requested))
            .map_err(AppError::from)
            .map_err(|error| error.context("could not register SIGINT handler"))?;
        Ok(Self {
            requested,
            _registration: registration,
        })
    }
}

#[cfg(not(unix))]
impl Interrupt {
    pub fn new() -> Result<Self, AppError> {
        Ok(Self {
            requested: Arc::new(AtomicBool::new(false)),
        })
    }
}

impl Interrupt {
    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.requested)
    }

    pub fn requested(&self) -> bool {
        self.requested.load(Ordering::Relaxed)
    }
}
