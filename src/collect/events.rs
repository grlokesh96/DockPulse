//! Lifecycle-event polling for the engine collector. The collector polls a
//! bounded `(since, until]` window each cycle instead of holding a permanent
//! `/events` stream: a dropped poll loses nothing (the next inventory is
//! ground truth) and there is no stream to babysit across reconnects.

use std::time::Duration;

use crate::{
    clock::UnixMs,
    engine::{Engine, EngineError, LifecycleEvent},
};

/// One poll's result. `fatal` is a connection-class failure: the caller feeds
/// it to the health machine and aborts the cycle.
pub struct EventsOutcome {
    pub events: Vec<LifecycleEvent>,
    pub fatal: Option<EngineError>,
}

/// Polls `(since_unix_ms, until_unix_ms]` with a hard timeout. A timeout is
/// reported as a connection failure (`EngineError::Timeout`).
pub async fn poll_events(
    engine: &dyn Engine,
    since_unix_ms: Option<UnixMs>,
    until_unix_ms: UnixMs,
    timeout: Duration,
) -> Result<Vec<LifecycleEvent>, EngineError> {
    match tokio::time::timeout(timeout, engine.events_since(since_unix_ms, until_unix_ms)).await {
        Ok(result) => result,
        Err(_) => Err(EngineError::Timeout),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::state::ContainerId,
        engine::{mock::MockEngine, LifecycleAction},
    };

    fn died(id: &str, at: u64) -> LifecycleEvent {
        LifecycleEvent {
            epoch: 1,
            id: ContainerId::new(id),
            action: LifecycleAction::Died,
            exit_code: Some(1),
            oom_killed: false,
            at_unix_ms: Some(at),
        }
    }

    #[tokio::test]
    async fn poll_returns_window_events() {
        let engine = MockEngine::new();
        engine.push_events(vec![died("aabbccdd", 1_000), died("aabbccdd", 9_000)]);
        let got = poll_events(&engine, Some(2_000), 10_000, Duration::from_secs(1))
            .await
            .expect("poll");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].at_unix_ms, Some(9_000));
    }

    #[tokio::test]
    async fn poll_surfaces_connection_failure() {
        let engine = MockEngine::new();
        engine.fail_next_calls(1, EngineError::Unavailable("down".into()));
        let err = poll_events(&engine, None, 10_000, Duration::from_secs(1))
            .await
            .expect_err("failure");
        assert!(err.is_connection_failure());
    }

    #[tokio::test]
    async fn poll_with_no_cursor_returns_all_buffered() {
        let engine = MockEngine::new();
        engine.push_events(vec![died("aabbccdd", 100)]);
        let got = poll_events(&engine, None, 1_000, Duration::from_secs(1))
            .await
            .expect("poll");
        assert_eq!(got.len(), 1);
    }
}
