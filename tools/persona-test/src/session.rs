//! Runs one conversation in a pseudo-terminal and records what happened.
//!
//! The assistant, started with `PCSA_TEST_MARKERS=1`, announces each prompt
//! with an invisible OSC marker `ESC ] 7710 ; pcsa ; <kind> ; <id> BEL`.
//! Password prompts from other programs (sudo, NetworkManager) carry no
//! marker and are recognized by their text.

use crate::persona::{Intent, Persona};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum Event {
    /// A marker from the assistant.
    Marker { t: f64, kind: String, id: String },
    /// What the persona answered (typed or spoken).
    Answer { t: f64, id: String, intent: Intent, text: String, spoken: bool },
    /// A password typed into another program's prompt.
    Secret { t: f64, what: String },
}

pub struct Transcript {
    /// The raw terminal stream (for debugging).
    pub raw: String,
    /// Everything shown on screen, ANSI-stripped, with markers replaced by `⟦kind:id⟧`.
    pub screen: String,
    pub events: Vec<Event>,
    pub exit_code: Option<u32>,
    pub timed_out: Option<String>,
    pub duration: Duration,
    pub sent: Vec<String>,
}

pub struct Options {
    pub launch: String,
    pub env: Vec<(String, String)>,
    pub mic_dir: Option<PathBuf>,
    pub idle_timeout: Duration,
    pub total_timeout: Duration,
}

/// Strips ANSI sequences; turns our OSC markers into `⟦kind:id⟧` tokens.
pub fn clean(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => match it.peek() {
                Some('[') => {
                    it.next();
                    for n in it.by_ref() {
                        if n.is_ascii_alphabetic() || n == '~' {
                            break;
                        }
                    }
                }
                Some(']') => {
                    it.next();
                    // OSC ends with BEL, or with ST (ESC \\), as systemd's OSC 3008 does.
                    let mut body = String::new();
                    while let Some(n) = it.next() {
                        if n == '\x07' {
                            break;
                        }
                        if n == '\x1b' {
                            if it.peek() == Some(&'\\') {
                                it.next();
                            }
                            break;
                        }
                        body.push(n);
                    }
                    if let Some(rest) = body.strip_prefix("7710;pcsa;") {
                        let (kind, id) = rest.split_once(';').unwrap_or((rest, ""));
                        out.push_str(&format!("⟦{kind}:{id}⟧"));
                    }
                }
                _ => {}
            },
            '\r' => {
                // Progress lines redraw themselves; keep only the final state.
                if it.peek() != Some(&'\n') {
                    if let Some(pos) = out.rfind('\n') {
                        out.truncate(pos + 1);
                    } else {
                        out.clear();
                    }
                }
            }
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

const PROMPT_KINDS: [&str; 4] = ["yesno", "choice", "select", "text"];

fn external_prompt(tail: &str) -> Option<&'static str> {
    // French typography puts a non-breaking space before ":".
    let tail = tail.replace('\u{a0}', " ");
    let t = tail.trim_end();
    if t.ends_with("Your password (for administrator rights):")
        || t.ends_with("Votre mot de passe (pour les droits d'administrateur) :")
        || t.contains("[sudo] password for") && t.ends_with(':')
    {
        return Some("admin");
    }
    if t.ends_with("password (alex):") || t.ends_with("Password for alex:") {
        return Some("admin"); // polkit text agent
    }
    if t.ends_with("Password (802-11-wireless-security.psk):") || t.ends_with("Password:") {
        return Some("wifi");
    }
    None
}

/// Writes `text` as speech into the fake microphone, using espeak-ng.
fn speak_into_mic(dir: &Path, text: &str) -> Result<(), String> {
    let tmp = dir.join("answer.tmp.wav");
    let st = std::process::Command::new("espeak-ng")
        .args(["-v", "en-us", "-s", "140", "-w"])
        .arg(&tmp)
        .arg(text)
        .status()
        .map_err(|e| format!("espeak-ng: {e}"))?;
    if !st.success() {
        return Err("espeak-ng failed".into());
    }
    std::fs::rename(&tmp, dir.join("answer.wav")).map_err(|e| e.to_string())
}

