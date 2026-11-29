//! Curated software catalog. Only packages listed here can ever be installed:
//! the LLM can help pick *categories*, never package names.

use crate::system::PackageManager::{self, *};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Weight {
    Light,
    Medium,
    Heavy,
}

impl Weight {
    pub fn label(self) -> &'static str {
        match self {
            Weight::Light => "light",
            Weight::Medium => "medium",
            Weight::Heavy => "heavy",
        }
    }
}

pub struct Package {
    pub label: &'static str,
    pub description: &'static str,
    pub weight: Weight,
    /// Name used when no override applies. `None` means "not packaged by default".
    default: Option<&'static str>,
    /// Per-package-manager names; `None` = unavailable there.
    overrides: &'static [(PackageManager, Option<&'static str>)],
}

impl Package {
    pub fn name_for(&self, pm: PackageManager) -> Option<&'static str> {
        self.overrides.iter().find(|(p, _)| *p == pm).map(|(_, n)| *n).unwrap_or(self.default)
    }
}

pub struct Category {
    pub id: &'static str,
    pub title: &'static str,
    pub keywords: &'static [&'static str],
    pub packages: &'static [Package],
}

const fn pkg(
    label: &'static str,
    description: &'static str,
    weight: Weight,
    default: Option<&'static str>,
    overrides: &'static [(PackageManager, Option<&'static str>)],
) -> Package {
    Package { label, description, weight, default, overrides }
}

