//! "I'm moving from Windows": making room for Linux on the same disk by
//! shrinking Windows, safely, step by step.
//!
//! Safety, in order:
//! 1. Look first, read-only: BitLocker, hibernation / Fast Startup, or a
//!    filesystem that needs checking all stop everything, with the fix to do
//!    in Windows explained in plain words.
//! 2. Never while the partition is open, never on battery only.
//! 3. A clear word about backups before anything is written.
//! 4. A rehearsal (`ntfsresize --no-action`) must succeed before the real
//!    resize; the partition table is saved to a file first; the filesystem is
//!    shrunk before the partition, and the partition is never made smaller
//!    than the filesystem; everything is re-checked afterwards.

use crate::actions::{self, Action, Outcome};
use crate::system::{PackageManager, SystemProfile, find_binary};
use crate::ui;
use crate::windows::{self, Candidate, NtfsState, RoomPlan, Why, WindowsPartition};
use std::path::Path;

fn record(done: &mut Vec<String>, list: &[Action], outs: &[Outcome]) {
    for (a, o) in list.iter().zip(outs) {
        if *o == Outcome::Done || *o == Outcome::DryRun {
            done.push(a.describe_for_user());
        }
    }
}

fn all_ok(outs: &[Outcome], dry_run: bool) -> bool {
    !outs.is_empty() && outs.iter().all(|o| o.ok() || (dry_run && *o == Outcome::DryRun))
}

/// The NTFS tools (ntfsresize), installed if missing.
fn ensure_tools(p: &SystemProfile, dry_run: bool, done: &mut Vec<String>) -> bool {
    if find_binary("ntfsresize").is_some() {
        return true;
    }
    let names: &[&str] = match p.pkg_manager {
        Some(PackageManager::Dnf) | Some(PackageManager::Zypper) => &["ntfs-3g", "ntfsprogs"],
        Some(PackageManager::Nix) => &["ntfs3g"],
        _ => &["ntfs-3g"],
    };
    let list = crate::install::system_packages(p, names);
    if list.is_empty() {
        ui::warn("I can't install the tool I need to work with Windows disks on this system.");
        return false;
    }
    let outs =
        actions::execute_batch("To work with the Windows part of the disk, I need a small tool first:", &list, dry_run);
    record(done, &list, &outs);
    all_ok(&outs, dry_run) && (dry_run || find_binary("ntfsresize").is_some())
}

/// Reads the partition's state; explains anything that blocks resizing.
fn check(w: &WindowsPartition, after_resize: bool) -> Option<u64> {
    let out = match actions::run_captured(&Action::NtfsInfo { device: w.device(), after_resize }) {
        Ok(o) => o,
        Err(e) => {
            ui::warn(&crate::i18n::tf(
                "I couldn't look at the Windows partition: {e}.",
                &[("e", (e).to_string().as_str())],
            ));
            return None;
        }
    };
    match windows::parse_ntfsresize_info(&out) {
        NtfsState::Resizable { min, .. } => Some(min),
        NtfsState::Hibernated => {
            ui::say(
                "Windows didn't really switch off last time: it's \"asleep\" (hibernated, or its \"Fast Startup\" \
                 feature is on). Changing its disk now could lose your files, so I'll stop here.",
            );
            ui::bullet(
                "Start Windows, then hold the Shift key while you click \"Shut down\". That switches it off completely.",
            );
            ui::bullet(
                "Even better: in Windows, open Control Panel → Power Options → \"Choose what the power buttons do\", and untick \"Turn on fast startup\".",
            );
            ui::bullet("Then come back here and run me again.");
            None
        }
        NtfsState::NeedsCheck => {
            ui::say("Windows wants to check its disk before anything else. I'll stop here to keep your files safe.");
            ui::info(
                "(If I made Windows smaller recently, that's expected: Windows checks its disk once after the change.)",
            );
            ui::bullet(
                "Start Windows and let it finish. If it doesn't check by itself: open \"Command Prompt\" as administrator and type: chkdsk C: /f",
            );
            ui::bullet(
                "Restart Windows once, shut it down completely (hold Shift while clicking \"Shut down\"), then run me again.",
            );
            None
        }
        NtfsState::Unknown(msg) => {
            ui::warn("I couldn't understand the state of the Windows partition, so I won't touch it.");
            ui::details(&msg);
            None
        }
    }
}

