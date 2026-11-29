//! Read-only detection of the machine: hardware, distribution, disks, tools.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Only these directories are searched for binaries. We never trust `$PATH`,
/// so a binary dropped in `~/bin` cannot impersonate `pacman` or `sudo`.
/// All are writable by root only; the `/run/...` ones exist on NixOS
/// (`/run/wrappers/bin` holds the setuid `sudo`).
const TRUSTED_DIRS: [&str; 6] =
    ["/run/wrappers/bin", "/usr/bin", "/usr/sbin", "/bin", "/sbin", "/run/current-system/sw/bin"];

pub fn find_binary(name: &str) -> Option<PathBuf> {
    TRUSTED_DIRS.iter().map(|d| Path::new(d).join(name)).find(|p| p.is_file())
}

/// Runs a read-only helper and returns its stdout, or None on any failure.
pub fn run_capture(bin: &str, args: &[&str]) -> Option<String> {
    let path = find_binary(bin)?;
    let out = Command::new(path)
        .args(args)
        .env("LC_ALL", "C") // stable, parseable output
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn is_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(2).map(|euid| euid == "0"))
        })
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageManager {
    Pacman,
    Apt,
    Dnf,
    Zypper,
    /// NixOS: packages are declared in a module and applied with nixos-rebuild.
    Nix,
}

impl PackageManager {
    pub fn binary(self) -> &'static str {
        match self {
            Self::Pacman => "pacman",
            Self::Apt => "apt-get",
            Self::Dnf => "dnf",
            Self::Zypper => "zypper",
            Self::Nix => "nixos-rebuild",
        }
    }

    fn detect(platform: &crate::platform::Platform) -> Option<Self> {
        if platform.kind == crate::platform::Kind::NixOS {
            return find_binary("nixos-rebuild").map(|_| Self::Nix);
        }
        [Self::Pacman, Self::Apt, Self::Dnf, Self::Zypper].into_iter().find(|pm| find_binary(pm.binary()).is_some())
    }
}

#[derive(Debug, Clone, Default)]
pub struct Partition {
    pub name: String,
    pub size: u64,
    pub fstype: Option<String>,
    pub mountpoint: Option<String>,
    pub fsavail: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct Disk {
    pub name: String,
    pub size: u64,
    pub rotational: bool,
    pub removable: bool,
    pub model: Option<String>,
    pub partitions: Vec<Partition>,
}

impl Disk {
    pub fn kind(&self) -> &'static str {
        if self.name.starts_with("nvme") {
            "NVMe SSD"
        } else if self.rotational {
            "hard drive (HDD)"
        } else {
            "SSD / flash"
        }
    }

    pub fn holds_root(&self) -> bool {
        self.partitions.iter().any(|p| p.mountpoint.as_deref() == Some("/"))
    }
}

#[derive(Debug, Clone, Default)]
pub struct SystemProfile {
    pub distro_name: String,
    /// Short name without version ("Ubuntu", "Debian GNU/Linux"), for beginners.
    pub distro_short: String,
    pub distro_id: String,
    pub id_like: String,
    pub kernel: String,
    pub cpu_model: String,
    pub cpu_threads: usize,
    /// CPU supports AVX2 (fast AI kernels).
    pub avx2: bool,
    pub ram_mb: u64,
    pub swap_mb: u64,
    pub zram_active: bool,
    /// systemd-oomd already protects against out-of-memory freezes (Fedora default).
    pub oomd_active: bool,
    pub snapper_configured: bool,
    pub uefi: bool,
    pub root_fs: Option<String>,
    pub root_avail: Option<u64>,
    pub disks: Vec<Disk>,
    pub pkg_manager: Option<PackageManager>,
    pub desktop: Option<String>,
    pub has_nmcli: bool,
    pub platform: crate::platform::Platform,
}

impl SystemProfile {
    pub fn detect() -> Self {
        let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let platform = crate::platform::Platform::detect(
            &os_release_field(&os, "ID").unwrap_or_default(),
            &os_release_field(&os, "VARIANT_ID").unwrap_or_default(),
        );
        let (ram_mb, swap_mb) = parse_meminfo(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default());
        let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let (cpu_model, cpu_threads) = parse_cpuinfo(&cpuinfo);
        let avx2 =
            cpuinfo.lines().find(|l| l.starts_with("flags")).is_some_and(|l| l.split_whitespace().any(|f| f == "avx2"));
        let disks = run_capture("lsblk", &["-J", "-b", "-o", "NAME,SIZE,TYPE,ROTA,RM,MODEL,FSTYPE,MOUNTPOINT,FSAVAIL"])
            .map(|j| parse_lsblk(&j))
            .unwrap_or_default();
        let root = disks.iter().flat_map(|d| &d.partitions).find(|p| p.mountpoint.as_deref() == Some("/"));
        let root_fs = run_capture("findmnt", &["-n", "-o", "FSTYPE", "/"])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| root.and_then(|p| p.fstype.clone()));

