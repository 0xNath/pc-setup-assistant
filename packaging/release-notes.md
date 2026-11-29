PC Setup Assistant: a warm, offline, AI-assisted helper that sets up a Linux computer step by step (Wi-Fi, save points, stability, useful programs, moving from Windows), in English or French. It explains everything in plain words and asks before changing anything.

## Which file do I need?

| Your system | Download | Install |
|---|---|---|
| Debian, Ubuntu, Linux Mint, Pop!_OS, elementary | the `.deb` | `sudo apt install ./pc-setup-assistant_*_amd64.deb` |
| Fedora, openSUSE | the `.rpm` | `sudo dnf install ./pc-setup-assistant-*.rpm` (openSUSE: `sudo zypper install`) |
| Arch, Manjaro, EndeavourOS, CachyOS | the `.pkg.tar.zst` | `sudo pacman -U pc-setup-assistant-*.pkg.tar.zst` |
| Anything else (NixOS, Fedora Atomic, Qubes, SteamOS...) | `pc-setup-assistant-x86_64-linux` | `chmod +x pc-setup-assistant-x86_64-linux`, then run it |

Then open **PC Setup Assistant** from your menu, or type `pc-setup-assistant` in a terminal. To try it without changing anything: `pc-setup-assistant --dry-run`.

Every file holds the same static program (x86-64). Check downloads with `sha256sum -c SHA256SUMS --ignore-missing`. The `.deb` and Arch packages are reproducible from the tagged source with `tools/build-static.sh && tools/build-packages.sh`.

The built-in AI and voice models are not in these files: the assistant offers to download them (pinned and verified) when your computer can run them.
