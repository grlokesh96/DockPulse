//! Playback state machine: play, pause, seek, speed, clamped at the
//! end. No I/O except streaming from the attached [`Reader`] in file
//! mode; the caller supplies elapsed milliseconds and applies the
//! envelopes `advance` returns (through the same app reducer as live
//! mode). Seek always lands paused (ADR-0010).

use std::collections::VecDeque;

use crate::record::{
    limits::PLAYBACK_WINDOW_BYTES,
    schema::{approx_bytes, RecordEnvelope, RecordEvent},
};

use super::reader::{IncidentRef, Reader};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Playing,
    Paused,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speed {
    Quarter,
    Half,
    One,
    Two,
    Four,
    Eight,
}

impl Speed {
    const ALL: [Speed; 6] = [
        Speed::Quarter,
        Speed::Half,
        Speed::One,
        Speed::Two,
        Speed::Four,
        Speed::Eight,
    ];

    /// Default demo speed (decided in Phase 01 Task 8).
    pub const DEFAULT: Speed = Speed::Four;

    /// Playback default for recorded files.
    pub const FILE_DEFAULT: Speed = Speed::One;

    pub const fn ratio(self) -> (u64, u64) {
        match self {
            Self::Quarter => (1, 4),
            Self::Half => (1, 2),
            Self::One => (1, 1),
            Self::Two => (2, 1),
            Self::Four => (4, 1),
            Self::Eight => (8, 1),
        }
    }

    /// Parses a CLI speed (`0.25`, `0.5`, `1`, `2`, `4`, `8`).
    pub fn from_value(v: f64) -> Option<Self> {
        match (v * 1000.0).round() as i64 {
            250 => Some(Self::Quarter),
            500 => Some(Self::Half),
            1_000 => Some(Self::One),
            2_000 => Some(Self::Two),
            4_000 => Some(Self::Four),
            8_000 => Some(Self::Eight),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Quarter => "0.25x",
            Self::Half => "0.5x",
            Self::One => "1x",
            Self::Two => "2x",
            Self::Four => "4x",
            Self::Eight => "8x",
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    pub fn faster(self) -> Self {
        Self::ALL[(self.index() + 1).min(Self::ALL.len() - 1)]
    }

    pub fn slower(self) -> Self {
        Self::ALL[self.index().saturating_sub(1)]
    }
}

/// What one `advance` call produced: the envelopes that became due.
#[derive(Debug, Clone, PartialEq)]
pub struct Advance {
    pub applied: Vec<RecordEnvelope>,
    pub moved: bool,
}

enum Source {
    Memory(Vec<RecordEnvelope>),
    File(Reader),
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player")
            .field("source", &match &self.source {
                Source::Memory(events) => format!("memory({} envelopes)", events.len()),
                Source::File(r) => format!("file({})", r.path().display()),
            })
            .field("head_ms", &self.head_ms)
            .field("duration_ms", &self.duration_ms)
            .field("speed", &self.speed)
            .field("state", &self.state)
            .finish()
    }
}

pub struct Player {
    source: Source,
    duration_ms: u64,
    tick_ms: u64,
    base_unix_ms: u64,
    head_ms: u64,
    speed: Speed,
    state: PlayState,
    /// Memory mode: next envelope index not yet applied.
    cursor: usize,
    /// File mode: parsed-but-not-yet-due envelopes (bounded window).
    pending: VecDeque<RecordEnvelope>,
    pending_bytes: usize,
    file_eof: bool,
    playback_error: Option<String>,
    /// Timestamps of last applied envelope, for gap annotation.
    last_applied_t: u64,
    /// `(t_ms where the gap ends, gap length)` for gaps over 3 ticks.
    gaps: Vec<(u64, u64)>,
    incidents: Vec<IncidentRef>,
}

impl Player {
    /// In-memory playback (the embedded demo). Envelopes carry absolute
    /// `seq`/`t_ms`; a leading header envelope supplies the base time.
    pub fn new_memory(events: Vec<RecordEnvelope>, tick_ms: u64, speed: Speed) -> Self {
        let duration_ms = events.iter().map(|e| e.t_ms).max().unwrap_or(0);
        let base_unix_ms = events.iter().find_map(|e| match &e.event {
            RecordEvent::Header(h) => Some(h.recorded_at_ms),
            _ => None,
        }).unwrap_or(0);
        let incidents = events
            .iter()
            .filter_map(|e| match &e.event {
                RecordEvent::Finding(f) => Some(IncidentRef {
                    t_ms: f.first_seen_ms,
                    rule: f.rule.clone(),
                    subject: f.subject.clone(),
                    severity: f.severity.clone(),
                }),
                _ => None,
            })
            .collect();
        Self {
            source: Source::Memory(events),
            duration_ms,
            tick_ms: tick_ms.max(1),
            base_unix_ms,
            head_ms: 0,
            speed,
            state: PlayState::Playing,
            cursor: 0,
            pending: VecDeque::new(),
            pending_bytes: 0,
            file_eof: false,
            playback_error: None,
            last_applied_t: 0,
            gaps: Vec::new(),
            incidents,
        }
    }

