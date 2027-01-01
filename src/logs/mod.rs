//! Bounded log storage: the ring the logs panel renders from.
//!
//! Two independent caps bind simultaneously (line count and total bytes);
//! either one evicts the oldest lines first. Every line is sanitized and
//! truncated at the ingestion boundary (`push_line`/`push_batch`), so the
//! store only ever holds terminal-safe text — and the render path sanitizes
//! again regardless (defence in depth, `SECURITY-ARCHITECTURE §4`).

pub mod filter;
pub mod sanitize;
pub mod stream;

use std::{collections::VecDeque, sync::Arc};

pub use filter::LogFilter;
pub use stream::{LogEndReason, LogStreamManager};

use crate::{
    app::state::ContainerId,
    clock::{TickMs, UnixMs},
    engine::LogStreamKind,
};

/// Bounded producer→UI channel depth for log batches (M11): the stream
/// task drops (and accounts) batches rather than blocking when full.
pub const LOG_QUEUE: usize = 256;

/// Default retention (spec): 500 lines and 512 KiB, whichever binds first.
pub const DEFAULT_MAX_LINES: usize = 500;
pub const DEFAULT_MAX_BYTES: usize = 512 * 1024;
pub const DEFAULT_MAX_LINE_BYTES: usize = 4 * 1024;

/// Batching limits for stream→UI transfer.
pub const BATCH_MAX_LINES: usize = 16;
pub const BATCH_MAX_BYTES: usize = 8 * 1024;

/// Per-line accounting overhead charged against the byte cap (timestamps,
/// container handle, flags) so the cap reflects memory, not just text.
const LINE_OVERHEAD_BYTES: usize = 24;

/// Identifies one log stream subscription. Batches and end events carry it;
/// the reducer drops anything whose generation is not current, so two
/// containers' lines can never interleave after a focus switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamKey {
    pub id: ContainerId,
    pub epoch: u32,
    pub generation: u64,
}

/// One sanitized log line.
#[derive(Debug, Clone, PartialEq)]
pub struct LogLine {
    /// Receive tick (app clock ms) when the line arrived.
    pub at: TickMs,
    /// Daemon timestamp when the engine reported one.
    pub source_ts: Option<UnixMs>,
    pub container: ContainerId,
    pub stream: LogStreamKind,
    pub text: Arc<str>,
    /// True when the line exceeded the per-line cap and was cut (with marker).
    pub truncated: bool,
}

impl LogLine {
    /// Bytes charged against the store's byte cap.
    pub fn charged_bytes(&self) -> usize {
        self.text.len() + LINE_OVERHEAD_BYTES
    }

    pub fn new(
        at: TickMs,
        container: ContainerId,
        stream: LogStreamKind,
        text: impl Into<Arc<str>>,
    ) -> Self {
        Self {
            at,
            source_ts: None,
            container,
            stream,
            text: text.into(),
            truncated: false,
        }
    }
}

/// A batch of lines from one stream, produced by the stream task.
#[derive(Debug, Clone, PartialEq)]
pub struct LogBatch {
    pub key: StreamKey,
    pub lines: Vec<LogLine>,
    /// Lines the producer dropped because the channel was full (accumulated
    /// since the last successfully sent batch).
    pub dropped: u32,
    /// Invalid-UTF-8 replacements decoded while producing this batch onward.
    pub decode_errors: u32,
}

/// Configurable retention limits (validated by the config layer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogLimits {
    pub max_lines: usize,
    pub max_bytes: usize,
    pub max_line_bytes: usize,
}

impl Default for LogLimits {
    fn default() -> Self {
        Self {
            max_lines: DEFAULT_MAX_LINES,
            max_bytes: DEFAULT_MAX_BYTES,
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
        }
    }
}

/// Stream lifecycle as the reducer records it for the panel header.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LogStreamStatus {
    #[default]
    Idle,
    Streaming,
    Ended(LogEndReason),
}

/// Bounded ring of log lines with dual (lines + bytes) caps.
#[derive(Debug, Clone, PartialEq)]
pub struct LogStore {
    lines: VecDeque<LogLine>,
    bytes: usize,
    dropped: u64,
    decode_errors: u64,
    limits: LogLimits,
}

