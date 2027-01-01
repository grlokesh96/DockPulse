//! Bounded, validating recording reader (INCIDENT-REPLAY §4).
//!
//! Recordings are untrusted input. Opening a file validates the header,
//! then streams the whole file once to build a bounded seek index plus
//! metadata (duration, sequence gaps, ignored kinds, incidents,
//! truncation) — the event payloads themselves are discarded, so
//! incident listing never loads the file into memory. Playback then
//! streams events from byte offsets, holding at most a small window.
//!
//! Corrupt middle lines are fatal ([`ReplayError::CorruptLine`] with the
//! 1-based line number); a truncated tail (partial last line and/or a
//! missing `end` line) loads with `truncated: true` instead.

use std::{
    fmt,
    fs::File,
    io::{self, BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use crate::record::{
    limits::{INDEX_CAP, INDEX_EVENTS, INDEX_INTERVAL_MS, MAX_LINE_BYTES, SCHEMA},
    schema::{self, HeaderBody, ParseError, RecordEnvelope, RecordEvent},
};

/// Playback-window incident cap kept from the index scan.
const INCIDENT_CAP: usize = 10_000;
/// Sequence gaps kept verbatim (counts are always exact; the list is
/// capped so a pathological file cannot grow memory without bound).
const GAP_CAP: usize = 10_000;

/// Why a recording could not be opened or streamed.
#[derive(Debug)]
pub enum ReplayError {
    Io(io::Error),
    /// First line missing, unparseable, not UTF-8, or not a header.
    BadHeader(String),
    /// Header names a schema this build does not read.
    UnsupportedVersion {
        schema: String,
    },
    /// A line in the middle of the file failed validation. Fatal.
    CorruptLine {
        line: u64,
        offset: u64,
        message: String,
    },
    /// The file ends mid-line (no `end` line either). Retained for API
    /// completeness; streaming surfaces this as `truncated` instead.
    TruncatedTail {
        line: u64,
    },
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "cannot read recording: {e}"),
            Self::BadHeader(m) => write!(f, "invalid recording header: {m}"),
            Self::UnsupportedVersion { schema } => write!(
                f,
                "recording uses schema {schema}; this build supports {SCHEMA}"
            ),
            Self::CorruptLine {
                line,
                offset,
                message,
            } => write!(
                f,
                "corrupt recording at line {line} (byte {offset}): {message}"
            ),
            Self::TruncatedTail { line } => write!(f, "recording truncated at line {line}"),
        }
    }
}

impl std::error::Error for ReplayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for ReplayError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// One seek-index entry: playback can resume at `offset` and rebuild
/// state from the most recent inventory at or before this point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexEntry {
    pub t_ms: u64,
    pub offset: u64,
    /// Last accepted seq before `offset`.
    pub seq_before: u64,
    pub line_no: u64,
    /// Offset of the most recent inventory at/before this entry
    /// (the first data line when none seen yet).
    pub inv_offset: u64,
    pub inv_seq_before: u64,
    pub inv_t_ms: u64,
    pub inv_line_no: u64,
}

/// A `seq` discontinuity found during the scan (dropped events).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeqGap {
    pub expected: u64,
    pub found: u64,
    pub t_ms: u64,
}

/// One recorded finding, indexed for incident listing/navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncidentRef {
    pub t_ms: u64,
    pub rule: String,
    pub subject: String,
    pub severity: String,
}

enum LineRead {
    Line(Vec<u8>, bool),
    Oversized,
    Eof,
}

/// Reads one LF-terminated line with a hard size cap. The returned bytes
/// exclude the LF; the bool reports whether an LF was present.
fn read_bounded_line(br: &mut BufReader<File>) -> io::Result<LineRead> {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let chunk = br.fill_buf()?;
        if chunk.is_empty() {
            return Ok(if buf.is_empty() {
                LineRead::Eof
            } else {
                LineRead::Line(buf, false)
            });
        }
        match chunk.iter().position(|&b| b == b'\n') {
            Some(pos) => {
                buf.extend_from_slice(&chunk[..pos]);
                let consumed = pos + 1;
                br.consume(consumed);
                if buf.len() > MAX_LINE_BYTES {
                    return Ok(LineRead::Oversized);
                }
                return Ok(LineRead::Line(buf, true));
            }
            None => {
                buf.extend_from_slice(chunk);
                let consumed = chunk.len();
                br.consume(consumed);
                if buf.len() > MAX_LINE_BYTES {
                    // Keep consuming to the newline/EOF is unnecessary:
                    // oversized is fatal corruption for the whole file.
                    return Ok(LineRead::Oversized);
                }
            }
        }
    }
}