    /// File playback. The reader has already validated the file and
    /// built its seek index; playback streams within a bounded window.
    pub fn new_file(reader: Reader, speed: Speed) -> Self {
        let duration_ms = reader.duration_ms();
        let tick_ms = reader.header().tick_ms.max(1);
        let base_unix_ms = reader.header().recorded_at_ms;
        let incidents = reader.incidents().to_vec();
        Self {
            source: Source::File(reader),
            duration_ms,
            tick_ms,
            base_unix_ms,
            head_ms: 0,
            speed,
            state: PlayState::Playing,
            cursor: 0,
            pending: VecDeque::new(),
            pending_bytes: 0,
            file_eof: false,
            playback_error: None,
            last_applied_t: 0,
            gaps: Vec::new(),
            incidents,
        }
    }

    pub const fn head_ms(&self) -> u64 {
        self.head_ms
    }

    pub const fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    pub const fn tick_ms(&self) -> u64 {
        self.tick_ms
    }

    pub const fn base_unix_ms(&self) -> u64 {
        self.base_unix_ms
    }

    /// Recording path in file mode (display only).
    pub fn source_path(&self) -> Option<&std::path::Path> {
        match &self.source {
            Source::File(r) => Some(r.path()),
            Source::Memory(_) => None,
        }
    }

    pub const fn state(&self) -> PlayState {
        self.state
    }

    pub const fn speed(&self) -> Speed {
        self.speed
    }

    pub fn gaps(&self) -> &[(u64, u64)] {
        &self.gaps
    }

    pub fn incidents(&self) -> &[IncidentRef] {
        &self.incidents
    }

    pub fn playback_error(&self) -> Option<&str> {
        self.playback_error.as_deref()
    }

    /// Reader-side sequence-gap count (file mode; 0 for memory).
    pub fn seq_gap_count(&self) -> u64 {
        match &self.source {
            Source::File(r) => r.gap_count(),
            Source::Memory(_) => 0,
        }
    }

    pub fn ignored_kinds(&self) -> u64 {
        match &self.source {
            Source::File(r) => r.ignored_kinds(),
            Source::Memory(_) => 0,
        }
    }

    pub fn truncated(&self) -> bool {
        match &self.source {
            Source::File(r) => r.truncated(),
            Source::Memory(events) => match events.last() {
                Some(e) => match &e.event {
                    RecordEvent::End(end) => end.truncated,
                    _ => true,
                },
                None => true,
            },
        }
    }

    fn note_gap(&mut self, t_ms: u64) {
        let threshold = self.tick_ms.saturating_mul(3);
        if threshold > 0 && t_ms > self.last_applied_t + threshold {
            let gap = (t_ms, t_ms - self.last_applied_t);
            if !self.gaps.contains(&gap) {
                self.gaps.push(gap);
            }
        }
        self.last_applied_t = t_ms;
    }

    /// Moves the playhead by `dt_ms` of wall time at the current speed
    /// and returns the envelopes that became due, in file order.
    /// No-ops unless playing.
    pub fn advance(&mut self, dt_ms: u64) -> Advance {
        if self.state != PlayState::Playing {
            return Advance {
                applied: Vec::new(),
                moved: false,
            };
        }
        let (num, den) = self.speed.ratio();
        let step = dt_ms.saturating_mul(num) / den;
        let old_head = self.head_ms;
        self.head_ms = self.head_ms.saturating_add(step).min(self.duration_ms);
        let moved = self.head_ms != old_head;

        let mut applied = Vec::new();
        match &self.source {
            Source::Memory(events) => {
                let upto = events.partition_point(|e| e.t_ms <= self.head_ms);
                let drained: Vec<RecordEnvelope> =
                    events[self.cursor..upto].to_vec();
                self.cursor = upto;
                for env in drained {
                    self.note_gap(env.t_ms);
                    applied.push(env);
                }
            }
            Source::File(_) => {
                self.fill_pending();
                loop {
                    let due = self
                        .pending
                        .front()
                        .is_some_and(|e| e.t_ms <= self.head_ms);
                    if !due {
                        break;
                    }
                    let env = self.pending.pop_front().expect("front checked");
                    self.pending_bytes = self
                        .pending_bytes
                        .saturating_sub(approx_bytes(&env.event));
                    self.note_gap(env.t_ms);
                    applied.push(env);
                }
            }
        }

        if self.head_ms >= self.duration_ms {
            self.state = PlayState::Ended;
        }
        Advance { applied, moved }
    }