fn describe_candidate(c: &Candidate) -> String {
    let name =
        c.path.strip_prefix(Path::new(windows::MOUNTPOINT).join("Users")).unwrap_or(&c.path).display().to_string();
    let why = match c.why {
        Why::OldDownload => "an old download, over a year old",
        Why::Temporary => "temporary files Windows doesn't need",
        Why::Big => "a very big file",
    };
    format!("{} — {}, {}", ui::sanitize(&name), ui::friendly_size(c.size), crate::i18n::t(why))
}

struct Look {
    users: Vec<windows::UserFolders>,
    candidates: Vec<Candidate>,
}

/// Opens Windows read-only, measures what's there, closes it again.
fn look_inside(w: &WindowsPartition, dry_run: bool, done: &mut Vec<String>) -> Option<Look> {
    let open = [Action::MountWindows { device: w.device(), writable: false }];
    let outs = actions::execute_batch("To see what's on Windows, without changing anything:", &open, dry_run);
    record(done, &open, &outs);
    if dry_run || !all_ok(&outs, dry_run) {
        return None;
    }
    let root = Path::new(windows::MOUNTPOINT);
    let mut look = None;
    ui::spinner("Looking at your Windows files", || {
        look = Some(Look { users: windows::user_folders(root), candidates: windows::cleanup_candidates(root) });
        true
    });
    actions::close_windows();
    look
}

/// Lets the person pick old/big files to delete from Windows. Returns true if something was deleted.
fn cleanup(w: &WindowsPartition, look: &Look, dry_run: bool, done: &mut Vec<String>) -> bool {
    if look.candidates.is_empty() {
        return false;
    }
    ui::say("Here are things on Windows that take a lot of room and are often not needed anymore:");
    let labels: Vec<String> = look.candidates.iter().map(describe_candidate).collect();
    let options: Vec<&str> = labels.iter().map(String::as_str).collect();
    let recommended: Vec<usize> =
        look.candidates.iter().enumerate().filter(|(_, c)| c.why != Why::Big).map(|(i, _)| i).collect();
    let picked = ui::ask_selection(
        "win-cleanup",
        "Which ones may I delete? (They'll be gone for good.)",
        &options,
        &recommended,
    );
    if picked.is_empty() {
        return false;
    }
    let paths = picked.iter().map(|&i| look.candidates[i].path.clone()).collect();
    let list = [
        Action::MountWindows { device: w.device(), writable: true },
        Action::DeleteWindowsFiles { paths },
        Action::UnmountWindows,
    ];
    let outs = actions::execute_batch("Here's what I'll do:", &list, dry_run);
    record(done, &list, &outs);
    actions::close_windows();
    all_ok(&outs, dry_run)
}

