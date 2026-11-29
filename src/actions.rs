//! The *only* place where the assistant changes the system.
//!
//! Every action is a typed value built from validated data. Before running,
//! it is described (in plain words for beginners), the exact command line is
//! shown as technical details, and the user must agree. Commands are executed
//! directly (no shell), from trusted directories only, so no text (from the
//! user, a Wi-Fi name or the AI) can ever be interpreted as shell syntax.

use crate::system::{PackageManager, find_binary};
use crate::ui;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Fixed set of files the assistant may ever write. Anything else is impossible by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemFile {
    ZramGeneratorConf,
    NixosModule,
}

impl SystemFile {
    fn path(self) -> &'static str {
        match self {
            Self::ZramGeneratorConf => "/etc/systemd/zram-generator.conf",
            Self::NixosModule => crate::nixos::MODULE_PATH,
        }
    }
}

/// Websites offered as desktop shortcuts (fixed list: name, address, icon).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebApp {
    WhatsApp,
    JitsiMeet,
}

impl WebApp {
    fn id(self) -> &'static str {
        match self {
            WebApp::WhatsApp => "whatsapp",
            WebApp::JitsiMeet => "jitsi-meet",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            WebApp::WhatsApp => "WhatsApp",
            WebApp::JitsiMeet => "Video call (Jitsi Meet)",
        }
    }
    fn url(self) -> &'static str {
        match self {
            WebApp::WhatsApp => "https://web.whatsapp.com",
            WebApp::JitsiMeet => "https://meet.jit.si",
        }
    }
    fn desktop_entry(self) -> String {
        let icon = match self {
            WebApp::WhatsApp => "internet-chat",
            WebApp::JitsiMeet => "camera-web",
        };
        crate::i18n::tf(
            "[Desktop Entry]\nType=Application\nName={v1}\nComment=Opens {v2} in your web browser\n\
             Exec=xdg-open {v3}\nIcon={icon}\nCategories=Network;\n# Created by pc-setup-assistant\n",
            &[
                ("v1", (self.name()).to_string().as_str()),
                ("v2", (self.url()).to_string().as_str()),
                ("v3", (self.url()).to_string().as_str()),
                ("icon", (icon).to_string().as_str()),
            ],
        )
    }
}

/// Desktops whose text size we know how to change (gsettings schema).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextSchema {
    Gnome,
    Cinnamon,
}

impl TextSchema {
    pub fn detect() -> Option<Self> {
        let d = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
        if d.contains("cinnamon") {
            Some(TextSchema::Cinnamon)
        } else if d.contains("gnome") || d.contains("unity") || d.contains("budgie") {
            Some(TextSchema::Gnome)
        } else {
            None
        }
    }
    fn schema(self) -> &'static str {
        match self {
            TextSchema::Gnome => "org.gnome.desktop.interface",
            TextSchema::Cinnamon => "org.cinnamon.desktop.interface",
        }
    }
}

/// How a Wi-Fi network is protected (from NetworkManager's scan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiSecurity {
    Open,
    /// WPA/WPA2 personal (also WPA2/WPA3 mixed).
    Psk,
    /// WPA3 personal only.
    Sae,
    /// 802.1X (work, university): needs a username and certificates.
    Enterprise,
}

impl WifiSecurity {
    pub fn from_nmcli(security: &str) -> Self {
        let s = security.to_uppercase();
        if s.trim().is_empty() || s.trim() == "--" {
            WifiSecurity::Open
        } else if s.contains("802.1X") {
            WifiSecurity::Enterprise
        } else if s.contains("WPA3") && !s.contains("WPA2") && !s.contains("WPA1") {
            WifiSecurity::Sae
        } else {
            WifiSecurity::Psk
        }
    }
    fn key_mgmt(self) -> &'static str {
        if self == WifiSecurity::Sae { "sae" } else { "wpa-psk" }
    }
}

/// Flatpak application ids: reverse-DNS, e.g. org.keepassxc.KeePassXC.
pub fn valid_flatpak_id(id: &str) -> bool {
    id.len() <= 128
        && id.split('.').count() >= 3
        && id.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        && id.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    RefreshPackageIndex(PackageManager),
    InstallPackages {
        pm: PackageManager,
        packages: Vec<String>,
    },
    EnableService(String),
    RestartService(String),
    WriteSystemFile {
        file: SystemFile,
        contents: String,
    },
    WifiRadioOn,
    /// Creates Snapper's configuration for the root filesystem.
    CreateSnapperRootConfig,
    /// nmcli asks for the password itself (`--ask`), so it never appears in
    /// our memory or in the process list.
    WifiConnect {
        ssid: String,
        security: WifiSecurity,
    },
    /// Read-only: how small the Windows (NTFS) partition can get, and whether it's safe.
    NtfsInfo {
        device: String,
        /// Right after a resize, ntfsresize itself flags the volume for Windows to check at
        /// its next start; `--force` looks past that flag (consistency is still verified).
        after_resize: bool,
    },
    /// Opens the Windows partition at `windows::MOUNTPOINT`, owned by this user.
    MountWindows {
        device: String,
        writable: bool,
    },
    UnmountWindows,
    /// Read-only: the disk's partition table, saved as a backup before changing it.
    DumpPartitionTable {
        disk: String,
    },
    /// Dry run of the NTFS shrink: nothing is written.
    NtfsResizeTest {
        device: String,
        size: u64,
    },
    NtfsResize {
        device: String,
        size: u64,
    },
    /// Sets partition `number`'s size (start unchanged), after its filesystem was shrunk.
    ResizePartition {
        disk: String,
        number: u32,
        sectors: u64,
    },
    /// Tells the kernel about the new partition size.
    RereadPartition {
        disk: String,
        number: u32,
    },
    /// Deletes files the person picked, inside the opened Windows Users folder only.
    DeleteWindowsFiles {
        paths: Vec<PathBuf>,
    },
    /// Adds the Flathub app store for this user (no administrator rights needed).
    AddFlathub,
    /// Installs Flatpak apps for this user only.
    InstallFlatpaks {
        apps: Vec<String>,
    },
    CreateWebShortcut(WebApp),
    SetTextScale {
        schema: TextSchema,
        percent: u16,
    },
    /// Opens a predefined firewalld service (e.g. "kdeconnect").
    FirewalldAllow(&'static str),
    FirewalldReload,
    /// Opens predefined ports in ufw (e.g. "1714:1764/udp").
    UfwAllow(&'static str),
    NixosRebuild,
    QubesInstall {
        template: String,
        distro: crate::qubes::TemplateDistro,
        packages: Vec<String>,
    },
    QubesCreate {
        name: String,
        template: String,
        label: &'static str,
    },
    QubesUpdateDom0,
    QubesUpdateTemplates,
}

/// Package names: lowercase letters, digits and `+._-`, not starting with `-`.
pub fn valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+._-".contains(c))
}

/// Block device paths: /dev/ followed by a kernel name (sda, vdb3, nvme0n1p3, mmcblk0p2).
pub fn valid_device(dev: &str) -> bool {
    dev.strip_prefix("/dev/").is_some_and(|n| {
        !n.is_empty()
            && n.len() <= 32
            && n.chars().all(|c| c.is_ascii_alphanumeric())
            && n.chars().next().is_some_and(|c| c.is_ascii_lowercase())
    })
}

pub fn valid_unit_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "@._-".contains(c))
        && (name.ends_with(".service") || name.ends_with(".timer"))
}