    /// Tops up the file-mode window until the next envelope is beyond
    /// the playhead or the window byte bound is reached.
    fn fill_pending(&mut self) {
        if self.file_eof {
            return;
        }
        let Source::File(reader) = &mut self.source else {
            return;
        };
        loop {
            // Stop once the buffered head is already past the playhead:
            // peeking is impossible without consuming, so instead fill
            // greedily and let `advance` drain only what is due.
            if self.pending_bytes >= PLAYBACK_WINDOW_BYTES {
                break;
            }
            let at_head = self
                .pending
                .back()
                .is_some_and(|e| e.t_ms > self.head_ms);
            if at_head {
                break;
            }
            match reader.next_envelope() {
                Ok(Some(env)) => {
                    self.pending_bytes =
                        self.pending_bytes.saturating_add(approx_bytes(&env.event));
                    self.pending.push_back(env);
                }
                Ok(None) => {
                    self.file_eof = true;
                    break;
                }
                Err(e) => {
                    self.playback_error = Some(e.to_string());
                    self.file_eof = true;
                    break;
                }
            }
        }
    }

    /// Seeks the playhead, landing paused (or ended at the duration).
    /// The caller rebuilds visible state via [`Self::for_each_rebuild`].
    pub fn seek_to(&mut self, t_ms: u64) {
        self.head_ms = t_ms.min(self.duration_ms);
        self.state = if self.head_ms >= self.duration_ms {
            PlayState::Ended
        } else {
            PlayState::Paused
        };
        self.last_applied_t = 0;
        match &mut self.source {
            Source::Memory(events) => {
                self.cursor = events.partition_point(|e| e.t_ms <= self.head_ms);
            }
            Source::File(_) => {
                self.pending.clear();
                self.pending_bytes = 0;
                self.file_eof = false;
            }
        }
    }

    pub fn seek_by(&mut self, delta_ms: i64) {
        let target = if delta_ms >= 0 {
            self.head_ms.saturating_add(delta_ms as u64)
        } else {
            self.head_ms.saturating_sub(delta_ms.unsigned_abs())
        };
        self.seek_to(target);
    }

    pub fn toggle_play(&mut self) {
        match self.state {
            PlayState::Playing => self.state = PlayState::Paused,
            PlayState::Paused => self.state = PlayState::Playing,
            PlayState::Ended => {
                self.seek_to(0);
                self.state = PlayState::Playing;
            }
        }
    }

    pub fn faster(&mut self) {
        self.speed = self.speed.faster();
    }

    pub fn slower(&mut self) {
        self.speed = self.speed.slower();
    }

    pub fn reset_speed(&mut self) {
        self.speed = Speed::One;
    }

