//! What kind of system we're on, beyond the package manager: NixOS
//! (declarative), Qubes OS (dom0 or a qube), atomic/read-only systems
//! (Fedora Atomic, Bazzite, SteamOS), and gaming-oriented distributions.

use crate::system::run_capture;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Standard,
    /// Software and services are declared in /etc/nixos and applied with nixos-rebuild.
    NixOS,
    /// Qubes OS administration domain: no network, manages the other qubes.
    QubesDom0,
    /// Inside a Qubes qube. In an AppVM, the system is reset at every restart;
    /// only the home folder persists.
    QubesQube { template: bool },
    /// Read-only system image (rpm-ostree, SteamOS): apps come from Flatpak.
    Atomic,
}

#[derive(Debug, Clone, Default)]
pub struct Platform {
    pub kind: Kind,
    /// Pretty name of a gaming-oriented distribution, if this is one.
    pub gaming: Option<&'static str>,
}

const GAMING: &[(&str, &str)] = &[
    ("bazzite", "Bazzite"),
    ("nobara", "Nobara"),
    ("cachyos", "CachyOS"),
    ("steamos", "SteamOS"),
    ("chimeraos", "ChimeraOS"),
    ("garuda", "Garuda Linux"),
    ("playtron", "Playtron"),
    ("regataos", "Regata OS"),
];

pub fn gaming_distro(id: &str, variant: &str) -> Option<&'static str> {
    GAMING.iter().find(|(i, _)| *i == id).map(|(_, n)| *n).or_else(|| {
        // e.g. Fedora "Bazzite" builds report VARIANT_ID=bazzite-*.
        GAMING.iter().find(|(i, _)| variant.starts_with(i)).map(|(_, n)| *n)
    })
}

impl Platform {
    pub fn detect(distro_id: &str, variant_id: &str) -> Self {
        let kind = if distro_id == "nixos" || Path::new("/etc/NIXOS").exists() {
            Kind::NixOS
        } else if Path::new("/etc/qubes-release").exists() && Path::new("/usr/bin/qvm-ls").exists() {
            Kind::QubesDom0
        } else if Path::new("/usr/bin/qubesdb-read").exists() {
            let template = run_capture("qubesdb-read", &["/type"]).is_some_and(|t| t.trim() == "TemplateVM");
            Kind::QubesQube { template }
        } else if Path::new("/run/ostree-booted").exists() || distro_id == "steamos" {
            Kind::Atomic
        } else {
            Kind::Standard
        };
        Platform { kind, gaming: gaming_distro(distro_id, variant_id) }
    }

    /// Apps should come from Flatpak (per user) rather than the system's packages.
    pub fn prefers_flatpak(&self) -> bool {
        matches!(self.kind, Kind::Atomic | Kind::QubesQube { template: false })
    }

    pub fn is_qubes(&self) -> bool {
        matches!(self.kind, Kind::QubesDom0 | Kind::QubesQube { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaming_detection() {
        assert_eq!(gaming_distro("bazzite", ""), Some("Bazzite"));
        assert_eq!(gaming_distro("fedora", "bazzite-deck"), Some("Bazzite"));
        assert_eq!(gaming_distro("debian", ""), None);
        let p = Platform { kind: Kind::Atomic, gaming: None };
        assert!(p.prefers_flatpak());
        assert!(!Platform { kind: Kind::QubesQube { template: true }, gaming: None }.prefers_flatpak());
    }
}