/// Plain-language names for the system packages the assistant may install.
fn friendly_package(name: &str) -> String {
    let known = match name {
        "earlyoom" => Some("a guard that stops the computer from freezing when memory is full"),
        "zram-generator" | "zram-tools" | "zram-generator-defaults" | "systemd-zram-service" => {
            Some("memory compression, so the computer stays fast with many things open")
        }
        "snapper" => Some("automatic save points of your system"),
        "snap-pac" => Some("save points before every update"),
        "timeshift" => Some("automatic save points of your system"),
        "linux-lts" => Some("a spare, extra-stable version of the system's core"),
        "gparted" => Some("GParted, a visual disk editor"),
        "espeak-ng" => Some("a voice, so I can talk out loud"),
        "flatpak" => Some("the Flatpak app store tool"),
        "cups" => Some("printer support"),
        "system-config-printer" => Some("a printer settings window"),
        "kdeconnect" | "kde-connect" | "gnome-shell-extension-gsconnect" => Some("KDE Connect, to link your phone"),
        "networkmanager-wifi" | "NetworkManager-wifi" => Some("Wi-Fi support"),
        _ => None,
    };
    known
        .map(crate::i18n::t)
        .or_else(|| {
            crate::catalog::label_for_package(name)
                .or_else(|| crate::catalog::label_for_flatpak(name))
                .map(|(l, d)| format!("{l} ({})", crate::i18n::t(d).to_lowercase()))
        })
        .unwrap_or_else(|| name.to_string())
}

struct Plan {
    needs_root: bool,
    program: &'static str,
    args: Vec<String>,
    stdin: Option<String>,
    /// Talks with the user directly (password prompts): never hidden behind a spinner.
    interactive: bool,
}

impl Action {
    /// Description for people comfortable with technical terms.
    pub fn describe(&self) -> String {
        match self {
            // On Arch, refreshing without upgrading ("-Sy") causes partial upgrades, which break systems.
            Self::RefreshPackageIndex(PackageManager::Pacman) => {
                "Bring the system fully up to date (Arch needs this before installing software)".into()
            }
            Self::RefreshPackageIndex(_) => "Refresh the list of available software".into(),
            Self::InstallPackages { packages, .. } => format!("Install: {}", packages.join(", ")),
            Self::EnableService(u) => {
                crate::i18n::tf("Enable and start the system service {u}", &[("u", (u).to_string().as_str())])
            }
            Self::RestartService(u) => {
                crate::i18n::tf("Restart the system service {u}", &[("u", (u).to_string().as_str())])
            }
            Self::WriteSystemFile { file, .. } => {
                crate::i18n::tf("Write the configuration file {v1}", &[("v1", (file.path()).to_string().as_str())])
            }
            Self::WifiRadioOn => "Turn on the Wi-Fi radio".into(),
            Self::CreateSnapperRootConfig => "Create Snapper's configuration for the system (/)".into(),
            Self::WifiConnect { ssid, .. } => {
                crate::i18n::tf("Connect to the Wi-Fi network \"{ssid}\"", &[("ssid", ui::sanitize(ssid).as_str())])
            }
            Self::NtfsInfo { device, .. } => crate::i18n::tf(
                "Check the Windows partition {device} (read-only)",
                &[("device", (device).to_string().as_str())],
            ),
            Self::MountWindows { device, writable } => crate::i18n::tf(
                "Open the Windows partition {device} ({v1})",
                &[
                    ("device", (device).to_string().as_str()),
                    ("v1", (if *writable { "read-write" } else { "read-only" }).to_string().as_str()),
                ],
            ),
            Self::UnmountWindows => "Close the Windows partition".into(),
            Self::DumpPartitionTable { disk } => {
                crate::i18n::tf("Save a backup of {disk}'s partition table", &[("disk", (disk).to_string().as_str())])
            }
            Self::NtfsResizeTest { device, size } => crate::i18n::tf(
                "Test shrinking {device} to {v1} (no change)",
                &[("device", (device).to_string().as_str()), ("v1", (ui::human_bytes(*size)).to_string().as_str())],
            ),
            Self::NtfsResize { device, size } => crate::i18n::tf(
                "Shrink the Windows filesystem on {device} to {v1}",
                &[("device", (device).to_string().as_str()), ("v1", (ui::human_bytes(*size)).to_string().as_str())],
            ),
            Self::ResizePartition { disk, number, sectors } => crate::i18n::tf(
                "Set partition {number} of {disk} to {sectors} sectors",
                &[
                    ("number", (number).to_string().as_str()),
                    ("disk", (disk).to_string().as_str()),
                    ("sectors", (sectors).to_string().as_str()),
                ],
            ),
            Self::RereadPartition { disk, number } => crate::i18n::tf(
                "Update the kernel's view of {disk} partition {number}",
                &[("disk", (disk).to_string().as_str()), ("number", (number).to_string().as_str())],
            ),
            Self::DeleteWindowsFiles { paths } => crate::i18n::tf(
                "Delete {v1} item(s) from the Windows user folders",
                &[("v1", (paths.len()).to_string().as_str())],
            ),
            Self::AddFlathub => "Add the Flathub app store (for this user)".into(),
            Self::InstallFlatpaks { apps } => crate::i18n::tf(
                "Install from Flathub (for this user): {v1}",
                &[("v1", (apps.join(", ")).to_string().as_str())],
            ),
            Self::CreateWebShortcut(w) => crate::i18n::tf(
                "Create a menu shortcut \"{v1}\" ({v2})",
                &[("v1", (w.name()).to_string().as_str()), ("v2", (w.url()).to_string().as_str())],
            ),
            Self::SetTextScale { percent, .. } => {
                crate::i18n::tf("Set the text size to {percent}%", &[("percent", (percent).to_string().as_str())])
            }
            Self::FirewalldAllow(s) => {
                crate::i18n::tf("Allow \"{s}\" through the firewall (firewalld)", &[("s", (s).to_string().as_str())])
            }
            Self::FirewalldReload => "Reload the firewall (firewalld)".into(),
            Self::UfwAllow(r) => {
                crate::i18n::tf("Allow {r} through the firewall (ufw)", &[("r", (r).to_string().as_str())])
            }
            Self::NixosRebuild => "Apply the NixOS configuration (nixos-rebuild switch)".into(),
            Self::QubesInstall { template, packages, .. } => crate::i18n::tf(
                "Install in template {template}: {packages}",
                &[("template", template.as_str()), ("packages", packages.join(", ").as_str())],
            ),
            Self::QubesCreate { name, template, label } => crate::i18n::tf(
                "Create the qube \"{name}\" ({label}, based on {template})",
                &[
                    ("name", (name).to_string().as_str()),
                    ("label", (label).to_string().as_str()),
                    ("template", (template).to_string().as_str()),
                ],
            ),
            Self::QubesUpdateDom0 => "Update dom0 (qubes-dom0-update)".into(),
            Self::QubesUpdateTemplates => "Update the templates (qubes-vm-update)".into(),
        }
    }

