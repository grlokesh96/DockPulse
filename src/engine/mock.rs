//! Scripted in-memory engine for tests and the collector's unit tests.
//! Configuration is imperative (`set_containers`, `fail_next_calls`, ...)
//! so a test can reprogram the engine between polls — flapping connections,
//! vanishing containers, stale epochs — without threads or a daemon.

use std::{collections::HashMap, sync::Mutex};

use crate::{app::state::ContainerId, clock::UnixMs};

use super::{
    ContainerInfo, ContainerStatsRaw, Engine, EngineError, EngineFuture, EngineInfo,
    LifecycleEvent, LogFeedChunk, LogStream, short_id,
};

#[derive(Default)]
struct MockState {
    info: Option<EngineInfo>,
    info_error: Option<EngineError>,
    containers: Vec<ContainerInfo>,
    list_error: Option<EngineError>,
    inspect: HashMap<ContainerId, Result<ContainerInfo, EngineError>>,
    stats: HashMap<ContainerId, Result<ContainerStatsRaw, EngineError>>,
    events: Vec<LifecycleEvent>,
    log_chunks: HashMap<ContainerId, Vec<LogFeedChunk>>,
    log_error: Option<EngineError>,
    log_hang: bool,
    log_delay: std::time::Duration,
    fail_next: usize,
    fail_next_error: Option<EngineError>,
    calls: HashMap<&'static str, usize>,
    /// Programmed result for `start_container` (default: success).
    start_result: Option<Result<(), EngineError>>,
    /// Programmed result for `stop_container` (default: success).
    stop_result: Option<Result<(), EngineError>>,
    /// Programmed result for `restart_container` (default: success).
    restart_result: Option<Result<(), EngineError>>,
    /// Every restart call's target id, in order (retry assertions).
    restart_calls: Vec<ContainerId>,
    /// Every stop call's target id, in order.
    stop_calls: Vec<ContainerId>,
    /// When true, `restart_container` hangs forever (timeout tests).
    restart_hang: bool,
}

pub struct MockEngine {
    state: Mutex<MockState>,
}

impl MockEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Successful `ping`/`version` payload.
    pub fn set_info(&self, info: EngineInfo) {
        let mut state = self.lock();
        state.info = Some(info);
        state.info_error = None;
    }

    /// Every `ping` fails with `error` until `set_info` is called.
    pub fn fail_ping(&self, error: EngineError) {
        self.lock().info_error = Some(error);
    }

    /// Inventory returned by `list_containers`.
    pub fn set_containers(&self, containers: Vec<ContainerInfo>) {
        let mut state = self.lock();
        state.containers = containers;
        state.list_error = None;
    }

    /// Every `list_containers` fails with `error` until `set_containers`.
    pub fn fail_list(&self, error: EngineError) {
        self.lock().list_error = Some(error);
    }

    /// Programs one container's `inspect_container` result. Without an entry,
    /// inspect falls back to the container's list record (or `NotFound`).
    pub fn set_inspect(&self, id: ContainerId, result: Result<ContainerInfo, EngineError>) {
        self.lock().inspect.insert(id, result);
    }

    /// Programs one container's `stats_once` result.
    pub fn set_stats(&self, id: ContainerId, result: Result<ContainerStatsRaw, EngineError>) {
        self.lock().stats.insert(id, result);
    }

    /// Programs the chunks `logs_stream` yields for one container (in order).
    pub fn set_log_chunks(&self, id: ContainerId, chunks: Vec<LogFeedChunk>) {
        self.lock().log_chunks.insert(id, chunks);
    }

    /// `logs_stream` fails immediately with `error` (single Err item).
    pub fn set_log_stream_error(&self, error: EngineError) {
        self.lock().log_error = Some(error);
    }

    /// After programmed chunks, the log stream stays open forever (used by
    /// cancellation tests; the task must be cancelled to end).
    pub fn set_log_hang(&self, hang: bool) {
        self.lock().log_hang = hang;
    }

    /// Delays each programmed chunk by `delay` (stream pacing for tests).
    pub fn set_log_delay(&self, delay: std::time::Duration) {
        self.lock().log_delay = delay;
    }

    /// Appends events served by `events_since` (window-filtered there).
    pub fn push_events(&self, events: Vec<LifecycleEvent>) {
        self.lock().events.extend(events);
    }

    /// The next `count` trait calls (any method) fail with `error`.
    pub fn fail_next_calls(&self, count: usize, error: EngineError) {
        let mut state = self.lock();
        state.fail_next = count;
        state.fail_next_error = Some(error);
    }

    /// Programs the result of `start_container` (default: success).
    /// `fail_next_calls` takes precedence, mirroring other methods.
    pub fn set_start_result(&self, result: Result<(), EngineError>) {
        self.lock().start_result = Some(result);
    }

    /// Programs the result of `stop_container` (default: success).
    pub fn set_stop_result(&self, result: Result<(), EngineError>) {
        self.lock().stop_result = Some(result);
    }

    /// Programs the result of `restart_container` (default: success).
    pub fn set_restart_result(&self, result: Result<(), EngineError>) {
        self.lock().restart_result = Some(result);
    }

    /// `restart_container` records its call, then hangs forever (the
    /// spawn must be cancelled by the caller's timeout).
    pub fn set_restart_hang(&self, hang: bool) {
        self.lock().restart_hang = hang;
    }

    /// Total lifecycle-action calls (`start`/`stop`/`restart`
    /// containers). Security tests assert this stays 0 in read-only
    /// and demo/replay contexts.
    pub fn action_calls(&self) -> usize {
        let state = self.lock();
        state.calls.get("start_container").copied().unwrap_or(0)
            + state.calls.get("stop_container").copied().unwrap_or(0)
            + state.calls.get("restart_container").copied().unwrap_or(0)
    }

    /// Target ids of every `restart_container` call, in order.
    pub fn restart_call_ids(&self) -> Vec<ContainerId> {
        self.lock().restart_calls.clone()
    }

    /// How often `method` ("ping", "list_containers", ...) was invoked.
    pub fn calls(&self, method: &str) -> usize {
        self.lock().calls.get(method).copied().unwrap_or(0)
    }

    pub fn total_calls(&self) -> usize {
        self.lock().calls.values().sum()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MockState> {
        self.state.lock().expect("mock engine mutex poisoned")
    }

    /// Records a call and returns the injected failure, if any is armed.
    fn enter(state: &mut MockState, method: &'static str) -> Option<EngineError> {
        *state.calls.entry(method).or_insert(0) += 1;
        if state.fail_next > 0 {
            let error = state
                .fail_next_error
                .clone()
                .unwrap_or_else(|| EngineError::Unavailable("injected failure".into()));
            state.fail_next -= 1;
            if state.fail_next == 0 {
                state.fail_next_error = None;
            }
            return Some(error);
        }
        None
    }
}