/// The whole "make room for Linux" conversation.
pub fn make_room(p: &SystemProfile, dry_run: bool, done: &mut Vec<String>) {
    let found = windows::detect(p);
    let Some(w) = found.first().cloned() else {
        ui::say("I can't find Windows on this computer's disks.");
        return;
    };
    if w.bitlocker {
        ui::say(
            "Your Windows disk is locked with BitLocker (encryption). It has to be turned off in Windows \
             before I can make room for Linux.",
        );
        ui::bullet(
            "In Windows: Settings → Privacy & security → Device encryption (or BitLocker), and turn it off. It can take a while.",
        );
        ui::bullet("Make sure you have your BitLocker recovery key written down before changing anything.");
        return;
    }
    if w.mounted {
        ui::say(
            "The Windows partition is open right now. Close every window showing Windows files, then run me again.",
        );
        return;
    }
    ui::say(&crate::i18n::tf(
        "I found Windows on this computer ({v1} on a {v2} disk). I can make it smaller, so Linux gets room \
         next to it. Windows and your files stay where they are.",
        &[
            ("v1", (ui::friendly_size(w.size)).to_string().as_str()),
            ("v2", (ui::friendly_size(w.disk_size)).to_string().as_str()),
        ],
    ));
    if !ui::ask_yes_no(
        "win-look",
        "Shall I look at the Windows part of the disk? I won't change anything yet.",
        true,
        "I'll check how full Windows is and whether it's safe to make it smaller. Nothing is changed at this step.",
    ) {
        return;
    }
    if !ensure_tools(p, dry_run, done) {
        return;
    }
    if dry_run {
        ui::info(&ui::yellow("(Practice mode: I'd now check the Windows partition and propose a plan.)"));
        return;
    }

    let mut w = w;
    for round in 0..3 {
        let Some(min) = check(&w, false) else { return };
        if round == 0
            && let Some(look) = look_inside(&w, dry_run, done)
        {
            for u in &look.users {
                ui::say(&crate::i18n::tf(
                    "{user}'s files on Windows ({size} in all):",
                    &[("user", &u.user), ("size", &ui::friendly_size(u.total()))],
                ));
                for (f, size) in &u.folders {
                    ui::bullet(&format!("{f}: {}", ui::friendly_size(*size)));
                }
            }
            if let RoomPlan::TooFull { .. } = windows::plan_room(&w, min, windows::unallocated_after(&w)) {
                if cleanup(&w, &look, dry_run, done) {
                    continue;
                }
                too_full(&w, min);
                return;
            }
        }
        match windows::plan_room(&w, min, windows::unallocated_after(&w)) {
            RoomPlan::AlreadyEnough { free } => {
                ui::success(&crate::i18n::tf(
                    "There's already {v1} of free space for Linux next to Windows.",
                    &[("v1", (ui::friendly_size(free)).to_string().as_str())],
                ));
                next_steps();
                return;
            }
            RoomPlan::TooFull { .. } => {
                too_full(&w, min);
                return;
            }
            RoomPlan::Shrink { new_size, free, half } => {
                ui::say(&crate::i18n::tf(
                    "My plan: Windows goes from {v1} to {v2}, and Linux gets {v3}.",
                    &[
                        ("v1", (ui::friendly_size(w.size)).to_string().as_str()),
                        ("v2", (ui::friendly_size(new_size)).to_string().as_str()),
                        ("v3", (ui::friendly_size(free)).to_string().as_str()),
                    ],
                ));
                if !half {
                    ui::info("That's less than half the disk, because Windows is quite full.");
                }
                if shrink(&w, new_size, dry_run, done) {
                    // Refresh sizes from the kernel and confirm the result.
                    let size = std::fs::read_to_string(format!("/sys/class/block/{}/size", w.name))
                        .ok()
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .map(|s| s * 512)
                        .unwrap_or(new_size);
                    w.size = size;
                    if check(&w, true).is_some() {
                        ui::success(&crate::i18n::tf(
                            "Done! Windows now uses {v1}, and {v2} is free for Linux.",
                            &[
                                ("v1", (ui::friendly_size(w.size)).to_string().as_str()),
                                ("v2", (ui::friendly_size(windows::unallocated_after(&w))).to_string().as_str()),
                            ],
                        ));
                        ui::info(
                            "The next time Windows starts, it may check its disk once. That's normal: let it finish.",
                        );
                        done.push(crate::i18n::tf(
                            "Made room for Linux ({v1} free)",
                            &[("v1", (ui::friendly_size(windows::unallocated_after(&w))).to_string().as_str())],
                        ));
                        next_steps();
                    } else {
                        ui::warn(
                            "Something doesn't look right after the change. Start Windows and let it check its disk.",
                        );
                    }
                }
                return;
            }
        }
    }
}