    /// Description in everyday words.
    pub fn describe_simple(&self) -> String {
        match self {
            Self::RefreshPackageIndex(PackageManager::Pacman) => "Bring your computer up to date".into(),
            Self::RefreshPackageIndex(_) => "Get the latest list of programs".into(),
            Self::InstallPackages { packages, .. } => crate::i18n::tf(
                "Install {v1}",
                &[("v1", packages.iter().map(|p| friendly_package(p)).collect::<Vec<_>>().join(", ").as_str())],
            ),
            Self::EnableService(u) | Self::RestartService(u) => match u.as_str() {
                "earlyoom.service" => "Switch on the freeze guard".into(),
                "fstrim.timer" => "Keep your disk fast with a weekly tidy-up".into(),
                "snapper-timeline.timer" => "Take a save point every hour".into(),
                "snapper-cleanup.timer" => "Delete old save points automatically, to save space".into(),
                "zramswap.service" => "Switch on memory compression".into(),
                "NetworkManager.service" => "Restart the network service".into(),
                _ => self.describe(),
            },
            Self::WriteSystemFile { file: SystemFile::ZramGeneratorConf, .. } => {
                "Switch on memory compression (after the next restart)".into()
            }
            Self::WriteSystemFile { file: SystemFile::NixosModule, .. } => {
                "Write your choices into the system settings".into()
            }
            Self::FirewalldReload => "Apply the firewall change".into(),
            Self::WifiRadioOn => "Turn on the Wi-Fi".into(),
            Self::CreateSnapperRootConfig => "Prepare the save points".into(),
            Self::WifiConnect { ssid, .. } => {
                crate::i18n::tf("Connect to the Wi-Fi network \"{ssid}\"", &[("ssid", ui::sanitize(ssid).as_str())])
            }
            Self::NtfsInfo { .. } => "Look at the Windows part of the disk, without changing it".into(),
            Self::MountWindows { writable: false, .. } => "Open your Windows files, without changing them".into(),
            Self::MountWindows { writable: true, .. } => {
                "Open your Windows files, so I can delete the ones you picked".into()
            }
            Self::UnmountWindows => "Close your Windows files".into(),
            Self::DumpPartitionTable { .. } => "Write down how the disk is divided today, just in case".into(),
            Self::NtfsResizeTest { .. } => "Rehearse making Windows smaller, without changing anything".into(),
            Self::NtfsResize { size, .. } => crate::i18n::tf(
                "Make Windows smaller ({v1})",
                &[("v1", (ui::friendly_size(*size)).to_string().as_str())],
            ),
            Self::ResizePartition { .. } => "Give the freed space to Linux".into(),
            Self::RereadPartition { .. } => "Let the computer see the new layout".into(),
            Self::DeleteWindowsFiles { paths } => {
                crate::i18n::tf("Delete the {v1} item(s) you picked", &[("v1", (paths.len()).to_string().as_str())])
            }
            Self::AddFlathub => "Connect to the free app store Flathub".into(),
            Self::InstallFlatpaks { apps } => crate::i18n::tf(
                "Install {v1}",
                &[("v1", apps.iter().map(|a| friendly_package(a)).collect::<Vec<_>>().join(", ").as_str())],
            ),
            Self::CreateWebShortcut(w) => {
                crate::i18n::tf("Put \"{v1}\" in your menu of programs", &[("v1", (w.name()).to_string().as_str())])
            }
            Self::SetTextScale { percent, .. } => crate::i18n::tf(
                "Make the writing on screen bigger ({percent}%)",
                &[("percent", (percent).to_string().as_str())],
            ),
            Self::FirewalldAllow(_) | Self::UfwAllow(_) => {
                "Let your phone and computer find each other on your Wi-Fi".into()
            }
            Self::NixosRebuild => "Apply the changes to your computer".into(),
            Self::QubesInstall { template, packages, .. } => crate::i18n::tf(
                "Install {v1} for the qubes based on {template}",
                &[
                    (
                        "v1",
                        (packages.iter().map(|p| friendly_package(p)).collect::<Vec<_>>().join(", "))
                            .to_string()
                            .as_str(),
                    ),
                    ("template", (template).to_string().as_str()),
                ],
            ),
            Self::QubesCreate { name, .. } => crate::i18n::tf(
                "Create a separate safe box called \"{name}\"",
                &[("name", (name).to_string().as_str())],
            ),
            Self::QubesUpdateDom0 => "Update Qubes itself".into(),
            Self::QubesUpdateTemplates => "Update the programs in all your templates".into(),
        }
    }

    /// Translated where it's made, so it reads right everywhere it's shown.
    pub fn describe_for_user(&self) -> String {
        crate::i18n::t(&if ui::beginner() { self.describe_simple() } else { self.describe() })
    }