impl Default for MockEngine {
    fn default() -> Self {
        Self {
            state: Mutex::new(MockState::default()),
        }
    }
}

impl Engine for MockEngine {
    fn ping(&self) -> EngineFuture<'_, EngineInfo> {
        Box::pin(async move {
            let mut state = self.lock();
            if let Some(error) = Self::enter(&mut state, "ping") {
                return Err(error);
            }
            if let Some(error) = &state.info_error {
                return Err(error.clone());
            }
            Ok(state.info.clone().unwrap_or_default())
        })
    }

    fn list_containers(&self) -> EngineFuture<'_, Vec<ContainerInfo>> {
        Box::pin(async move {
            let mut state = self.lock();
            if let Some(error) = Self::enter(&mut state, "list_containers") {
                return Err(error);
            }
            if let Some(error) = &state.list_error {
                return Err(error.clone());
            }
            Ok(state.containers.clone())
        })
    }

    fn inspect_container<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ContainerInfo> {
        Box::pin(async move {
            let mut state = self.lock();
            if let Some(error) = Self::enter(&mut state, "inspect_container") {
                return Err(error);
            }
            if let Some(result) = state.inspect.get(id) {
                return result.clone();
            }
            match state.containers.iter().find(|c| &c.id == id) {
                Some(info) => Ok(info.clone()),
                None => Err(EngineError::NotFound(short_id(id))),
            }
        })
    }

    fn stats_once<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ContainerStatsRaw> {
        Box::pin(async move {
            let mut state = self.lock();
            if let Some(error) = Self::enter(&mut state, "stats_once") {
                return Err(error);
            }
            match state.stats.get(id) {
                Some(result) => result.clone(),
                None => Err(EngineError::NotFound(short_id(id))),
            }
        })
    }

    fn events_since(
        &self,
        since_unix_ms: Option<UnixMs>,
        until_unix_ms: UnixMs,
    ) -> EngineFuture<'_, Vec<LifecycleEvent>> {
        Box::pin(async move {
            let mut state = self.lock();
            if let Some(error) = Self::enter(&mut state, "events_since") {
                return Err(error);
            }
            Ok(state
                .events
                .iter()
                .filter(|event| {
                    let at = event.at_unix_ms;
                    let after_since =
                        since_unix_ms.is_none_or(|since| at.is_none_or(|t| t > since));
                    let before_until = at.is_none_or(|t| t <= until_unix_ms);
                    after_since && before_until
                })
                .cloned()
                .collect())
        })
    }

    fn logs_stream<'a>(&'a self, id: &'a ContainerId, _tail: usize) -> LogStream<'a> {
        use futures_util::StreamExt;
        let mut state = self.lock();
        if let Some(error) = Self::enter(&mut state, "logs_stream") {
            return Box::pin(futures_util::stream::once(async move { Err(error) }));
        }
        if let Some(error) = &state.log_error {
            let error = error.clone();
            return Box::pin(futures_util::stream::once(async move { Err(error) }));
        }
        let chunks = state.log_chunks.get(id).cloned().unwrap_or_default();
        let hang = state.log_hang;
        let delay = state.log_delay;
        drop(state);
        let base: LogStream<'a> = if delay.is_zero() {
            Box::pin(futures_util::stream::iter(chunks.into_iter().map(Ok)))
        } else {
            let items: std::collections::VecDeque<Result<LogFeedChunk, EngineError>> =
                chunks.into_iter().map(Ok).collect();
            Box::pin(futures_util::stream::unfold(
                items,
                move |mut items| async move {
                    tokio::time::sleep(delay).await;
                    items.pop_front().map(|item| (item, items))
                },
            ))
        };
        if hang {
            Box::pin(base.chain(futures_util::stream::pending()))
        } else {
            Box::pin(base)
        }
    }

    fn start_container<'a>(&'a self, _id: &'a ContainerId) -> EngineFuture<'a, ()> {
        Box::pin(async move {
            let mut state = self.lock();
            if let Some(error) = Self::enter(&mut state, "start_container") {
                return Err(error);
            }
            state.start_result.clone().unwrap_or(Ok(()))
        })
    }

    fn stop_container<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ()> {
        Box::pin(async move {
            let mut state = self.lock();
            if let Some(error) = Self::enter(&mut state, "stop_container") {
                return Err(error);
            }
            state.stop_calls.push(id.clone());
            state.stop_result.clone().unwrap_or(Ok(()))
        })
    }

    fn restart_container<'a>(&'a self, id: &'a ContainerId) -> EngineFuture<'a, ()> {
        Box::pin(async move {
            // Scope the guard so it is released before any await (the
            // future must stay Send); a hang test cancels by timeout.
            let (hang, result) = {
                let mut state = self.lock();
                if let Some(error) = Self::enter(&mut state, "restart_container") {
                    return Err(error);
                }
                state.restart_calls.push(id.clone());
                (
                    state.restart_hang,
                    state.restart_result.clone().unwrap_or(Ok(())),
                )
            };
            if hang {
                futures_util::future::pending::<()>().await;
            }
            result
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::{ContainerId, ContainerState, Health};
    use std::sync::Arc;

    fn info(id: &str) -> ContainerInfo {
        ContainerInfo {
            id: ContainerId::new(id),
            name: Arc::from("web"),
            state: ContainerState::Running,
            health: Health::Healthy,
            ..ContainerInfo::default()
        }
    }

    #[tokio::test]
    async fn mock_lists_and_inspects() {
        let engine = MockEngine::new();
        let one = info("aabbccdd0011");
        engine.set_containers(vec![one.clone()]);
        let listed = engine.list_containers().await.expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name.as_ref(), "web");
        // Inspect falls back to the list record.
        let inspected = engine.inspect_container(&one.id).await.expect("inspect");
        assert_eq!(inspected.id, one.id);
        assert_eq!(engine.calls("list_containers"), 1);
        assert_eq!(engine.calls("inspect_container"), 1);
    }

    #[tokio::test]
    async fn mock_injects_failures_then_recovers() {
        let engine = MockEngine::new();
        engine.fail_next_calls(2, EngineError::Unavailable("down".into()));
        assert!(engine.ping().await.is_err());
        assert!(engine.list_containers().await.is_err());
        assert!(engine.ping().await.is_ok(), "injection exhausted");
    }

    #[tokio::test]
    async fn mock_events_filter_by_window() {
        let engine = MockEngine::new();
        let id = ContainerId::new("aabbccdd0011");
        engine.push_events(vec![
            LifecycleEvent {
                epoch: 1,
                id: id.clone(),
                action: super::super::LifecycleAction::Started,
                exit_code: None,
                oom_killed: false,
                at_unix_ms: Some(1_000),
            },
            LifecycleEvent {
                epoch: 1,
                id,
                action: super::super::LifecycleAction::Died,
                exit_code: Some(1),
                oom_killed: false,
                at_unix_ms: Some(5_000),
            },
        ]);
        let got = engine
            .events_since(Some(2_000), 6_000)
            .await
            .expect("events");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].exit_code, Some(1));
    }
}
