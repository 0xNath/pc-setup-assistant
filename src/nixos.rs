//! NixOS support. On NixOS, software and services are *declared*, not
//! installed one by one. The assistant owns a single module file,
//! `/etc/nixos/pc-setup-assistant.nix`, adds what the person chose to it,
//! and applies it with `nixos-rebuild switch`. It never edits the person's
//! own configuration: it only tells them the one import line to add.
//!
//! Every rebuild is a new NixOS "generation": the boot menu can always go
//! back to the previous one, so mistakes are undoable.

use crate::actions::{Action, SystemFile};
use std::collections::BTreeSet;

pub const MODULE_PATH: &str = "/etc/nixos/pc-setup-assistant.nix";
const BEGIN_PKGS: &str = "  environment.systemPackages = with pkgs; [";

/// Nix attribute path (package): letters, digits, `._+-`, no leading dot.
pub fn valid_attr(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

/// Boolean NixOS options we may set, e.g. `services.earlyoom.enable`.
pub fn valid_option(s: &str) -> bool {
    s.ends_with(".enable") && s.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric()))
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Module {
    pub packages: BTreeSet<String>,
    pub options: BTreeSet<String>,
}

impl Module {
    /// Parses a module previously written by us (anything else is ignored).
    pub fn parse(text: &str) -> Module {
        let mut m = Module::default();
        let mut in_pkgs = false;
        for line in text.lines() {
            if line == BEGIN_PKGS {
                in_pkgs = true;
            } else if in_pkgs && line.trim() == "];" {
                in_pkgs = false;
            } else if in_pkgs {
                let a = line.trim();
                if valid_attr(a) {
                    m.packages.insert(a.to_string());
                }
            } else if let Some(opt) = line.trim().strip_suffix(" = true;")
                && valid_option(opt)
            {
                m.options.insert(opt.to_string());
            }
        }
        m
    }

    pub fn load() -> Module {
        std::fs::read_to_string(MODULE_PATH).map(|t| Module::parse(&t)).unwrap_or_default()
    }

    pub fn render(&self) -> String {
        let mut s = String::from(
            "# Managed by pc-setup-assistant. Safe to read; edits may be overwritten.\n\
             # To use it, add it to the imports of /etc/nixos/configuration.nix:\n\
             #   imports = [ ./pc-setup-assistant.nix ];\n\
             { pkgs, ... }:\n{\n",
        );
        s.push_str(BEGIN_PKGS);
        s.push('\n');
        for p in &self.packages {
            s.push_str(&format!("    {p}\n"));
        }
        s.push_str("  ];\n");
        for o in &self.options {
            s.push_str(&format!("  {o} = true;\n"));
        }
        s.push_str("}\n");
        s
    }
}

/// Is our module imported by the system configuration (classic or flake)?
pub fn imported() -> bool {
    ["/etc/nixos/configuration.nix", "/etc/nixos/flake.nix"]
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .any(|t| t.lines().any(|l| !l.trim_start().starts_with('#') && l.contains("pc-setup-assistant.nix")))
}

/// Actions that add `packages` and `options` to our module and apply it.
/// If the module isn't imported yet, only the file is written; the caller
/// explains the import line.
pub fn apply(packages: &[String], options: &[&str]) -> Vec<Action> {
    let mut m = Module::load();
    let before = m.clone();
    m.packages.extend(packages.iter().filter(|p| valid_attr(p)).cloned());
    m.options.extend(options.iter().filter(|o| valid_option(o)).map(|o| o.to_string()));
    if m == before && imported() {
        return Vec::new();
    }
    let mut actions = vec![Action::WriteSystemFile { file: SystemFile::NixosModule, contents: m.render() }];
    if imported() {
        actions.push(Action::NixosRebuild);
    }
    actions
}

pub fn import_hint() -> String {
    crate::i18n::tf(
        "One last thing: NixOS only uses my settings once they're imported. Add this line to the \
         imports of /etc/nixos/configuration.nix, then run \"sudo nixos-rebuild switch\":\n    ./{v1}",
        &[("v1", (MODULE_PATH.rsplit('/').next().unwrap_or("pc-setup-assistant.nix")).to_string().as_str())],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut m = Module::default();
        m.packages.insert("firefox".into());
        m.packages.insert("kdePackages.falkon".into());
        m.options.insert("services.earlyoom.enable".into());
        let text = m.render();
        assert!(text.contains("    kdePackages.falkon\n"));
        assert!(text.contains("  services.earlyoom.enable = true;\n"));
        assert_eq!(Module::parse(&text), m);
    }

    #[test]
    fn validation() {
        assert!(valid_attr("xfce.ristretto") && !valid_attr("a b") && !valid_attr("${evil}") && !valid_attr(".x"));
        assert!(valid_option("zramSwap.enable") && !valid_option("boot.kernelPackages") && !valid_option("a..enable"));
        // Injected content in a hand-edited file is ignored, not copied over.
        let m = Module::parse(&format!("{BEGIN_PKGS}\n    firefox\n    (import ./evil.nix)\n  ];\n"));
        assert_eq!(m.packages.len(), 1);
    }
}
