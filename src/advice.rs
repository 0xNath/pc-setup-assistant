//! Snapshot and stability recommendations. Pure logic: produces explanations
//! plus the typed actions to offer, so it is easy to test.

use crate::actions::{Action, SystemFile};
use crate::platform::Kind;
use crate::system::{PackageManager, SystemProfile};

pub struct Recommendation {
    pub explanation: Vec<String>,
    /// The same advice in everyday words, for people new to computers.
    pub simple: Vec<String>,
    pub actions: Vec<Action>,
}

impl Recommendation {
    pub fn for_user(&self) -> &[String] {
        if crate::ui::beginner() { &self.simple } else { &self.explanation }
    }
}

pub struct SnapshotAnswers {
    pub tinkers: bool,
    pub data_critical: bool,
}

/// Systems that already keep previous versions by design.
fn builtin_rollback(technical: &str) -> Recommendation {
    Recommendation {
        explanation: vec![technical.to_string()],
        simple: vec![
            "Good news: your computer already keeps save points by itself. If an update ever goes wrong, \
             you can choose the previous version when the computer starts."
                .into(),
        ],
        actions: Vec::new(),
    }
}

pub fn snapshots(profile: &SystemProfile, a: &SnapshotAnswers) -> Option<Recommendation> {
    match profile.platform.kind {
        Kind::NixOS => {
            return Some(builtin_rollback(
                "NixOS keeps every previous system configuration as a \"generation\": pick an older one in \
                 the boot menu, or run \"sudo nixos-rebuild switch --rollback\". No extra snapshot tool needed.",
            ));
        }
        Kind::Atomic => {
            return Some(builtin_rollback(
                "Your system is an atomic image: the previous version stays available in the boot menu after \
                 every update (or run \"rpm-ostree rollback\").",
            ));
        }
        Kind::QubesDom0 | Kind::QubesQube { .. } => {
            return Some(Recommendation {
                explanation: vec![
                    "On Qubes, templates can be reverted (qvm-volume revert <template>:root) and AppVMs reset \
                     their system at every restart. Use Qubes Backup for your data."
                        .into(),
                ],
                simple: vec![
                    "Qubes already protects your system: every box goes back to a clean state when it restarts.".into(),
                ],
                actions: Vec::new(),
            });
        }
        _ => {}
    }
    if !a.tinkers && !a.data_critical {
        return None;
    }
    let pm = profile.pkg_manager?;
    let mut explanation = Vec::new();
    let mut simple = vec![
        "I can set up automatic save points. If an update ever goes wrong, your computer can go back \
         to how it was before, like an \"undo\" button."
            .to_string(),
    ];
    let mut packages: Vec<String> = Vec::new();
    let mut actions = Vec::new();

    let btrfs = profile.root_fs.as_deref() == Some("btrfs");
    if btrfs {
        explanation.push(
            "Your system is on Btrfs, so snapshots are instant and take almost no space. \
             I recommend Snapper: it takes a snapshot automatically before and after each update."
                .into(),
        );
        packages.push("snapper".into());
        if pm == PackageManager::Pacman {
            packages.push("snap-pac".into());
            explanation.push("snap-pac makes Snapper take a snapshot around every pacman update.".into());
        }
        if !profile.snapper_configured {
            actions.push(Action::CreateSnapperRootConfig);
        }
        actions.push(Action::EnableService("snapper-timeline.timer".into()));
        actions.push(Action::EnableService("snapper-cleanup.timer".into()));
    } else {
        explanation.push(crate::i18n::tf(
            "Your system uses {v1}, so I recommend Timeshift in rsync mode: it copies your system files \
             to a safe place and lets you roll back if an update goes wrong.",
            &[("v1", (profile.root_fs.as_deref().unwrap_or("a classic filesystem")).to_string().as_str())],
        ));
        explanation.push(
            "To spare a small disk, keep only 3 daily and 1 weekly snapshot, and exclude /home \
             (your personal files deserve a real backup on another drive)."
                .into(),
        );
        packages.push("timeshift".into());
    }
    if let Some(avail) = profile.root_avail
        && avail < 20 * 1024 * 1024 * 1024
    {
        explanation.push(crate::i18n::tf(
            "Heads-up: only {v1} is free on your system disk. Snapshots need room; consider freeing some space first.",
            &[("v1", (crate::ui::human_bytes(avail)).to_string().as_str())],
        ));
        simple.push("Your computer is a bit short on space, so I'll keep only a few save points.".into());
    }
    if a.data_critical {
        explanation.push(
            "Remember: snapshots live on the same disk. For important documents, also keep a copy \
             on a USB drive or another computer."
                .into(),
        );
        simple.push(
            "Save points protect the computer itself, not your photos and letters: keep a copy of those \
             on a USB stick too."
                .into(),
        );
    }
    actions.insert(0, Action::InstallPackages { pm, packages });
    Some(Recommendation { explanation, simple, actions })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Stability,
    Balanced,
    Latest,
}

