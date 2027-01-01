//! Log stream task and lifecycle manager.
//!
//! `run_log_stream` owns one engine log subscription: it reassembles lines
//! split across chunks (per stream kind), strips daemon timestamp prefixes,
//! lossy-decodes UTF-8 (counting replacements), sanitizes, and forwards
//! batches of ≤16 lines / 8 KiB over a bounded channel with `try_send` —
//! drops are counted, never blocking. `LogStreamManager` serializes
//! switches: cancel the old token, join its task (≤250 ms), then start the
//! new stream, emitting exactly one end event per key.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use futures_util::StreamExt;
use tokio::sync::mpsc;

use crate::{
    app::event::{AppEvent, Effect},
    clock::Clock,
    engine::{Engine, EngineError, LogFeedChunk, LogStreamKind},
};

use super::{
    sanitize, LogBatch, LogLine, StreamKey, BATCH_MAX_BYTES, BATCH_MAX_LINES,
};

/// Why a log stream ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogEndReason {
    /// The engine closed the stream (container stopped/exited).
    Finished,
    /// Replaced by a stream for another container/epoch.
    Switched,
    /// The engine connection failed mid-stream.
    Disconnected,
    /// The stream could not be established.
    Failed,
    /// Stopped because no container is being viewed any more.
    Stopped,
}

impl LogEndReason {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Switched => "switched",
            Self::Disconnected => "disconnected",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}

/// Reassembles complete lines from arbitrary byte chunks, per stream kind.
/// A chunk may split a line anywhere (including inside a UTF-8 sequence or
/// an escape sequence); leftovers stay buffered until completed or flushed.
#[derive(Debug, Default)]
pub struct LineAssembler {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

pub struct RawLine {
    kind: LogStreamKind,
    bytes: Vec<u8>,
}

impl LineAssembler {
    /// Feeds one chunk; returns every line completed by it, in order.
    pub fn feed(&mut self, chunk: &LogFeedChunk, out: &mut Vec<RawLine>) {
        let buf = match chunk.kind {
            LogStreamKind::Stdout => &mut self.stdout,
            LogStreamKind::Stderr => &mut self.stderr,
        };
        buf.extend_from_slice(&chunk.bytes);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let mut line: Vec<u8> = buf.drain(..=pos).collect();
            line.pop(); // the \n itself
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            out.push(RawLine {
                kind: chunk.kind,
                bytes: line,
            });
        }
        // Bound the unterminated remainder: a container spewing one endless
        // line must not grow this buffer without limit. At 64 KiB the
        // partial line is force-emitted (store truncation caps it at 4 KiB
        // anyway after sanitization markers).
        const MAX_PARTIAL: usize = 64 * 1024;
        if buf.len() > MAX_PARTIAL {
            let line: Vec<u8> = buf.drain(..).collect();
            out.push(RawLine {
                kind: chunk.kind,
                bytes: line,
            });
        }
    }

    /// Flushes any unterminated remainder as a final line (stream end).
    pub fn finish(&mut self, out: &mut Vec<RawLine>) {
        for (kind, buf) in [
            (LogStreamKind::Stdout, &mut self.stdout),
            (LogStreamKind::Stderr, &mut self.stderr),
        ] {
            if !buf.is_empty() {
                out.push(RawLine {
                    kind,
                    bytes: std::mem::take(buf),
                });
            }
        }
    }
}

/// Splits an optional daemon timestamp prefix (`2026-01-01T…Z rest`).
/// Returns `(source_ts, rest)`; the prefix is only stripped when it parses
/// as a real RFC3339 instant, so log text that merely starts with a date
/// stays intact unless it has the exact daemon shape.
fn split_timestamp(bytes: &[u8]) -> (Option<crate::clock::UnixMs>, &[u8]) {
    let Some(space) = bytes.iter().position(|&b| b == b' ') else {
        return (None, bytes);
    };
    if !(19..=40).contains(&space) {
        return (None, bytes);
    }
    let Ok(token) = std::str::from_utf8(&bytes[..space]) else {
        return (None, bytes);
    };
    match crate::engine::parse_rfc3339_ms(token) {
        Some(ms) => (Some(ms), &bytes[space + 1..]),
        None => (None, bytes),
    }
}

