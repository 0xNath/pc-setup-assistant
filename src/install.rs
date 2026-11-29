//! Decides *how* to install what the person picked, for this kind of system:
//! * standard distributions: native packages, Flathub for apps that aren't packaged,
//! * NixOS: our declarative module + `nixos-rebuild switch`,
//! * atomic systems (Fedora Atomic, Bazzite, SteamOS) and Qubes AppVMs: Flathub, per user,
//! * Qubes dom0: nothing here (programs go into templates, see `qubes`).

use crate::actions::Action;
use crate::catalog::{self, Package};
use crate::platform::Kind;
use crate::system::{PackageManager, SystemProfile, find_binary};

/// Result of planning: the actions, plus apps we couldn't place.
pub struct InstallPlan {
    pub actions: Vec<Action>,
    pub unavailable: Vec<&'static str>,
    /// NixOS: our module still needs to be imported (show `nixos::import_hint`).
    pub needs_nix_import: bool,
}

/// System packages (native names) — for system tools like earlyoom or cups.
pub fn system_packages(p: &SystemProfile, names: &[&str]) -> Vec<Action> {
    if names.is_empty() {
        return Vec::new();
    }
    let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    match (p.platform.kind, p.pkg_manager) {
        (Kind::NixOS, _) => crate::nixos::apply(&names, &[]),
        (Kind::QubesDom0, _) | (Kind::QubesQube { template: false }, _) | (Kind::Atomic, _) => Vec::new(),
        (_, Some(pm)) => vec![Action::InstallPackages { pm, packages: names }],
        (_, None) => Vec::new(),
    }
}

/// Is this app already there? (Avoids reinstalling what the person has.)
pub fn already_installed(p: &Package, native: Option<&str>) -> bool {
    let bin = match p.label {
        "Steam" => "steam",
        "Firefox" => "firefox",
        _ => native.unwrap_or(""),
    };
    !bin.is_empty() && !bin.contains('.') && find_binary(bin).is_some()
}

pub fn apps(profile: &SystemProfile, picks: &[&'static Package]) -> InstallPlan {
    let mut native: Vec<String> = Vec::new();
    let mut nix_pkgs: Vec<String> = Vec::new();
    let mut nix_opts: Vec<&'static str> = Vec::new();
    let mut flatpaks: Vec<String> = Vec::new();
    let mut unavailable = Vec::new();
    let pm = profile.pkg_manager;
    let flatpak_first = profile.platform.prefers_flatpak();

    for p in picks {
        let native_name = pm.and_then(|pm| p.name_for(pm));
        if already_installed(p, native_name) {
            continue;
        }
        let fp = catalog::flatpak_for(p.label);
        match profile.platform.kind {
            Kind::QubesDom0 => unavailable.push(p.label),
            Kind::NixOS => match native_name {
                Some(n) if n.starts_with("option:") => nix_opts.push(&n[7..]),
                Some(n) => nix_pkgs.push(n.to_string()),
                None => unavailable.push(p.label),
            },
            _ if flatpak_first => match fp {
                Some(id) => flatpaks.push(id.to_string()),
                None => unavailable.push(p.label),
            },
            _ => match (native_name, fp) {
                (Some(n), _) => native.push(n.to_string()),
                (None, Some(id)) => flatpaks.push(id.to_string()),
                (None, None) => unavailable.push(p.label),
            },
        }
    }

    let mut actions = Vec::new();
    let mut needs_nix_import = false;
    if !nix_pkgs.is_empty() || !nix_opts.is_empty() {
        actions.extend(crate::nixos::apply(&nix_pkgs, &nix_opts));
        needs_nix_import = !crate::nixos::imported();
    }
    if !flatpaks.is_empty() && find_binary("flatpak").is_none() {
        match pm {
            Some(pm) if pm != PackageManager::Nix && !flatpak_first => native.push("flatpak".into()),
            _ => {
                unavailable.extend(
                    picks
                        .iter()
                        .filter(|p| catalog::flatpak_for(p.label).is_some_and(|id| flatpaks.iter().any(|f| f == id)))
                        .map(|p| p.label),
                );
                flatpaks.clear();
            }
        }
    }
    if !native.is_empty()
        && let Some(pm) = pm
    {
        actions.push(Action::InstallPackages { pm, packages: native });
    }
    if !flatpaks.is_empty() {
        actions.push(Action::AddFlathub);
        actions.push(Action::InstallFlatpaks { apps: flatpaks });
    }
    InstallPlan { actions, unavailable, needs_nix_import }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Platform;

    fn profile(kind: Kind, pm: Option<PackageManager>) -> SystemProfile {
        SystemProfile { pkg_manager: pm, platform: Platform { kind, gaming: None }, ..Default::default() }
    }

    fn pick(labels: &[&str]) -> Vec<&'static Package> {
        labels.iter().map(|l| catalog::find_package(l).unwrap()).collect()
    }

    #[test]
    fn standard_mixes_native_and_flathub() {
        let plan = apps(&profile(Kind::Standard, Some(PackageManager::Apt)), &pick(&["mpv", "Signal"]));
        assert!(
            matches!(&plan.actions[0], Action::InstallPackages { packages, .. } if packages.contains(&"mpv".to_string()))
        );
        assert!(
            plan.actions
                .iter()
                .any(|a| matches!(a, Action::InstallFlatpaks { apps } if apps == &["org.signal.Signal"]))
        );
    }

    #[test]
    fn atomic_uses_flathub_only() {
        let plan = apps(&profile(Kind::Atomic, Some(PackageManager::Dnf)), &pick(&["mpv", "Heroic"]));
        assert!(!plan.actions.iter().any(|a| matches!(a, Action::InstallPackages { .. })));
    }

    #[test]
    fn nixos_and_qubes() {
        let plan = apps(&profile(Kind::NixOS, Some(PackageManager::Nix)), &pick(&["mpv"]));
        assert!(matches!(&plan.actions[0], Action::WriteSystemFile { contents, .. } if contents.contains("    mpv")));
        let plan = apps(&profile(Kind::QubesDom0, None), &pick(&["mpv"]));
        assert!(plan.actions.is_empty() && plan.unavailable == ["mpv"]);
    }
}