    fn plan(&self) -> Result<Plan, String> {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let plan = |needs_root, program, args| Plan { needs_root, program, args, stdin: None, interactive: false };
        Ok(match self {
            // Non-interactive flags: the user already agreed in our own, clearer words.
            Self::RefreshPackageIndex(pm) => match pm {
                PackageManager::Pacman => plan(true, "pacman", s(&["-Syu", "--noconfirm"])),
                PackageManager::Apt => plan(
                    true,
                    "env",
                    s(&[
                        "DEBIAN_FRONTEND=noninteractive",
                        "/usr/bin/apt-get",
                        "-q",
                        APT_LOCK_WAIT.0,
                        APT_LOCK_WAIT.1,
                        "update",
                    ]),
                ),
                PackageManager::Dnf => plan(true, "dnf", s(&["-y", "makecache"])),
                PackageManager::Zypper => plan(true, "zypper", s(&["--non-interactive", "refresh"])),
                PackageManager::Nix => return Err("on NixOS, changes go through the system configuration".into()),
            },
            Self::InstallPackages { pm, packages } => {
                if packages.is_empty() {
                    return Err("nothing to install".into());
                }
                if let Some(bad) = packages.iter().find(|p| !valid_package_name(p)) {
                    return Err(crate::i18n::tf(
                        "refusing suspicious package name '{v1}'",
                        &[("v1", (ui::sanitize(bad)).to_string().as_str())],
                    ));
                }
                let (program, mut args) = match pm {
                    PackageManager::Pacman => ("pacman", s(&["-S", "--needed", "--noconfirm"])),
                    PackageManager::Apt => (
                        "env",
                        s(&[
                            "DEBIAN_FRONTEND=noninteractive",
                            "/usr/bin/apt-get",
                            "-q",
                            "-y",
                            APT_LOCK_WAIT.0,
                            APT_LOCK_WAIT.1,
                            "install",
                        ]),
                    ),
                    PackageManager::Dnf => ("dnf", s(&["-y", "install"])),
                    PackageManager::Zypper => {
                        ("env", s(&["ZYPP_LOCK_TIMEOUT=300", "/usr/bin/zypper", "--non-interactive", "install"]))
                    }
                    PackageManager::Nix => {
                        return Err("on NixOS, programs are added to the system configuration".into());
                    }
                };
                args.extend(packages.iter().cloned());
                plan(true, program, args)
            }
            Self::EnableService(unit) | Self::RestartService(unit) => {
                if !valid_unit_name(unit) {
                    return Err(crate::i18n::tf(
                        "refusing suspicious unit name '{v1}'",
                        &[("v1", (ui::sanitize(unit)).to_string().as_str())],
                    ));
                }
                let verb: &[&str] =
                    if matches!(self, Self::EnableService(_)) { &["enable", "--now"] } else { &["restart"] };
                let mut args = s(verb);
                args.push(unit.clone());
                plan(true, "systemctl", args)
            }
            Self::WriteSystemFile { file, contents } => Plan {
                needs_root: true,
                // `tee` writes stdin to the file; its stdout is discarded.
                program: "tee",
                args: vec![file.path().into()],
                stdin: Some(contents.clone()),
                interactive: false,
            },
            Self::WifiRadioOn => plan(false, "nmcli", s(&["radio", "wifi", "on"])),
            Self::CreateSnapperRootConfig => plan(true, "snapper", s(&["-c", "root", "create-config", "/"])),
            Self::WifiConnect { ssid, security } => {
                if ssid.is_empty() || ssid.len() > 32 {
                    return Err("invalid network name".into());
                }
                if *security == WifiSecurity::Enterprise {
                    return Err("this network needs a username and certificates (work or school Wi-Fi)".into());
                }
                // Shown as technical details; the real steps are in `connect_wifi`.
                let args = if *security == WifiSecurity::Open {
                    vec!["--wait".into(), "30".into(), "device".into(), "wifi".into(), "connect".into(), ssid.clone()]
                } else {
                    vec![
                        "--wait".into(),
                        "30".into(),
                        "connection".into(),
                        "up".into(),
                        "id".into(),
                        ssid.clone(),
                        "passwd-file".into(),
                        "/dev/stdin".into(),
                    ]
                };
                Plan { interactive: true, ..plan(false, "nmcli", args) }
            }
            Self::NtfsInfo { device, after_resize } => {
                check_device(device)?;
                let mut args = vec!["--info".to_string(), "--no-progress-bar".into()];
                if *after_resize {
                    args.push("--force".into());
                }
                args.push(device.clone());
                plan(true, "ntfsresize", args)
            }
            Self::MountWindows { device, writable } => {
                check_device(device)?;
                // The kernel's ntfs3 driver when present (no extra tool), else ntfs-3g.
                let fstype = if kernel_has_ntfs3() { "ntfs3" } else { "ntfs-3g" };
                let ids = current_ids();
                let opts = format!("{},uid={},gid={},umask=077", if *writable { "rw" } else { "ro" }, ids.0, ids.1);
                plan(
                    true,
                    "mount",
                    vec![
                        "--mkdir".into(),
                        "-t".into(),
                        fstype.into(),
                        "-o".into(),
                        opts,
                        device.clone(),
                        crate::windows::MOUNTPOINT.into(),
                    ],
                )
            }
            Self::UnmountWindows => plan(true, "umount", vec![crate::windows::MOUNTPOINT.into()]),
            Self::DumpPartitionTable { disk } => {
                check_device(disk)?;
                plan(true, "sfdisk", vec!["--dump".into(), disk.clone()])
            }
            Self::NtfsResizeTest { device, size } | Self::NtfsResize { device, size } => {
                check_device(device)?;
                if *size < crate::windows::GIB {
                    return Err("refusing an implausibly small size".into());
                }
                let mut args = vec!["--size".into(), size.to_string(), "--no-progress-bar".into()];
                if matches!(self, Self::NtfsResizeTest { .. }) {
                    args.push("--no-action".into());
                }
                args.push(device.clone());
                // ntfsresize asks "Are you sure you want to proceed (y/[n])?": we already asked.
                Plan { stdin: Some("y\n".into()), ..plan(true, "ntfsresize", args) }
            }
            Self::ResizePartition { disk, number, sectors } => {
                check_device(disk)?;
                if *number == 0 || *sectors < crate::windows::GIB / 4096 {
                    return Err("refusing an implausible partition size".into());
                }
                Plan {
                    // ", <size>": keep the start, set the size (in sectors).
                    stdin: Some(format!(",{sectors}\n")),
                    ..plan(
                        true,
                        "sfdisk",
                        vec![
                            "--no-reread".into(),
                            "--no-tell-kernel".into(),
                            "-N".into(),
                            number.to_string(),
                            disk.clone(),
                        ],
                    )
                }
            }
            Self::RereadPartition { disk, number } => {
                check_device(disk)?;
                plan(true, "partx", vec!["-u".into(), "--nr".into(), number.to_string(), disk.clone()])
            }
            Self::DeleteWindowsFiles { paths } => {
                if paths.is_empty() || paths.iter().any(|p| !crate::windows::deletable(p)) {
                    return Err("refusing to delete outside the Windows user folders".into());
                }
                let mut args = vec!["-rf".into(), "--".into()];
                args.extend(paths.iter().map(|p| p.display().to_string()));
                // The partition is opened as this user: no administrator rights needed.
                plan(false, "rm", args)
            }
            Self::AddFlathub => plan(
                false,
                "flatpak",
                s(&[
                    "remote-add",
                    "--user",
                    "--if-not-exists",
                    "flathub",
                    "https://dl.flathub.org/repo/flathub.flatpakrepo",
                ]),
            ),
            Self::InstallFlatpaks { apps } => {
                if apps.is_empty() {
                    return Err("nothing to install".into());
                }
                if let Some(bad) = apps.iter().find(|a| !valid_flatpak_id(a)) {
                    return Err(crate::i18n::tf(
                        "refusing suspicious app id '{v1}'",
                        &[("v1", (ui::sanitize(bad)).to_string().as_str())],
                    ));
                }
                let mut args = s(&["install", "--user", "--noninteractive", "-y", "flathub"]);
                args.extend(apps.iter().cloned());
                plan(false, "flatpak", args)
            }
            Self::CreateWebShortcut(w) => {
                let home =
                    std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute()).ok_or("no home folder")?;
                let dest = home.join(format!(".local/share/applications/pcsa-{}.desktop", w.id()));
                Plan {
                    needs_root: false,
                    // `install -D` creates the folder if needed and writes stdin to the file.
                    program: "install",
                    args: vec!["-D".into(), "-m".into(), "644".into(), "/dev/stdin".into(), dest.display().to_string()],
                    stdin: Some(w.desktop_entry()),
                    interactive: false,
                }
            }
            Self::SetTextScale { schema, percent } => {
                if !(100..=200).contains(percent) {
                    return Err("text size out of range".into());
                }
                let factor = format!("{:.2}", *percent as f64 / 100.0);
                plan(
                    false,
                    "gsettings",
                    vec!["set".into(), schema.schema().into(), "text-scaling-factor".into(), factor],
                )
            }
            Self::FirewalldAllow(service) => {
                plan(true, "firewall-cmd", vec!["--permanent".into(), format!("--add-service={service}")])
            }
            Self::FirewalldReload => plan(true, "firewall-cmd", s(&["--reload"])),
            Self::UfwAllow(rule) => plan(true, "ufw", vec!["allow".into(), rule.to_string()]),
            Self::NixosRebuild => plan(true, "nixos-rebuild", s(&["switch"])),
            Self::QubesInstall { template, distro, packages } => {
                if !crate::qubes::valid_qube_name(template) {
                    return Err("invalid template name".into());
                }
                if packages.is_empty() || packages.iter().any(|p| !valid_package_name(p)) {
                    return Err("invalid package list".into());
                }
                // qvm-run takes the command as one string, run by the template's shell:
                // it is built only from validated package names.
                plan(
                    false,
                    "qvm-run",
                    vec![
                        "--pass-io".into(),
                        "--no-gui".into(),
                        "--user".into(),
                        "root".into(),
                        template.clone(),
                        distro.install_command(packages),
                    ],
                )
            }
            Self::QubesCreate { name, template, label } => {
                if !crate::qubes::valid_qube_name(name)
                    || !crate::qubes::valid_qube_name(template)
                    || !crate::qubes::LABELS.contains(label)
                {
                    return Err("invalid qube settings".into());
                }
                plan(
                    false,
                    "qvm-create",
                    vec!["--template".into(), template.clone(), "--label".into(), label.to_string(), name.clone()],
                )
            }
            Self::QubesUpdateDom0 => plan(true, "qubes-dom0-update", s(&["-y"])),
            Self::QubesUpdateTemplates => plan(false, "qubes-vm-update", Vec::new()),
        })
    }
}

