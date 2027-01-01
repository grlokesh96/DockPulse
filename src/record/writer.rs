//! The recording writer: a bounded producer queue feeding one blocking
//! writer task with a buffered sink (ADR-0009, INCIDENT-REPLAY §3).
//!
//! Guarantees:
//! - `seq` is assigned by the producer *before* enqueue, so queue order
//!   is file order and gaps in `seq` prove loss.
//! - The producer never blocks: a full queue drops + counts.
//! - One `write_all` per line; flush every 1 s / 32 KiB; `sync_all`
//!   only on graceful finalise.
//! - At `max_bytes` the writer finalises with `reason:"size_limit"`,
//!   keeping a reserve so the `end` line always fits.
//! - A write error stops recording, attempts one `end{reason:"error"}`,
//!   and surfaces the error in [`RecordStats`] — never a silent retry.

use std::{
    fs::File,
    io::{self, BufWriter, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use super::{
    limits::{
        now_unix_ms, BUFFER_BYTES, END_RESERVE_BYTES, FLUSH_BYTES, FLUSH_INTERVAL_MS,
        QUEUE_CAPACITY, SCHEMA,
    },
    schema::{self, EndBody, HeaderBody, HeaderHost, HeaderOptions, RecordEvent},
};

/// Why recording stopped. Serialized verbatim into the `end` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinaliseReason {
    Duration,
    Signal,
    SizeLimit,
    Error,
}

impl FinaliseReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Duration => "duration",
            Self::Signal => "signal",
            Self::SizeLimit => "size_limit",
            Self::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "duration" => Some(Self::Duration),
            "signal" => Some(Self::Signal),
            "size_limit" => Some(Self::SizeLimit),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// What the writer has done so far. Shared between producer (drop
/// counters) and writer (bytes/events/errors); snapshotted for the UI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordStats {
    /// Data lines written (everything except the `end` line, header incl.).
    pub events: u64,
    /// Payload bytes written (lines + LFs), header incl.
    pub bytes: u64,
    /// Events dropped because the queue was full (channel `record_event`).
    pub dropped_record_events: u64,
    /// Events refused for exceeding the serialized-size guard.
    pub oversized_events: u64,
    /// Events dropped by the writer at/after the size limit or an error.
    pub refused_events: u64,
    /// Set once the writer finalised (successfully or not).
    pub reason: Option<String>,
    /// First write error, if any (io error text only; never payload data).
    pub error: Option<String>,
    /// Last sequence number handed out by the producer.
    pub last_seq: u64,
}

impl RecordStats {
    pub fn dropped_total(&self) -> u64 {
        self.dropped_record_events + self.oversized_events + self.refused_events
    }

    pub fn is_finalised(&self) -> bool {
        self.reason.is_some()
    }
}

/// Everything needed to open a recording session.
#[derive(Debug, Clone)]
pub struct RecordStart {
    pub duration_ms: u64,
    pub max_bytes: u64,
    /// Host-metric cadence the header advertises (ms).
    pub stats_every: u64,
    /// App tick the header advertises (ms); player gap thresholds use it.
    pub tick_ms: u64,
    pub include_logs: bool,
    pub include_host: bool,
    pub tool_version: String,
}

/// Byte sink seam so tests can inject short writes / ENOSPC. Production
/// sinks are [`FileSink`] and [`StdoutSink`], both pre-buffered.
pub trait EventSink: Send {
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()>;
    fn flush(&mut self) -> io::Result<()>;
    fn sync_all(&mut self) -> io::Result<()>;
}

/// Buffered file sink (64 KiB buffer; real `sync_all` on finalise).
pub struct FileSink(BufWriter<File>);

impl FileSink {
    pub fn new(file: File) -> Self {
        Self(BufWriter::with_capacity(BUFFER_BYTES, file))
    }
}

impl EventSink for FileSink {
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        Write::write_all(&mut self.0, buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Write::flush(&mut self.0)
    }
    fn sync_all(&mut self) -> io::Result<()> {
        self.flush()?;
        self.0.get_ref().sync_all()
    }
}

/// Buffered stdout sink for `--output -` (redirected stdout). There is no
/// fd to fsync through this seam; flush is the strongest honest sync.
pub struct StdoutSink(BufWriter<io::Stdout>);

impl StdoutSink {
    pub fn new() -> Self {
        Self(BufWriter::with_capacity(BUFFER_BYTES, io::stdout()))
    }
}

impl Default for StdoutSink {
    fn default() -> Self {
        Self::new()
    }
}

impl EventSink for StdoutSink {
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        Write::write_all(&mut self.0, buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Write::flush(&mut self.0)
    }
    fn sync_all(&mut self) -> io::Result<()> {
        self.flush()
    }
}

