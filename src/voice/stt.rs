//! Speech-to-text with Whisper (base.en), running in-process with candle.
//! Nothing is sent anywhere: audio goes from the microphone to memory to text.

use candle_core::{D, Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as w, audio, model::Whisper};
use std::path::Path;
use tokenizers::Tokenizer;

/// Longest answer we decode (tokens). Answers to our questions are short.
const MAX_TOKENS: usize = 96;

pub struct SpeechToText {
    /// Tokens that start every transcription (start, [language, task,] no timestamps).
    prefix: Vec<u32>,
    model: Whisper,
    config: w::Config,
    tokenizer: Tokenizer,
    filters: Vec<f32>,
    eot: u32,
    no_speech: Option<u32>,
    suppress: Vec<u32>,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// ---- mel filter bank (librosa "slaney" mel scale and normalization, as used by Whisper)

fn hz_to_mel(f: f64) -> f64 {
    let f_sp = 200.0 / 3.0;
    let (min_log_hz, min_log_mel, logstep) = (1000.0, 1000.0 / f_sp, (6.4f64).ln() / 27.0);
    if f >= min_log_hz { min_log_mel + (f / min_log_hz).ln() / logstep } else { f / f_sp }
}

fn mel_to_hz(m: f64) -> f64 {
    let f_sp = 200.0 / 3.0;
    let (min_log_hz, min_log_mel, logstep) = (1000.0, 1000.0 / f_sp, (6.4f64).ln() / 27.0);
    if m >= min_log_mel { min_log_hz * (logstep * (m - min_log_mel)).exp() } else { f_sp * m }
}

/// `n_mels × (n_fft/2 + 1)` triangular filters, row-major.
pub fn mel_filters(sample_rate: usize, n_fft: usize, n_mels: usize) -> Vec<f32> {
    let n_freqs = n_fft / 2 + 1;
    let fft_freqs: Vec<f64> =
        (0..n_freqs).map(|i| i as f64 * (sample_rate as f64 / 2.0) / (n_freqs - 1) as f64).collect();
    let (lo, hi) = (hz_to_mel(0.0), hz_to_mel(sample_rate as f64 / 2.0));
    let mel_f: Vec<f64> = (0..n_mels + 2).map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (n_mels + 1) as f64)).collect();
    let mut out = vec![0f32; n_mels * n_freqs];
    for m in 0..n_mels {
        let enorm = 2.0 / (mel_f[m + 2] - mel_f[m]);
        for (k, &f) in fft_freqs.iter().enumerate() {
            let lower = (f - mel_f[m]) / (mel_f[m + 1] - mel_f[m]);
            let upper = (mel_f[m + 2] - f) / (mel_f[m + 2] - mel_f[m + 1]);
            out[m * n_freqs + k] = (lower.min(upper).max(0.0) * enorm) as f32;
        }
    }
    out
}

impl SpeechToText {
    /// `files` = [config.json, tokenizer.json, model.safetensors] (see `models::WHISPER_FILES`).
    /// `language` is a Whisper language token such as `<|fr|>` (multilingual models only).
    pub fn load(files: &[impl AsRef<Path>], language: Option<&str>) -> Result<Self, String> {
        let [config, tokenizer, weights] = files else { return Err("incomplete speech model".into()) };
        let config: w::Config = serde_json::from_str(&std::fs::read_to_string(config).map_err(err)?)
            .map_err(|e| format!("invalid speech config: {e}"))?;
        let tokenizer = Tokenizer::from_file(tokenizer).map_err(|e| format!("invalid speech tokenizer: {e}"))?;
        // Read into memory (no mmap: the file can't change under us).
        let bytes = std::fs::read(weights).map_err(err)?;
        let vb = VarBuilder::from_buffered_safetensors(bytes, w::DTYPE, &Device::Cpu).map_err(err)?;
        let model = Whisper::load(&vb, config.clone()).map_err(err)?;
        let id = |t: &str| tokenizer.token_to_id(t).ok_or_else(|| format!("speech tokenizer lacks {t}"));
        let (sot, eot, no_timestamps) = (id(w::SOT_TOKEN)?, id(w::EOT_TOKEN)?, id(w::NO_TIMESTAMPS_TOKEN)?);
        let no_speech = w::NO_SPEECH_TOKENS.iter().find_map(|t| tokenizer.token_to_id(t));
        let mut suppress = config.suppress_tokens.clone();
        // Never produce timestamps or other control tokens in the text.
        // Never produce control tokens (start, languages, tasks, timestamps) in the text.
        suppress.extend(eot + 1..config.vocab_size as u32);
        let prefix = match language {
            Some(lang) => vec![sot, id(lang)?, id(w::TRANSCRIBE_TOKEN)?, no_timestamps],
            None => vec![sot, no_timestamps],
        };
        Ok(Self {
            prefix,
            filters: mel_filters(w::SAMPLE_RATE, w::N_FFT, config.num_mel_bins),
            model,
            config,
            tokenizer,
            eot,
            no_speech,
            suppress,
        })
    }