fn check_device(dev: &str) -> Result<(), String> {
    if valid_device(dev) && std::path::Path::new(dev).exists() {
        Ok(())
    } else {
        Err(crate::i18n::tf(
            "'{v1}' is not a disk or partition on this computer",
            &[("v1", (ui::sanitize(dev)).to_string().as_str())],
        ))
    }
}

fn kernel_has_ntfs3() -> bool {
    std::fs::read_to_string("/proc/filesystems").is_ok_and(|f| f.lines().any(|l| l.trim_end().ends_with("ntfs3")))
        || std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|r| {
            let base = format!("/lib/modules/{}/kernel/fs/ntfs3", r.trim());
            std::path::Path::new(&base).exists()
        })
}

/// This user's uid and gid (so the opened Windows files belong to them).
fn current_ids() -> (u32, u32) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |k: &str| {
        status
            .lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    (field("Uid:"), field("Gid:"))
}

/// Closes the Windows partition if the assistant opened it. Closing what we
/// opened ourselves needs no new agreement; it's never anything else.
pub fn close_windows() {
    let mounted = std::fs::read_to_string("/proc/mounts")
        .is_ok_and(|m| m.lines().any(|l| l.split_whitespace().nth(1) == Some(crate::windows::MOUNTPOINT)));
    if !mounted {
        return;
    }
    if let Ok(mut p) = prepare(&Action::UnmountWindows) {
        let _ = p.cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

/// Runs a privileged *read-only* step and returns its output (stdout + stderr).
pub fn run_captured(action: &Action) -> Result<String, String> {
    if !matches!(action, Action::NtfsInfo { .. } | Action::DumpPartitionTable { .. }) {
        return Err("only read-only steps can be captured".into());
    }
    let mut p = prepare(action)?;
    if p.elevate && !confirm_admin_password() {
        return Err("administrator password not accepted".into());
    }
    let out = p.cmd.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() || matches!(action, Action::NtfsInfo { .. }) {
        Ok(text)
    } else {
        Err(ui::sanitize(text.trim()))
    }
}

/// Finds how to get root: sudo, then doas, then pkexec.
fn elevator() -> Option<PathBuf> {
    ["sudo", "doas", "pkexec"].into_iter().find_map(find_binary)
}

fn quote_for_display(arg: &str) -> String {
    let arg = ui::sanitize(arg);
    if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "-_./@:=+".contains(c)) {
        arg
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// With sudo, checks the password up front (cached for a few minutes), with a
/// friendly prompt, so a mistyped password is explained instead of surfacing
/// as a cryptic failure of the real command.
fn confirm_admin_password() -> bool {
    let Some(sudo) = find_binary("sudo") else { return true };
    if elevator().as_deref() != Some(sudo.as_path()) {
        return true; // doas / pkexec handle their own prompt
    }
    // Already authorized recently: no prompt at all.
    if Command::new(&sudo).args(["-n", "-v"]).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) {
        return true;
    }
    ui::explain_password("Your computer will now ask for your password: the one you use to log in.");
    let ok = Command::new(&sudo)
        .args(["-v", "-p", &crate::i18n::t("  Your password (for administrator rights): ")])
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        ui::warn("Your password wasn't accepted, so I left everything as it was.");
        ui::info(
            "Note: after several wrong tries, some computers pause password checks for a few minutes. \
             If that happens, take a short break and run me again.",
        );
    }
    ok
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Declined,
    DryRun,
    Failed(String),
}

impl Outcome {
    pub fn ok(&self) -> bool {
        matches!(self, Outcome::Done)
    }
}

struct Prepared {
    cmd: Command,
    argv: Vec<String>,
    stdin: Option<String>,
    elevate: bool,
    interactive: bool,
}

fn prepare(action: &Action) -> Result<Prepared, String> {
    let plan = action.plan()?;
    let program = find_binary(plan.program).ok_or_else(|| {
        if ui::beginner() {
            "a tool it needs is missing on this computer".to_string()
        } else {
            crate::i18n::tf("'{v1}' is not installed on this system", &[("v1", (plan.program).to_string().as_str())])
        }
    })?;
    let mut argv: Vec<String> = Vec::new();
    let elevate = plan.needs_root && !crate::system::is_root();
    let mut cmd = if elevate {
        let el = elevator().ok_or(if ui::beginner() {
            "it needs the computer's administrator permission, which I can't ask for here (the person who set \
             up this computer can help)"
        } else {
            "this needs administrator rights, but sudo/doas/pkexec were not found"
        })?;
        argv.push(el.display().to_string());
        let mut c = Command::new(&el);
        if el.ends_with("sudo") {
            c.arg("--");
            argv.push("--".into());
        }
        c.arg(&program);
        c
    } else {
        Command::new(&program)
    };
    argv.push(program.display().to_string());
    argv.extend(plan.args.iter().cloned());
    cmd.args(&plan.args);
    Ok(Prepared { cmd, argv, stdin: plan.stdin, elevate, interactive: plan.interactive })
}

fn show(action: &Action, p: &Prepared) {
    ui::details(&p.argv.iter().map(|a| quote_for_display(a)).collect::<Vec<_>>().join(" "));
    if let Some(content) = &p.stdin
        && !ui::beginner()
    {
        ui::info(&ui::dim("Content to be written:"));
        for line in content.lines() {
            ui::info(&ui::dim(&format!("  │ {line}")));
        }
    }
    let _ = action;
}

/// apt waits (up to 5 minutes) for background updates to release their lock
/// instead of failing at once — common right after a desktop boots.
const APT_LOCK_WAIT: (&str, &str) = ("-o", "DPkg::Lock::Timeout=300");

/// Keep only the most recent step logs.
const MAX_LOGS: usize = 30;

fn pacman_running() -> bool {
    std::fs::read_dir("/proc")
        .map(|it| {
            it.flatten().any(|e| {
                std::fs::read_to_string(e.path().join("comm"))
                    .is_ok_and(|c| matches!(c.trim(), "pacman" | "yay" | "paru"))
            })
        })
        .unwrap_or(false)
}

/// pacman refuses to start while another one runs. Wait for it, kindly.
/// Returns false if the lock stays (e.g. left over from a crash).
fn wait_for_pacman() -> bool {
    let lock = std::path::Path::new("/var/lib/pacman/db.lck");
    if !lock.exists() {
        return true;
    }
    if !pacman_running() {
        ui::warn(
            "The software installer seems stuck: it left a lock behind (probably after an interrupted update). \
             Restarting the computer usually fixes this.",
        );
        ui::details("stale lock: /var/lib/pacman/db.lck (remove it only if no pacman is running)");
        return false;
    }
    ui::info("Your computer is already installing something. I'll wait until it's finished...");
    let start = std::time::Instant::now();
    ui::spinner("Waiting for the other installation", || {
        !lock.exists() || start.elapsed() > std::time::Duration::from_secs(600)
    });
    !lock.exists()
}

/// Free space (bytes) on the filesystem holding `path`.
fn free_bytes(path: &str) -> Option<u64> {
    let out = crate::system::run_capture("df", &["--output=avail", "-B1", path])?;
    out.lines().nth(1)?.trim().parse().ok()
}

/// Installing needs room: warn before starting rather than failing halfway.
fn check_space(actions: &[&Action]) {
    let installs_system =
        actions.iter().any(|a| matches!(a, Action::InstallPackages { .. } | Action::RefreshPackageIndex(_)));
    let installs_user = actions.iter().any(|a| matches!(a, Action::InstallFlatpaks { .. }));
    let low = |path: &str, need: u64| free_bytes(path).filter(|f| *f < need);
    let short = if installs_system { low("/", 1_500_000_000) } else { None }.or(if installs_user {
        std::env::var("HOME").ok().and_then(|h| low(&h, 2_000_000_000))
    } else {
        None
    });
    if let Some(free) = short {
        ui::warn(&crate::i18n::tf(
            "Your computer is almost full ({free} free). Installing may not fit; deleting old files or emptying the \
             trash first can help.",
            &[("free", &ui::friendly_size(free))],
        ));
    }
}

fn prune_logs(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut logs: Vec<_> = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("step-"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if logs.len() <= MAX_LOGS {
        return;
    }
    logs.sort();
    for (_, p) in &logs[..logs.len() - MAX_LOGS] {
        let _ = std::fs::remove_file(p);
    }
}

fn log_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    let dir = base.join("pc-setup-assistant/logs");
    std::fs::create_dir_all(&dir).ok()?;
    prune_logs(&dir);
    Some(dir)
}

/// Runs a prepared command. Long, non-interactive steps run quietly behind a
/// progress line with their output saved to a log (shown in expert mode).
fn run(action: &Action, mut p: Prepared) -> Outcome {
    if matches!(
        action,
        Action::InstallPackages { pm: PackageManager::Pacman, .. }
            | Action::RefreshPackageIndex(PackageManager::Pacman)
    ) && !wait_for_pacman()
    {
        return Outcome::Failed("the package database is locked".into());
    }
    ui::marker("run", &action.describe());
    let quiet = !p.interactive && ui::level() != ui::Level::Expert;
    let mut log_path = None;
    if quiet {
        // Nanoseconds: quick steps in a row must not overwrite each other's log.
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        if let Some(path) = log_dir().map(|d| d.join(format!("step-{stamp}.log")))
            && let Ok(mut out) = File::create(&path)
            && let Ok(err) = out.try_clone()
        {
            let _ = writeln!(out, "$ {}", p.argv.join(" "));
            p.cmd.stdout(out).stderr(err);
            log_path = Some(path);
        } else {
            p.cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    p.cmd.stdin(if p.stdin.is_some() {
        Stdio::piped()
    } else if quiet {
        Stdio::null()
    } else {
        Stdio::inherit()
    });
    if p.stdin.is_some() && !quiet {
        p.cmd.stdout(Stdio::null());
    }

    let child = p.cmd.spawn().and_then(|mut child| {
        if let (Some(content), Some(mut stdin)) = (&p.stdin, child.stdin.take()) {
            stdin.write_all(content.as_bytes())?;
        }
        Ok(child)
    });
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            ui::warn(&crate::i18n::tf("I couldn't start that step: {e}", &[("e", (e).to_string().as_str())]));
            return Outcome::Failed(e.to_string());
        }
    };
    let status = if quiet {
        let mut status = None;
        let label = action.describe_for_user();
        ui::spinner(&label, || {
            status = child.try_wait().ok().flatten();
            status.is_some()
        });
        status.ok_or_else(|| std::io::Error::other("lost track of the step"))
    } else {
        child.wait()
    };

    match status {
        Ok(st) if st.success() => {
            ui::success(&crate::i18n::tf("Done: {what}.", &[("what", &lower_first(&action.describe_for_user()))]));
            Outcome::Done
        }
        Ok(st) => {
            ui::warn("That step didn't work. Nothing else was changed.");
            if let Some(path) = &log_path {
                if let Ok(text) = std::fs::read_to_string(path) {
                    for line in text.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev() {
                        ui::info(&ui::dim(&ui::sanitize(line)));
                    }
                }
                ui::info(&ui::dim(&crate::i18n::tf(
                    "(The full report is saved in {v1})",
                    &[("v1", (path.display()).to_string().as_str())],
                )));
            }
            Outcome::Failed(crate::i18n::tf("the command ended with {st}", &[("st", (st).to_string().as_str())]))
        }
        Err(e) => {
            ui::warn(&crate::i18n::tf("I couldn't run that step: {e}", &[("e", (e).to_string().as_str())]));
            Outcome::Failed(e.to_string())
        }
    }
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Shows one action, asks for agreement, then runs it.
pub fn execute(action: &Action, dry_run: bool) -> Outcome {
    let p = match prepare(action) {
        Ok(p) => p,
        Err(e) => {
            ui::warn(&crate::i18n::tf("I can't do this step: {e}.", &[("e", (e).to_string().as_str())]));
            return Outcome::Failed(e);
        }
    };
    println!();
    ui::say(&crate::i18n::tf(
        "Here is what I'd like to do: {action}.",
        &[("action", ui::bold(&action.describe_for_user()).as_str())],
    ));
    show(action, &p);
    if dry_run {
        ui::info(&ui::yellow("(dry run: nothing was executed)"));
        return Outcome::DryRun;
    }
    if !ui::ask_yes_no(
        "confirm",
        "Shall I go ahead?",
        true,
        "I'll do exactly what's written above, nothing more. Say no to skip it.",
    ) {
        ui::info("Okay, I've skipped that step.");
        return Outcome::Declined;
    }
    if p.elevate && !confirm_admin_password() {
        return Outcome::Failed("administrator password not accepted".into());
    }
    if let Action::WifiConnect { ssid, security } = action {
        ui::marker("run", &action.describe());
        return connect_wifi(ssid, *security);
    }
    check_space(&[action]);
    run(action, p)
}

/// Does changing the network need an extra authorization (polkit "auth")?
/// Then NetworkManager must be able to ask for it, so its output can't be hidden.
fn network_needs_auth() -> bool {
    crate::system::run_capture("nmcli", &["-t", "-f", "PERMISSION,VALUE", "general", "permissions"]).is_some_and(
        |out| {
            out.lines()
                .any(|l| l.starts_with("org.freedesktop.NetworkManager.network-control:") && l.ends_with(":auth"))
        },
    )
}

/// Runs nmcli with captured output (shown only if something goes wrong).
fn nmcli(args: &[&str], stdin: Option<&str>) -> (bool, String) {
    let Some(bin) = find_binary("nmcli") else { return (false, "nmcli is missing".into()) };
    if network_needs_auth() {
        let mut cmd = Command::new(bin);
        cmd.arg("--ask").args(args).stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::inherit() });
        let ok = cmd
            .spawn()
            .and_then(|mut c| {
                if let (Some(text), Some(mut pipe)) = (stdin, c.stdin.take()) {
                    pipe.write_all(text.as_bytes())?;
                }
                c.wait()
            })
            .is_ok_and(|s| s.success());
        return (ok, String::new());
    }
    let child = Command::new(bin)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let Ok(mut child) = child else { return (false, "couldn't start nmcli".into()) };
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let _ = pipe.write_all(text.as_bytes());
    }
    let mut out = None;
    ui::spinner("Connecting", || {
        out = child.try_wait().ok().flatten();
        out.is_some()
    });
    let output = child.wait_with_output();
    let ok = out.is_some_and(|s| s.success());
    let text = output
        .map(|o| format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
        .unwrap_or_default();
    (ok, ui::sanitize(text.trim()))
}

