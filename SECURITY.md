# Security

PC Setup Assistant runs with the user's rights, asks for administrator rights
step by step, and is often used by people who can't judge what a command does.
So its design assumes that **the person must be protected from the program
itself, from the AI, and from what's around them** (Wi-Fi names, downloads).

## Threat model and mitigations

| Risk | Mitigation |
|---|---|
| The AI suggests something harmful | The AI cannot act. Its output is displayed (sanitized) or parsed into a closed list of category IDs. Disk topics always carry a fixed warning |
| Shell injection through Wi-Fi names, answers or AI text | No shell anywhere. Arguments are passed as a vector. Package, unit, Flatpak, Nix and qube names are validated against strict patterns. For Qubes `qvm-run`, the in-template command string is built only from validated names |
| `$PATH` hijacking (a fake `sudo` in `~/bin`) | Binaries are resolved only in root-owned directories: `/usr/bin`, `/usr/sbin`, `/bin`, `/sbin`, plus `/run/wrappers/bin` and `/run/current-system/sw/bin` on NixOS |
| Terminal escape injection (a malicious SSID, disk model or AI reply) | Control characters are stripped before display |
| Changes the person didn't want | Every action is described, its exact command is shown, and it runs only after a yes. "I don't know" picks the safe, recommended default. Ctrl-D ends the session without doing anything |
| Password exposure | `sudo` and NetworkManager (`nmcli --ask`) prompt for passwords themselves. Nothing is stored, logged or passed on the command line |
| Tampered model downloads | HTTPS only, each file pinned to an exact upstream revision, size and SHA-256, verified before use. Mismatches are deleted |
| Data leaving the machine | The AI and speech recognition run in-process. An optional external LLM server must be on loopback, with redirects disabled |
| Data loss from disk changes | The only disk change is shrinking Windows ("Moving from Windows"). It's refused for BitLocker, hibernated/Fast Startup or unchecked volumes, on battery power, or while mounted. A backup reminder comes first; `ntfsresize --no-action` must succeed; the partition table is saved; the filesystem is shrunk before the partition, which is never smaller than it; the result is re-checked. File deletion is limited to `Users\` on the opened Windows partition, and only for files the person picked. Partitioning otherwise stays a plan |
| Running as root | Refused unless `--allow-root` is given |
| NixOS configuration damage | Only our own module file is written, never `configuration.nix`. Hand-edited content in our file isn't copied over, and every rebuild is a rollback-able generation |

## Reporting a vulnerability

Please use GitHub's private vulnerability reporting (the "Security" tab, then
"Report a vulnerability") rather than a public issue. Include the distribution,
the command you ran (with `--dry-run` output if possible), and what happened.