fn too_full(w: &WindowsPartition, min: u64) {
    let can_free = w.size.saturating_sub(min + windows::margin(min));
    ui::say(&crate::i18n::tf(
        "Windows is too full to leave enough room for Linux: I could only free {v1}, and Linux needs at least {v2}.",
        &[
            ("v1", (ui::friendly_size(can_free)).to_string().as_str()),
            ("v2", (ui::friendly_size(windows::LINUX_MIN)).to_string().as_str()),
        ],
    ));
    ui::bullet("Move big files (videos, photos) to a USB disk, then delete them from Windows.");
    ui::bullet("In Windows, run \"Disk Cleanup\" and empty the Recycle Bin.");
    ui::bullet("Uninstall programs and games you no longer use.");
    ui::bullet("Then run me again.");
}

fn next_steps() {
    ui::say("Next: start your Linux installer and choose \"Install alongside Windows\" (or \"use the free space\").");
}

fn shrink(w: &WindowsPartition, new_size: u64, dry_run: bool, done: &mut Vec<String>) -> bool {
    if windows::on_battery_only() {
        ui::say("Please plug in the charger first: this must not be interrupted by an empty battery.");
        if !ui::ask_yes_no("win-power", "Is it plugged in now?", true, "") || windows::on_battery_only() {
            ui::info("Okay, let's do it another time, plugged in.");
            return false;
        }
    }
    ui::say(
        "Before I change the disk: making Windows smaller is safe when nothing interrupts it, but a power cut or \
         a disk fault during the change could lose files.",
    );
    if !ui::ask_yes_no(
        "win-backup",
        "Do you have a copy of your important files somewhere else (a USB disk, a cloud service)?",
        false,
        "A copy elsewhere means that even in the worst case, your photos and documents are safe.",
    ) {
        ui::say(
            "I strongly suggest copying your important files to a USB disk first. I can wait: run me again once that's done.",
        );
        if !ui::ask_yes_no(
            "win-no-backup",
            "Or do you want to continue anyway, without a copy?",
            false,
            "Most of the time this works perfectly. But without a copy, a problem during the change could not be undone.",
        ) {
            return false;
        }
    }
    // Keep the current partition table, just in case.
    match actions::run_captured(&Action::DumpPartitionTable { disk: w.disk_device() }) {
        Ok(table) => {
            if let Some(path) = save_table(&w.disk, &table) {
                let shown = std::env::var("HOME")
                    .ok()
                    .and_then(|h| path.strip_prefix(&h).ok().map(|r| format!("~/{}", r.display())))
                    .unwrap_or_else(|| path.display().to_string());
                ui::info(&ui::dim(&crate::i18n::tf(
                    "(A record of how your disk is divided today is saved in {shown})",
                    &[("shown", (shown).to_string().as_str())],
                )));
            }
        }
        Err(e) => {
            ui::warn(&crate::i18n::tf(
                "I couldn't save the current partition table ({e}), so I won't change anything.",
                &[("e", (e).to_string().as_str())],
            ));
            return false;
        }
    }
    let sectors = windows::partition_sectors(new_size, w.sector_size);
    let list = [
        Action::NtfsResizeTest { device: w.device(), size: new_size },
        Action::NtfsResize { device: w.device(), size: new_size },
        Action::ResizePartition { disk: w.disk_device(), number: w.number, sectors },
        Action::RereadPartition { disk: w.disk_device(), number: w.number },
    ];
    let outs =
        actions::execute_batch("Here's what I'll do, in this order (it can take several minutes):", &list, dry_run);
    record(done, &list, &outs);
    all_ok(&outs, dry_run)
}

fn save_table(disk: &str, table: &str) -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state")))?;
    let dir = base.join("pc-setup-assistant");
    std::fs::create_dir_all(&dir).ok()?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let path = dir.join(format!("partition-table-{disk}-{stamp}.sfdisk"));
    std::fs::write(&path, table).ok()?;
    Some(path)
}