/// Connects to a Wi-Fi network. For protected networks, the assistant asks
/// for the password itself (nothing shown on screen) and hands it to
/// NetworkManager through a pipe — never on a command line, where other
/// programs could see it. NetworkManager then remembers it for next time.
fn connect_wifi(ssid: &str, security: WifiSecurity) -> Outcome {
    if security == WifiSecurity::Open {
        let (ok, out) = nmcli(&["--wait", "30", "device", "wifi", "connect", ssid], None);
        return if ok {
            Outcome::Done
        } else {
            ui::warn("I couldn't connect to that network. It may be too far away right now.");
            ui::details(&out);
            Outcome::Failed("connection failed".into())
        };
    }
    // Reuse a profile the computer already knows, or create one (without the password).
    let known = crate::system::run_capture("nmcli", &["-t", "-f", "NAME", "connection", "show"])
        .is_some_and(|l| l.lines().any(|n| n.replace("\\:", ":") == ssid));
    let mut created_uuid = None;
    if !known {
        let (ok, out) = nmcli(
            &[
                "connection",
                "add",
                "type",
                "wifi",
                "con-name",
                ssid,
                "ifname",
                "*",
                "ssid",
                ssid,
                "wifi-sec.key-mgmt",
                security.key_mgmt(),
            ],
            None,
        );
        if !ok {
            ui::warn("I couldn't prepare the connection to that network.");
            ui::details(&out);
            return Outcome::Failed("profile creation failed".into());
        }
        // "Connection 'X' (uuid) successfully added."
        created_uuid = out.split('(').nth(1).and_then(|r| r.split(')').next()).map(str::to_string);
    }
    let target: Vec<&str> = match &created_uuid {
        Some(u) => vec!["uuid", u.as_str()],
        None => vec!["id", ssid],
    };

    let mut result = Outcome::Declined;
    for attempt in 1..=5 {
        let prompt = if attempt == 1 {
            crate::i18n::tf(
                "Type the password of the Wi-Fi network \"{v1}\", then press Enter. It's often written on a sticker \
                 on your internet box. For your safety, nothing appears on the screen while you type.",
                &[("v1", (ui::sanitize(ssid)).to_string().as_str())],
            )
        } else {
            "Type the Wi-Fi password again, then press Enter.".to_string()
        };
        let Some(password) = ui::ask_secret("wifi-password", &prompt) else {
            ui::info("Okay, I didn't connect.");
            break;
        };
        if password.chars().count() < 8 || password.chars().count() > 63 {
            ui::say("Wi-Fi passwords have between 8 and 63 characters. Let's check it once more.");
            continue;
        }
        let mut args = vec!["--wait", "30", "connection", "up"];
        args.extend(&target);
        args.extend(["passwd-file", "/dev/stdin"]);
        let (ok, out) = nmcli(&args, Some(&format!("802-11-wireless-security.psk:{password}\n")));
        drop(password);
        if ok {
            result = Outcome::Done;
            break;
        }
        result = Outcome::Failed("connection failed".into());
        ui::say(
            "That didn't connect. Usually it's a small typo in the password: capital letters matter, and some \
             characters look alike (0 and O, 1 and l).",
        );
        ui::details(&out);
        if !ui::ask_yes_no(
            "wifi-retry",
            "Would you like to try again?",
            true,
            "I'll ask for the password once more. Take your time.",
        ) {
            break;
        }
    }
    // Don't leave a half-made profile behind.
    if result != Outcome::Done
        && let Some(u) = &created_uuid
    {
        let _ = nmcli(&["connection", "delete", "uuid", u], None);
    }
    result
}

