//! Microphone capture with automatic end-of-speech detection.
//!
//! Audio is captured by the system's own recorder (`parecord`, which also
//! works on PipeWire, or ALSA's `arecord`), started from a trusted directory
//! without a shell, as raw 16 kHz mono 16-bit PCM read from its stdout.

use crate::system::find_binary;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const RATE: usize = 16_000;
/// 30 ms analysis frames.
const FRAME: usize = RATE * 30 / 1000;

pub fn recorder() -> Option<(std::path::PathBuf, Vec<&'static str>)> {
    if let Some(p) = find_binary("parecord") {
        return Some((p, vec!["--raw", "--rate=16000", "--channels=1", "--format=s16le", "--latency-msec=30"]));
    }
    find_binary("arecord").map(|p| (p, vec!["-q", "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1"]))
}

pub struct VadSettings {
    /// Give up if nobody starts speaking within this time.
    pub wait_for_speech: Duration,
    /// Stop after this much silence once speech has started.
    pub trailing_silence: Duration,
    pub max_length: Duration,
}

impl Default for VadSettings {
    fn default() -> Self {
        Self {
            wait_for_speech: Duration::from_secs(10),
            trailing_silence: Duration::from_millis(1200),
            max_length: Duration::from_secs(20),
        }
    }
}

fn rms(frame: &[f32]) -> f32 {
    (frame.iter().map(|s| s * s).sum::<f32>() / frame.len().max(1) as f32).sqrt()
}

/// Energy-based voice activity detection over a stream of frames.
/// Returns the speech samples (with a little context), or None if no speech.
pub fn capture_utterance(mut next_frame: impl FnMut() -> Option<Vec<f32>>, s: &VadSettings) -> Option<Vec<f32>> {
    let frame_dur = Duration::from_millis(30);
    let mut noise = 0.0f32;
    let mut calibrated = 0;
    let mut speech: Vec<f32> = Vec::new();
    let mut preroll: std::collections::VecDeque<Vec<f32>> = Default::default();
    let (mut elapsed, mut silence, mut talking) = (Duration::ZERO, Duration::ZERO, false);
    while let Some(frame) = next_frame() {
        elapsed += frame_dur;
        let e = rms(&frame);
        if calibrated < 10 {
            // First 300 ms: learn the room's background noise level.
            noise = (noise * calibrated as f32 + e) / (calibrated + 1) as f32;
            calibrated += 1;
            preroll.push_back(frame);
            continue;
        }
        let threshold = (noise * 3.0).max(0.01);
        let voiced = e > threshold;
        if !talking {
            preroll.push_back(frame);
            if preroll.len() > 10 {
                preroll.pop_front();
            }
            if voiced {
                talking = true;
                speech.extend(preroll.drain(..).flatten());
            } else {
                noise = noise * 0.95 + e * 0.05;
                if elapsed > s.wait_for_speech {
                    return None;
                }
            }
            continue;
        }
        speech.extend_from_slice(&frame);
        silence = if voiced { Duration::ZERO } else { silence + frame_dur };
        if silence >= s.trailing_silence || elapsed >= s.max_length {
            break;
        }
    }
    talking.then_some(speech)
}

/// Records one spoken answer from the microphone.
pub fn record_answer() -> Result<Option<Vec<f32>>, String> {
    let (bin, args) = recorder().ok_or("no audio recorder found (parecord or arecord)")?;
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("couldn't open the microphone: {e}"))?;
    let mut out = child.stdout.take().ok_or("no audio stream")?;
    let started = Instant::now();
    let mut buf = vec![0u8; FRAME * 2];
    let result = capture_utterance(
        || {
            out.read_exact(&mut buf).ok()?;
            Some(buf.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect())
        },
        &VadSettings::default(),
    );
    let _ = child.kill();
    let _ = child.wait();
    if result.is_none() && started.elapsed() < Duration::from_millis(500) {
        return Err("the microphone stopped immediately (is one connected?)".into());
    }
    Ok(result)
}

/// Reads a 16-bit PCM WAV file (mono or stereo, 16 kHz), as produced by espeak-ng -w.
pub fn read_wav_16k(bytes: &[u8]) -> Result<Vec<f32>, String> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let mut pos = 12;
    let (mut channels, mut rate, mut bits) = (1u16, 0u32, 16u16);
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
        let body = pos + 8;
        // espeak-ng writes a placeholder (0x7fffffff) length when streaming.
        let end = body.saturating_add(len).min(bytes.len());
        if id == b"fmt " && end >= body + 16 {
            channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]);
            rate = u32::from_le_bytes([bytes[body + 4], bytes[body + 5], bytes[body + 6], bytes[body + 7]]);
            bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
        } else if id == b"data" {
            if bits != 16 || channels == 0 {
                return Err("unsupported WAV format".into());
            }
            let samples: Vec<f32> = bytes[body..end]
                .chunks_exact(2 * channels as usize)
                .map(|f| i16::from_le_bytes([f[0], f[1]]) as f32 / 32768.0)
                .collect();
            return Ok(resample(&samples, rate as usize, RATE));
        }
        pos = end + (len & 1);
    }
    Err("WAV file has no audio data".into())
}

/// Linear resampling (good enough for speech recognition).
pub fn resample(samples: &[f32], from: usize, to: usize) -> Vec<f32> {
    if from == to || from == 0 {
        return samples.to_vec();
    }
    let n = samples.len() * to / from;
    (0..n)
        .map(|i| {
            let x = i as f64 * from as f64 / to as f64;
            let j = x as usize;
            let t = (x - j as f64) as f32;
            let a = samples[j.min(samples.len() - 1)];
            let b = samples[(j + 1).min(samples.len() - 1)];
            a + (b - a) * t
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(ms: usize, amp: f32) -> Vec<f32> {
        (0..RATE * ms / 1000).map(|i| amp * (i as f32 * 0.3).sin()).collect()
    }

    #[test]
    fn vad_finds_speech_between_silences() {
        let mut signal = tone(600, 0.001);
        signal.extend(tone(900, 0.3));
        signal.extend(tone(2000, 0.001));
        let mut frames = signal.chunks(FRAME).map(|c| c.to_vec());
        let speech = capture_utterance(|| frames.next(), &VadSettings::default()).unwrap();
        let secs = speech.len() as f32 / RATE as f32;
        assert!((0.9..2.6).contains(&secs), "{secs}s");
    }

    #[test]
    fn vad_gives_up_on_silence() {
        let signal = tone(12_000, 0.001);
        let mut frames = signal.chunks(FRAME).map(|c| c.to_vec());
        assert!(capture_utterance(|| frames.next(), &VadSettings::default()).is_none());
    }

    #[test]
    fn wav_and_resample() {
        let mut wav = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes()); // PCM
        wav.extend(1u16.to_le_bytes()); // mono
        wav.extend(22050u32.to_le_bytes());
        wav.extend((22050u32 * 2).to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(0x7fff_ffffu32.to_le_bytes()); // streaming placeholder
        for i in 0..22050i32 {
            wav.extend(((i % 100) as i16 * 100).to_le_bytes());
        }
        let s = read_wav_16k(&wav).unwrap();
        assert_eq!(s.len(), 16000);
    }
}
