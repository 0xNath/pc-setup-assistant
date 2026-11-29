//! Useful extras for a computer that already works: a password manager,
//! linking a phone, email, WhatsApp, video calls, Signal, a printer,
//! automatic backups, bigger text. Each one comes with plain-language
//! guidance for the last steps only the person can do (an account, a phone).

use crate::actions::{self, Action, Outcome, TextSchema, WebApp};
use crate::catalog::{self, Package};
use crate::install;
use crate::platform::Kind;
use crate::system::{PackageManager, SystemProfile, find_binary, run_capture};
use crate::ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extra {
    Passwords,
    Phone,
    Email,
    WhatsApp,
    VideoCalls,
    Signal,
    Printer,
    Backups,
    BiggerText,
}

pub const ALL: [Extra; 9] = [
    Extra::Passwords,
    Extra::Phone,
    Extra::Email,
    Extra::WhatsApp,
    Extra::VideoCalls,
    Extra::Signal,
    Extra::Printer,
    Extra::Backups,
    Extra::BiggerText,
];

impl Extra {
    pub fn title(self) -> &'static str {
        match self {
            Extra::Passwords => "A password manager, to keep all your passwords safe",
            Extra::Phone => "Link your phone (share photos, see messages and calls)",
            Extra::Email => "Read and send email",
            Extra::WhatsApp => "WhatsApp on the computer",
            Extra::VideoCalls => "Video calls with family and friends",
            Extra::Signal => "Signal, for private messages",
            Extra::Printer => "Use a printer",
            Extra::Backups => "Automatic copies of your photos and files",
            Extra::BiggerText => "Bigger writing on the screen",
        }
    }

    fn guidance(self, p: &SystemProfile, bitwarden: bool) -> Vec<&'static str> {
        match self {
            Extra::Passwords if bitwarden => vec![
                "Open Bitwarden and create a free account (or sign in).",
                "Install Bitwarden on your phone too: your passwords will be on both.",
                "Choose one long master password you'll never forget. Write it on paper kept safely at home.",
            ],
            Extra::Passwords => vec![
                "Open KeePassXC, then choose \"Create new database\".",
                "Pick one long master password you'll never forget. Write it on paper kept safely at home.",
                "From then on, KeePassXC remembers all your other passwords for you.",
            ],
            Extra::Phone => vec![
                "On your phone, install the free app \"KDE Connect\" (Play Store, F-Droid or the App Store).",
                "Make sure the phone and the computer are on the same Wi-Fi.",
                "Open KDE Connect on both, choose your computer on the phone, and accept the pairing on the computer.",
            ],
            Extra::Email => vec![
                "Open Thunderbird and type your name, email address and password.",
                "It finds the right settings by itself. For Gmail or Outlook, a sign-in window opens: just log in there.",
            ],
            Extra::WhatsApp => vec![
                "Open \"WhatsApp\" from your menu of programs: a QR code (a square of dots) appears.",
                "On your phone, open WhatsApp → Settings (or ⋮) → Linked devices → Link a device.",
                "Point the phone at the square on the screen. That's it: your chats appear on the computer.",
            ],
            Extra::VideoCalls => vec![
                "Open \"Video call (Jitsi Meet)\" from your menu, type a room name, and share the link with your family.",
                "WhatsApp, Google Meet and Zoom calls also work in the web browser: just open the link you receive.",
            ],
            Extra::Signal => vec![
                "Signal needs the app on your phone first.",
                "Then open Signal on the computer: on your phone go to Settings → Linked devices, and scan the code.",
            ],
            Extra::Printer if p.platform.kind == Kind::NixOS => {
                vec!["Open your desktop's printer settings and choose \"Add printer\"."]
            }
            Extra::Printer => vec![
                "Plug in your printer with its cable, or connect it to the same Wi-Fi.",
                "Open \"Print Settings\" from your menu and choose \"Add\": most printers are found automatically.",
            ],
            Extra::Backups => vec![
                "Plug in a USB disk, open \"Backups\" (Déjà Dup), and choose that disk.",
                "Turn on \"Back up automatically\". Your photos and documents will be copied regularly.",
            ],
            Extra::BiggerText => {
                vec!["In most programs, you can also hold Ctrl and press + to zoom in (Ctrl and - to zoom out)."]
            }
        }
    }
}

fn has_browser() -> bool {
    ["firefox", "firefox-esr", "chromium", "chromium-browser", "falkon", "google-chrome-stable", "brave-browser"]
        .iter()
        .any(|b| find_binary(b).is_some())
}

fn active(unit: &str) -> bool {
    run_capture("systemctl", &["is-active", unit]).is_some_and(|s| s.trim() == "active")
}

/// Native package for KDE Connect, depending on the desktop.
fn phone_link_package(p: &SystemProfile) -> Option<&'static str> {
    let gnome = p.desktop.as_deref().is_some_and(|d| d.to_lowercase().contains("gnome"));
    match (p.pkg_manager?, gnome) {
        (PackageManager::Nix, _) => None,
        (_, true) => Some("gnome-shell-extension-gsconnect"),
        (PackageManager::Dnf, false) => Some("kde-connect"),
        (PackageManager::Zypper, false) => Some("kdeconnect-kde"),
        (_, false) => Some("kdeconnect"),
    }
}

