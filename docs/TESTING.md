# Testing PC Setup Assistant yourself

There are five ways to test, from the safest and quickest to the most realistic.

| | What | Changes your system? | Time |
|---|---|---|---|
| 1 | Dry run on your own computer | No | 2 min |
| 2 | Unit tests | No | 1 min |
| 3 | Persona tests in dry-run mode | No | 5–10 min |
| 4 | Real runs in disposable VMs | Only the VMs | 30–60 min |
| 5 | AI and voice checks | No | 5 min |

## 1. Dry run: see everything, change nothing

```sh
cargo run --release -- --dry-run
```

Answer the questions as you like. Every command the assistant would run is
shown, and none is executed. Try different comfort levels and different kinds
of answers: "yes please", "I don't know", "what does that mean?", "the second
one". Add `--no-llm` to skip the AI, which makes it faster to start.

To see exactly what a beginner sees, pick option 1 for the first question. To
explore the extras (password manager, phone, WhatsApp...), pick option 2 for
"What would you like to do today?".

## 2. Unit tests

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

They cover answer understanding, every action's input validation, the install
plans for each kind of system (standard, NixOS, atomic, Qubes), the advice
logic, Wi-Fi parsing, the NixOS module format, the speech pipeline's mel
filters (checked against Whisper's reference) and voice activity detection.

## 3. Persona tests

`persona-test` runs the assistant in a real pseudo-terminal and answers as a
specific person would, including their typos, hesitations and passwords. Then
it checks that the assistant served them well. In dry-run mode it's safe on
your own computer:

```sh
cargo build --release --workspace
cd tools/persona-test
../../target/release/persona-test --only odette,bernard,mireille --skip-machine-checks \
  --launch "env {env} ../../target/release/pc-setup-assistant --dry-run --no-llm"
```

It prints a verdict per check and writes `persona-report/report.md`, plus a
full transcript of each conversation in `persona-report/transcripts/`.

**What is checked:**
- The conversation finishes, and there's no crash or raw error message.
- Nothing is changed without the person's "yes" (and nothing at all for Bernard).
- The person's answers are understood, without endless "I didn't catch that".
- Beginners see plain language: no "kernel", "zram", "sudo", "partition"...
  outside the "Technical details" lines.
- Screens stay short, and lines fit 80 columns.
- AI answers arrive in time, and answers on disk topics always carry the safety
  reminder.
- Voice is offered on powerful machines only.
- Persona-specific results on the machine, such as "she's on her home Wi-Fi" or
  "a browser is installed". These need a real run (section 4).

**Write your own persona:** copy a file from
[`tools/persona-test/personas/`](../tools/persona-test/personas). Each one
declares:

- who the person is, and their comfort level,
- how they talk: `polite`, `terse`, `confused`, `refuser` or `expert`,
- their language (`lang = "fr"` for French; `odette-fr` is an example),
- their passwords and Wi-Fi network, and what they want,
- optional per-question answers: `[answers]` keyed by prompt ID, such as
  `wifi-help`, `mode`, `extras` or `software-plan`,
- an optional `setup` command run on the tested machine first (for example,
  `lucienne` plugs in the USB stick and fills the disk),
- the expectations, and shell checks run on the tested machine.

## 4. Real runs in disposable VMs

The VMs are deliberately modest: 2 CPUs and 2 GB RAM. The Debian one also has
an old CPU model without AVX2. Their Wi-Fi is simulated: three access points,
one of them password-protected ("Maison-Martin", password `bonjour123`). On
Debian and Arch, the assistant sees the machine as offline until it joins a
Wi-Fi network.

**Needs:** KVM, `qemu-system-x86_64`, `qemu-img`, `xorriso`, UEFI firmware
(`edk2-ovmf`), and podman or docker for the static build.

```sh
tools/build-static.sh                 # one binary that runs on every distro
tools/vm/vm.sh fetch                  # Debian 13, Arch, Fedora (checksums verified)

for d in debian arch fedora; do
  tools/vm/vm.sh start $d && tools/vm/vm.sh provision $d && tools/vm/vm.sh snapshot $d
done
```

Then run personas, starting each one from the clean snapshot:

```sh
cd tools/persona-test
VM=../vm/vm.sh
../../target/release/persona-test --only odette,claire \
  --launch "$VM ssh debian -tt env {env} pc-setup-assistant" \
  --check-prefix "$VM ssh debian" --before-each "$VM reset debian"
```

Swap `debian` for `arch` or `fedora`. Personas that fit each machine:

| VM | Personas |
|---|---|
| debian | odette, claire |
| arch | sam |
| fedora | bernard, lea, mireille |
| debian + `vm.sh windows-disk debian` | gerard and gerard-fr (make room), monique (bring files), henri (leaving Windows for good) |
| debian + `vm.sh windows-disk debian 28000M` | paulette (Windows too full: cleanup, then make room) |
| debian + `vm.sh windows-disk debian` + `vm.sh usb-disk debian` | lucienne (Linux too small: the rest goes to a USB stick) |

To test another build (a branch, a fix) in a clean VM, reset it and push your binary
before each persona:

```sh
--before-each "$VM reset debian && $VM push debian ../../target/x86_64-unknown-linux-musl/release/pc-setup-assistant"
```

To test another build (a branch, a fix) in a clean VM, reset it and push your binary
before each persona:

```sh
--before-each "$VM reset debian && $VM push debian ../../target/x86_64-unknown-linux-musl/release/pc-setup-assistant"
```

To look around inside a VM yourself, use `tools/vm/vm.sh ssh debian`. The user
is `alex` and the password is `sunflower`. VM state lives in
`~/.cache/pc-setup-assistant-vms`; delete that folder to clean everything up.

## 5. The AI and voice

```sh
# Download and verify the built-in AI, then time it on your hardware
./target/release/pc-setup-assistant --download-model --model qwen2.5-0.5b
RAYON_NUM_THREADS=2 ./target/release/pc-setup-assistant --benchmark-ai --model qwen2.5-0.5b

# Speech recognition (on capable machines the assistant downloads it when you accept voice)
espeak-ng -w /tmp/say.wav "Yes please, the second one"
./target/release/pc-setup-assistant --transcribe /tmp/say.wav
```

Reference timings for 2 threads with AVX2: about 2 s before the first word,
then 6–7 words per second. Transcribing one answer takes about 0.7 s.

The voice persona (Jean) needs `espeak-ng` and a computer with 8 GB of RAM or
more. It "speaks" through a fake microphone folder instead of real audio:

```sh
cd tools/persona-test
../../target/release/persona-test --only jean --skip-machine-checks \
  --launch "env {env} PCSA_MODEL=qwen2.5-0.5b ../../target/release/pc-setup-assistant --dry-run"
```

## Not yet covered by automated tests

- **NixOS:** test in a NixOS VM. Add `./pc-setup-assistant.nix` to the
  `imports` in `configuration.nix` when the assistant asks you to.
- **Qubes OS:** run the binary in dom0, after copying it there the usual Qubes
  way with `qvm-run --pass-io`. Template installs and `qvm-create` are used as
  documented by Qubes. `qubes-vm-update` is only offered when it exists.
- **Gaming distributions:** Bazzite and Nobara VMs work for testing the
  detection and the Flathub route.
- **Real microphones and voices.** Synthetic speech is understood well, but
  real voices in real rooms haven't been tested.

If you try any of these, please open an issue with what you saw.