/// Validating recording reader with a bounded seek index.
#[derive(Debug)]
pub struct Reader {
    path: PathBuf,
    header: HeaderBody,
    header_end_offset: u64,
    index: Vec<IndexEntry>,
    duration_ms: u64,
    total_events: u64,
    gaps: Vec<SeqGap>,
    gap_total: u64,
    ignored_kinds: u64,
    nonmonotonic: u64,
    truncated: bool,
    /// The file ends mid-line (subset of `truncated`); distinguishes a
    /// cut tail (`Completeness::Truncated`) from clean lines that
    /// simply lack an `end` record (`Completeness::MissingEnd`).
    tail_truncated: bool,
    end_reason: Option<String>,
    incidents: Vec<IncidentRef>,
    final_last_seq: u64,
    // Streaming state.
    br: BufReader<File>,
    pos: u64,
    line_no: u64,
    seq_before: u64,
    eof: bool,
}

impl Reader {
    /// Opens and validates a recording, building the seek index.
    /// Header problems and corrupt lines are errors here (exit-2 class
    /// for the CLI); a truncated tail is reported, not fatal.
    pub fn open(path: &Path) -> Result<Self, ReplayError> {
        let file = File::open(path).map_err(ReplayError::Io)?;
        let mut br = BufReader::with_capacity(64 * 1024, file);

        // --- Header line -------------------------------------------------
        let (header, header_env_seq, header_len) = match read_bounded_line(&mut br)? {
            LineRead::Eof => {
                return Err(ReplayError::BadHeader("empty recording file".to_owned()));
            }
            LineRead::Oversized => {
                return Err(ReplayError::BadHeader(
                    "header line exceeds the 1 MiB limit".to_owned(),
                ));
            }
            LineRead::Line(bytes, had_newline) => {
                let line = String::from_utf8(bytes)
                    .map_err(|_| ReplayError::BadHeader("header line is not UTF-8".to_owned()))?;
                let len = line.len() as u64 + u64::from(had_newline);
                match schema::parse_line(&line) {
                    Ok(env) => match env.event {
                        RecordEvent::Header(h) => {
                            if h.schema != SCHEMA {
                                return Err(ReplayError::UnsupportedVersion { schema: h.schema });
                            }
                            (h, env.seq, len)
                        }
                        _ => {
                            return Err(ReplayError::BadHeader(
                                "first line is not a header".to_owned(),
                            ));
                        }
                    },
                    Err(ParseError::UnsupportedVersion(v)) => {
                        let schema_name = schema::peek_schema(&line)
                            .unwrap_or_else(|| format!("dockpulse.record/{v}"));
                        return Err(ReplayError::UnsupportedVersion {
                            schema: schema_name,
                        });
                    }
                    Err(ParseError::UnknownKind { .. }) => {
                        return Err(ReplayError::BadHeader(
                            "first line is not a header".to_owned(),
                        ));
                    }
                    Err(ParseError::Corrupt(m)) => {
                        return Err(ReplayError::BadHeader(m));
                    }
                }
            }
        };

        // --- Index scan ---------------------------------------------------
        let mut index: Vec<IndexEntry> = Vec::new();
        let mut gaps: Vec<SeqGap> = Vec::new();
        let mut gap_total: u64 = 0;
        let mut ignored_kinds: u64 = 0;
        let mut nonmonotonic: u64 = 0;
        let mut total_events: u64 = 0;
        let mut duration_ms: u64 = 0;
        let mut end_reason: Option<String> = None;
        let mut incidents: Vec<IncidentRef> = Vec::new();
        let mut tail_truncated = false;

        let mut offset = header_len;
        let mut line_no: u64 = 2;
        let mut expected_seq = header_env_seq + 1;
        let mut last_seq = header_env_seq;
        let mut prev_t: u64 = 0;
        // Inventory baseline starts at the first data line.
        let mut inv_offset = header_len;
        let mut inv_seq_before = header_env_seq;
        let mut inv_t_ms: u64 = 0;
        let mut inv_line_no: u64 = 2;
        let mut last_entry_t: Option<u64> = None;
        let mut since_entry: u64 = 0;

        loop {
            let line_start = offset;
            let raw = match read_bounded_line(&mut br)? {
                LineRead::Eof => break,
                LineRead::Oversized => {
                    return Err(ReplayError::CorruptLine {
                        line: line_no,
                        offset: line_start,
                        message: "line exceeds the 1 MiB limit".to_owned(),
                    });
                }
                LineRead::Line(bytes, had_newline) => {
                    offset += bytes.len() as u64 + u64::from(had_newline);
                    (bytes, had_newline)
                }
            };
            let (bytes, had_newline) = raw;
            let is_tail = !had_newline;
            let line = match String::from_utf8(bytes) {
                Ok(s) => s,
                Err(_) => {
                    if is_tail {
                        tail_truncated = true;
                        break;
                    }
                    return Err(ReplayError::CorruptLine {
                        line: line_no,
                        offset: line_start,
                        message: "line is not UTF-8".to_owned(),
                    });
                }
            };

            // Envelope-level accounting shared by known/unknown kinds.
            let (seq, t_ms, parse_result) = match schema::parse_line(&line) {
                Ok(env) => (env.seq, env.t_ms, Ok(env.event)),
                Err(ParseError::UnknownKind { seq, t_ms, .. }) => (
                    seq,
                    t_ms,
                    Err(ParseError::UnknownKind {
                        kind: "unknown".to_owned(),
                        seq,
                        t_ms,
                    }),
                ),
                Err(e) => {
                    if is_tail {
                        tail_truncated = true;
                        break;
                    }
                    let message = match e {
                        ParseError::Corrupt(m) => m,
                        ParseError::UnsupportedVersion(v) => {
                            format!("unsupported record version {v}")
                        }
                        ParseError::UnknownKind { .. } => "unknown kind".to_owned(),
                    };
                    return Err(ReplayError::CorruptLine {
                        line: line_no,
                        offset: line_start,
                        message,
                    });
                }
            };

            let seq_before_this = last_seq;
            if seq <= last_seq {
                return Err(ReplayError::CorruptLine {
                    line: line_no,
                    offset: line_start,
                    message: "duplicate or out-of-order seq".to_owned(),
                });
            }
            if seq > expected_seq {
                gap_total += 1;
                if gaps.len() < GAP_CAP {
                    gaps.push(SeqGap {
                        expected: expected_seq,
                        found: seq,
                        t_ms,
                    });
                }
            }
            expected_seq = seq + 1;
            last_seq = seq;
            if t_ms < prev_t {
                nonmonotonic += 1;
            }
            prev_t = t_ms;
            duration_ms = duration_ms.max(t_ms);
            total_events += 1;

            match parse_result {
                Ok(RecordEvent::Inventory(_)) => {
                    inv_offset = line_start;
                    inv_seq_before = seq_before_this;
                    inv_t_ms = t_ms;
                    inv_line_no = line_no;
                }
                Ok(RecordEvent::Header(_)) => {
                    return Err(ReplayError::CorruptLine {
                        line: line_no,
                        offset: line_start,
                        message: "duplicate header".to_owned(),
                    });
                }
                Ok(RecordEvent::Finding(f)) => {
                    if incidents.len() < INCIDENT_CAP {
                        incidents.push(IncidentRef {
                            t_ms: f.first_seen_ms,
                            rule: f.rule,
                            subject: f.subject,
                            severity: f.severity,
                        });
                    }
                }
                Ok(RecordEvent::End(e)) => {
                    end_reason = Some(e.reason);
                }
                Ok(_) => {}
                Err(ParseError::UnknownKind { .. }) => {
                    ignored_kinds += 1;
                }
                Err(_) => unreachable!("handled above"),
            }

            let due_entry = index.len() < INDEX_CAP
                && match last_entry_t {
                    None => true,
                    Some(last) => {
                        t_ms.saturating_sub(last) >= INDEX_INTERVAL_MS
                            || since_entry >= INDEX_EVENTS
                    }
                };
            if due_entry {
                index.push(IndexEntry {
                    t_ms,
                    offset: line_start,
                    seq_before: seq_before_this,
                    line_no,
                    inv_offset,
                    inv_seq_before,
                    inv_t_ms,
                    inv_line_no,
                });
                last_entry_t = Some(t_ms);
                since_entry = 0;
            } else {
                since_entry += 1;
            }
            line_no += 1;
        }

        let truncated = tail_truncated || end_reason.is_none();
        let final_last_seq = last_seq;

        // Rewind streaming to the first data line.
        br.seek(SeekFrom::Start(header_len))
            .map_err(ReplayError::Io)?;

        Ok(Self {
            path: path.to_path_buf(),
            header,
            header_end_offset: header_len,
            index,
            duration_ms,
            total_events,
            gaps,
            gap_total,
            ignored_kinds,
            nonmonotonic,
            truncated,
            tail_truncated,
            end_reason,
            incidents,
            final_last_seq,
            br,
            pos: header_len,
            line_no: 2,
            seq_before: header_env_seq,
            eof: false,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub const fn header(&self) -> &HeaderBody {
        &self.header
    }

    pub const fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    /// Data lines after the header (known + unknown kinds).
    pub const fn total_events(&self) -> u64 {
        self.total_events
    }

    pub fn gaps(&self) -> &[SeqGap] {
        &self.gaps
    }

    pub const fn gap_count(&self) -> u64 {
        self.gap_total
    }

    pub const fn ignored_kinds(&self) -> u64 {
        self.ignored_kinds
    }

    pub const fn nonmonotonic(&self) -> u64 {
        self.nonmonotonic
    }

    pub const fn truncated(&self) -> bool {
        self.truncated
    }

    /// True when the file ends with a partial final line.
    pub const fn tail_truncated(&self) -> bool {
        self.tail_truncated
    }

    pub fn end_reason(&self) -> Option<&str> {
        self.end_reason.as_deref()
    }

    pub fn incidents(&self) -> &[IncidentRef] {
        &self.incidents
    }

    pub const fn final_last_seq(&self) -> u64 {
        self.final_last_seq
    }

    pub fn index(&self) -> &[IndexEntry] {
        &self.index
    }

    /// Repositions streaming to an absolute byte offset (seek support).
    /// `seq_before`/`line_no` describe the line at `offset`.
    pub fn seek_to_offset(
        &mut self,
        offset: u64,
        seq_before: u64,
        line_no: u64,
    ) -> Result<(), ReplayError> {
        self.br.seek(SeekFrom::Start(offset))?;
        self.pos = offset;
        self.seq_before = seq_before;
        self.line_no = line_no;
        self.eof = false;
        Ok(())
    }

    /// Positions at the inventory baseline for rebuilding state at
    /// `target_ms` and returns that baseline's `t_ms`. Events from the
    /// baseline through the target rebuild the exact playback state.
    pub fn seek_for_rebuild(&mut self, target_ms: u64) -> Result<u64, ReplayError> {
        if self.index.is_empty() {
            self.seek_to_offset(self.header_end_offset, self.header.first_seq, 2)?;
            return Ok(0);
        }
        let past = self.index.partition_point(|e| e.t_ms <= target_ms);
        let entry = &self.index[past.saturating_sub(1)];
        let (off, before, line, inv_t) = (
            entry.inv_offset,
            entry.inv_seq_before,
            entry.inv_line_no,
            entry.inv_t_ms,
        );
        self.seek_to_offset(off, before, line)?;
        Ok(inv_t)
    }

    /// Streams the next playable envelope. Unknown kinds are skipped
    /// internally (counted in [`Self::ignored_kinds`] during the scan;
    /// playback skips without recounting the precomputed total).
    /// Returns `None` at EOF or at the `end` line's successor.
    pub fn next_envelope(&mut self) -> Result<Option<RecordEnvelope>, ReplayError> {
        if self.eof {
            return Ok(None);
        }
        loop {
            let line_start = self.pos;
            let current_line = self.line_no;
            let (bytes, had_newline) = match read_bounded_line(&mut self.br)? {
                LineRead::Eof => {
                    self.eof = true;
                    return Ok(None);
                }
                LineRead::Oversized => {
                    return Err(ReplayError::CorruptLine {
                        line: current_line,
                        offset: line_start,
                        message: "line exceeds the 1 MiB limit".to_owned(),
                    });
                }
                LineRead::Line(bytes, had_newline) => {
                    self.pos += bytes.len() as u64 + u64::from(had_newline);
                    (bytes, had_newline)
                }
            };
            let line = match String::from_utf8(bytes) {
                Ok(s) => s,
                Err(_) => {
                    if !had_newline {
                        self.eof = true;
                        return Ok(None);
                    }
                    return Err(ReplayError::CorruptLine {
                        line: current_line,
                        offset: line_start,
                        message: "line is not UTF-8".to_owned(),
                    });
                }
            };
            match schema::parse_line(&line) {
                Ok(env) => {
                    self.line_no += 1;
                    if env.seq <= self.seq_before {
                        return Err(ReplayError::CorruptLine {
                            line: current_line,
                            offset: line_start,
                            message: "duplicate or out-of-order seq".to_owned(),
                        });
                    }
                    self.seq_before = env.seq;
                    let is_end = matches!(env.event, RecordEvent::End(_));
                    if is_end {
                        self.eof = true;
                    }
                    return Ok(Some(env));
                }
                Err(ParseError::UnknownKind { seq, .. }) => {
                    self.line_no += 1;
                    self.seq_before = self.seq_before.max(seq);
                    continue;
                }
                Err(ParseError::Corrupt(m)) => {
                    if !had_newline {
                        self.eof = true;
                        return Ok(None);
                    }
                    return Err(ReplayError::CorruptLine {
                        line: current_line,
                        offset: line_start,
                        message: m,
                    });
                }
                Err(ParseError::UnsupportedVersion(v)) => {
                    return Err(ReplayError::CorruptLine {
                        line: current_line,
                        offset: line_start,
                        message: format!("unsupported record version {v}"),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{RecordEvent, schema};
    use std::io::Write as _;

    fn write_file(name: &str, lines: &[String]) -> PathBuf {
        let dir = std::env::temp_dir().join("dockpulse-reader-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let mut f = std::fs::File::create(&path).unwrap();
        for line in lines {
            writeln!(f, "{line}").unwrap();
        }
        path
    }

    fn header_line() -> String {
        schema::to_line(
            1,
            0,
            &RecordEvent::Header(HeaderBody {
                schema: SCHEMA.to_owned(),
                tool_version: "test".to_owned(),
                recorded_at_ms: 1_700_000_000_000,
                tick_ms: 100,
                first_seq: 1,
                options: crate::record::HeaderOptions {
                    include_logs: false,
                    stats_every: 1_000,
                    max_bytes: 1 << 20,
                },
                host: Default::default(),
            }),
        )
        .unwrap()
    }

    fn host_line(seq: u64, t: u64) -> String {
        schema::to_line(
            seq,
            t,
            &RecordEvent::HostMetric(schema::HostMetricBody {
                cpu_pct: Some(10.0),
                ..Default::default()
            }),
        )
        .unwrap()
    }

    fn end_line(seq: u64, t: u64) -> String {
        schema::to_line(
            seq,
            t,
            &RecordEvent::End(schema::EndBody {
                reason: "duration".to_owned(),
                last_seq: seq - 1,
                events: seq - 2,
                dropped_total: 0,
                truncated: false,
            }),
        )
        .unwrap()
    }

    #[test]
    fn clean_file_opens_with_metadata() {
        let path = write_file(
            "clean.jsonl",
            &[
                header_line(),
                host_line(2, 0),
                host_line(3, 100),
                end_line(4, 100),
            ],
        );
        let r = Reader::open(&path).unwrap();
        assert!(!r.truncated());
        assert_eq!(r.duration_ms(), 100);
        assert_eq!(r.gap_count(), 0);
        assert_eq!(r.end_reason(), Some("duration"));
    }

    #[test]
    fn missing_end_is_truncated_not_fatal() {
        let path = write_file("no-end.jsonl", &[header_line(), host_line(2, 0)]);
        let r = Reader::open(&path).unwrap();
        assert!(r.truncated());
        assert_eq!(r.end_reason(), None);
    }

    #[test]
    fn corrupt_middle_line_is_fatal_with_line_number() {
        let path = write_file(
            "corrupt.jsonl",
            &[
                header_line(),
                host_line(2, 0),
                "{\"v\":1,\"seq\":3,\"t_ms\":100,\"kind\":\"host_metric\",".to_owned(),
                host_line(4, 200),
                end_line(5, 200),
            ],
        );
        match Reader::open(&path) {
            Err(ReplayError::CorruptLine { line, .. }) => assert_eq!(line, 3),
            other => panic!("expected CorruptLine at line 3, got {other:?}"),
        }
    }

    #[test]
    fn partial_tail_loads_as_truncated() {
        let dir = std::env::temp_dir().join("dockpulse-reader-tests");
        let path = dir.join("partial.jsonl");
        {
            let mut f = std::fs::File::create(&path).unwrap();
            writeln!(f, "{}", header_line()).unwrap();
            writeln!(f, "{}", host_line(2, 0)).unwrap();
            write!(f, "{{\"v\":1,\"seq\":3,\"t_ms\":100,\"kind\":\"host_me").unwrap();
        }
        let r = Reader::open(&path).unwrap();
        assert!(r.truncated());
        assert_eq!(r.duration_ms(), 0);
    }

    #[test]
    fn future_schema_header_is_rejected_with_name() {
        let mut line = header_line();
        line = line.replace(SCHEMA, "dockpulse.record/2");
        let path = write_file("future.jsonl", &[line]);
        match Reader::open(&path) {
            Err(ReplayError::UnsupportedVersion { schema }) => {
                assert_eq!(schema, "dockpulse.record/2");
            }
            other => panic!("expected UnsupportedVersion, got {other:?}"),
        }
    }

    #[test]
    fn garbage_first_line_is_bad_header() {
        let path = write_file("garbage.jsonl", &["not json at all".to_owned()]);
        assert!(matches!(
            Reader::open(&path),
            Err(ReplayError::BadHeader(_))
        ));
    }

    #[test]
    fn seq_gap_and_unknown_kind_are_counted() {
        let unknown = r#"{"v":1,"seq":3,"t_ms":100,"kind":"from_the_future","x":1}"#.to_owned();
        let path = write_file(
            "gaps.jsonl",
            &[
                header_line(),
                host_line(2, 0),
                unknown,
                host_line(5, 200),
                end_line(6, 200),
            ],
        );
        let r = Reader::open(&path).unwrap();
        assert_eq!(r.ignored_kinds(), 1);
        assert_eq!(r.gap_count(), 1, "seq 4 never arrived");
        assert_eq!(r.gaps()[0].expected, 4);
        assert_eq!(r.gaps()[0].found, 5);
    }

    #[test]
    fn duplicate_seq_is_corrupt() {
        let path = write_file(
            "dup.jsonl",
            &[
                header_line(),
                host_line(2, 0),
                host_line(2, 100),
                end_line(3, 100),
            ],
        );
        assert!(matches!(
            Reader::open(&path),
            Err(ReplayError::CorruptLine { .. })
        ));
    }

    #[test]
    fn streaming_yields_envelopes_then_none() {
        let path = write_file(
            "stream.jsonl",
            &[
                header_line(),
                host_line(2, 0),
                host_line(3, 100),
                end_line(4, 100),
            ],
        );
        let mut r = Reader::open(&path).unwrap();
        let mut seen = Vec::new();
        while let Some(env) = r.next_envelope().unwrap() {
            seen.push(env.seq);
        }
        assert_eq!(seen, vec![2, 3, 4]);
        assert!(r.next_envelope().unwrap().is_none());
    }
}