impl LogStore {
    pub fn new() -> Self {
        Self::with_limits(LogLimits::default())
    }

    pub fn with_limits(limits: LogLimits) -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            dropped: 0,
            decode_errors: 0,
            limits,
        }
    }

    pub const fn limits(&self) -> LogLimits {
        self.limits
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Lines dropped by backpressure (counted by the producer).
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Invalid-UTF-8 replacement characters decoded so far.
    pub const fn decode_errors(&self) -> u64 {
        self.decode_errors
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.bytes = 0;
    }

    pub fn iter(&self) -> impl Iterator<Item = &LogLine> {
        self.lines.iter()
    }

    /// Ingestion boundary for one line: sanitize, truncate, then store under
    /// the caps. Used by demo snapshots and defensive paths; the stream task
    /// pre-sanitizes and `push_batch` re-checks truncation cheaply.
    pub fn push_line(&mut self, line: LogLine) {
        self.store_line(line, true);
    }

    /// Appends a producer batch (lines arrive sanitized; truncation is
    /// re-applied so the caps hold even for a misbehaving producer).
    pub fn push_batch(&mut self, batch: LogBatch) {
        self.dropped = self.dropped.saturating_add(u64::from(batch.dropped));
        self.decode_errors = self
            .decode_errors
            .saturating_add(u64::from(batch.decode_errors));
        for line in batch.lines {
            self.store_line(line, false);
        }
    }

    fn store_line(&mut self, mut line: LogLine, sanitize: bool) {
        if sanitize {
            line.text = sanitize::sanitize(&line.text).into_owned().into();
        }
        let cap = self.limits.max_line_bytes.min(self.limits.max_bytes.max(1));
        if line.text.len() > cap {
            line.text = sanitize::truncate_line(&line.text, cap).into_owned().into();
            line.truncated = true;
            // A second truncation pass can only shrink; covers the case
            // where sanitization expanded nothing but cap < marker needs.
            if line.text.len() > cap {
                let cut = floor_char_boundary(&line.text, cap);
                line.text = line.text[..cut].to_owned().into();
            }
        }
        self.bytes = self.bytes.saturating_add(line.charged_bytes());
        self.lines.push_back(line);
        self.evict();
    }

    fn evict(&mut self) {
        while self.lines.len() > self.limits.max_lines
            || (self.bytes > self.limits.max_bytes && !self.lines.is_empty())
        {
            match self.lines.pop_front() {
                Some(evicted) => {
                    self.bytes = self.bytes.saturating_sub(evicted.charged_bytes());
                }
                None => break,
            }
        }
        if self.lines.is_empty() {
            self.bytes = 0;
        }
    }

    /// Indices (oldest-first positions) of lines belonging to `container`
    /// that pass `filter`. Precomputed by the reducer on change; rendering
    /// never re-filters.
    pub fn visible_indices(
        &self,
        container: Option<&ContainerId>,
        filter: &LogFilter,
    ) -> Vec<usize> {
        self.lines
            .iter()
            .enumerate()
            .filter(|(_, line)| {
                container.is_none_or(|id| &line.container == id) && filter.matches(line)
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Lines for one container, oldest first (demo/shared-store views).
    pub fn for_container<'a>(
        &'a self,
        id: &'a ContainerId,
    ) -> impl Iterator<Item = &'a LogLine> + 'a {
        self.lines.iter().filter(move |line| &line.container == id)
    }

    pub fn line_at(&self, index: usize) -> Option<&LogLine> {
        self.lines.get(index)
    }
}

fn floor_char_boundary(text: &str, max_bytes: usize) -> usize {
    let mut end = max_bytes.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::LogStreamKind;

    fn line_at(text: &str, at: TickMs) -> LogLine {
        LogLine::new(
            at,
            ContainerId::new("aabbccdd"),
            LogStreamKind::Stdout,
            Arc::from(text),
        )
    }

    fn batch(lines: Vec<LogLine>) -> LogBatch {
        LogBatch {
            key: StreamKey {
                id: ContainerId::new("aabbccdd"),
                epoch: 1,
                generation: 1,
            },
            lines,
            dropped: 0,
            decode_errors: 0,
        }
    }

    #[test]
    fn evicts_oldest_when_line_cap_hit() {
        let mut store = LogStore::with_limits(LogLimits {
            max_lines: 3,
            max_bytes: usize::MAX,
            max_line_bytes: 4096,
        });
        for i in 0..5 {
            store.push_line(line_at(&format!("line{i}"), i));
        }
        assert_eq!(store.len(), 3);
        let texts: Vec<_> = store.iter().map(|l| l.text.to_string()).collect();
        assert_eq!(texts, vec!["line2", "line3", "line4"]);
    }

    #[test]
    fn evicts_when_byte_cap_hit() {
        let mut store = LogStore::with_limits(LogLimits {
            max_lines: 10_000,
            max_bytes: 200,
            max_line_bytes: 4096,
        });
        // Each line charges 10 + 24 = 34 bytes; cap 200 fits 5 (170), not 6.
        for i in 0..8 {
            store.push_line(line_at("0123456789", i));
        }
        assert!(store.bytes() <= 200, "bytes {}", store.bytes());
        assert_eq!(store.len(), 5);
    }

    #[test]
    fn single_huge_line_is_truncated_before_store() {
        let mut store = LogStore::new();
        let huge = "x".repeat(100_000);
        store.push_line(line_at(&huge, 0));
        assert_eq!(store.len(), 1);
        let stored = &store.iter().next().expect("line");
        assert!(stored.text.len() <= DEFAULT_MAX_LINE_BYTES);
        assert!(stored.truncated);
        assert!(stored.text.contains("… (+"));
    }

    #[test]
    fn line_and_byte_caps_apply_independently() {
        // Byte cap binds first when lines are long.
        let mut by_bytes = LogStore::with_limits(LogLimits {
            max_lines: 500,
            max_bytes: 300,
            max_line_bytes: 4096,
        });
        for i in 0..20 {
            by_bytes.push_line(line_at(&"y".repeat(50), i));
        }
        assert!(
            by_bytes.len() < 500,
            "byte cap bound first: {}",
            by_bytes.len()
        );
        assert!(by_bytes.bytes() <= 300);

        // Line cap binds first when lines are short.
        let mut by_lines = LogStore::with_limits(LogLimits {
            max_lines: 4,
            max_bytes: 512 * 1024,
            max_line_bytes: 4096,
        });
        for i in 0..20 {
            by_lines.push_line(line_at("z", i));
        }
        assert_eq!(by_lines.len(), 4);
    }

    #[test]
    fn bytes_counter_never_goes_negative() {
        let mut store = LogStore::with_limits(LogLimits {
            max_lines: 2,
            max_bytes: 10,
            max_line_bytes: 4096,
        });
        for i in 0..50 {
            store.push_line(line_at("some text here", i));
            assert!(store.bytes() <= 10 || store.is_empty());
        }
        // Charge of one line (14+24=38) exceeds the tiny cap: the line is
        // evicted immediately rather than underflowing the counter.
        assert_eq!(store.bytes(), 0);
        assert!(store.is_empty());
    }

    #[test]
    fn push_batch_counts_dropped_and_decode_errors() {
        let mut store = LogStore::new();
        let mut b = batch(vec![line_at("one", 0)]);
        b.dropped = 7;
        b.decode_errors = 3;
        store.push_batch(b);
        assert_eq!(store.dropped(), 7);
        assert_eq!(store.decode_errors(), 3);
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn hostile_line_is_sanitized_at_ingest() {
        let mut store = LogStore::new();
        store.push_line(line_at("ok\x1b[2J\x1b]52;c;evil\x07end", 0));
        let stored = store.iter().next().expect("line");
        assert_eq!(stored.text.as_ref(), "okend");
        assert!(!stored.text.contains('\x1b'));
    }

    #[test]
    fn empty_lines_are_stored() {
        let mut store = LogStore::new();
        store.push_line(line_at("", 0));
        store.push_line(line_at("", 1));
        assert_eq!(store.len(), 2);
    }

    #[test]
    fn flood_keeps_line_count_and_bytes_under_caps() {
        let mut store = LogStore::new();
        for i in 0..10_000u64 {
            store.push_line(line_at(&format!("flood line {i} with some text"), i));
        }
        assert_eq!(store.len(), DEFAULT_MAX_LINES);
        assert!(store.bytes() <= DEFAULT_MAX_BYTES, "{}", store.bytes());
    }
}
