# Third-party notices

## Code

- **`src/ai/qwen2.rs`** is adapted from
  [candle-transformers](https://github.com/huggingface/candle)'
  `quantized_qwen2.rs`, Copyright The candle authors, licensed MIT OR
  Apache-2.0. Changes: KV-cache truncation, a batched prompt path, f16
  embeddings.
- **`tests/fixtures/whisper-melfilters-80.bytes`** comes from candle's Whisper
  example (MIT OR Apache-2.0), itself derived from OpenAI Whisper's mel filters
  (MIT). It is used only to test our own filter computation.
- Rust dependencies keep their own licenses. Run `cargo tree` to list them.

## Models (downloaded at runtime, not included in this repository)

| Model | Source | License |
|---|---|---|
| Qwen2.5-0.5B/1.5B-Instruct (GGUF, q4_k_m) | huggingface.co/Qwen | Apache-2.0 |
| Whisper base.en | huggingface.co/openai/whisper-base.en | MIT |

## Tools used at runtime (not bundled)

NetworkManager (`nmcli`), `sudo`, the distribution's package manager, Flatpak,
`espeak-ng` (GPL-3.0, run as a separate program), PulseAudio/PipeWire or ALSA
recorders, and the Qubes `qvm-*` tools.