/// Runs one log subscription until the stream ends, fails, or `cancel` is
/// set. Emits exactly one `LogStreamEnded` on natural end/failure; on
/// cancellation it emits nothing (the manager owns the Switched/Stopped
/// event, so a key never gets two end events).
pub async fn run_log_stream(
    engine: Arc<dyn Engine>,
    key: StreamKey,
    tx: mpsc::Sender<AppEvent>,
    cancel: Arc<AtomicBool>,
    tail: usize,
    clock: Arc<dyn Clock>,
) {
    // The stream borrows the container id; keep an owned copy so `key` can
    // move into the final end event.
    let container_id = key.id.clone();
    let mut stream = engine.logs_stream(&container_id, tail);
    let mut assembler = LineAssembler::default();
    let mut batch: Vec<LogLine> = Vec::with_capacity(BATCH_MAX_LINES);
    let mut batch_bytes = 0usize;
    let mut pending_dropped: u32 = 0;
    let mut pending_decode_errors: u32 = 0;

    let mut raw_lines: Vec<RawLine> = Vec::new();
    let outcome: Result<(), EngineError> = 'outer: loop {
        if cancel.load(Ordering::Relaxed) {
            return; // manager emits the end event; late batches die by generation
        }
        // Poll the stream with a short leash so cancellation is prompt even
        // when the engine is silent. Stream branch first (biased) so a
        // chatty stream is never starved by the sleep branch.
        let next = tokio::select! {
            biased;
            item = stream.next() => item,
            _ = tokio::time::sleep(Duration::from_millis(10)) => {
                continue 'outer;
            }
        };
        let chunk = match next {
            None => {
                assembler.finish(&mut raw_lines);
                break Ok(());
            }
            Some(Err(error)) => break Err(error),
            Some(Ok(chunk)) => chunk,
        };
        assembler.feed(&chunk, &mut raw_lines);
        for raw in raw_lines.drain(..) {
            push_raw(
                &raw,
                &key,
                &clock,
                &mut batch,
                &mut batch_bytes,
                &mut pending_decode_errors,
            );
            if batch.len() >= BATCH_MAX_LINES || batch_bytes >= BATCH_MAX_BYTES {
                if !flush_batch(
                    &key,
                    &tx,
                    &mut batch,
                    &mut batch_bytes,
                    &mut pending_dropped,
                    &mut pending_decode_errors,
                ) {
                    return; // UI gone
                }
            }
        }
    };

    // Final partial lines / batch flush on natural end.
    for raw in raw_lines.drain(..) {
        push_raw(
            &raw,
            &key,
            &clock,
            &mut batch,
            &mut batch_bytes,
            &mut pending_decode_errors,
        );
    }
    flush_batch(
        &key,
        &tx,
        &mut batch,
        &mut batch_bytes,
        &mut pending_dropped,
        &mut pending_decode_errors,
    );

    let reason = match &outcome {
        Ok(()) => LogEndReason::Finished,
        Err(error) if error.is_connection_failure() => LogEndReason::Disconnected,
        Err(EngineError::NotFound(_)) => LogEndReason::Finished,
        Err(_) => LogEndReason::Failed,
    };
    let _ = tx.try_send(AppEvent::LogStreamEnded { key, reason });
}

/// Decodes, timestamp-splits, and sanitizes one assembled raw line into the
/// pending batch.
#[allow(clippy::too_many_arguments)]
fn push_raw(
    raw: &RawLine,
    key: &StreamKey,
    clock: &Arc<dyn Clock>,
    batch: &mut Vec<LogLine>,
    batch_bytes: &mut usize,
    pending_decode_errors: &mut u32,
) {
    let (source_ts, payload) = split_timestamp(&raw.bytes);
    let (decoded, errors) = sanitize::decode_lossy(payload);
    *pending_decode_errors = pending_decode_errors.saturating_add(errors as u32);
    let text = sanitize::sanitize(&decoded).into_owned();
    *batch_bytes += text.len();
    batch.push(LogLine {
        at: clock.now_tick(),
        source_ts,
        container: key.id.clone(),
        stream: raw.kind,
        text: text.into(),
        truncated: false,
    });
}

/// Sends the pending batch (bounded, non-blocking). On a full channel the
/// batch is accounted as dropped and its counters roll into the next
/// successful batch. Returns `false` when the receiver is gone.
#[allow(clippy::too_many_arguments)]
fn flush_batch(
    key: &StreamKey,
    tx: &mpsc::Sender<AppEvent>,
    batch: &mut Vec<LogLine>,
    batch_bytes: &mut usize,
    pending_dropped: &mut u32,
    pending_decode_errors: &mut u32,
) -> bool {
    if batch.is_empty() {
        return true;
    }
    let event = AppEvent::LogBatch(LogBatch {
        key: key.clone(),
        lines: std::mem::take(batch),
        dropped: *pending_dropped,
        decode_errors: *pending_decode_errors,
    });
    *pending_dropped = 0;
    *pending_decode_errors = 0;
    *batch_bytes = 0;
    match tx.try_send(event) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Full(event)) => {
            if let AppEvent::LogBatch(b) = event {
                *pending_dropped = pending_dropped.saturating_add(b.lines.len() as u32);
                *pending_decode_errors =
                    pending_decode_errors.saturating_add(b.decode_errors);
            }
            true
        }
        Err(mpsc::error::TrySendError::Closed(_)) => false,
    }
}

struct ActiveStream {
    key: StreamKey,
    cancel: Arc<AtomicBool>,
    handle: tokio::task::JoinHandle<()>,
}

