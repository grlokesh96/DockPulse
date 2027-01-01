//! Metric value types and bounded history buffers.
//!
//! Phase 01 only defines the shapes; real host and engine collection arrives in
//! later phases. Values are `Option` so "not available" is never shown as zero.

pub mod history;

/// One host-level sample. `None` means the metric is unavailable.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostSample {
    pub cpu_pct: Option<f32>,
    pub mem_pct: Option<f32>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub net_rx_bps: Option<f32>,
    pub net_tx_bps: Option<f32>,
}