pub fn run(persona: &Persona, o: &Options) -> Result<Transcript, String> {
    let pty = native_pty_system();
    let pair = pty
        .openpty(PtySize { rows: 40, cols: 80, pixel_width: 0, pixel_height: 0 })
        .map_err(|e| format!("pty: {e}"))?;
    let env_str = o.env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
    let launch = o.launch.replace("{env}", &env_str);
    let mut cmd = CommandBuilder::new("sh");
    cmd.args(["-c", &launch]);
    for (k, v) in &o.env {
        cmd.env(k, v);
    }
    if let Ok(cwd) = std::env::current_dir() {
        cmd.cwd(cwd);
    }
    let mut child = pair.slave.spawn_command(cmd).map_err(|e| format!("spawn: {e}"))?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let mut writer = pair.master.take_writer().map_err(|e| e.to_string())?;

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    let start = Instant::now();
    let t = || start.elapsed().as_secs_f64();
    let mut raw = String::new();
    let mut pending = Vec::<u8>::new();
    let mut handled_upto = 0usize; // position in `screen` already acted upon
    let mut events = Vec::new();
    let mut sent = Vec::new();
    let mut asked: HashMap<String, usize> = HashMap::new();
    let mut answers_given = 0usize;
    let mut wifi_tries = 0usize;
    let mut voice_on = false;
    let mut speak_next: Option<String> = None;
    let mut last_output = Instant::now();
    let mut timed_out = None;
    let mut exit_code = None;
    let mut backlog = false;

    let send = |writer: &mut Box<dyn Write + Send>, text: &str, sent: &mut Vec<String>| {
        std::thread::sleep(Duration::from_millis(150));
        let _ = writer.write_all(format!("{text}\r").as_bytes());
        let _ = writer.flush();
        if !text.is_empty() {
            sent.push(text.to_string());
        }
    };

    loop {
        let wait = if backlog { 5 } else { 200 };
        backlog = false;
        match rx.recv_timeout(Duration::from_millis(wait)) {
            Ok(bytes) => {
                last_output = Instant::now();
                pending.extend(bytes);
                // Keep incomplete UTF-8 for the next read.
                let valid = match std::str::from_utf8(&pending) {
                    Ok(s) => s.len(),
                    Err(e) => e.valid_up_to(),
                };
                raw.push_str(std::str::from_utf8(&pending[..valid]).unwrap_or(""));
                pending.drain(..valid);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Ok(Some(st)) = child.try_wait() {
            // Drain what's left.
            while let Ok(b) = rx.recv_timeout(Duration::from_millis(300)) {
                raw.push_str(&String::from_utf8_lossy(&b));
            }
            exit_code = Some(st.exit_code());
            break;
        }
        if last_output.elapsed() > o.idle_timeout {
            timed_out = Some(format!("no progress for {}s", o.idle_timeout.as_secs()));
            break;
        }
        if start.elapsed() > o.total_timeout {
            timed_out = Some(format!("session longer than {} min", o.total_timeout.as_secs() / 60));
            break;
        }

        // Work on the raw stream: it only ever grows, so positions stay valid.
        if raw.len() <= handled_upto {
            continue;
        }
        let new = &raw[handled_upto..];
        const MARK: &str = "\x1b]7710;pcsa;";

        // 1) Markers, in order.
        if let Some(open) = new.find(MARK) {
            let Some(close_rel) = new[open..].find('\x07') else { continue }; // incomplete marker
            let body = &new[open + MARK.len()..open + close_rel];
            let (kind, id) = body.split_once(';').unwrap_or((body, ""));
            let (kind, id) = (kind.to_string(), id.to_string());
            handled_upto += open + close_rel + 1;
            backlog = true;
            events.push(Event::Marker { t: t(), kind: kind.clone(), id: id.clone() });
            match kind.as_str() {
                "voice-on" => voice_on = true,
                "secret" => {
                    let p = persona
                        .wifi_passwords
                        .get(wifi_tries)
                        .or(persona.wifi_passwords.last())
                        .cloned()
                        .unwrap_or_default();
                    wifi_tries += 1;
                    events.push(Event::Secret { t: t(), what: "wifi".into() });
                    send(&mut writer, &p, &mut Vec::new());
                }
                "listen" => {
                    if let (Some(text), Some(dir)) = (speak_next.take(), &o.mic_dir)
                        && let Err(e) = speak_into_mic(dir, &text)
                    {
                        timed_out = Some(format!("couldn't produce speech: {e}"));
                        break;
                    }
                }
                k if PROMPT_KINDS.contains(&k) => {
                    let n = asked.entry(id.clone()).or_default();
                    let intent = persona.intent(k, &id, *n);
                    *n += 1;
                    let speak = voice_on && persona.speaks && o.mic_dir.is_some();
                    let text = persona.render(&intent, answers_given, speak);
                    answers_given += 1;
                    events.push(Event::Answer { t: t(), id: id.clone(), intent, text: text.clone(), spoken: speak });
                    if speak {
                        speak_next = Some(text.clone());
                        sent.push(text);
                        send(&mut writer, "", &mut sent); // Enter = "I'll speak"
                    } else {
                        send(&mut writer, &text, &mut sent);
                    }
                }
                _ => {}
            }
            continue;
        }

        // 2) Other programs' password prompts (only once output settles).
        if last_output.elapsed() > Duration::from_millis(400) {
            if let Some(which) = external_prompt(&clean(new)) {
                handled_upto = raw.len();
                let secret = if which == "admin" {
                    persona.admin_password.clone()
                } else {
                    let p = persona
                        .wifi_passwords
                        .get(wifi_tries)
                        .or(persona.wifi_passwords.last())
                        .cloned()
                        .unwrap_or_default();
                    wifi_tries += 1;
                    p
                };
                events.push(Event::Secret { t: t(), what: which.to_string() });
                send(&mut writer, &secret, &mut Vec::new());
            } else if let Some(pos) = new.rfind('\n') {
                // Complete lines without markers or prompts: plain output, already seen.
                handled_upto += pos + 1;
            }
        }
    }
    // Markers that arrived together with the program's exit.
    let mut rest = &raw[handled_upto.min(raw.len())..];
    const MARK: &str = "\x1b]7710;pcsa;";
    while let Some(open) = rest.find(MARK) {
        let Some(close) = rest[open..].find('\x07') else { break };
        let body = &rest[open + MARK.len()..open + close];
        let (kind, id) = body.split_once(';').unwrap_or((body, ""));
        events.push(Event::Marker { t: t(), kind: kind.to_string(), id: id.to_string() });
        rest = &rest[open + close + 1..];
    }
    let _ = child.kill();
    Ok(Transcript {
        screen: clean(&raw),
        raw: raw.clone(),
        events,
        exit_code,
        timed_out,
        duration: start.elapsed(),
        sent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaning() {
        assert_eq!(clean("\x1b[1mhi\x1b[0m\x1b]7710;pcsa;yesno;wifi-help\x07"), "hi⟦yesno:wifi-help⟧");
        assert_eq!(clean("\r  50%\r  100%\n"), "  100%\n");
        assert_eq!(clean("a\x1b]3008;start=x;type=session\x1b\\b\x1b]7710;pcsa;end;done\x07"), "ab⟦end:done⟧");
        assert_eq!(external_prompt("blah\n  Your password (for administrator rights): "), Some("admin"));
        assert_eq!(external_prompt("Password (802-11-wireless-security.psk): "), Some("wifi"));
        assert_eq!(external_prompt("hello"), None);
        assert_eq!(external_prompt("  Votre mot de passe (pour les droits d'administrateur)\u{a0}: "), Some("admin"));
    }
}