/// Lets the person pick extras, installs them in one go, then guides the last steps.
pub fn run(p: &SystemProfile, dry_run: bool, done: &mut Vec<String>) {
    if p.platform.kind == Kind::QubesDom0 {
        ui::say(
            "On Qubes, these extras belong inside a qube (for example \"personal\"), not in dom0. Run me in that qube.",
        );
        return;
    }
    let titles: Vec<&str> = ALL.iter().map(|e| e.title()).collect();
    let picked: Vec<Extra> = ui::ask_selection("extras", "Which of these would you like?", &titles, &[2, 4])
        .into_iter()
        .map(|i| ALL[i])
        .collect();
    if picked.is_empty() {
        ui::say("No problem. You can come back for these any time.");
        return;
    }

    let bitwarden = picked.contains(&Extra::Passwords)
        && ui::ask_yes_no(
            "passwords-phone",
            "Would you like your passwords on your phone too?",
            false,
            "If yes, I'll set up Bitwarden: it keeps your passwords in a safe online vault, on the computer and the phone. \
             If no, KeePassXC keeps them only on this computer.",
        );

    let mut apps: Vec<&'static Package> = Vec::new();
    let mut system: Vec<&str> = Vec::new();
    let mut extra_actions: Vec<Action> = Vec::new();
    let mut nix_options: Vec<&str> = Vec::new();
    let mut skipped: Vec<&str> = Vec::new();
    let add_app = |label: &str, apps: &mut Vec<&'static Package>| {
        if let Some(pkg) = catalog::find_package(label)
            && !apps.iter().any(|a| a.label == pkg.label)
        {
            apps.push(pkg);
        }
    };

    for e in &picked {
        match e {
            Extra::Passwords => add_app(if bitwarden { "Bitwarden" } else { "KeePassXC" }, &mut apps),
            Extra::Email => add_app("Thunderbird", &mut apps),
            Extra::Signal => add_app("Signal", &mut apps),
            Extra::Backups => add_app("Déjà Dup", &mut apps),
            Extra::WhatsApp | Extra::VideoCalls => {
                if !has_browser() {
                    add_app("Firefox", &mut apps);
                }
                extra_actions.push(Action::CreateWebShortcut(if *e == Extra::WhatsApp {
                    WebApp::WhatsApp
                } else {
                    WebApp::JitsiMeet
                }));
            }
            Extra::Phone => match (p.platform.kind, phone_link_package(p)) {
                (Kind::NixOS, _) => nix_options.push("programs.kdeconnect.enable"),
                (Kind::Standard, Some(pkg)) => {
                    system.push(pkg);
                    if active("firewalld.service") {
                        extra_actions.push(Action::FirewalldAllow("kdeconnect"));
                        extra_actions.push(Action::FirewalldReload);
                    } else if active("ufw.service") {
                        extra_actions.push(Action::UfwAllow("1714:1764/udp"));
                        extra_actions.push(Action::UfwAllow("1714:1764/tcp"));
                    }
                }
                _ => skipped.push(e.title()),
            },
            Extra::Printer => match p.platform.kind {
                Kind::NixOS => nix_options.push("services.printing.enable"),
                Kind::Standard => {
                    system.extend(["cups", "system-config-printer"]);
                    extra_actions.push(Action::EnableService("cups.service".into()));
                }
                // Atomic images already ship printing support.
                _ => {}
            },
            Extra::BiggerText => {
                if let Some(schema) = TextSchema::detect() {
                    let i = ui::choose(
                        "text-size",
                        "How much bigger?",
                        &["A little bigger (125%)", "Much bigger (150%)", "Very big (175%)"],
                        Some(0),
                        "This changes the size of the writing everywhere on the screen. You can change it again later.",
                    );
                    extra_actions.push(Action::SetTextScale { schema, percent: [125, 150, 175][i] });
                }
            }
        }
    }

    let mut list = Vec::new();
    let plan = install::apps(p, &apps);
    skipped.extend(plan.unavailable.iter().copied());
    list.extend(plan.actions);
    if p.platform.kind == Kind::NixOS {
        if !nix_options.is_empty() {
            list.extend(crate::nixos::apply(&[], &nix_options));
        }
    } else {
        list.extend(install::system_packages(p, &system));
    }
    // Merge consecutive NixOS writes into the last one (each write contains everything so far).
    list.dedup_by(|b, a| matches!((a, b), (Action::NixosRebuild, Action::NixosRebuild)));
    list.extend(extra_actions);

    for s in &skipped {
        ui::warn(&crate::i18n::tf(
            "I can't set up \"{s}\" on this kind of system, sorry.",
            &[("s", (s).to_string().as_str())],
        ));
    }
    if !list.is_empty() {
        let outs = actions::execute_batch("Here's what I'll do:", &list, dry_run);
        for (a, o) in list.iter().zip(&outs) {
            if *o == Outcome::Done || *o == Outcome::DryRun {
                done.push(a.describe_for_user());
            }
        }
        if outs.iter().any(|o| matches!(o, Outcome::Failed(_) | Outcome::Declined)) {
            return;
        }
        if plan.needs_nix_import {
            ui::say(&crate::nixos::import_hint());
        }
    }

    ui::heading("Your next steps");
    for e in &picked {
        if skipped.contains(&e.title()) {
            continue;
        }
        ui::say(e.title());
        for g in e.guidance(p, bitwarden) {
            ui::bullet(g);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_extra_has_guidance_and_title() {
        let p = SystemProfile::default();
        for e in ALL {
            assert!(!e.title().is_empty());
            assert!(!e.guidance(&p, false).is_empty());
        }
    }

    #[test]
    fn phone_package_per_desktop() {
        let mut p = SystemProfile {
            pkg_manager: Some(PackageManager::Dnf),
            desktop: Some("GNOME".into()),
            ..Default::default()
        };
        assert_eq!(phone_link_package(&p), Some("gnome-shell-extension-gsconnect"));
        p.desktop = Some("KDE".into());
        assert_eq!(phone_link_package(&p), Some("kde-connect"));
    }
}
