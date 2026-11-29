//! Partitioning advice. This module never modifies a disk: it proposes a
//! layout adapted to the hardware and explains how to apply it safely.

use crate::system::{Disk, SystemProfile};
use crate::ui::human_bytes;

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedPartition {
    pub purpose: &'static str,
    /// `None` means "the rest of the disk".
    pub size: Option<u64>,
    pub fs: &'static str,
    pub mount: &'static str,
    pub note: String,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub table: &'static str,
    pub partitions: Vec<PlannedPartition>,
    pub mount_options: String,
    pub tips: Vec<String>,
}

pub struct Preferences {
    pub snapshots: bool,
    pub hibernate: bool,
}

/// Swap size: generous on very small RAM, enough to hibernate if requested.
pub fn swap_size(ram_mb: u64, hibernate: bool) -> u64 {
    let ram = ram_mb * MIB;
    let base = if ram_mb <= 2048 {
        2 * GIB
    } else if ram_mb <= 8192 {
        ram.div_ceil(GIB) * GIB / 2
    } else {
        4 * GIB
    };
    if hibernate { base.max(ram.div_ceil(GIB) * GIB) } else { base }
}

pub fn plan_for(disk: &Disk, profile: &SystemProfile, prefs: &Preferences) -> Plan {
    let mut parts = Vec::new();
    let mut tips = Vec::new();

    if profile.uefi {
        parts.push(PlannedPartition {
            purpose: "EFI system partition",
            size: Some(512 * MIB),
            fs: "FAT32",
            mount: "/boot/efi",
            note: "needed to boot in UEFI mode".into(),
        });
    } else {
        parts.push(PlannedPartition {
            purpose: "BIOS boot",
            size: Some(MIB),
            fs: "(none)",
            mount: "-",
            note: "lets GRUB boot from a GPT disk on legacy BIOS".into(),
        });
    }

    let swap = swap_size(profile.ram_mb, prefs.hibernate);
    // Keep at least 16 GiB for the system itself on tiny disks.
    let swap = if disk.size < 64 * GIB { swap.min(2 * GIB) } else { swap };
    parts.push(PlannedPartition {
        purpose: "Swap",
        size: Some(swap),
        fs: "swap",
        mount: "[SWAP]",
        note: if prefs.hibernate {
            "as big as your RAM, so you can hibernate".into()
        } else {
            "safety net when memory runs out (zram handles the everyday load)".into()
        },
    });

    let mount_options;
    if prefs.snapshots {
        parts.push(PlannedPartition {
            purpose: "System + home",
            size: None,
            fs: "Btrfs",
            mount: "/",
            note: "subvolumes: @ (/), @home (/home), @log (/var/log), @cache (/var/cache), @snapshots (/.snapshots)"
                .into(),
        });
        mount_options = if disk.rotational {
            "noatime,compress=zstd:1,autodefrag".to_string()
        } else {
            "noatime,compress=zstd:1,discard=async".to_string()
        };
        tips.push("Compression (zstd:1) saves space and often speeds up slow disks, at almost no CPU cost.".into());
        tips.push("Keeping /var/log and /var/cache in their own subvolumes keeps snapshots small.".into());
    } else {
        mount_options = "noatime".to_string();
        let used = parts.iter().filter_map(|p| p.size).sum::<u64>();
        let remaining = disk.size.saturating_sub(used);
        if remaining >= 120 * GIB {
            let root = (remaining / 4).clamp(40 * GIB, 80 * GIB);
            parts.push(PlannedPartition {
                purpose: "System",
                size: Some(root),
                fs: "ext4",
                mount: "/",
                note: "programs and settings".into(),
            });
            parts.push(PlannedPartition {
                purpose: "Personal files",
                size: None,
                fs: "ext4",
                mount: "/home",
                note: "separate, so you can reinstall the system without touching your files".into(),
            });
        } else {
            parts.push(PlannedPartition {
                purpose: "System + home",
                size: None,
                fs: "ext4",
                mount: "/",
                note: "a single partition makes the best use of a small disk".into(),
            });
        }
        tips.push("ext4 is the most robust, lowest-overhead choice for a modest machine.".into());
    }

    if !disk.rotational {
        tips.push("On an SSD, enable the weekly trim timer (fstrim.timer) to keep it fast.".into());
    } else {
        tips.push(
            "This is a spinning hard drive: an inexpensive SSD would be the single biggest speed upgrade.".into(),
        );
    }
    if profile.ram_mb < 4096 {
        tips.push(
            "With little RAM, also enable zram (compressed memory). I can set that up in the stability step.".into(),
        );
    }

    Plan { table: "GPT", partitions: parts, mount_options, tips }
}

pub fn render_plan(plan: &Plan, disk: &Disk) -> String {
    let mut s = format!(
        "Proposed layout for /dev/{} ({}, {}), partition table {}:\n",
        disk.name,
        human_bytes(disk.size),
        disk.kind(),
        plan.table
    );
    for (i, p) in plan.partitions.iter().enumerate() {
        let size = p.size.map(human_bytes).unwrap_or_else(|| "rest of disk".into());
        s.push_str(&format!("  {}. {:<16} {:>12}  {:<7} {:<10}  {}\n", i + 1, p.purpose, size, p.fs, p.mount, p.note));
    }
    s.push_str(&format!("  Recommended mount options: {}\n", plan.mount_options));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(ram_mb: u64, uefi: bool) -> SystemProfile {
        SystemProfile { ram_mb, uefi, ..Default::default() }
    }

    #[test]
    fn swap_sizes() {
        assert_eq!(swap_size(2048, false), 2 * GIB);
        assert_eq!(swap_size(4096, false), 2 * GIB);
        assert_eq!(swap_size(4096, true), 4 * GIB);
        assert_eq!(swap_size(16384, false), 4 * GIB);
    }

    #[test]
    fn btrfs_plan_on_ssd() {
        let disk = Disk { name: "sda".into(), size: 128 * GIB, ..Default::default() };
        let p = plan_for(&disk, &profile(4096, true), &Preferences { snapshots: true, hibernate: false });
        assert_eq!(p.partitions[0].fs, "FAT32");
        assert_eq!(p.partitions.last().unwrap().fs, "Btrfs");
        assert!(p.mount_options.contains("discard=async"));
    }

    #[test]
    fn ext4_split_on_large_hdd_bios() {
        let disk = Disk { name: "sda".into(), size: 500 * GIB, rotational: true, ..Default::default() };
        let p = plan_for(&disk, &profile(2048, false), &Preferences { snapshots: false, hibernate: false });
        assert_eq!(p.partitions[0].purpose, "BIOS boot");
        assert!(p.partitions.iter().any(|x| x.mount == "/home"));
        let root = p.partitions.iter().find(|x| x.mount == "/").unwrap();
        assert!(root.size.unwrap() <= 80 * GIB);
    }

    #[test]
    fn small_disk_single_root() {
        let disk = Disk { name: "mmcblk0".into(), size: 32 * GIB, ..Default::default() };
        let p = plan_for(&disk, &profile(2048, true), &Preferences { snapshots: false, hibernate: true });
        assert_eq!(p.partitions.iter().filter(|x| x.fs == "ext4").count(), 1);
        assert_eq!(p.partitions[1].size, Some(2 * GIB));
    }
}