enum Control {
    Line { t_ms: u64, text: String },
    Finalise(FinaliseReason),
    /// Producer went away without finalise (panic/shutdown race): the
    /// best honest marker is an `error` end line.
    Abandoned,
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorder")
            .field("stats", &self.snapshot())
            .field("elapsed_ms", &self.elapsed_ms())
            .finish()
    }
}

/// Live recording handle owned by the runtime (never by the reducer).
pub struct Recorder {
    tx: SyncSender<Control>,
    stats: Arc<Mutex<RecordStats>>,
    handle: Option<JoinHandle<RecordStats>>,
    /// Last seq handed out (header took seq 1 at start).
    seq_counter: Arc<AtomicU64>,
    start_unix_ms: u64,
    started: Instant,
    duration_ms: u64,
    include_logs: bool,
    stats_every_ms: u64,
}

impl Recorder {
    /// Starts the writer task and enqueues the header (seq 1, t_ms 0).
    pub fn start<S>(sink: S, start: RecordStart) -> Self
    where
        S: EventSink + 'static,
    {
        let stats = Arc::new(Mutex::new(RecordStats::default()));
        let seq_counter = Arc::new(AtomicU64::new(1));
        let (tx, rx) = mpsc::sync_channel::<Control>(QUEUE_CAPACITY);
        let recorded_at_ms = now_unix_ms();
        let header = {
            let host = super::limits::host_info(start.include_host);
            HeaderBody {
                schema: SCHEMA.to_owned(),
                tool_version: start.tool_version.clone(),
                recorded_at_ms,
                tick_ms: start.tick_ms,
                first_seq: 1,
                options: HeaderOptions {
                    include_logs: start.include_logs,
                    stats_every: start.stats_every,
                    max_bytes: start.max_bytes,
                },
                host: HeaderHost {
                    os: host.os,
                    arch: host.arch,
                    logical_cpus: host.logical_cpus,
                    mem_total: host.mem_total,
                    hostname: host.hostname,
                },
            }
        };
        let writer_stats = Arc::clone(&stats);
        let writer_seq = Arc::clone(&seq_counter);
        let max_bytes = start.max_bytes;
        let handle = std::thread::spawn(move || {
            run_writer(sink, rx, writer_stats, writer_seq, max_bytes)
        });

        let recorder = Self {
            tx,
            stats,
            handle: Some(handle),
            seq_counter,
            start_unix_ms: recorded_at_ms,
            started: Instant::now(),
            duration_ms: start.duration_ms,
            include_logs: start.include_logs,
            stats_every_ms: start.stats_every.max(1),
        };
        // Header first, guaranteed: the queue is FIFO and nothing else
        // has been enqueued yet.
        if let Some(line) = schema::to_line(1, 0, &RecordEvent::Header(header)) {
            recorder.enqueue_raw(0, &line);
        }
        recorder
    }

    fn enqueue_raw(&self, t_ms: u64, line: &str) {
        match self.tx.try_send(Control::Line {
            t_ms,
            text: line.to_owned(),
        }) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => self.bump_dropped(),
            Err(mpsc::TrySendError::Disconnected(_)) => self.bump_dropped(),
        }
    }

    fn bump_dropped(&self) {
        if let Ok(mut s) = self.stats.lock() {
            s.dropped_record_events = s.dropped_record_events.saturating_add(1);
        }
    }

    /// Queues one event. Assigns `seq` before enqueue; never blocks.
    /// Oversized serialized events are refused and counted.
    pub fn record(&self, event: &RecordEvent, now_unix_ms: u64) {
        let seq = self.seq_counter.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut s) = self.stats.lock() {
            s.last_seq = seq;
        }
        let t_ms = now_unix_ms.saturating_sub(self.start_unix_ms);
        match schema::to_line(seq, t_ms, event) {
            Some(line) => self.enqueue_raw(t_ms, &line),
            None => {
                if let Ok(mut s) = self.stats.lock() {
                    s.oversized_events = s.oversized_events.saturating_add(1);
                }
            }
        }
    }

    /// Convenience using the wall clock (runtime producers).
    pub fn record_now(&self, event: &RecordEvent) {
        self.record(event, now_unix_ms());
    }

    pub const fn include_logs(&self) -> bool {
        self.include_logs
    }

    /// Unix epoch ms stamped into the header (`recorded_at_ms`).
    pub const fn start_unix_ms(&self) -> u64 {
        self.start_unix_ms
    }

    pub const fn stats_every_ms(&self) -> u64 {
        self.stats_every_ms
    }

    pub fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// True once the requested duration has elapsed.
    pub fn is_expired(&self) -> bool {
        self.elapsed_ms() >= self.duration_ms
    }

    pub fn snapshot(&self) -> RecordStats {
        self.stats
            .lock()
            .map_or_else(|_| RecordStats::default(), |s| s.clone())
    }

    /// Finalises (flush + sync + `end` line) and joins the writer task.
    /// If the writer already finished (size limit or error), the
    /// requested reason is ignored and its recorded reason stands.
    pub fn finalise(mut self, reason: FinaliseReason) -> RecordStats {
        let _ = self.tx.send(Control::Finalise(reason));
        if let Some(handle) = self.handle.take() {
            if let Ok(stats) = handle.join() {
                let mut out = self.snapshot();
                out.events = stats.events;
                out.bytes = stats.bytes;
                out.refused_events = stats.refused_events;
                out.last_seq = stats.last_seq;
                if stats.reason.is_some() {
                    out.reason = stats.reason.clone();
                }
                if stats.error.is_some() {
                    out.error = stats.error.clone();
                }
                return out;
            }
        }
        self.snapshot()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // Best effort: tell a still-running writer we went away so it can
        // write an error end line instead of hanging. After `finalise`
        // the channel is disconnected and this is a no-op.
        let _ = self.tx.try_send(Control::Abandoned);
    }
}

