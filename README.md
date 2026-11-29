# PC Setup Assistant

A warm, patient helper that sets up a Linux computer **with** the person in
front of it, whether they have never touched a computer or are an expert. It's
built for modest, older machines, runs **entirely offline** (its AI included),
and never changes anything without asking first.

```
◆ Hello, and welcome! I'm your PC Setup Assistant.
◆ First, so I can explain things the right way: how comfortable are you with computers?
    1) I'm new to computers (or I've hardly ever used one)
    2) I know the basics
    3) I'm comfortable with technical things
  > I'm new to computers
◆ Wonderful, we'll go gently. You can answer in your own words, like "yes please"
  or "no thank you". If something isn't clear, just ask "what does that mean?".
```

> **Status:** early (0.1). Tested in VMs on Debian 13, Arch Linux and Fedora 45.
> Support for NixOS, Qubes OS and gaming distributions is implemented and
> unit-tested, but not yet tried on real installs. See [docs/TESTING.md](docs/TESTING.md).

## What it does

**Step-by-step setup**
- **Wi-Fi:** lists nearby networks, closest first, and connects. A mistyped
  password gets a gentle "let's try again".
- **Safety:** save points (Snapper, Timeshift, or the system's own rollback on
  NixOS and atomic systems), a freeze guard (earlyoom), memory compression (zram)
  and SSD care.
