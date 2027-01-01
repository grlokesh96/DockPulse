//! Fixed-capacity ring buffers for sparkline history.

use super::HostSample;

/// Fixed-capacity ring. Pushing past capacity overwrites the oldest value.
#[derive(Debug, Clone, PartialEq)]
pub struct Ring<T> {
    items: Vec<T>,
    head: usize,
    capacity: usize,
}

impl<T> Ring<T> {
    /// Capacity is clamped to at least one slot.
    pub fn with_capacity(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            items: Vec::with_capacity(capacity),
            head: 0,
            capacity,
        }
    }

    pub fn push(&mut self, value: T) {
        if self.items.len() < self.capacity {
            self.items.push(value);
        } else {
            self.items[self.head] = value;
            self.head = (self.head + 1) % self.capacity;
        }
    }

    /// Iterates from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = &T> + '_ {
        let (newer, older) = self.items.split_at(self.head);
        older.iter().chain(newer.iter())
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.head = 0;
    }
}

/// Host sparkline history. Each series holds the last [`HostHistory::CAPACITY`] samples.
#[derive(Debug, Clone, PartialEq)]
pub struct HostHistory {
    pub cpu: Ring<Option<f32>>,
    pub mem: Ring<Option<f32>>,
    pub swap: Ring<Option<f32>>,
    pub net_rx: Ring<Option<f32>>,
    pub net_tx: Ring<Option<f32>>,
}

impl HostHistory {
    pub const CAPACITY: usize = 120;

    pub fn new() -> Self {
        Self::with_capacity(Self::CAPACITY)
    }

    /// History rings sized for `capacity` samples (configurable 10..=600;
    /// the value is clamped by config resolution before it reaches here).
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            cpu: Ring::with_capacity(capacity),
            mem: Ring::with_capacity(capacity),
            swap: Ring::with_capacity(capacity),
            net_rx: Ring::with_capacity(capacity),
            net_tx: Ring::with_capacity(capacity),
        }
    }

    pub fn push(&mut self, sample: &HostSample) {
        self.cpu.push(sample.cpu_pct);
        self.mem.push(sample.mem_pct);
        self.swap.push(sample.swap_pct);
        self.net_rx.push(sample.net_rx_bps);
        self.net_tx.push(sample.net_tx_bps);
    }

    pub fn clear(&mut self) {
        self.cpu.clear();
        self.mem.clear();
        self.swap.clear();
        self.net_rx.clear();
        self.net_tx.clear();
    }
}

impl Default for HostHistory {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_wraps_and_keeps_order() {
        let mut ring = Ring::with_capacity(3);
        for value in 1..=5 {
            ring.push(value);
        }
        assert_eq!(ring.len(), 3);
        assert_eq!(ring.iter().copied().collect::<Vec<_>>(), vec![3, 4, 5]);
    }

    #[test]
    fn ring_with_capacity_one() {
        let mut ring = Ring::with_capacity(1);
        ring.push('a');
        ring.push('b');
        assert_eq!(ring.iter().copied().collect::<Vec<_>>(), vec!['b']);
        assert_eq!(ring.capacity(), 1);
    }

    #[test]
    fn ring_capacity_zero_is_clamped() {
        let mut ring = Ring::with_capacity(0);
        ring.push(7);
        assert_eq!(ring.capacity(), 1);
        assert_eq!(ring.iter().copied().collect::<Vec<_>>(), vec![7]);
    }

    #[test]
    fn history_preserves_none_as_gaps() {
        let mut history = HostHistory::new();
        history.push(&HostSample {
            cpu_pct: Some(10.0),
            ..HostSample::default()
        });
        history.push(&HostSample::default()); // unavailable sample
        history.push(&HostSample {
            cpu_pct: Some(20.0),
            ..HostSample::default()
        });
        let cpu: Vec<Option<f32>> = history.cpu.iter().copied().collect();
        assert_eq!(cpu, [Some(10.0), None, Some(20.0)]);
    }

    #[test]
    fn history_caps_at_configured_samples() {
        let mut history = HostHistory::new();
        let capacities: Vec<usize> = [
            history.cpu.capacity(),
            history.mem.capacity(),
            history.swap.capacity(),
            history.net_rx.capacity(),
            history.net_tx.capacity(),
        ]
        .to_vec();
        assert!(capacities.iter().all(|c| *c == HostHistory::CAPACITY));
        for _ in 0..(HostHistory::CAPACITY * 3) {
            history.push(&HostSample::default());
        }
        assert_eq!(history.cpu.capacity(), HostHistory::CAPACITY);
        assert_eq!(history.cpu.len(), HostHistory::CAPACITY);
        assert_eq!(history.swap.len(), HostHistory::CAPACITY);
    }

    #[test]
    fn empty_history_has_no_samples() {
        let history = HostHistory::new();
        assert!(history.cpu.is_empty());
        assert_eq!(history.cpu.iter().count(), 0);
    }

    #[test]
    fn host_history_is_capped() {
        let mut history = HostHistory::new();
        for _ in 0..(HostHistory::CAPACITY * 2) {
            history.push(&HostSample::default());
        }
        assert_eq!(history.cpu.len(), HostHistory::CAPACITY);
    }
}