pub const ZRAM_CONF: &str = "\
# Written by pc-setup-assistant: compressed swap in RAM.
[zram0]
zram-size = min(ram, 4096)
compression-algorithm = zstd
";

/// NixOS (declarative options), Qubes and atomic systems.
fn stability_special(profile: &SystemProfile) -> Option<Recommendation> {
    let low_ram = profile.ram_mb <= 8192;
    let ssd = profile.disks.iter().any(|d| !d.rotational && d.holds_root());
    match profile.platform.kind {
        Kind::NixOS => {
            let mut opts = Vec::new();
            let mut explanation = Vec::new();
            let mut simple = Vec::new();
            if low_ram && !profile.zram_active {
                opts.push("zramSwap.enable");
                explanation.push("zramSwap.enable: compressed swap in RAM, much faster than disk swap.".to_string());
                simple.push("Memory compression: your computer stays quick even with several things open.".to_string());
            }
            if low_ram {
                opts.push("services.earlyoom.enable");
                explanation
                    .push("services.earlyoom.enable: closes the biggest program before the system freezes.".into());
                simple.push("A freeze guard: if the memory gets full, it closes the biggest program instead of letting the whole computer freeze.".into());
            }
            if ssd {
                opts.push("services.fstrim.enable");
                explanation.push("services.fstrim.enable: weekly TRIM keeps the SSD fast.".into());
                simple.push("A weekly tidy-up that keeps your disk fast.".into());
            }
            explanation.push("NixOS uses a long-term-support kernel by default.".into());
            if simple.is_empty() {
                simple.push("Your computer is already in good shape here. Nothing to change!".into());
            }
            Some(Recommendation { explanation, simple, actions: crate::nixos::apply(&[], &opts) })
        }
        Kind::QubesDom0 | Kind::QubesQube { .. } => Some(Recommendation {
            explanation: vec![
                "Memory and stability are managed by Qubes itself (qmemman, dom0); nothing to change here.".into(),
            ],
            simple: vec!["Qubes already balances memory between your boxes. Nothing to change!".into()],
            actions: Vec::new(),
        }),
        Kind::Atomic => {
            let mut r = Recommendation {
                explanation: vec![
                    "On an atomic system, system tools come with the image; I'll only adjust services.".into(),
                ],
                simple: vec!["Your computer is already well tuned.".into()],
                actions: Vec::new(),
            };
            if ssd {
                r.actions.push(Action::EnableService("fstrim.timer".into()));
                r.explanation.push("Weekly TRIM keeps the SSD fast.".into());
                r.simple.push("A weekly tidy-up that keeps your disk fast.".into());
            }
            Some(r)
        }
        Kind::Standard => None,
    }
}