        SystemProfile {
            distro_name: os_release_field(&os, "PRETTY_NAME").unwrap_or_else(|| "Linux".into()),
            distro_short: os_release_field(&os, "NAME").unwrap_or_else(|| "Linux".into()),
            distro_id: os_release_field(&os, "ID").unwrap_or_default(),
            id_like: os_release_field(&os, "ID_LIKE").unwrap_or_default(),
            kernel: std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .map(|s| s.trim().to_string())
                .unwrap_or_default(),
            cpu_model,
            cpu_threads,
            avx2,
            ram_mb,
            swap_mb,
            zram_active: std::fs::read_to_string("/proc/swaps").is_ok_and(|s| s.contains("zram")),
            oomd_active: run_capture("systemctl", &["is-active", "systemd-oomd.service"])
                .is_some_and(|s| s.trim() == "active"),
            snapper_configured: Path::new("/etc/snapper/configs/root").exists(),
            uefi: Path::new("/sys/firmware/efi").exists(),
            root_avail: root.and_then(|p| p.fsavail),
            root_fs,
            disks,
            pkg_manager: PackageManager::detect(&platform),
            desktop: std::env::var("XDG_CURRENT_DESKTOP").ok().filter(|s| !s.is_empty()),
            has_nmcli: find_binary("nmcli").is_some(),
            platform,
        }
    }

    pub fn is_arch_like(&self) -> bool {
        self.distro_id == "arch" || self.id_like.split_whitespace().any(|w| w == "arch")
    }

    /// One friendly line for people new to computers.
    pub fn friendly_summary(&self) -> String {
        let storage: u64 = self.disks.iter().filter(|d| !d.removable).map(|d| d.size).sum();
        let name = if self.distro_short.is_empty() { "Linux" } else { self.distro_short.trim() };
        crate::i18n::tf(
            "Your computer runs {name}, with {v1} of memory and {v2} of storage.",
            &[
                ("name", (name).to_string().as_str()),
                ("v1", (crate::ui::friendly_size(self.ram_mb * 1024 * 1024)).to_string().as_str()),
                ("v2", (crate::ui::friendly_size(storage)).to_string().as_str()),
            ],
        )
    }

    pub fn is_low_end(&self) -> bool {
        self.ram_mb < 4096 || self.cpu_threads <= 2
    }

    /// Plain-text summary, used both for display and as LLM context.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "Distribution: {}\nKernel: {}\nCPU: {} ({} threads)\nMemory: {:.1} GiB RAM, {:.1} GiB swap{}\nFirmware: {}\n",
            self.distro_name,
            self.kernel,
            self.cpu_model,
            self.cpu_threads,
            self.ram_mb as f64 / 1024.0,
            self.swap_mb as f64 / 1024.0,
            if self.zram_active { " (zram active)" } else { "" },
            if self.uefi { "UEFI" } else { "Legacy BIOS" },
        );
        if let Some(fs) = &self.root_fs {
            s.push_str(&crate::i18n::tf("System filesystem: {fs}", &[("fs", (fs).to_string().as_str())]));
            if let Some(a) = self.root_avail {
                s.push_str(&format!(" ({} free)", crate::ui::human_bytes(a)));
            }
            s.push('\n');
        }
        if let Some(d) = &self.desktop {
            s.push_str(&format!("Desktop: {d}\n"));
        }
        for d in &self.disks {
            s.push_str(&format!(
                "Disk /dev/{}: {} {}{}{}\n",
                d.name,
                crate::ui::human_bytes(d.size),
                d.kind(),
                d.model.as_deref().map(|m| format!(", {m}")).unwrap_or_default(),
                if d.removable { ", removable" } else { "" },
            ));
        }
        crate::ui::sanitize(&s)
    }
}

fn os_release_field(content: &str, key: &str) -> Option<String> {
    content.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').trim_matches('\'').to_string())
    })
}

fn parse_meminfo(content: &str) -> (u64, u64) {
    let get = |key: &str| {
        content
            .lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .map(|kb| kb / 1024)
            .unwrap_or(0)
    };
    (get("MemTotal:"), get("SwapTotal:"))
}

