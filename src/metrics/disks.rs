//! Mount selection: drop pseudo-filesystems, compute usage, sort, cap.
//! The filter list is deliberately conservative and platform-neutral; a
//! filesystem kind we do not recognise is kept rather than hidden.

use std::sync::Arc;

use super::{MountUsage, clean_pct, source::RawDisk};

/// Filesystem kinds that are kernel plumbing, not user storage.
const PSEUDO_FILESYSTEMS: &[&str] = &[
    "autofs",
    "bpf",
    "cgroup",
    "cgroup2",
    "configfs",
    "debugfs",
    "devfs",
    "devpts",
    "devtmpfs",
    "fusectl",
    "hugetlbfs",
    "mqueue",
    "nsfs",
    "overlay",
    "proc",
    "pstore",
    "ramfs",
    "securityfs",
    "sysfs",
    "tmpfs",
    "tracefs",
];

/// Mount points that are never user storage, whatever the filesystem says.
const PSEUDO_MOUNTS: &[&str] = &["/proc", "/sys", "/dev", "/run"];

pub fn is_pseudo(file_system: &str, mount_point: &str) -> bool {
    let fs = file_system.trim().to_ascii_lowercase();
    if PSEUDO_FILESYSTEMS.contains(&fs.as_str()) {
        return true;
    }
    PSEUDO_MOUNTS.iter().any(|mount| {
        // `/run` itself is plumbing; `/run/user/<uid>` mounts are real (and
        // normally already caught by the tmpfs filter above).
        mount_point == *mount || (*mount != "/run" && mount_point.starts_with(&format!("{mount}/")))
    })
}

/// Converts raw disks to derived mount usages: pseudo filesystems and
/// zero-total entries are dropped, the rest sorted by used % descending.
pub fn select_mounts(all: &[RawDisk], max: usize) -> Vec<MountUsage> {
    let mut mounts: Vec<MountUsage> = all
        .iter()
        .filter(|disk| disk.total > 0 && !is_pseudo(&disk.file_system, &disk.mount_point))
        .map(|disk| {
            let used = disk.total.saturating_sub(disk.available);
            MountUsage {
                name: Arc::from(disk.name.as_str()),
                mount_point: Arc::from(disk.mount_point.as_str()),
                used,
                total: disk.total,
                available: disk.available,
                used_pct: super::derive::pct(used, disk.total).unwrap_or(0.0),
            }
        })
        .collect();
    mounts.sort_by(|a, b| {
        b.used_pct
            .partial_cmp(&a.used_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.mount_point.cmp(&b.mount_point))
    });
    mounts.truncate(max);
    // Keep the percentage tidy (one decimal) like every other gauge.
    for mount in &mut mounts {
        mount.used_pct = clean_pct(mount.used_pct).unwrap_or(0.0);
    }
    mounts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(fs: &str, mount: &str, total: u64, available: u64) -> RawDisk {
        RawDisk {
            name: format!("dev-{mount}"),
            mount_point: mount.into(),
            file_system: fs.into(),
            total,
            available,
            ..RawDisk::default()
        }
    }

    #[test]
    fn mounts_excludes_pseudo_filesystems() {
        let all = vec![
            disk("ext4", "/", 200, 100),
            disk("tmpfs", "/run", 100, 90),
            disk("proc", "/proc", 0, 0),
            disk("sysfs", "/sys", 0, 0),
            disk("devtmpfs", "/dev", 100, 100),
            disk("overlay", "/var/lib/docker", 100, 10),
            disk("vfat", "/boot", 100, 25),
        ];
        let selected = select_mounts(&all, 8);
        let mounts: Vec<&str> = selected.iter().map(|m| m.mount_point.as_ref()).collect();
        assert_eq!(mounts, ["/boot", "/"], "sorted by used % descending");
        // /boot (75% used) sorts above / (50%).
        assert_eq!(selected[0].mount_point.as_ref(), "/boot");
        assert_eq!(selected[0].used, 75);
        assert_eq!(selected[1].used_pct, 50.0);
    }

    #[test]
    fn zero_total_and_missing_stats_are_dropped() {
        let all = vec![
            disk("ext4", "/empty", 0, 0),
            disk("ext4", "/full-avail", 100, 200), // available > total: saturates
        ];
        let selected = select_mounts(&all, 8);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].used, 0);
        assert_eq!(selected[0].used_pct, 0.0);
    }

    #[test]
    fn selection_is_capped_and_sorted_by_usage() {
        let all: Vec<RawDisk> = (0..20)
            .map(|i| disk("ext4", &format!("/m{i}"), 100, 100 - i * 5))
            .collect();
        let selected = select_mounts(&all, 8);
        assert_eq!(selected.len(), 8);
        assert_eq!(selected[0].used_pct, 95.0);
        assert!(selected.windows(2).all(|w| w[0].used_pct >= w[1].used_pct));
    }

    #[test]
    fn pseudo_mount_prefixes_are_excluded() {
        assert!(is_pseudo("ext4", "/proc/sys/fs"));
        assert!(is_pseudo("ext4", "/dev/shm"));
        assert!(!is_pseudo("ext4", "/home/user"));
        assert!(!is_pseudo("ext4", "/run/user/1000/project"));
    }
}