pub fn stability(profile: &SystemProfile, priority: Priority) -> Recommendation {
    if let Some(r) = stability_special(profile) {
        return r;
    }
    let mut explanation = Vec::new();
    let mut simple = Vec::new();
    let mut actions = Vec::new();
    let Some(pm) = profile.pkg_manager else {
        explanation.push("I couldn't detect your package manager, so I can only give general advice here.".into());
        simple.push("I can't install anything on this computer, but it should work fine as it is.".into());
        return Recommendation { explanation, simple, actions };
    };

    // zram: the biggest win on low-RAM machines.
    if !profile.zram_active && profile.ram_mb <= 8192 {
        explanation.push(
            "zram keeps a compressed swap area in memory. On a low-RAM machine it makes the system \
             far more responsive when many tabs or apps are open."
                .into(),
        );
        simple.push("Memory compression: your computer stays quick even with several things open.".into());
        match pm {
            PackageManager::Pacman => {
                actions.push(Action::InstallPackages { pm, packages: vec!["zram-generator".into()] });
                actions
                    .push(Action::WriteSystemFile { file: SystemFile::ZramGeneratorConf, contents: ZRAM_CONF.into() });
                explanation.push("zram will be active after the next reboot.".into());
            }
            PackageManager::Apt => {
                actions.push(Action::InstallPackages { pm, packages: vec!["zram-tools".into()] });
            }
            PackageManager::Dnf => {
                actions.push(Action::InstallPackages { pm, packages: vec!["zram-generator-defaults".into()] });
            }
            PackageManager::Zypper => {
                actions.push(Action::InstallPackages { pm, packages: vec!["systemd-zram-service".into()] });
                actions.push(Action::EnableService("zramswap.service".into()));
            }
            PackageManager::Nix => {}
        }
    }

    // earlyoom: avoids the dreaded total freeze when memory runs out.
    if profile.oomd_active {
        explanation.push(
            "Your system already runs systemd-oomd, which prevents freezes when memory runs out. Nothing to add there."
                .into(),
        );
        simple.push("Good news: your computer already protects itself against freezing.".into());
    } else if profile.ram_mb <= 8192 {
        explanation
            .push("earlyoom watches memory and closes the biggest program *before* the whole computer freezes.".into());
        simple.push(
            "A freeze guard: if the memory gets full, it closes the biggest program instead of letting \
             the whole computer freeze."
                .into(),
        );
        actions.push(Action::InstallPackages { pm, packages: vec!["earlyoom".into()] });
        actions.push(Action::EnableService("earlyoom.service".into()));
    }

    match priority {
        Priority::Stability => {
            if profile.is_arch_like() {
                explanation.push(
                    "For maximum stability on Arch, keep a long-term-support kernel (linux-lts) installed \
                     as a fallback boot option."
                        .into(),
                );
                simple.push(
                    "A spare, extra-stable version of the system's core, in case an update causes trouble.".into(),
                );
                actions.push(Action::InstallPackages { pm, packages: vec!["linux-lts".into()] });
            } else {
                explanation.push(
                    "Your distribution already favors stability. Stick to its official repositories and \
                     install updates regularly, but not in the middle of important work."
                        .into(),
                );
            }
        }
        Priority::Balanced => explanation.push(
            "A balanced setup: install updates weekly, and avoid third-party repositories unless you need them.".into(),
        ),
        Priority::Latest => explanation.push(
            "Wanting the latest software is fine. Just pair it with snapshots so you can roll back a bad update."
                .into(),
        ),
    }

    if profile.ram_mb < 4096 {
        explanation.push(
            "With under 4 GB of RAM, a light desktop (XFCE, LXQt or MATE) leaves much more memory \
             for your apps than GNOME or KDE Plasma."
                .into(),
        );
    }
    if profile.disks.iter().any(|d| !d.rotational && d.holds_root()) {
        actions.push(Action::EnableService("fstrim.timer".into()));
        explanation.push("Your system is on an SSD: a weekly trim keeps it fast over time.".into());
        simple.push("A weekly tidy-up that keeps your disk fast.".into());
    }
    if simple.is_empty() {
        simple.push("Your computer is already in good shape here. Nothing to change!".into());
    }
    Recommendation { explanation, simple, actions }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arch_profile(ram_mb: u64, fs: &str) -> SystemProfile {
        SystemProfile {
            ram_mb,
            distro_id: "arch".into(),
            root_fs: Some(fs.into()),
            pkg_manager: Some(PackageManager::Pacman),
            ..Default::default()
        }
    }

    #[test]
    fn snapshots_btrfs_vs_ext4() {
        let a = SnapshotAnswers { tinkers: true, data_critical: false };
        let r = snapshots(&arch_profile(4096, "btrfs"), &a).unwrap();
        assert!(
            matches!(&r.actions[0], Action::InstallPackages { packages, .. } if packages.contains(&"snap-pac".to_string()))
        );
        let r = snapshots(&arch_profile(4096, "ext4"), &a).unwrap();
        assert!(matches!(&r.actions[0], Action::InstallPackages { packages, .. } if packages == &["timeshift"]));
        assert!(
            snapshots(&arch_profile(4096, "ext4"), &SnapshotAnswers { tinkers: false, data_critical: false }).is_none()
        );
    }

    #[test]
    fn low_ram_gets_zram_and_earlyoom() {
        let r = stability(&arch_profile(2048, "ext4"), Priority::Stability);
        assert!(r.actions.iter().any(|a| matches!(a, Action::WriteSystemFile { .. })));
        assert!(r.actions.contains(&Action::EnableService("earlyoom.service".into())));
        assert!(
            r.actions
                .iter()
                .any(|a| matches!(a, Action::InstallPackages { packages, .. } if packages == &["linux-lts"]))
        );
    }

    #[test]
    fn special_platforms() {
        let mut p = arch_profile(2048, "btrfs");
        p.platform.kind = Kind::NixOS;
        p.pkg_manager = Some(PackageManager::Nix);
        let r = snapshots(&p, &SnapshotAnswers { tinkers: true, data_critical: true }).unwrap();
        assert!(r.actions.is_empty() && r.simple[0].contains("already keeps save points"));
        let r = stability(&p, Priority::Stability);
        assert!(
            matches!(&r.actions[0], Action::WriteSystemFile { contents, .. } if contents.contains("services.earlyoom.enable = true;"))
        );
        p.platform.kind = Kind::QubesDom0;
        assert!(stability(&p, Priority::Stability).actions.is_empty());
    }

    #[test]
    fn big_machine_with_zram_gets_little() {
        let mut p = arch_profile(32768, "ext4");
        p.zram_active = true;
        let r = stability(&p, Priority::Balanced);
        assert!(r.actions.is_empty());
    }
}
