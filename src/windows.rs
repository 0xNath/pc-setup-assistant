//! Moving from Windows: finding the Windows partition, checking it can be
//! resized safely, and planning how much room to make for Linux.
//!
//! Everything here is read-only or pure. The changes themselves (resizing,
//! deleting files) are typed actions in `actions.rs`, run by `migration.rs`
//! after explicit agreement.

use crate::system::SystemProfile;
use std::path::{Path, PathBuf};

pub const MIB: u64 = 1024 * 1024;
pub const GIB: u64 = 1024 * MIB;
/// Where the assistant opens the Windows partition (never anywhere else).
pub const MOUNTPOINT: &str = "/run/pcsa-windows";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsPartition {
    /// e.g. "vdb3", "nvme0n1p3", "sda2"
    pub name: String,
    pub disk: String,
    pub number: u32,
    pub size: u64,
    pub disk_size: u64,
    pub sector_size: u64,
    pub start_sector: u64,
    pub label: Option<String>,
    pub bitlocker: bool,
    pub mounted: bool,
}

impl WindowsPartition {
    pub fn device(&self) -> String {
        format!("/dev/{}", self.name)
    }
    pub fn disk_device(&self) -> String {
        format!("/dev/{}", self.disk)
    }
}

fn sysfs(path: &str) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// NTFS (or BitLocker-encrypted) partitions big enough to be a Windows system.
pub fn detect(profile: &SystemProfile) -> Vec<WindowsPartition> {
    let mut found = Vec::new();
    for d in &profile.disks {
        for p in &d.partitions {
            let fs = p.fstype.as_deref().unwrap_or("").to_lowercase();
            let bitlocker = fs == "bitlocker";
            if fs != "ntfs" && !bitlocker || p.size < 10 * GIB {
                continue;
            }
            let base = format!("/sys/class/block/{}", p.name);
            let (Some(start), Some(number)) = (sysfs(&format!("{base}/start")), sysfs(&format!("{base}/partition")))
            else {
                continue;
            };
            found.push(WindowsPartition {
                name: p.name.clone(),
                disk: d.name.clone(),
                number: number as u32,
                size: p.size,
                disk_size: d.size,
                sector_size: sysfs(&format!("/sys/block/{}/queue/logical_block_size", d.name)).unwrap_or(512),
                // sysfs always counts in 512-byte units.
                start_sector: start,
                label: None,
                bitlocker,
                mounted: p.mountpoint.is_some(),
            });
        }
    }
    // The biggest one is most likely C:.
    found.sort_by_key(|w| std::cmp::Reverse(w.size));
    found
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NtfsState {
    /// Clean; can shrink down to `min` bytes.
    Resizable {
        current: u64,
        min: u64,
    },
    /// Windows was hibernated (or "Fast Startup" kept it half-asleep).
    Hibernated,
    /// Windows wants to check the disk first.
    NeedsCheck,
    Unknown(String),
}

fn number_after(text: &str, marker: &str) -> Option<u64> {
    let rest = &text[text.find(marker)? + marker.len()..];
    rest.trim_start().split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// Parses `ntfsresize --info` (stdout and stderr together).
pub fn parse_ntfsresize_info(out: &str) -> NtfsState {
    let lower = out.to_lowercase();
    if lower.contains("hibernat") || lower.contains("fast restart") || lower.contains("windows cache") {
        return NtfsState::Hibernated;
    }
    if lower.contains("inconsistent") || lower.contains("scheduled for check") || lower.contains("chkdsk") {
        return NtfsState::NeedsCheck;
    }
    match (number_after(out, "Current volume size:"), number_after(out, "You might resize at")) {
        (Some(current), Some(min)) => NtfsState::Resizable { current, min },
        _ => NtfsState::Unknown(out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomPlan {
    /// Free space already there (e.g. Windows was shrunk before).
    AlreadyEnough { free: u64 },
    /// Shrink Windows to `new_size`, freeing `free` for Linux. `ideal`: Linux
    /// gets what we aim for (half the disk, and never less than `LINUX_MIN`).
    Shrink { new_size: u64, free: u64, ideal: bool },
    /// Windows is too full: we need `missing` more bytes freed first.
    TooFull { missing: u64 },
}

/// Room Linux needs at the very least (system + a little space for files).
pub const LINUX_MIN: u64 = 20 * GIB;

/// Safety margin on top of the minimum NTFS size: Windows needs room to
/// breathe (updates, temporary files), and resizing too tight is risky.
pub fn margin(min: u64) -> u64 {
    (min / 10).max(4 * GIB)
}

/// Aims for half the disk for Linux (but never less than `LINUX_MIN`: on a
/// small disk, half may not be enough); settles for less, down to
/// `LINUX_MIN`, when Windows can't shrink that far.
pub fn plan_room(w: &WindowsPartition, min: u64, unallocated_after: u64) -> RoomPlan {
    let target = (w.disk_size / 2).max(LINUX_MIN);
    if unallocated_after >= target {
        return RoomPlan::AlreadyEnough { free: unallocated_after };
    }
    let floor = min + margin(min);
    let wanted_free = target - unallocated_after;
    let align = |b: u64| b / MIB * MIB;
    if w.size.saturating_sub(wanted_free) >= floor {
        let new_size = align(w.size - wanted_free);
        return RoomPlan::Shrink { new_size, free: w.size - new_size + unallocated_after, ideal: true };
    }
    let possible = w.size.saturating_sub(floor) + unallocated_after;
    if possible >= LINUX_MIN {
        let new_size = align(floor.next_multiple_of(MIB));
        return RoomPlan::Shrink { new_size, free: w.size - new_size + unallocated_after, ideal: false };
    }
    RoomPlan::TooFull { missing: LINUX_MIN - possible }
}

/// Partition size (in sectors) for a filesystem of `fs_bytes`: rounded up to
/// a 1 MiB boundary, plus 1 MiB of slack, so the partition is never smaller
/// than the filesystem inside it.
pub fn partition_sectors(fs_bytes: u64, sector_size: u64) -> u64 {
    (fs_bytes.next_multiple_of(MIB) + MIB) / sector_size
}

/// Is the computer running on battery? Resizing must never be interrupted.
pub fn on_battery_only() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else { return false };
    let mut has_battery = false;
    let mut mains_online = false;
    for e in entries.flatten() {
        let p = e.path();
        let kind = std::fs::read_to_string(p.join("type")).unwrap_or_default();
        match kind.trim() {
            "Battery" => has_battery = true,
            "Mains" | "USB" => mains_online |= std::fs::read_to_string(p.join("online")).is_ok_and(|o| o.trim() == "1"),
            _ => {}
        }
    }
    has_battery && !mains_online
}

// ---------------------------------------------------------------- what's on it

#[derive(Debug, Clone, Default)]
pub struct UserFolders {
    pub user: String,
    /// (folder name, bytes): Documents, Pictures, Music, Videos, Desktop, Downloads
    pub folders: Vec<(String, u64)>,
}

impl UserFolders {
    pub fn total(&self) -> u64 {
        self.folders.iter().map(|f| f.1).sum()
    }
}

pub const USER_FOLDERS: [&str; 6] = ["Desktop", "Documents", "Pictures", "Music", "Videos", "Downloads"];
const NOT_PEOPLE: [&str; 4] = ["Default", "Default User", "Public", "All Users"];

pub fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    std::fs::read_dir(path).map(|it| it.flatten().map(|e| dir_size(&e.path())).sum()).unwrap_or(0)
}

/// Unallocated bytes right after the partition (up to the next one or the disk's end).
pub fn unallocated_after(w: &WindowsPartition) -> u64 {
    let end = w.start_sector + w.size / 512;
    let mut next = sysfs(&format!("/sys/block/{}/size", w.disk)).unwrap_or(end);
    if let Ok(it) = std::fs::read_dir(format!("/sys/block/{}", w.disk)) {
        for e in it.flatten() {
            if let Some(start) = sysfs(&format!("{}/start", e.path().display()))
                && start >= end
                && start < next
            {
                next = start;
            }
        }
    }
    // GPT keeps a backup table in the disk's last 33 sectors.
    next.saturating_sub(end).saturating_sub(34) * 512
}

/// The people on this Windows, and the size of their main folders.
pub fn user_folders(root: &Path) -> Vec<UserFolders> {
    let Ok(users) = std::fs::read_dir(root.join("Users")) else { return Vec::new() };
    let mut out: Vec<UserFolders> = users
        .flatten()
        .filter(|u| u.path().is_dir())
        .filter_map(|u| {
            let name = u.file_name().to_string_lossy().to_string();
            if NOT_PEOPLE.contains(&name.as_str()) {
                return None;
            }
            let folders = USER_FOLDERS
                .iter()
                .map(|f| (f.to_string(), dir_size(&u.path().join(f))))
                .filter(|(_, s)| *s > 0)
                .collect::<Vec<_>>();
            (!folders.is_empty()).then_some(UserFolders { user: crate::ui::sanitize(&name), folders })
        })
        .collect();
    out.sort_by_key(|u| std::cmp::Reverse(u.total()));
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    OldDownload,
    Temporary,
    Big,
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub path: PathBuf,
    pub size: u64,
    pub why: Why,
}

const BIG: u64 = 300 * MIB;
const YEAR: std::time::Duration = std::time::Duration::from_secs(365 * 24 * 3600);

fn walk(path: &Path, out: &mut Vec<(PathBuf, std::fs::Metadata)>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(it) = std::fs::read_dir(path) else { return };
    for e in it.flatten() {
        let Ok(m) = e.metadata() else { continue };
        if m.is_dir() {
            walk(&e.path(), out, depth + 1);
        } else if m.is_file() {
            out.push((e.path(), m));
        }
    }
}

/// Things that could go to free up room: old downloads (installers, archives
/// older than a year), temporary files, and very big files. Only inside
/// Users\ — never Windows itself or installed programs.
pub fn cleanup_candidates(root: &Path) -> Vec<Candidate> {
    let mut out = Vec::new();
    for u in user_folders(root) {
        let home = root.join("Users").join(&u.user);
        let temp = home.join("AppData/Local/Temp");
        let temp_size = dir_size(&temp);
        if temp_size > 50 * MIB {
            out.push(Candidate { path: temp, size: temp_size, why: Why::Temporary });
        }
        let mut files = Vec::new();
        walk(&home, &mut files, 0);
        for (p, m) in files {
            if p.starts_with(home.join("AppData")) {
                continue;
            }
            let old = m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > YEAR);
            if p.starts_with(home.join("Downloads")) && old && m.len() > 10 * MIB {
                out.push(Candidate { path: p, size: m.len(), why: Why::OldDownload });
            } else if m.len() >= BIG {
                out.push(Candidate { path: p, size: m.len(), why: Why::Big });
            }
        }
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.size));
    out.truncate(15);
    out
}

/// A path the assistant may delete: inside the opened Windows partition's
/// Users folder, never Windows, Program Files or another place.
pub fn deletable(path: &Path) -> bool {
    let users = Path::new(MOUNTPOINT).join("Users");
    path.is_absolute()
        && path.starts_with(&users)
        && path.components().count() > users.components().count() + 1
        && !path.components().any(|c| matches!(c, std::path::Component::ParentDir))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "ntfsresize v2022.10.3 (libntfs-3g)\nDevice name        : /dev/vdb3\n\
        Current volume size: 25478296064 bytes (25479 MB)\nCurrent device size: 25478299648 bytes (25479 MB)\n\
        Space in use       : 4193 MB (16.5%)\nYou might resize at 4192923648 bytes or 4193 MB (freeing 21286 MB).\n";

    #[test]
    fn parses_ntfsresize() {
        assert_eq!(parse_ntfsresize_info(INFO), NtfsState::Resizable { current: 25478296064, min: 4192923648 });
        assert_eq!(
            parse_ntfsresize_info("The NTFS partition is in an unsafe state. Windows is hibernated, refused to mount."),
            NtfsState::Hibernated
        );
        assert_eq!(parse_ntfsresize_info("NTFS is inconsistent. Run chkdsk /f on Windows"), NtfsState::NeedsCheck);
        assert!(matches!(parse_ntfsresize_info("ERROR: something odd"), NtfsState::Unknown(_)));
    }

    fn win(size: u64, disk: u64) -> WindowsPartition {
        WindowsPartition {
            name: "sda3".into(),
            disk: "sda".into(),
            number: 3,
            size,
            disk_size: disk,
            sector_size: 512,
            start_sector: 567296,
            label: None,
            bitlocker: false,
            mounted: false,
        }
    }

    #[test]
    fn plans_half_when_possible() {
        let w = win(236 * GIB, 256 * GIB);
        match plan_room(&w, 40 * GIB, 0) {
            RoomPlan::Shrink { new_size, free, ideal } => {
                assert!(ideal);
                assert_eq!(free, 128 * GIB);
                assert_eq!(new_size, 108 * GIB);
            }
            p => panic!("{p:?}"),
        }
    }

    #[test]
    fn settles_for_less_or_says_too_full() {
        let w = win(236 * GIB, 256 * GIB);
        match plan_room(&w, 180 * GIB, 0) {
            RoomPlan::Shrink { ideal, free, new_size } => {
                assert!(!ideal);
                assert!(free >= LINUX_MIN && new_size >= 180 * GIB + margin(180 * GIB));
            }
            p => panic!("{p:?}"),
        }
        assert!(matches!(plan_room(&w, 220 * GIB, 0), RoomPlan::TooFull { .. }));
        assert!(matches!(plan_room(&w, 40 * GIB, 128 * GIB), RoomPlan::AlreadyEnough { .. }));
    }

    #[test]
    fn small_disk_still_gives_linux_its_minimum() {
        // 32 GiB disk: half (16 GiB) is not enough for Linux; aim for 20.
        let w = win(31 * GIB, 32 * GIB);
        match plan_room(&w, 4 * GIB, 0) {
            RoomPlan::Shrink { free, ideal, .. } => assert!(ideal && free >= LINUX_MIN, "{free}"),
            p => panic!("{p:?}"),
        }
        // 24 GiB disk with 4 GiB in use: 8 GiB must stay for Windows, so
        // only ~15.7 GiB could be freed. That's too little: say so.
        let w = win(23 * GIB + 700 * MIB, 24 * GIB);
        assert!(matches!(plan_room(&w, 4 * GIB, 0), RoomPlan::TooFull { .. }));
    }

    #[test]
    fn partition_never_smaller_than_filesystem() {
        let fs = 12_345_678_901;
        let sectors = partition_sectors(fs, 512);
        assert!(sectors * 512 >= fs + MIB);
        assert_eq!((sectors * 512) % MIB, 0);
    }

    #[test]
    fn only_user_files_are_deletable() {
        assert!(deletable(Path::new("/run/pcsa-windows/Users/Odette/Downloads/old.exe")));
        assert!(!deletable(Path::new("/run/pcsa-windows/Windows/System32/x.dll")));
        assert!(!deletable(Path::new("/run/pcsa-windows/Users/Odette")));
        assert!(!deletable(Path::new("/run/pcsa-windows/Users/Odette/../../Windows")));
        assert!(!deletable(Path::new("/home/alex/file")));
    }
}
