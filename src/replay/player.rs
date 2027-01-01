//! Playback state machine: play, pause, seek, speed, clamped at the end.
//! No I/O, no clock reads. The caller supplies elapsed milliseconds.

use std::ops::Range;

use super::ScriptEvent;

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

/// What one `advance` call did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Indices of script events that became due, in order.
    pub range: Range<usize>,
    /// Whether the playhead moved.
    pub moved: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Player {
    events: Vec<ScriptEvent>,
    duration_ms: u64,
    head_ms: u64,
    /// Number of events with `t_ms <= head_ms`.
    cursor: usize,
    speed: Speed,
    state: PlayState,
}

impl Player {
    /// Starts playing from the beginning at the default speed.
    pub fn new(events: Vec<ScriptEvent>) -> Self {
        let duration_ms = events.last().map_or(0, |event| event.t_ms);
        // Nothing is applied yet: the first `advance` reports the t=0 events.
        Self {
            events,
            duration_ms,
            head_ms: 0,
            cursor: 0,
            speed: Speed::DEFAULT,
            state: PlayState::Playing,
        }
    }

    pub fn events(&self) -> &[ScriptEvent] {
        &self.events
    }

    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    pub fn head_ms(&self) -> u64 {
        self.head_ms
    }

    pub fn state(&self) -> PlayState {
        self.state
    }

    pub fn speed(&self) -> Speed {
        self.speed
    }

    /// Index of the latest event at or before the playhead.
    pub fn current_index(&self) -> Option<usize> {
        self.cursor.checked_sub(1)
    }

    fn upto(&self, t_ms: u64) -> usize {
        self.events.partition_point(|event| event.t_ms <= t_ms)
    }

    /// Moves the playhead by `dt_ms` of real time scaled by the speed.
    pub fn advance(&mut self, dt_ms: u64) -> Step {
        let previous_cursor = self.cursor;
        if self.state != PlayState::Playing {
            return Step {
                range: previous_cursor..previous_cursor,
                moved: false,
            };
        }

        let (num, den) = self.speed.ratio();
        let scaled = dt_ms.saturating_mul(num) / den;
        let next_head = self.head_ms.saturating_add(scaled).min(self.duration_ms);
        let moved = next_head != self.head_ms;
        self.head_ms = next_head;
        self.cursor = self.upto(self.head_ms);
        if self.head_ms >= self.duration_ms {
            self.state = PlayState::Ended;
        }

        Step {
            range: previous_cursor..self.cursor,
            moved,
        }
    }

    /// Jumps to `t_ms` (clamped) and pauses. Reaching the end marks the player `Ended`.
    pub fn seek_to(&mut self, t_ms: u64) {
        self.head_ms = t_ms.min(self.duration_ms);
        self.cursor = self.upto(self.head_ms);
        self.state = if self.head_ms >= self.duration_ms {
            PlayState::Ended
        } else {
            PlayState::Paused
        };
    }

    pub fn seek_by(&mut self, delta_ms: i64) {
        let target = if delta_ms.is_negative() {
            self.head_ms.saturating_sub(delta_ms.unsigned_abs())
        } else {
            self.head_ms.saturating_add(delta_ms.unsigned_abs())
        };
        self.seek_to(target);
    }

    /// Play/pause. From `Ended`, restarts at the beginning.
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::HostSample;
    use crate::replay::Snapshot;

    fn script(times: &[u64]) -> Vec<ScriptEvent> {
        times
            .iter()
            .map(|&t_ms| ScriptEvent {
                t_ms,
                snapshot: Snapshot {
                    host: HostSample::default(),
                    containers: Vec::new(),
                    logs: Vec::new(),
                    findings: Vec::new(),
                },
            })
            .collect()
    }

    #[test]
    fn player_seek_lands_paused() {
        let mut player = Player::new(script(&[0, 1_000, 2_000, 3_000]));
        player.seek_to(1_500);
        assert_eq!(player.state(), PlayState::Paused);
        assert_eq!(player.current_index(), Some(1));
        assert!(
            !player.advance(10_000).moved,
            "paused players do not advance"
        );
    }

    #[test]
    fn player_clamps_at_end() {
        let mut player = Player::new(script(&[0, 1_000, 2_000]));
        player.set_speed_for_test(Speed::Eight);
        player.advance(10_000);
        assert_eq!(player.head_ms(), 2_000);
        assert_eq!(player.state(), PlayState::Ended);
        player.seek_by(60_000);
        assert_eq!(player.head_ms(), 2_000);
        assert_eq!(player.state(), PlayState::Ended);
    }

    #[test]
    fn speed_doubling_halves_ticks_needed() {
        let ticks_to_reach = |speed: Speed| {
            let mut player = Player::new(script(&[0, 10_000]));
            player.set_speed_for_test(speed);
            let mut ticks = 0;
            while player.head_ms() < 10_000 {
                player.advance(100);
                ticks += 1;
            }
            ticks
        };
        assert_eq!(ticks_to_reach(Speed::One), 100);
        assert_eq!(ticks_to_reach(Speed::Two), 50);
    }

    #[test]
    fn advance_reports_each_event_exactly_once() {
        let mut player = Player::new(script(&[0, 500, 1_000]));
        player.set_speed_for_test(Speed::One);
        let first = player.advance(0);
        assert_eq!(first.range, 0..1, "the event at t=0 is due immediately");
        let second = player.advance(600);
        assert_eq!(second.range, 1..2);
        let third = player.advance(600);
        assert_eq!(third.range, 2..3);
    }

    #[test]
    fn speed_steps_are_bounded() {
        assert_eq!(Speed::Eight.faster(), Speed::Eight);
        assert_eq!(Speed::Quarter.slower(), Speed::Quarter);
        assert_eq!(Speed::DEFAULT.label(), "4x");
    }

    impl Player {
        fn set_speed_for_test(&mut self, speed: Speed) {
            self.speed = speed;
        }
    }
}
