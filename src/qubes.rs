//! Qubes OS support.
//!
//! Qubes keeps each activity in its own isolated virtual machine (a "qube").
//! The administration domain, dom0, has no network on purpose. Programs are
//! installed in *templates*; the qubes based on a template get them after a
//! restart. Inside an ordinary qube (AppVM), only the home folder survives a
//! restart, so the assistant uses per-user Flatpaks there instead.
//!
//! From dom0, the assistant only uses the standard `qvm-*` tools, with
//! validated qube names, labels and package names (never free text).

use crate::actions::{self, Action, Outcome};
use crate::system::{find_binary, run_capture};
use crate::ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateDistro {
    Fedora,
    Debian,
}

impl TemplateDistro {
    pub fn install_command(self, packages: &[String]) -> String {
        match self {
            TemplateDistro::Fedora => format!("dnf -y install {}", packages.join(" ")),
            TemplateDistro::Debian => crate::i18n::tf(
                "env DEBIAN_FRONTEND=noninteractive apt-get -y install {v1}",
                &[("v1", (packages.join(" ")).to_string().as_str())],
            ),
        }
    }

    pub fn package_manager(self) -> crate::system::PackageManager {
        match self {
            TemplateDistro::Fedora => crate::system::PackageManager::Dnf,
            TemplateDistro::Debian => crate::system::PackageManager::Apt,
        }
    }
}

