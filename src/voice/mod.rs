//! Voice conversation: the assistant speaks its messages and understands
//! spoken answers. Offered only on computers powerful enough to do this
//! smoothly, and entirely offline:
//! * listening: microphone → Whisper (in-process, see [`stt`]),
//! * speaking: `espeak-ng`, a small speech synthesizer available on every
//!   distribution (the assistant can install it).
//!
//! Testing hook: with `PCSA_TEST_MIC_DIR=<dir>`, nothing is played and the
//! "microphone" is a WAV file `<dir>/answer.wav` written by the persona tester.

pub mod audio;
pub mod stt;

use crate::system::{SystemProfile, find_binary, run_capture};
use crate::ui;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const MIN_RAM_MB: u64 = 8 * 1024 - 512; // "8 GB" machines report a little less
pub const MIN_THREADS: usize = 4;

fn test_mic_dir() -> Option<PathBuf> {
    std::env::var_os("PCSA_TEST_MIC_DIR").map(PathBuf::from)
}

/// Is there a real microphone (not just an audio output's monitor)?
pub fn microphone_present() -> bool {
    if test_mic_dir().is_some() {
        return true;
    }
    if let Some(list) = run_capture("pactl", &["list", "short", "sources"]) {
        return list.lines().any(|l| l.split('\t').nth(1).is_some_and(|name| !name.ends_with(".monitor")));
    }
    run_capture("arecord", &["-l"]).is_some_and(|s| s.contains("card "))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Assessment {
    /// Too modest for smooth voice; we don't offer it.
    NotPowerful,
    NoMicrophone,
    /// Can be offered. Lists what still has to be installed.
    Possible {
        needs_speech_synth: bool,
        needs_model: bool,
    },
}

pub fn powerful(p: &SystemProfile) -> bool {
    p.ram_mb >= MIN_RAM_MB && p.cpu_threads >= MIN_THREADS && p.avx2
}

pub fn assess(p: &SystemProfile) -> Assessment {
    if !powerful(p) {
        return Assessment::NotPowerful;
    }
    if audio::recorder().is_none() && test_mic_dir().is_none() || !microphone_present() {
        return Assessment::NoMicrophone;
    }
    Assessment::Possible {
        needs_speech_synth: find_binary("espeak-ng").is_none() && test_mic_dir().is_none(),
        needs_model: crate::ai::models::locate_files(crate::ai::models::whisper_for_language().0).is_none(),
    }
}

/// Makes text pleasant to hear: no symbols, bars or URLs read out letter by letter.
pub fn speakable(text: &str) -> String {
    let fr = crate::i18n::current() == crate::i18n::Lang::Fr;
    let t = ui::strip_ansi(text)
        .replace('\u{a0}', " ")
        .replace(['◆', '✔', '•', '▂', '▄', '▆', '█', '│', '“', '”', '(', ')', '[', ']'], " ")
        .replace("Y/n", "")
        .replace("y/N", "")
        .replace("e.g.", "for example")
        .replace(" GB", " gigabytes")
        .replace(" MB", " megabytes")
        .replace("Wi-Fi", "WiFi");
    let t = if fr { t.replace(" Go", " gigaoctets").replace(" Mo", " mégaoctets") } else { t };
    t.split_whitespace().filter(|w| !w.starts_with("http") && !w.starts_with('/')).collect::<Vec<_>>().join(" ")
}

fn espeak_voice() -> &'static str {
    match crate::i18n::current() {
        crate::i18n::Lang::En => "en-us",
        crate::i18n::Lang::Fr => "fr-fr",
    }
}

pub struct Voice {
    stt: stt::SpeechToText,
    speaking: Option<Child>,
    speed_wpm: u32,
}

impl Voice {
    pub fn new(stt: stt::SpeechToText) -> Self {
        Self { stt, speaking: None, speed_wpm: if ui::beginner() { 140 } else { 160 } }
    }

    fn wait_until_quiet(&mut self) {
        if let Some(mut c) = self.speaking.take() {
            let _ = c.wait();
        }
    }
}

impl ui::VoiceIo for Voice {
    fn speak(&mut self, text: &str) {
        let text = speakable(text);
        if text.is_empty() {
            return;
        }
        self.wait_until_quiet();
        if test_mic_dir().is_some() {
            ui::marker("spoke", &text);
            return;
        }
        let Some(espeak) = find_binary("espeak-ng") else { return };
        let child = Command::new(espeak)
            .args(["-v", espeak_voice(), "-s", &self.speed_wpm.to_string(), "-g", "3", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            self.speaking = Some(child);
        }
    }

    fn listen(&mut self) -> Option<String> {
        self.wait_until_quiet();
        let samples = if let Some(dir) = test_mic_dir() {
            let file = dir.join("answer.wav");
            let start = Instant::now();
            loop {
                if let Ok(bytes) = std::fs::read(&file) {
                    let _ = std::fs::remove_file(&file);
                    break audio::read_wav_16k(&bytes).ok();
                }
                if start.elapsed() > Duration::from_secs(120) {
                    break None;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        } else {
            match audio::record_answer() {
                Ok(s) => s,
                Err(e) => {
                    ui::warn(&crate::i18n::tf(
                        "I couldn't use the microphone: {e}.",
                        &[("e", (e).to_string().as_str())],
                    ));
                    None
                }
            }
        }?;
        let mut text = None;
        ui::spinner("Understanding what you said", || {
            text = Some(self.stt.transcribe(&samples));
            true
        });
        text?.ok().filter(|t| !t.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speakable_text() {
        assert_eq!(speakable("◆ Shall I go ahead? \x1b[2m[Y/n]\x1b[0m"), "Shall I go ahead?");
        assert_eq!(speakable("1) ▂▄▆█ Maison-Martin"), "1 Maison-Martin");
        assert!(!speakable("see /usr/bin/nmcli or https://x.org").contains('/'));
        assert_eq!(
            speakable(&format!("Linux gets {}.", crate::ui::friendly_size(21_000_000_000))),
            "Linux gets 21 gigabytes."
        );
    }

    #[test]
    fn powerful_machines_only() {
        let mut p = SystemProfile { ram_mb: 16_000, cpu_threads: 8, avx2: true, ..Default::default() };
        assert!(powerful(&p));
        p.ram_mb = 4096;
        assert!(!powerful(&p));
        p.ram_mb = 16_000;
        p.avx2 = false;
        assert!(!powerful(&p));
    }
}