pub static CATALOG: &[Category] = &[
    Category {
        id: "web",
        title: "Web browsing & email",
        keywords: &[
            "web", "internet", "browse", "browser", "email", "mail", "youtube", "online", "navigat", "courriel",
            "site", "actualit", "journal", "infos",
        ],
        packages: &[
            pkg("Firefox", "Fast, private web browser", Weight::Medium, Some("firefox"), &[(Apt, Some("firefox-esr"))]),
            pkg(
                "Falkon",
                "Very light web browser for older machines",
                Weight::Light,
                Some("falkon"),
                &[(Nix, Some("kdePackages.falkon"))],
            ),
            pkg("Thunderbird", "Email, calendar and contacts", Weight::Medium, Some("thunderbird"), &[]),
        ],
    },
    Category {
        id: "office",
        title: "Office & documents",
        keywords: &[
            "office",
            "document",
            "lettre",
            "écrire",
            "tableur",
            "école",
            "devoirs",
            "travail",
            "bureautique",
            "word",
            "excel",
            "spreadsheet",
            "pdf",
            "write",
            "letter",
            "school",
            "study",
            "work",
            "bureau",
        ],
        packages: &[
            pkg(
                "LibreOffice",
                "Full office suite (documents, spreadsheets, slides)",
                Weight::Heavy,
                Some("libreoffice"),
                &[(Pacman, Some("libreoffice-fresh"))],
            ),
            pkg("AbiWord", "Light word processor", Weight::Light, Some("abiword"), &[(Pacman, None)]),
            pkg("Gnumeric", "Light spreadsheet", Weight::Light, Some("gnumeric"), &[]),
            pkg(
                "Zathura (PDF)",
                "Very light PDF reader",
                Weight::Light,
                Some("zathura-pdf-mupdf"),
                &[(Apt, Some("zathura")), (Dnf, Some("zathura-pdf-mupdf")), (Nix, Some("zathura"))],
            ),
        ],
    },
    Category {
        id: "media",
        title: "Music, videos & photos",
        keywords: &[
            "music", "video", "movie", "film", "photo", "picture", "image", "media", "audio", "stream", "musique",
            "vidéo", "chanson", "radio",
        ],
        packages: &[
            pkg("mpv", "Lightweight, efficient video player", Weight::Light, Some("mpv"), &[]),
            pkg("VLC", "Plays almost every format", Weight::Medium, Some("vlc"), &[]),
            pkg("Audacious", "Light music player", Weight::Light, Some("audacious"), &[]),
            pkg(
                "Ristretto",
                "Simple, fast image viewer",
                Weight::Light,
                Some("ristretto"),
                &[(Nix, Some("xfce.ristretto"))],
            ),
        ],
    },
    Category {
        id: "graphics",
        title: "Graphics & creativity",
        keywords: &[
            "draw",
            "design",
            "graphic",
            "edit photo",
            "paint",
            "art",
            "creative",
            "illustrat",
            "dessin",
            "retouche",
            "peinture",
        ],
        packages: &[
            pkg("GIMP", "Photo editing and retouching", Weight::Heavy, Some("gimp"), &[]),
            pkg("Inkscape", "Vector drawing", Weight::Heavy, Some("inkscape"), &[]),
            pkg("Pinta", "Simple paint program", Weight::Light, Some("pinta"), &[(Pacman, None)]),
        ],
    },
    Category {
        id: "dev",
        title: "Programming",
        keywords: &[
            "code",
            "coding",
            "program",
            "develop",
            "dev",
            "python",
            "rust",
            "script",
            "git",
            "web dev",
            "programmer",
            "programmation",
            "coder",
        ],
        packages: &[
            pkg("Git", "Version control", Weight::Light, Some("git"), &[]),
            pkg("Geany", "Fast, lightweight code editor", Weight::Light, Some("geany"), &[]),
            pkg(
                "Build tools",
                "Compilers and make",
                Weight::Medium,
                Some("gcc"),
                &[(Pacman, Some("base-devel")), (Apt, Some("build-essential"))],
            ),
            pkg("Python 3", "Python programming language", Weight::Light, Some("python3"), &[(Pacman, Some("python"))]),
        ],
    },
    Category {
        id: "system",
        title: "System tools",
        keywords: &[
            "system",
            "monitor",
            "disk",
            "partition",
            "maintenance",
            "tool",
            "clean",
            "space",
            "storage",
            "disque",
            "nettoyer",
            "outil",
        ],
        packages: &[
            pkg("htop", "See what's using your CPU and memory", Weight::Light, Some("htop"), &[]),
            pkg("GParted", "Visual disk partition editor", Weight::Light, Some("gparted"), &[]),
            pkg("ncdu", "Find what fills up your disk", Weight::Light, Some("ncdu"), &[]),
            pkg(
                "Archive tools",
                "Open .zip / .7z files",
                Weight::Light,
                Some("p7zip"),
                &[(Pacman, Some("7zip")), (Apt, Some("7zip"))],
            ),
        ],
    },
    Category {
        id: "security",
        title: "Security & privacy",
        keywords: &[
            "secur",
            "privacy",
            "firewall",
            "password",
            "safe",
            "protect",
            "antivirus",
            "sécurité",
            "mot de passe",
            "pare-feu",
            "protéger",
            "vie privée",
        ],
        packages: &[
            pkg("UFW", "Simple firewall", Weight::Light, Some("ufw"), &[(Dnf, None), (Nix, None)]),
            pkg("Bitwarden", "Password manager that syncs with your phone", Weight::Medium, None, &[]),
            pkg("KeePassXC", "Offline password manager", Weight::Light, Some("keepassxc"), &[]),
        ],
    },
    Category {
        id: "communication",
        title: "Chat & video calls",
        keywords: &[
            "chat",
            "call",
            "video call",
            "appel",
            "visio",
            "famille",
            "petits-enfants",
            "petit-fils",
            "petite-fille",
            "enfants",
            "amis",
            "discuter",
            "message",
            "talk",
            "friend",
            "family",
            "meeting",
            "grandchild",
            "grandson",
            "granddaughter",
            "grandkids",
            "kids",
            "children",
            "skype",
            "zoom",
            "whatsapp",
            "visio",
            "facetime",
            "see my",
        ],
        packages: &[
            pkg(
                "Firefox",
                "Video calls with family (WhatsApp, Jitsi, Google Meet work in it)",
                Weight::Medium,
                Some("firefox"),
                &[(Apt, Some("firefox-esr"))],
            ),
            pkg("Pidgin", "Light multi-network chat client", Weight::Light, Some("pidgin"), &[]),
            pkg(
                "Element",
                "Secure, decentralized messaging (Matrix)",
                Weight::Heavy,
                None,
                &[(Pacman, Some("element-desktop")), (Nix, Some("element-desktop"))],
            ),
            pkg(
                "Signal",
                "Private messages and calls, linked to your phone",
                Weight::Medium,
                None,
                &[(Nix, Some("signal-desktop"))],
            ),
        ],
    },
    Category {
        id: "games",
        title: "Games",
        keywords: &[
            "game",
            "games",
            "gaming",
            "jeu",
            "jouer",
            "steam",
            "play",
            "jeu",
            "jeux",
            "jouer",
            "minecraft",
            "fortnite",
            "proton",
        ],
        packages: &[
            pkg(
                "Steam",
                "The biggest game store, with Proton for Windows games",
                Weight::Heavy,
                None,
                &[(Nix, Some("option:programs.steam.enable"))],
            ),
            pkg("Heroic", "Epic Games and GOG games", Weight::Heavy, None, &[]),
            pkg("Lutris", "One place for all your games", Weight::Medium, Some("lutris"), &[]),
            pkg("ProtonUp-Qt", "Easy updates of Proton/Wine versions", Weight::Light, None, &[]),
            pkg("Discord", "Chat with friends while gaming", Weight::Heavy, None, &[]),
            pkg(
                "GameMode",
                "Boosts the computer while a game runs",
                Weight::Light,
                Some("gamemode"),
                &[(Nix, Some("option:programs.gamemode.enable"))],
            ),
            pkg("MangoHud", "Shows FPS and temperatures in games", Weight::Light, Some("mangohud"), &[]),
        ],
    },
    Category {
        id: "backup",
        title: "Backups",
        keywords: &[
            "backup",
            "back up",
            "save my",
            "keep my photos",
            "sauvegarde",
            "safe copy",
            "sauvegarder",
            "copie",
        ],
        packages: &[pkg(
            "Déjà Dup",
            "Automatic backups of your files to a USB disk",
            Weight::Light,
            Some("deja-dup"),
            &[],
        )],
    },
];