/// Qube names: what Qubes itself accepts, minus anything unusual.
pub fn valid_qube_name(s: &str) -> bool {
    (1..=31).contains(&s.len())
        && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub const LABELS: [&str; 8] = ["red", "orange", "yellow", "green", "gray", "blue", "purple", "black"];

#[derive(Debug, Clone)]
pub struct Template {
    pub name: String,
    pub distro: TemplateDistro,
}

/// Fedora/Debian templates known to dom0 (Whonix and others are left alone).
pub fn templates() -> Vec<Template> {
    let out = run_capture("qvm-ls", &["--raw-data", "--fields", "NAME,CLASS"]).unwrap_or_default();
    parse_templates(&out)
}

pub fn parse_templates(out: &str) -> Vec<Template> {
    out.lines()
        .filter_map(|l| {
            let (name, class) = l.split_once('|')?;
            if class.trim() != "TemplateVM" || !valid_qube_name(name) {
                return None;
            }
            let distro = if name.starts_with("fedora") {
                TemplateDistro::Fedora
            } else if name.starts_with("debian") {
                TemplateDistro::Debian
            } else {
                return None;
            };
            Some(Template { name: name.to_string(), distro })
        })
        .collect()
}

/// Ready-made qubes for common needs: (plain description, name, label).
pub const PURPOSES: &[(&str, &str, &str)] = &[
    ("Email, in its own safe box", "mail", "blue"),
    ("Banking and shopping, kept apart from everything else", "banking", "green"),
    ("Everyday browsing and documents", "personal", "yellow"),
    ("Risky things: unknown files and websites", "untrusted", "red"),
];

fn existing_qubes() -> Vec<String> {
    run_capture("qvm-ls", &["--raw-list"]).unwrap_or_default().lines().map(|l| l.trim().to_string()).collect()
}

/// The Qubes flow, run in dom0 instead of the standard setup steps.
pub fn dom0_step(dry_run: bool, done: &mut Vec<String>) {
    ui::say(
        "You're using Qubes OS, which keeps each activity in its own sealed box (a \"qube\"). \
         If something bad happens in one box, the others stay safe.",
    );
    // Wi-Fi lives in sys-net; dom0 itself never touches the network.
    if let Some(list) = run_capture(
        "qvm-run",
        &["--pass-io", "--no-gui", "sys-net", "nmcli -t -e yes -f IN-USE,SIGNAL,SECURITY,SSID device wifi list"],
    ) {
        let nets = crate::wifi::parse_list(&list);
        if !nets.is_empty() {
            ui::say("Your network box (sys-net) can see these Wi-Fi networks, closest first:");
            for n in nets.iter().take(6) {
                ui::info(&format!(
                    "{} {} {}",
                    n.bars(),
                    ui::sanitize(&n.ssid),
                    if n.in_use { "(connected)" } else { "" }
                ));
            }
        }
    }
    ui::info("To join a Wi-Fi network, click the network icon at the top right of the screen.");

    let tpls = templates();
    let run = |a: Action, done: &mut Vec<String>| {
        let out = actions::execute(&a, dry_run);
        if out == Outcome::Done || out == Outcome::DryRun {
            done.push(a.describe_for_user());
        }
    };

    if ui::ask_yes_no(
        "qubes-update",
        "Shall I bring Qubes and your templates up to date?",
        true,
        "Updates fix security problems. On Qubes, dom0 and each template are updated separately; I'll do both.",
    ) {
        run(Action::QubesUpdateDom0, done);
        if find_binary("qubes-vm-update").is_some() {
            run(Action::QubesUpdateTemplates, done);
        }
    }

    if !tpls.is_empty()
        && ui::ask_yes_no(
            "qubes-install",
            "Would you like to add some programs to one of your templates?",
            false,
            "Programs are installed in a template; every qube based on it gets them after it restarts.",
        )
    {
        let names: Vec<&str> = tpls.iter().map(|t| t.name.as_str()).collect();
        let t = &tpls[ui::choose("qubes-template", "Which template?", &names, Some(0), "")];
        let pm = t.distro.package_manager();
        let offers: Vec<(&str, &'static str)> = crate::catalog::CATALOG
            .iter()
            .flat_map(|c| c.packages)
            .filter_map(|p| p.name_for(pm).map(|n| (p.label, n)))
            .fold(Vec::new(), |mut v, x| {
                if !v.iter().any(|(_, n)| *n == x.1) {
                    v.push(x);
                }
                v
            });
        let labels: Vec<&str> = offers.iter().map(|(l, _)| *l).collect();
        let sel = ui::ask_selection("qubes-packages", "Which programs?", &labels, &[]);
        if !sel.is_empty() {
            let packages = sel.iter().map(|&i| offers[i].1.to_string()).collect();
            run(Action::QubesInstall { template: t.name.clone(), distro: t.distro, packages }, done);
            ui::info("Restart the qubes based on this template to see the new programs in their menus.");
        }
    }

    let existing = existing_qubes();
    let missing: Vec<_> = PURPOSES.iter().filter(|(_, n, _)| !existing.iter().any(|e| e == n)).collect();
    if let Some(base) = tpls.first()
        && !missing.is_empty()
        && ui::ask_yes_no(
            "qubes-create",
            "Would you like me to create separate qubes for things like email or banking?",
            false,
            "A separate qube for your bank means that even if a website you visit elsewhere is dangerous, it can't reach your bank.",
        )
    {
        let opts: Vec<&str> = missing.iter().map(|(d, _, _)| *d).collect();
        for i in ui::ask_selection("qubes-purposes", "Which ones?", &opts, &[0, 1]) {
            let (_, name, label) = missing[i];
            run(Action::QubesCreate { name: name.to_string(), template: base.name.clone(), label }, done);
        }
    }
    ui::info(
        "For backups, use the \"Backup Qubes\" tool from the Qubes menu: it saves your qubes, \
         encrypted, to a USB disk.",
    );
}

/// Inside an ordinary qube: explain where changes go.
pub fn qube_notice(template: bool) {
    if template {
        ui::say(
            "This is a Qubes template: programs installed here appear in every qube based on it \
             (after they restart).",
        );
    } else {
        ui::say(
            "This is a Qubes qube: the system resets every time it restarts, and only your home folder \
             is kept. So I'll install programs just for you (Flatpak), in your home folder, where they \
             stay. For system-wide programs, run me in dom0 instead.",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_and_names() {
        let out =
            "dom0|AdminVM\nfedora-41-xfce|TemplateVM\ndebian-12|TemplateVM\nwhonix-gateway-17|TemplateVM\nwork|AppVM\n";
        let t = parse_templates(out);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].distro, TemplateDistro::Fedora);
        assert!(
            valid_qube_name("banking") && !valid_qube_name("a;b") && !valid_qube_name("-x") && !valid_qube_name("")
        );
        assert_eq!(TemplateDistro::Fedora.install_command(&["mpv".into()]), "dnf -y install mpv");
    }
}