    /// Streams every envelope from the seek baseline through the
    /// playhead (used to rebuild state identically after a seek).
    /// Memory mode replays the slice; file mode seeks the reader to
    /// its inventory baseline and streams, buffering the first
    /// beyond-head envelope for continued playback.
    pub fn for_each_rebuild<F>(&mut self, mut f: F)
    where
        F: FnMut(&RecordEnvelope),
    {
        self.last_applied_t = 0;
        if matches!(self.source, Source::Memory(_)) {
            let (upto, slice) = match &self.source {
                Source::Memory(events) => {
                    let upto = events.partition_point(|e| e.t_ms <= self.head_ms);
                    (upto, events[..upto].to_vec())
                }
                Source::File(_) => (0, Vec::new()),
            };
            self.cursor = upto;
            for env in &slice {
                self.note_gap(env.t_ms);
                f(env);
            }
            return;
        }

        // File mode: seek to the inventory baseline, then stream in
        // bounded chunks (applying each chunk after releasing the
        // reader borrow). The first beyond-head envelope is buffered
        // for continued playback.
        self.pending.clear();
        self.pending_bytes = 0;
        self.file_eof = false;
        let seek_result = match &mut self.source {
            Source::File(r) => r.seek_for_rebuild(self.head_ms),
            Source::Memory(_) => unreachable!("memory handled above"),
        };
        if let Err(e) = seek_result {
            self.playback_error = Some(e.to_string());
            return;
        }
        'outer: loop {
            let mut chunk: Vec<RecordEnvelope> = Vec::new();
            let mut beyond: Option<RecordEnvelope> = None;
            let mut hit_end_or_eof = false;
            let mut read_err: Option<String> = None;
            {
                let Source::File(reader) = &mut self.source else {
                    unreachable!("file source checked above")
                };
                for _ in 0..1024 {
                    match reader.next_envelope() {
                        Ok(Some(env)) => {
                            if env.t_ms > self.head_ms {
                                beyond = Some(env);
                                break;
                            }
                            let is_end = matches!(env.event, RecordEvent::End(_));
                            chunk.push(env);
                            if is_end {
                                hit_end_or_eof = true;
                                break;
                            }
                        }
                        Ok(None) => {
                            hit_end_or_eof = true;
                            break;
                        }
                        Err(e) => {
                            read_err = Some(e.to_string());
                            break;
                        }
                    }
                }
            }
            let has_beyond = beyond.is_some();
            if let Some(env) = &beyond {
                self.pending_bytes =
                    self.pending_bytes.saturating_add(approx_bytes(&env.event));
            }
            if let Some(env) = beyond {
                self.pending.push_back(env);
            }
            for env in &chunk {
                self.note_gap(env.t_ms);
                f(env);
            }
            if let Some(e) = read_err {
                self.playback_error = Some(e);
                self.file_eof = true;
                break 'outer;
            }
            if hit_end_or_eof || has_beyond || chunk.is_empty() {
                if hit_end_or_eof {
                    self.file_eof = true;
                }
                break 'outer;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::schema::HostMetricBody;

    fn script(times: &[u64]) -> Vec<RecordEnvelope> {
        times
            .iter()
            .enumerate()
            .map(|(i, &t_ms)| RecordEnvelope {
                seq: i as u64 + 1,
                t_ms,
                event: RecordEvent::HostMetric(HostMetricBody::default()),
            })
            .collect()
    }

    fn player(times: &[u64]) -> Player {
        Player::new_memory(script(times), 1_000, Speed::One)
    }

    #[test]
    fn player_seek_lands_paused() {
        let mut p = player(&[0, 1_000, 2_000, 3_000]);
        p.seek_to(1_500);
        assert_eq!(p.state(), PlayState::Paused);
        assert_eq!(p.head_ms(), 1_500);
        assert!(
            !p.advance(10_000).moved,
            "paused players do not advance"
        );
    }

    #[test]
    fn player_clamps_at_end() {
        let mut p = Player::new_memory(script(&[0, 1_000, 2_000]), 1_000, Speed::Eight);
        p.advance(10_000);
        assert_eq!(p.head_ms(), 2_000);
        assert_eq!(p.state(), PlayState::Ended);
        p.seek_by(60_000);
        assert_eq!(p.head_ms(), 2_000);
        assert_eq!(p.state(), PlayState::Ended);
    }

    #[test]
    fn speed_doubling_halves_ticks_needed() {
        let ticks_to_reach = |speed: Speed| {
            let mut p = Player::new_memory(script(&[0, 10_000]), 1_000, speed);
            let mut ticks = 0;
            while p.head_ms() < 10_000 {
                p.advance(100);
                ticks += 1;
            }
            ticks
        };
        assert_eq!(ticks_to_reach(Speed::One), 100);
        assert_eq!(ticks_to_reach(Speed::Two), 50);
    }

    #[test]
    fn advance_reports_each_event_exactly_once() {
        let mut p = player(&[0, 500, 1_000]);
        let first = p.advance(0);
        assert_eq!(first.applied.len(), 1, "the event at t=0 is due immediately");
        assert_eq!(first.applied[0].seq, 1);
        let second = p.advance(600);
        assert_eq!(second.applied.len(), 1);
        assert_eq!(second.applied[0].seq, 2);
        let third = p.advance(600);
        assert_eq!(third.applied.len(), 1);
        assert_eq!(third.applied[0].seq, 3);
        assert!(p.advance(600).applied.is_empty());
    }

    #[test]
    fn speed_steps_are_bounded() {
        assert_eq!(Speed::Eight.faster(), Speed::Eight);
        assert_eq!(Speed::Quarter.slower(), Speed::Quarter);
        assert_eq!(Speed::DEFAULT.label(), "4x");
        assert_eq!(Speed::from_value(0.25), Some(Speed::Quarter));
        assert_eq!(Speed::from_value(3.0), None);
    }

    #[test]
    fn seek_then_rebuild_replays_prefix_in_order() {
        let mut p = player(&[0, 1_000, 2_000, 3_000]);
        p.seek_to(2_500);
        let mut seen = Vec::new();
        p.for_each_rebuild(|e| seen.push(e.t_ms));
        assert_eq!(seen, vec![0, 1_000, 2_000]);
    }

    #[test]
    fn toggle_from_ended_restarts_playing() {
        let mut p = player(&[0, 1_000]);
        p.advance(10_000);
        assert_eq!(p.state(), PlayState::Ended);
        p.toggle_play();
        assert_eq!(p.state(), PlayState::Playing);
        assert_eq!(p.head_ms(), 0);
    }
}