/// Flatpak (Flathub) id for a catalog app, by label.
pub fn flatpak_for(label: &str) -> Option<&'static str> {
    const FLATPAK: &[(&str, &str)] = &[
        ("Firefox", "org.mozilla.firefox"),
        ("Falkon", "org.kde.falkon"),
        ("Thunderbird", "org.mozilla.Thunderbird"),
        ("LibreOffice", "org.libreoffice.LibreOffice"),
        ("AbiWord", "com.abisource.AbiWord"),
        ("Gnumeric", "org.gnome.Gnumeric"),
        ("Zathura (PDF)", "org.pwmt.zathura"),
        ("mpv", "io.mpv.Mpv"),
        ("VLC", "org.videolan.VLC"),
        ("Audacious", "org.atheme.audacious"),
        ("GIMP", "org.gimp.GIMP"),
        ("Inkscape", "org.inkscape.Inkscape"),
        ("Pinta", "com.github.PintaProject.Pinta"),
        ("Geany", "org.geany.Geany"),
        ("KeePassXC", "org.keepassxc.KeePassXC"),
        ("Bitwarden", "com.bitwarden.desktop"),
        ("Pidgin", "im.pidgin.Pidgin"),
        ("Element", "im.riot.Riot"),
        ("Signal", "org.signal.Signal"),
        ("Steam", "com.valvesoftware.Steam"),
        ("Heroic", "com.heroicgameslauncher.hgl"),
        ("Lutris", "net.lutris.Lutris"),
        ("ProtonUp-Qt", "net.davidotek.pupgui2"),
        ("Discord", "com.discordapp.Discord"),
        ("Déjà Dup", "org.gnome.DejaDup"),
    ];
    FLATPAK.iter().find(|(l, _)| *l == label).map(|(_, id)| *id)
}

/// Catalog label and description for a Flathub app id.
pub fn label_for_flatpak(id: &str) -> Option<(&'static str, &'static str)> {
    CATALOG.iter().flat_map(|c| c.packages).find(|p| flatpak_for(p.label) == Some(id)).map(|p| (p.label, p.description))
}

pub fn find_package(label: &str) -> Option<&'static Package> {
    CATALOG.iter().flat_map(|c| c.packages).find(|p| p.label == label)
}

/// Catalog label and description for a package name on any distribution.
pub fn label_for_package(name: &str) -> Option<(&'static str, &'static str)> {
    use crate::system::PackageManager::*;
    CATALOG.iter().flat_map(|c| c.packages).find_map(|p| {
        [Pacman, Apt, Dnf, Zypper]
            .into_iter()
            .any(|pm| p.name_for(pm) == Some(name))
            .then_some((p.label, p.description))
    })
}

pub fn category(id: &str) -> Option<&'static Category> {
    CATALOG.iter().find(|c| c.id == id)
}

/// Keyword fallback used when no LLM is available (and merged with LLM picks).
pub fn match_keywords(text: &str) -> Vec<&'static str> {
    let text = text.to_lowercase();
    CATALOG.iter().filter(|c| c.keywords.iter().any(|k| text.contains(k))).map(|c| c.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::valid_package_name;

    #[test]
    fn all_names_are_valid() {
        for c in CATALOG {
            for p in c.packages {
                for pm in [Pacman, Apt, Dnf, Zypper] {
                    if let Some(n) = p.name_for(pm) {
                        assert!(valid_package_name(n), "{n}");
                    }
                }
                if let Some(n) = p.name_for(Nix) {
                    let ok = n
                        .strip_prefix("option:")
                        .map(crate::nixos::valid_option)
                        .unwrap_or_else(|| crate::nixos::valid_attr(n));
                    assert!(ok, "nix: {n}");
                }
                if let Some(id) = flatpak_for(p.label) {
                    assert!(crate::actions::valid_flatpak_id(id), "{id}");
                }
                // Every app is installable somewhere.
                assert!(p.name_for(Pacman).is_some() || flatpak_for(p.label).is_some(), "{}", p.label);
            }
        }
    }

    #[test]
    fn overrides() {
        let lo = &category("office").unwrap().packages[0];
        assert_eq!(lo.name_for(Pacman), Some("libreoffice-fresh"));
        assert_eq!(lo.name_for(Dnf), Some("libreoffice"));
        let abi = &category("office").unwrap().packages[1];
        assert_eq!(abi.name_for(Pacman), None);
    }

    #[test]
    fn keywords() {
        let m = match_keywords("I mostly watch YouTube and write letters");
        assert!(m.contains(&"web") && m.contains(&"office"));
    }
}