fn parse_cpuinfo(content: &str) -> (String, usize) {
    let model = content
        .lines()
        .find(|l| l.starts_with("model name") || l.starts_with("Model"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_else(|| "Unknown CPU".into());
    let threads = content.lines().filter(|l| l.starts_with("processor")).count();
    let threads =
        if threads == 0 { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) } else { threads };
    (model, threads)
}

// lsblk's JSON changed over versions: numbers/booleans may be strings.
fn as_u64(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())
}
fn as_bool(v: &Value) -> bool {
    v.as_bool()
        .or_else(|| v.as_str().map(|s| s == "1" || s == "true"))
        .or_else(|| v.as_u64().map(|n| n == 1))
        .unwrap_or(false)
}
fn as_string(v: &Value) -> Option<String> {
    v.as_str().map(|s| crate::ui::sanitize(s.trim())).filter(|s| !s.is_empty())
}

fn collect_partitions(node: &Value, out: &mut Vec<Partition>) {
    for child in node["children"].as_array().into_iter().flatten() {
        out.push(Partition {
            name: as_string(&child["name"]).unwrap_or_default(),
            size: as_u64(&child["size"]).unwrap_or(0),
            fstype: as_string(&child["fstype"]),
            mountpoint: as_string(&child["mountpoint"]),
            fsavail: as_u64(&child["fsavail"]),
        });
        // LVM / LUKS layers nest further down.
        collect_partitions(child, out);
    }
}

pub fn parse_lsblk(json: &str) -> Vec<Disk> {
    let Ok(root) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    root["blockdevices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["type"].as_str() == Some("disk"))
        .filter_map(|d| {
            let name = as_string(&d["name"])?;
            if name.starts_with("zram") || name.starts_with("loop") {
                return None;
            }
            let mut partitions = Vec::new();
            collect_partitions(d, &mut partitions);
            Some(Disk {
                name,
                size: as_u64(&d["size"]).unwrap_or(0),
                rotational: as_bool(&d["rota"]),
                removable: as_bool(&d["rm"]),
                model: as_string(&d["model"]),
                partitions,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lsblk_new_and_old_formats() {
        let new = r#"{"blockdevices":[
          {"name":"sda","size":256060514304,"type":"disk","rota":false,"rm":false,"model":"SSD 256","fstype":null,"mountpoint":null,"fsavail":null,
           "children":[{"name":"sda1","size":536870912,"type":"part","rota":false,"rm":false,"model":null,"fstype":"vfat","mountpoint":"/boot","fsavail":400000000},
                       {"name":"sda2","size":255000000000,"type":"part","rota":false,"rm":false,"model":null,"fstype":"btrfs","mountpoint":"/","fsavail":100000000000}]},
          {"name":"zram0","size":4000000000,"type":"disk","rota":false,"rm":false,"model":null,"fstype":null,"mountpoint":"[SWAP]","fsavail":null}]}"#;
        let d = parse_lsblk(new);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].partitions.len(), 2);
        assert!(d[0].holds_root() && !d[0].rotational);
        assert_eq!(d[0].partitions[1].fsavail, Some(100000000000));

        let old = r#"{"blockdevices":[{"name":"sdb","size":"500107862016","type":"disk","rota":"1","rm":"0","model":"HDD  ","fstype":null,"mountpoint":null}]}"#;
        let d = parse_lsblk(old);
        assert!(d[0].rotational && !d[0].removable);
        assert_eq!(d[0].size, 500107862016);
        assert_eq!(d[0].model.as_deref(), Some("HDD"));
        assert_eq!(d[0].kind(), "hard drive (HDD)");
    }

    #[test]
    fn meminfo_cpuinfo_osrelease() {
        assert_eq!(parse_meminfo("MemTotal:  4028416 kB\nSwapTotal: 2097148 kB\n"), (3934, 2047));
        let (m, t) = parse_cpuinfo("processor\t: 0\nmodel name\t: Intel Celeron\nprocessor\t: 1\n");
        assert_eq!((m.as_str(), t), ("Intel Celeron", 2));
        let os = "NAME=\"Debian\"\nID=debian\nPRETTY_NAME=\"Debian GNU/Linux 12\"\n";
        assert_eq!(os_release_field(os, "ID").as_deref(), Some("debian"));
        assert_eq!(os_release_field(os, "PRETTY_NAME").as_deref(), Some("Debian GNU/Linux 12"));
    }
}