- **Programs:** you say what you want to do ("video calls with my grandchildren,
  look at photos") and it suggests light, suitable programs.
- **Disk partitioning plan,** for experienced users. This is advice only.
- **Moving from Windows:** makes Windows smaller (to half the disk when it
  fits) so Linux can be installed next to it, with every safety check first.
  It refuses BitLocker-encrypted, hibernated or "Fast Startup" Windows (with
  the fix explained), never runs on battery only, rehearses the change, saves
  the partition table, then re-checks Windows. If Windows is too full, it shows
  the old and big files that could go. It can also **bring the Windows files
  into Linux**: Documents, Pictures, Music, Videos, Desktop and Downloads are
  copied (never overwriting, resumable) into "From Windows" folders, most
  precious first when room is short, with the rest offered to a USB disk. Someone
  leaving Windows for good can then free that space on Windows. Only originals
  whose copy is byte-for-byte identical (SHA-256) are deleted.

**Useful extras for a computer that already works**
- A password manager (KeePassXC, or Bitwarden to sync with a phone)
- Linking a phone (KDE Connect or GSConnect, including the firewall opening)
- Email (Thunderbird), WhatsApp (official web version, with a menu shortcut and
  phone-linking steps), video calls, Signal
- A printer, automatic photo backups, bigger text on screen

**Adapts to the person**
- **English and French** (« Bonjour, et bienvenue ! »), chosen from the system's
  language or with `--lang fr`. The polite "vous" is used throughout.
- Three comfort levels. Beginners get everyday words ("save points", "freeze
  guard"), fewer questions, one confirmation per group of steps, and a heads-up
  before every password prompt.
- Understands natural answers: "yes please", "the one called Maison-Martin",
  "the second one", "I don't know" (it takes the recommended option) and "what
  does that mean?" (it explains).
- **Voice conversation** on powerful computers, in English or French: it
  speaks (espeak-ng) and understands spoken answers offline (Whisper base.en
  for English, Whisper small for French, downloaded once and hash-verified).
- A **built-in AI** (Qwen2.5, run in-process) answers questions in the person's
  own words. Answers on risky topics always carry a fixed safety reminder.

**Adapts to the system**

| System | How changes are made |
|---|---|
| Debian/Ubuntu, Fedora, Arch, openSUSE | Native packages (apt, dnf, pacman, zypper), plus Flathub for apps that aren't packaged |
| **NixOS** | Declared in `/etc/nixos/pc-setup-assistant.nix`, applied with `nixos-rebuild switch`. It never edits your own configuration |
| **Qubes OS** (dom0) | Programs installed into templates, purpose-made qubes (mail, banking...), updates. Wi-Fi stays in sys-net |
| Qubes qubes (AppVMs) | Per-user Flatpaks, which survive restarts |
| Atomic systems (Fedora Atomic, **Bazzite**, SteamOS) | Flathub, per user. The built-in rollback serves as save points |
| **Gaming distributions** (Bazzite, Nobara, CachyOS, SteamOS, ChimeraOS, Garuda) | Detected. Steam, Heroic, Lutris, ProtonUp-Qt, Discord, GameMode and MangoHud are suggested |

## Install

Download the file for your system from the
[latest release](https://github.com/0xNath/pc-setup-assistant/releases/latest),
then install it (it then appears in your menu as **PC Setup Assistant**):

| Your system | File | Install with |
|---|---|---|
| Debian, Ubuntu, Linux Mint, Pop!_OS, elementary | `pc-setup-assistant_<version>_amd64.deb` | `sudo apt install ./pc-setup-assistant_*_amd64.deb` |
| Fedora, openSUSE, RHEL-like | `pc-setup-assistant-<version>-1.x86_64.rpm` | `sudo dnf install ./pc-setup-assistant-*.rpm` (openSUSE: `sudo zypper install`) |
| Arch, Manjaro, EndeavourOS, CachyOS | `pc-setup-assistant-<version>-1-x86_64.pkg.tar.zst` | `sudo pacman -U pc-setup-assistant-*.pkg.tar.zst` |
| Anything else (NixOS, Fedora Atomic, Qubes, SteamOS...) | `pc-setup-assistant-x86_64-linux` | `chmod +x pc-setup-assistant-x86_64-linux && ./pc-setup-assistant-x86_64-linux` |

All of them hold the same static program, so they work on any version of
these systems. `SHA256SUMS` lets you check the downloads:
`sha256sum -c SHA256SUMS --ignore-missing`.

## Try it safely

```sh
git clone https://github.com/0xNath/pc-setup-assistant
cd pc-setup-assistant
cargo run --release -- --dry-run      # shows every command, runs none
```

Then run it for real, as your normal user. It asks for your password only for
steps that need it:

```sh
cargo build --release
./target/release/pc-setup-assistant
```

| Option | Effect |
|---|---|
| `--dry-run` | Show what would be done, change nothing |
| `--no-llm` | No AI (fastest on very old machines) |
| `--lang en` / `fr` | Interface language (default: your system's language) |
| `--model qwen2.5-0.5b` / `qwen2.5-1.5b` | Choose the built-in AI (default: chosen from your RAM) |
| `--download-model` | Download and verify the AI ahead of time, for offline installs |
| `--llm-url http://127.0.0.1:11434/v1` | Use a local Ollama or llama.cpp server instead (localhost only) |

A single static binary for every distribution can be built with
[`tools/build-static.sh`](tools/build-static.sh), and the release packages
with [`tools/build-packages.sh`](tools/build-packages.sh).

**Requirements:** Linux on x86-64 (ARM builds should work but are untested), and
NetworkManager for Wi-Fi. For the AI: about 1.5 GB RAM (0.5B model) or 4 GB
(1.5B model). For voice: 8 GB RAM, 4+ CPU threads with AVX2, and a microphone.

## How it stays safe

- **The AI only talks.** Its output is displayed, with control characters
  stripped, or mapped onto a fixed list of categories. It never chooses commands
  or package names.
- **A closed set of typed actions** in [`src/actions.rs`](src/actions.rs). Every
  value is validated, and commands run without a shell, using binaries from
  root-owned directories only (never `$PATH`).
- **Consent first.** Every change is described in plain words, with the exact
  command shown as "Technical details", and runs only after a yes.
- **Offline by default.** The AI and speech recognition run in-process. The only
  network use is the optional one-time model download: HTTPS only, pinned to an
  exact revision, size and SHA-256.
- **Passwords never pass through the assistant.** `sudo` and NetworkManager ask
  for them directly.
- **Disks are only changed to shrink Windows,** after the checks above and an
  explicit yes. Everything else about disks is a plan only.

Details: [SECURITY.md](SECURITY.md) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Testing

```sh
cargo test --workspace     # unit tests
```

[`tools/persona-test`](tools/persona-test) plays the assistant as real kinds of
people in a terminal and checks that it serves them well:

- Odette, 78, who has never used a computer
- Sam, 15, who types "yse"
- Bernard, who refuses everything
- Claire, who is easily confused
- Léa, an expert asking a risky question
- Jean, who prefers to talk
- Mireille, who only wants the extras

[`tools/vm`](tools/vm) runs it all in disposable low-end VMs (2 CPUs, 2 GB RAM)
with simulated Wi-Fi. See **[docs/TESTING.md](docs/TESTING.md)**.

## Contributing

Ideas, personas and fixes are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md).
Adding a persona is a small TOML file and needs no code.

## License

MIT, see [LICENSE](LICENSE). Third-party notices are in
[THIRD_PARTY.md](THIRD_PARTY.md). The AI and speech models are downloaded at
runtime under their own licenses (Apache-2.0 and MIT).