fn run_writer<S>(
    mut sink: S,
    rx: Receiver<Control>,
    stats: Arc<Mutex<RecordStats>>,
    seq_counter: Arc<AtomicU64>,
    max_bytes: u64,
) -> RecordStats
where
    S: EventSink,
{
    let mut written_events: u64 = 0;
    let mut written_bytes: u64 = 0;
    let mut since_flush: u64 = 0;
    let mut last_flush = Instant::now();
    let mut last_t_ms: u64 = 0;
    let mut finalised: Option<FinaliseReason> = None;
    let mut failed: Option<String> = None;

    'outer: loop {
        let control = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(c) => c,
            Err(RecvTimeoutError::Timeout) => {
                if finalised.is_none()
                    && failed.is_none()
                    && since_flush > 0
                    && (since_flush >= FLUSH_BYTES as u64
                        || last_flush.elapsed() >= Duration::from_millis(FLUSH_INTERVAL_MS))
                {
                    if let Err(e) = sink.flush() {
                        failed = Some(e.to_string());
                        break 'outer;
                    }
                    since_flush = 0;
                    last_flush = Instant::now();
                }
                continue 'outer;
            }
            Err(RecvTimeoutError::Disconnected) => {
                finalised.get_or_insert(FinaliseReason::Error);
                break 'outer;
            }
        };
        match control {
            Control::Line { t_ms, text } => {
                if finalised.is_some() || failed.is_some() {
                    bump(&stats, |s| {
                        s.refused_events = s.refused_events.saturating_add(1);
                    });
                    continue 'outer;
                }
                let mut bytes = text.into_bytes();
                bytes.push(b'\n');
                let cost = bytes.len() as u64;
                if written_bytes.saturating_add(cost)
                    > max_bytes.saturating_sub(END_RESERVE_BYTES)
                {
                    finalised = Some(FinaliseReason::SizeLimit);
                    bump(&stats, |s| {
                        s.refused_events = s.refused_events.saturating_add(1);
                    });
                    break 'outer;
                }
                match sink.write_all(&bytes) {
                    Ok(()) => {
                        last_t_ms = t_ms;
                        written_events += 1;
                        written_bytes += cost;
                        since_flush += cost;
                        bump(&stats, |s| {
                            s.events = written_events;
                            s.bytes = written_bytes;
                        });
                        if since_flush >= FLUSH_BYTES as u64 {
                            match sink.flush() {
                                Ok(()) => {
                                    since_flush = 0;
                                    last_flush = Instant::now();
                                }
                                Err(e) => {
                                    failed = Some(e.to_string());
                                    break 'outer;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        failed = Some(e.to_string());
                        break 'outer;
                    }
                }
            }
            Control::Finalise(reason) => {
                finalised = Some(reason);
                break 'outer;
            }
            Control::Abandoned => {
                finalise_or(&mut finalised, FinaliseReason::Error);
                break 'outer;
            }
        }
    }

    // Drain anything still queued so post-finalise refusals are counted
    // honestly rather than vanishing into the channel buffer.
    let mut refused: u64 = 0;
    while let Ok(msg) = rx.try_recv() {
        if matches!(msg, Control::Line { .. }) {
            refused += 1;
        }
    }

    let reason = match (&failed, finalised) {
        (Some(_), _) => FinaliseReason::Error,
        (None, Some(r)) => r,
        (None, None) => FinaliseReason::Error,
    };
    let last_seq = seq_counter.load(Ordering::SeqCst);
    let dropped_before = stats.lock().map_or(0, |s| s.dropped_total());
    let end = EndBody {
        reason: reason.as_str().to_owned(),
        last_seq,
        events: written_events,
        dropped_total: dropped_before.saturating_add(refused),
        truncated: false,
    };
    let mut end_error: Option<String> = None;
    if let Some(line) = schema::to_line(last_seq + 1, last_t_ms, &RecordEvent::End(end)) {
        let mut bytes = line.into_bytes();
        bytes.push(b'\n');
        if let Err(e) = sink.write_all(&bytes) {
            end_error = Some(e.to_string());
        }
    }
    let sync_result = sink.sync_all();
    let error = failed
        .or(end_error)
        .or_else(|| sync_result.err().map(|e| e.to_string()));

    let (dropped_record_events, oversized_events, refused_events) = {
        let s = stats.lock().ok();
        (
            s.as_ref().map_or(0, |s| s.dropped_record_events),
            s.as_ref().map_or(0, |s| s.oversized_events),
            s.as_ref().map_or(0, |s| s.refused_events).saturating_add(refused),
        )
    };
    let final_stats = RecordStats {
        events: written_events,
        bytes: written_bytes,
        dropped_record_events,
        oversized_events,
        refused_events,
        reason: Some(reason.as_str().to_owned()),
        error,
        last_seq,
    };
    if let Ok(mut s) = stats.lock() {
        *s = final_stats.clone();
    }
    final_stats
}

fn finalise_or(slot: &mut Option<FinaliseReason>, reason: FinaliseReason) {
    if slot.is_none() {
        *slot = Some(reason);
    }
}

fn bump(stats: &Arc<Mutex<RecordStats>>, f: impl FnOnce(&mut RecordStats)) {
    if let Ok(mut s) = stats.lock() {
        f(&mut s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[derive(Default)]
    struct MemSink {
        buf: Vec<u8>,
        fail_after: Option<usize>,
        synced: bool,
    }

    impl EventSink for MemSink {
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            if let Some(limit) = self.fail_after {
                if self.buf.len() + bytes.len() > limit {
                    return Err(io::Error::new(io::ErrorKind::StorageFull, "no space"));
                }
            }
            self.buf.extend_from_slice(bytes);
            Ok(())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn sync_all(&mut self) -> io::Result<()> {
            self.synced = true;
            Ok(())
        }
    }

    const TEST_MAX: u64 = 8 * 1024;

    fn start(sink: MemSink, max_bytes: u64) -> Recorder {
        Recorder::start(
            sink,
            RecordStart {
                duration_ms: 60_000,
                max_bytes,
                stats_every: 1_000,
                tick_ms: 100,
                include_logs: false,
                include_host: false,
                tool_version: "test".to_owned(),
            },
        )
    }

    #[test]
    fn lines_are_sequential_and_finalise_writes_end() {
        let rec = start(MemSink::default(), 1 << 20);
        rec.record_now(&RecordEvent::HostMetric(Default::default()));
        rec.record_now(&RecordEvent::Dropped(schema::DroppedBody {
            channel: "record_event".to_owned(),
            count: 2,
            window_ms: 1_000,
        }));
        let stats = rec.finalise(FinaliseReason::Signal);
        assert_eq!(stats.reason.as_deref(), Some("signal"));
        assert_eq!(stats.events, 3, "header + 2 events");
        assert_eq!(stats.last_seq, 3);
        assert!(stats.bytes > 0);
        assert!(stats.error.is_none());
    }

    #[test]
    fn seq_is_assigned_before_enqueue() {
        let rec = start(MemSink::default(), 1 << 20);
        for _ in 0..5 {
            rec.record_now(&RecordEvent::HostMetric(Default::default()));
        }
        let snap = rec.snapshot();
        assert_eq!(snap.last_seq, 6, "header took seq 1");
        let _ = rec.finalise(FinaliseReason::Duration);
    }

    #[test]
    fn size_limit_finalises_with_size_limit_reason() {
        let rec = start(MemSink::default(), TEST_MAX);
        for _ in 0..200 {
            rec.record_now(&RecordEvent::Log(schema::LogBody {
                container: None,
                stream: "stdout".to_owned(),
                text: "payload".repeat(200),
            }));
        }
        let stats = rec.finalise(FinaliseReason::Signal);
        assert_eq!(stats.reason.as_deref(), Some("size_limit"));
        assert!(stats.bytes <= TEST_MAX);
        assert!(stats.refused_events > 0 || stats.dropped_record_events > 0);
    }

    #[test]
    fn write_error_is_reported_not_retried() {
        let sink = MemSink {
            fail_after: Some(10),
            ..Default::default()
        };
        let rec = start(sink, 1 << 20);
        rec.record_now(&RecordEvent::HostMetric(Default::default()));
        let stats = rec.finalise(FinaliseReason::Signal);
        assert_eq!(stats.reason.as_deref(), Some("error"));
        assert!(stats.error.is_some());
    }
}
