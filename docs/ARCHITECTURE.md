# Architecture

```
            ┌───────────── person (keyboard / microphone) ─────────────┐
            ▼                                                          ▲
   ui.rs  ── prompts, wrapping, colors, voice hooks ──  answers.rs (natural answers)
            │
   wizard.rs  ── the conversation: level → mode → Wi-Fi → safety → programs → extras
     │   │   │
     │   │   ├─ extras.rs       password manager, phone, email, WhatsApp, printer...
     │   │   ├─ qubes.rs        Qubes OS flow (dom0) and notices (qubes)
     │   │   └─ advice.rs       snapshots & stability recommendations (pure logic)
     │   │
     │   └─ install.rs  ── how to install on *this* system: native / NixOS / Flathub
     │          └─ nixos.rs     the declarative module we own
     │
     ├─ actions.rs  ── the ONLY code that changes the system (typed, validated, confirmed)
     │
     ├─ system.rs, platform.rs, wifi.rs, disks.rs  ── read-only detection
     │
     ├─ ai/   embedded.rs + qwen2.rs (in-process LLM), models.rs (pinned downloads),
     │        server.rs (optional localhost server)
     └─ voice/ stt.rs (Whisper), audio.rs (mic + voice activity detection), mod.rs (espeak-ng)
```

## The rules every change follows

1. **Detection is read-only.** `system.rs`, `platform.rs`, `wifi.rs` and
   `disks.rs` only read `/proc` and `/sys`, or run read-only tools (`lsblk`,
   `nmcli ... list`).
2. **Advice is pure.** `advice.rs` and `install.rs` turn a `SystemProfile` into
   explanations and a list of `Action`s. That makes them easy to unit-test for
   every platform.
3. **Only `actions.rs` executes anything.** Each `Action` variant maps to one
   command built from validated values (package-name, unit-name, Flatpak-ID,
   qube-name and Nix-attribute checks). It runs without a shell, from trusted
   directories, after an explicit yes. Long steps run behind a progress line,
   and their output goes to `~/.local/state/pc-setup-assistant/logs/`.
4. **The AI is advisory.** Its text is sanitized and displayed. The only thing
   parsed from it is a JSON list of software-category IDs, filtered against the
   catalog. Disk-related answers always get a fixed safety note appended.

## Performance on low-end hardware

- **Qwen2.5 4-bit models** run in-process with candle. `ai/qwen2.rs` adapts
  candle's model in three ways:
  - **Batched prompt processing:** for long inputs, one layer's 4-bit weights
    are expanded to f32 and multiplied with an optimized matrix routine. This
    is about 24× faster than row-by-row quantized dot products on a 2-core CPU.
  - **KV-cache truncation,** so the system prompt is never recomputed.
  - **f16 embeddings,** which save 270–470 MB of RAM.
- **The model loads, and its system prompt is pre-computed, in a background
  thread** while the person answers the first questions.
- **candle chooses AVX2/FMA kernels at runtime,** so one portable binary is
  fast on recent CPUs and still works on old ones.
- **Voice:** Whisper base.en in f32. It's only offered on machines with 8 GB of
  RAM and 4 or more threads with AVX2.

## Test markers

With `PCSA_TEST_MARKERS=1`, `ui::marker` prints invisible OSC sequences
(`ESC ] 7710 ; pcsa ; <kind> ; <id> BEL`): one before every prompt, plus
`run`, `reask`, `ai-start` and `ai-end`, `details`, `voice-on`, `heard` and
`end`. `tools/persona-test` follows the conversation through them instead of
parsing wording, so tests survive text changes. Real users never get these
markers.
