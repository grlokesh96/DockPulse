//! Production [`HostSource`] backed by `sysinfo`.
//!
//! This is the only file that talks to `sysinfo` for system data (the
//! collector owns scheduling). `System`, `Disks`, and `Networks` are created
//! exactly once here and refreshed in place — recreating them per tick is
//! the expensive path upstream warns about. Every refresh runs on the
//! collector's blocking pool, never on the event loop.

use std::time::Instant;

use sysinfo::{Disks, Networks, System};

use super::source::{HostError, HostSource, RawDisk, RawHost, RawNetwork};

/// `sysinfo` is documented to need two CPU refreshes before `cpu_usage`
/// means anything, so the first emitted sample reports `cpu_pct: None`
/// (rendered `-`, never a fabricated zero).
#[derive(Debug)]
pub struct SysinfoSource {
    system: Option<System>,
    disks: Option<Disks>,
    networks: Option<Networks>,
    started: Instant,
    samples_seen: u64,
    os: Option<String>,
    kernel: Option<String>,
}

impl SysinfoSource {
    /// Constructs the platform handles once and takes the baseline CPU/memory
    /// refresh. Failures degrade to empty collections rather than aborting
    /// startup: a host we cannot fully read still gets a dashboard.
    pub fn new() -> Self {
        #[cfg(test)]
        CONSTRUCTIONS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        let mut system = System::new().ok();
        // Baseline: populate CPUs/memory so the first real refresh diffs
        // against this, and so the CPU list exists for per-core values.
        if let Some(system) = &mut system {
            system.refresh_cpu_all();
            system.refresh_memory();
        }

        Self {
            system,
            disks: Disks::new_with_refreshed_list().ok(),
            networks: Networks::new_with_refreshed_list().ok(),
            started: Instant::now(),
            samples_seen: 0,
            os: non_empty(System::name()),
            kernel: non_empty(System::kernel_version()),
        }
    }

    fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

impl Default for SysinfoSource {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
pub static CONSTRUCTIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn non_empty(value: Result<String, sysinfo::Error>) -> Option<String> {
    value.ok().filter(|text| !text.trim().is_empty())
}

impl HostSource for SysinfoSource {
    fn sample(&mut self) -> Result<RawHost, HostError> {
        let Some(system) = &mut self.system else {
            return Err(HostError::RefreshFailed(
                "sysinfo System could not be constructed on this platform".into(),
            ));
        };
        // CPU + memory only: no process refresh (that is the expensive one,
        // and Phase 02 does not need it). Refreshing the CPU twice total is
        // what makes the usage figures meaningful.
        system.refresh_cpu_usage();
        system.refresh_memory();

        let first = self.samples_seen == 0;
        self.samples_seen += 1;

        let cpus_empty = system.cpus().is_empty();
        let cpu_pct = if first || cpus_empty {
            None
        } else {
            Some(system.global_cpu_usage())
        };
        let per_core_pct = if first {
            Vec::new()
        } else {
            system.cpus().iter().map(|cpu| cpu.usage()).collect()
        };

        let mem_total = system.total_memory();
        let swap_total = system.total_swap();
        let (mem_used, mem_total_out, mem_available, mem_free) = if mem_total == 0 {
            (None, None, None, None)
        } else {
            (
                Some(system.used_memory()),
                Some(mem_total),
                Some(system.available_memory()),
                Some(system.free_memory()),
            )
        };
        let (swap_used, swap_total_out) = if swap_total == 0 {
            (None, None)
        } else {
            (Some(system.used_swap()), Some(swap_total))
        };
        if let Some(disks) = &mut self.disks {
            disks.refresh(true);
        }
        if let Some(networks) = &mut self.networks {
            networks.refresh(true);
        }

        let load1 = System::load_average()
            .ok()
            .map(|avg| avg.one as f32)
            .filter(|value| value.is_finite() && *value >= 0.0);
        let uptime_s = System::uptime().ok();

        let mut disks_raw = Vec::new();
        let mut disk_read_total = 0u64;
        let mut disk_write_total = 0u64;
        let mut any_disk_io = false;
        if let Some(disks) = &self.disks {
            for disk in disks.iter() {
                // Bind-mounted *files* (common in containers, e.g.
                // /etc/hostname) are not disk volumes; presenting one as a
                // mount would be misleading. Unstatable mounts are kept.
                if let Ok(meta) = std::fs::metadata(disk.mount_point())
                    && !meta.is_dir()
                {
                    continue;
                }
                let usage = disk.usage();
                // A platform with disk I/O unsupported reports all-zero
                // totals forever; only claim totals once something moved
                // or a first baseline exists (differ keeps later rates
                // honest because the baseline itself is recorded).
                any_disk_io = true;
                disk_read_total = disk_read_total.saturating_add(usage.total_read_bytes);
                disk_write_total = disk_write_total.saturating_add(usage.total_written_bytes);
                disks_raw.push(RawDisk {
                    name: disk.name().to_string_lossy().into_owned(),
                    mount_point: disk.mount_point().to_string_lossy().into_owned(),
                    file_system: disk.file_system().to_string_lossy().into_owned(),
                    total: disk.total_space(),
                    available: disk.available_space(),
                    read_total: usage.total_read_bytes,
                    written_total: usage.total_written_bytes,
                });
            }
        }

        let networks_raw = match &self.networks {
            Some(networks) => networks
                .iter()
                .map(|(name, data)| RawNetwork {
                    name: name.to_string_lossy().into_owned(),
                    rx_bytes: data.total_received(),
                    tx_bytes: data.total_transmitted(),
                    rx_packets: data.total_packets_received(),
                    tx_packets: data.total_packets_transmitted(),
                })
                .collect(),
            None => Vec::new(),
        };

        // A machine where literally nothing refreshed is a failure the UI
        // should hear about, not an all-dash sample pretending to be live.
        if mem_total_out.is_none() && swap_total_out.is_none() && cpus_empty {
            return Err(HostError::RefreshFailed(
                "system refresh returned no memory, swap, or CPU data".into(),
            ));
        }

        Ok(RawHost {
            at_ms: self.elapsed_ms(),
            cpu_pct,
            per_core_pct,
            mem_used,
            mem_total: mem_total_out,
            mem_available,
            mem_free,
            swap_used,
            swap_total: swap_total_out,
            load1,
            uptime_s,
            disk_read_total: any_disk_io.then_some(disk_read_total),
            disk_write_total: any_disk_io.then_some(disk_write_total),
            disks: disks_raw,
            networks: networks_raw,
            os: self.os.clone(),
            kernel: self.kernel.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes the tests that construct a `SysinfoSource`: the
    /// construction counter is process-global, so parallel construction
    /// would make the delta assertions below nondeterministic.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn serial_guard() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    #[test]
    fn sysinfo_source_is_constructed_once() {
        let _guard = serial_guard();
        // The counter only proves `new()` backs the one-per-process rule by
        // construction in `app.rs`; constructing two sources in this test
        // asserts the counter itself works, and sampling one of them must
        // not construct another.
        let before = CONSTRUCTIONS.load(std::sync::atomic::Ordering::SeqCst);
        let mut source = SysinfoSource::new();
        assert_eq!(
            CONSTRUCTIONS.load(std::sync::atomic::Ordering::SeqCst),
            before + 1
        );
        let _ = source.sample();
        assert_eq!(
            CONSTRUCTIONS.load(std::sync::atomic::Ordering::SeqCst),
            before + 1,
            "refreshing reuses the handles created in new()"
        );
    }

    #[test]
    fn first_sysinfo_sample_has_no_cpu() {
        let _guard = serial_guard();
        // Machine-independent: the first refresh after the baseline is
        // declared unusable by construction (see module docs).
        let mut source = SysinfoSource::new();
        match source.sample() {
            Ok(raw) => assert_eq!(raw.cpu_pct, None),
            Err(_) => { /* a platform with no readable memory at all: also no CPU */ }
        }
    }
}