/// Several related actions under a single agreement (gentler for beginners).
/// Stops at the first failure. Returns one outcome per action that was attempted.
pub fn execute_batch(intro: &str, actions: &[Action], dry_run: bool) -> Vec<Outcome> {
    // One outcome per action, in order (callers zip them with `actions`).
    // A step that needs a tool installed by an earlier step of the same group
    // (e.g. Snapper's setup after installing Snapper) is prepared just before
    // it runs, not now.
    enum Step {
        Ready(Box<Prepared>),
        Later,
        Skip(String),
    }
    let mut steps = Vec::new();
    for (i, a) in actions.iter().enumerate() {
        let installs_before =
            actions[..i].iter().any(|b| matches!(b, Action::InstallPackages { .. } | Action::InstallFlatpaks { .. }));
        steps.push(match prepare(a) {
            Ok(p) => Step::Ready(Box::new(p)),
            Err(_) if installs_before => Step::Later,
            Err(e) => {
                ui::warn(&crate::i18n::tf(
                    "I'll skip one step ({v1}): {e}.",
                    &[("v1", (a.describe_for_user()).to_string().as_str()), ("e", (e).to_string().as_str())],
                ));
                Step::Skip(e)
            }
        });
    }
    let runnable = steps.iter().filter(|s| !matches!(s, Step::Skip(_))).count();
    let skipped = |steps: Vec<Step>, out: fn() -> Outcome| -> Vec<Outcome> {
        steps.into_iter().map(|s| if let Step::Skip(e) = s { Outcome::Failed(e) } else { out() }).collect()
    };
    if runnable == 0 {
        return skipped(steps, || Outcome::Declined);
    }
    println!();
    ui::say(intro);
    for (a, s) in actions.iter().zip(&steps) {
        if !matches!(s, Step::Skip(_)) {
            ui::bullet(&a.describe_for_user());
        }
    }
    for (a, s) in actions.iter().zip(&steps) {
        if let Step::Ready(p) = s {
            show(a, p);
        }
    }
    if dry_run {
        ui::info(&ui::yellow("(dry run: nothing was executed)"));
        return skipped(steps, || Outcome::DryRun);
    }
    if !ui::ask_yes_no(
        "confirm-batch",
        "Shall I go ahead?",
        true,
        "I'll do exactly the steps listed above, nothing more. Say no to skip them.",
    ) {
        ui::info("Okay, I've skipped these steps.");
        return skipped(steps, || Outcome::Declined);
    }
    let needs_root = steps.iter().any(|s| matches!(s, Step::Ready(p) if p.elevate))
        || actions.iter().zip(&steps).any(|(a, s)| matches!(s, Step::Later) && a.plan().is_ok_and(|p| p.needs_root));
    if needs_root && !confirm_admin_password() {
        return actions.iter().map(|_| Outcome::Failed("administrator password not accepted".into())).collect();
    }
    check_space(
        &actions.iter().zip(&steps).filter(|(_, s)| !matches!(s, Step::Skip(_))).map(|(a, _)| a).collect::<Vec<_>>(),
    );
    let mut outcomes = Vec::new();
    let mut stopped = false;
    for (a, s) in actions.iter().zip(steps) {
        if stopped {
            outcomes.push(Outcome::Declined);
            continue;
        }
        let out = match s {
            Step::Skip(e) => Outcome::Failed(e),
            Step::Ready(p) => run(a, *p),
            Step::Later => match prepare(a) {
                Ok(p) => {
                    show(a, &p);
                    run(a, p)
                }
                Err(e) => {
                    ui::warn(&crate::i18n::tf(
                        "I'll skip one step ({v1}): {e}.",
                        &[("v1", (a.describe_for_user()).to_string().as_str()), ("e", (e).to_string().as_str())],
                    ));
                    Outcome::Failed(e)
                }
            },
        };
        stopped = matches!(out, Outcome::Failed(_));
        outcomes.push(out);
    }
    outcomes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_names() {
        assert!(valid_package_name("libreoffice-fresh"));
        assert!(valid_package_name("g++"));
        assert!(!valid_package_name("-y"));
        assert!(!valid_package_name("foo;rm -rf /"));
        assert!(!valid_package_name("Foo"));
        assert!(!valid_package_name(""));
    }

    #[test]
    fn unit_names() {
        assert!(valid_unit_name("earlyoom.service"));
        assert!(valid_unit_name("fstrim.timer"));
        assert!(!valid_unit_name("--now"));
        assert!(!valid_unit_name("foo"));
    }

    #[test]
    fn install_plan_rejects_bad_names() {
        let a = Action::InstallPackages { pm: PackageManager::Apt, packages: vec!["ok".into(), "-o=x".into()] };
        assert!(a.plan().is_err());
        let a = Action::InstallPackages { pm: PackageManager::Pacman, packages: vec!["htop".into()] };
        let p = a.plan().unwrap();
        assert_eq!(p.args, vec!["-S", "--needed", "--noconfirm", "htop"]);
        assert!(p.needs_root);
        let a = Action::InstallPackages { pm: PackageManager::Apt, packages: vec!["mpv".into()] };
        assert_eq!(a.plan().unwrap().args.last().unwrap(), "mpv");
    }

    #[test]
    fn wifi_ssid_is_a_single_argument() {
        let a = Action::WifiConnect { ssid: "Café; reboot".into(), security: WifiSecurity::Open };
        let p = a.plan().unwrap();
        assert_eq!(p.args.last().unwrap(), "Café; reboot");
        assert!(!p.needs_root && p.interactive);
        let a = Action::WifiConnect { ssid: "Box".into(), security: WifiSecurity::Psk };
        assert!(a.plan().unwrap().args.contains(&"passwd-file".to_string()));
        assert!(Action::WifiConnect { ssid: "Work".into(), security: WifiSecurity::Enterprise }.plan().is_err());
    }

    #[test]
    fn wifi_security_from_scan() {
        assert_eq!(WifiSecurity::from_nmcli(""), WifiSecurity::Open);
        assert_eq!(WifiSecurity::from_nmcli("--"), WifiSecurity::Open);
        assert_eq!(WifiSecurity::from_nmcli("WPA2"), WifiSecurity::Psk);
        assert_eq!(WifiSecurity::from_nmcli("WPA2 WPA3"), WifiSecurity::Psk);
        assert_eq!(WifiSecurity::from_nmcli("WPA3"), WifiSecurity::Sae);
        assert_eq!(WifiSecurity::from_nmcli("WPA2 802.1X"), WifiSecurity::Enterprise);
    }

    #[test]
    fn simple_descriptions_have_no_jargon() {
        let a = Action::InstallPackages { pm: PackageManager::Pacman, packages: vec!["earlyoom".into()] };
        assert!(!a.describe_simple().contains("earlyoom"));
        assert_eq!(
            Action::EnableService("fstrim.timer".into()).describe_simple(),
            "Keep your disk fast with a weekly tidy-up"
        );
    }

    #[test]
    fn new_action_validation() {
        assert!(valid_flatpak_id("org.keepassxc.KeePassXC") && valid_flatpak_id("com.valvesoftware.Steam"));
        assert!(!valid_flatpak_id("steam") && !valid_flatpak_id("org..x") && !valid_flatpak_id("org.x.y;rm"));
        let a = Action::InstallFlatpaks { apps: vec!["org.signal.Signal".into()] };
        assert_eq!(a.plan().unwrap().args.last().unwrap(), "org.signal.Signal");
        assert!(!a.plan().unwrap().needs_root);
        assert!(Action::SetTextScale { schema: TextSchema::Gnome, percent: 500 }.plan().is_err());
        assert_eq!(
            Action::SetTextScale { schema: TextSchema::Gnome, percent: 125 }.plan().unwrap().args.last().unwrap(),
            "1.25"
        );
        let q = Action::QubesCreate { name: "bank;rm".into(), template: "fedora-41".into(), label: "green" };
        assert!(q.plan().is_err());
        let q = Action::QubesInstall {
            template: "debian-12".into(),
            distro: crate::qubes::TemplateDistro::Debian,
            packages: vec!["mpv".into()],
        };
        assert!(q.plan().unwrap().args.last().unwrap().ends_with("install mpv"));
        assert!(WebApp::WhatsApp.desktop_entry().contains("Exec=xdg-open https://web.whatsapp.com"));
    }

    #[test]
    fn disk_actions_are_validated() {
        assert!(valid_device("/dev/sda3") && valid_device("/dev/nvme0n1p3") && valid_device("/dev/vdb"));
        assert!(
            !valid_device("/dev/../etc")
                && !valid_device("sda")
                && !valid_device("/dev/sda;rm")
                && !valid_device("/dev/")
        );
        let del = Action::DeleteWindowsFiles { paths: vec!["/run/pcsa-windows/Windows/System32".into()] };
        assert!(del.plan().is_err());
        let del = Action::DeleteWindowsFiles { paths: vec!["/home/alex".into()] };
        assert!(del.plan().is_err());
    }

    #[test]
    fn batch_reports_one_outcome_per_step_in_dry_run() {
        // A tool that doesn't exist, after an install step: deferred, not dropped.
        let list = [
            Action::InstallPackages { pm: PackageManager::Pacman, packages: vec!["snapper".into()] },
            Action::CreateSnapperRootConfig,
        ];
        let outs = execute_batch("test", &list, true);
        assert_eq!(outs.len(), list.len());
    }

    #[test]
    fn flatpak_apps_have_friendly_names() {
        assert!(friendly_package("com.abisource.AbiWord").starts_with("AbiWord"));
    }

    #[test]
    fn apt_waits_for_background_updates() {
        let a = Action::InstallPackages { pm: PackageManager::Apt, packages: vec!["mpv".into()] };
        assert!(a.plan().unwrap().args.windows(2).any(|w| w == ["-o", "DPkg::Lock::Timeout=300"]));
    }

    #[test]
    fn old_logs_are_pruned() {
        let dir = std::env::temp_dir().join(format!("pcsa-logs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..(MAX_LOGS + 5) {
            std::fs::write(dir.join(format!("step-{i:03}.log")), "x").unwrap();
        }
        std::fs::write(dir.join("keep.txt"), "x").unwrap();
        prune_logs(&dir);
        let left = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(left, MAX_LOGS + 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn display_quoting() {
        assert_eq!(quote_for_display("htop"), "htop");
        assert_eq!(quote_for_display("My Wifi"), "'My Wifi'");
        assert_eq!(quote_for_display("it's"), r"'it'\''s'");
    }
}