    /// Transcribes 16 kHz mono samples (at most ~25 s). Returns "" for silence.
    pub fn transcribe(&mut self, samples: &[f32]) -> Result<String, String> {
        let dev = Device::Cpu;
        let mel = audio::pcm_to_mel(&self.config, samples, &self.filters);
        let frames = mel.len() / self.config.num_mel_bins;
        let mel = Tensor::from_vec(mel, (1, self.config.num_mel_bins, frames), &dev).map_err(err)?;
        // Encode only the speech (plus a margin), not the full 30 s window:
        // several times faster for short answers. Must stay even (conv stride 2).
        let speech_frames = samples.len() / w::HOP_LENGTH;
        let keep = (speech_frames + 500).next_multiple_of(2).clamp(1000, w::N_FRAMES).min(frames);
        let mel = mel.narrow(2, 0, keep).map_err(err)?;
        let features = self.model.encoder.forward(&mel, true).map_err(err)?;

        let vocab = self.config.vocab_size;
        let mut mask = vec![0f32; vocab];
        for &t in &self.suppress {
            if (t as usize) < vocab {
                mask[t as usize] = f32::NEG_INFINITY;
            }
        }
        let mask = Tensor::new(mask.as_slice(), &dev).map_err(err)?;

        let mut tokens = self.prefix.clone();
        for i in 0..MAX_TOKENS {
            let input = Tensor::new(tokens.as_slice(), &dev).and_then(|t| t.unsqueeze(0)).map_err(err)?;
            let ys = self.model.decoder.forward(&input, &features, i == 0).map_err(err)?;
            let (_, seq, _) = ys.dims3().map_err(err)?;
            let last = ys.i((..1, seq - 1..)).map_err(err)?;
            let logits = self.model.decoder.final_linear(&last).map_err(err)?;
            let logits = logits.i(0).and_then(|t| t.i(0)).map_err(err)?;
            if i == 0
                && let Some(ns) = self.no_speech
            {
                let probs = candle_nn::ops::softmax(&logits, D::Minus1).map_err(err)?;
                let p: f32 = probs.i(ns as usize).and_then(|t| t.to_scalar()).map_err(err)?;
                if f64::from(p) > w::NO_SPEECH_THRESHOLD {
                    return Ok(String::new());
                }
            }
            let next = logits
                .broadcast_add(&mask)
                .and_then(|l| l.argmax(D::Minus1))
                .and_then(|t| t.to_scalar::<u32>())
                .map_err(err)?;
            if next == self.eot {
                break;
            }
            tokens.push(next);
        }
        let text = self.tokenizer.decode(&tokens[self.prefix.len()..], true).map_err(err)?;
        Ok(crate::ui::sanitize(text.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mel_filters_match_whisper_reference() {
        let reference: Vec<f32> = include_bytes!("../../tests/fixtures/whisper-melfilters-80.bytes")
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        let ours = mel_filters(16000, 400, 80);
        assert_eq!(ours.len(), reference.len());
        let max_diff = ours.iter().zip(&reference).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(max_diff < 1e-6, "max difference {max_diff}");
    }
}