/// Serializes log-stream effects: at most one stream at a time, switches
/// cancel-and-join (≤250 ms) before starting the next, and every started
/// key receives exactly one end event from exactly one owner (the task on
/// natural end, the manager on switch/stop).
pub struct LogStreamManager {
    engine: Option<Arc<dyn Engine>>,
    endpoint: Option<Result<crate::engine::endpoint::Endpoint, EngineError>>,
    /// Discovery source (production): connects through the same
    /// engine-selection path as the collector and action executor.
    source: Option<crate::engine::discovery::EngineSource>,
    current: Option<ActiveStream>,
    enabled: bool,
}

impl LogStreamManager {
    /// No engine will ever be contacted (demo mode / tests without logs).
    pub fn disabled() -> Self {
        Self {
            engine: None,
            endpoint: None,
            source: None,
            current: None,
            enabled: false,
        }
    }

    /// Manager over an already-connected engine (tests).
    pub fn with_engine(engine: Arc<dyn Engine>) -> Self {
        Self {
            engine: Some(engine),
            endpoint: None,
            source: None,
            current: None,
            enabled: true,
        }
    }

    /// Manager that connects lazily to `endpoint` on first use (tests /
    /// fixed-endpoint paths).
    pub fn with_endpoint(
        endpoint: Result<crate::engine::endpoint::Endpoint, EngineError>,
    ) -> Self {
        Self {
            engine: None,
            endpoint: Some(endpoint),
            source: None,
            current: None,
            enabled: true,
        }
    }

    /// Manager that connects lazily through an engine-selection source
    /// (production): the same discovery/classification path the
    /// collector uses, so logs always follow the selected engine.
    pub fn with_source(source: crate::engine::discovery::EngineSource) -> Self {
        Self {
            engine: None,
            endpoint: None,
            source: Some(source),
            current: None,
            enabled: true,
        }
    }

    pub fn current_key(&self) -> Option<&StreamKey> {
        self.current.as_ref().map(|active| &active.key)
    }

    async fn engine(&mut self) -> Option<Arc<dyn Engine>> {
        if let Some(engine) = &self.engine {
            return Some(engine.clone());
        }
        let connected = if let Some(source) = &self.source {
            crate::engine::discovery::connect_source(source)
                .await
                .map(|(engine, _endpoint)| engine)
        } else {
            let endpoint = self.endpoint.as_ref()?.clone().ok()?;
            crate::engine::docker::connect(&endpoint).await
        };
        match connected {
            Ok(engine) => {
                self.engine = Some(engine.clone());
                Some(engine)
            }
            Err(_) => None,
        }
    }

    /// Applies reducer effects in order.
    pub async fn apply(
        &mut self,
        effects: &[Effect],
        tx: &mpsc::Sender<AppEvent>,
        tail: usize,
        clock: Arc<dyn Clock>,
    ) {
        if !self.enabled {
            return;
        }
        for effect in effects {
            match effect {
                Effect::StartLogs(key) => {
                    if self.current.as_ref().is_some_and(|a| &a.key == key) {
                        continue; // already streaming this key
                    }
                    self.stop_current(tx, LogEndReason::Switched).await;
                    match self.engine().await {
                        Some(engine) => {
                            let cancel = Arc::new(AtomicBool::new(false));
                            let handle = tokio::spawn(run_log_stream(
                                engine,
                                key.clone(),
                                tx.clone(),
                                cancel.clone(),
                                tail,
                                clock.clone(),
                            ));
                            self.current = Some(ActiveStream {
                                key: key.clone(),
                                cancel,
                                handle,
                            });
                        }
                        None => {
                            let _ = tx.try_send(AppEvent::LogStreamEnded {
                                key: key.clone(),
                                reason: LogEndReason::Failed,
                            });
                        }
                    }
                }
                Effect::StopLogs(key) => {
                    if self.current.as_ref().is_some_and(|a| &a.key == key) {
                        self.stop_current(tx, LogEndReason::Stopped).await;
                    }
                }
                // Action effects are executed by the runtime executor,
                // never by the log manager.
                Effect::ExecuteAction(_) | Effect::ActionAudit(_) => {}
            }
        }
    }

    async fn stop_current(&mut self, tx: &mpsc::Sender<AppEvent>, reason: LogEndReason) {
        let Some(active) = self.current.take() else {
            return;
        };
        active.cancel.store(true, Ordering::Relaxed);
        let mut handle = active.handle;
        match tokio::time::timeout(Duration::from_millis(250), &mut handle).await {
            Ok(_) => {}
            Err(_) => {
                // Hung stream task: abort rather than leak it.
                handle.abort();
            }
        }
        let _ = tx.try_send(AppEvent::LogStreamEnded {
            key: active.key,
            reason,
        });
    }

    /// Final shutdown: cancel + join without emitting events.
    pub async fn shutdown(&mut self) {
        if let Some(active) = self.current.take() {
            active.cancel.store(true, Ordering::Relaxed);
            let mut handle = active.handle;
            if tokio::time::timeout(Duration::from_millis(250), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
            }
        }
    }
}
