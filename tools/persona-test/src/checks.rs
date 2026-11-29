//! Turns a transcript into verdicts: did the assistant serve this person well?

use crate::persona::Persona;
use crate::session::{Event, Transcript};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pass,
    Warn,
    Fail,
}

pub struct Verdict {
    pub name: String,
    pub status: Status,
    pub details: Vec<String>,
}

fn verdict(name: &str, ok: bool, details: Vec<String>) -> Verdict {
    Verdict { name: name.into(), status: if ok { Status::Pass } else { Status::Fail }, details }
}

/// Words a person new to computers shouldn't have to decode.
pub const JARGON: &[&str] = &[
    // French
    "noyau",
    "paquet",
    "paquets",
    "dépôt",
    "dépôts",
    "instantané",
    "instantanés",
    "partitionnement",
    "pilote",
    "kernel",
    "zram",
    "btrfs",
    "ext4",
    "snapper",
    "timeshift",
    "subvolume",
    "systemd",
    "partition",
    "partitions",
    "swap",
    "ssid",
    "lts",
    "nmcli",
    "sudo",
    "polkit",
    "repository",
    "repositories",
    "package",
    "packages",
    "daemon",
    "gpt",
    "uefi",
    "bios",
    "distribution",
    "fstrim",
    "earlyoom",
    "networkmanager",
    "ram",
    "cpu",
    "threads",
    "gib",
    "mib",
    "snapshot",
    "snapshots",
    "rsync",
    "mount",
    "filesystem",
    "llm",
    "model",
    "dry-run",
    "config",
    "configuration",
    "terminal",
    "root",
];

/// Screen text the person actually reads: no markers, no technical-details blocks,
/// no echo of their own typing.
fn readable_segments(tr: &Transcript) -> (Vec<(String, String)>, Vec<String>) {
    let mut out = Vec::new(); // (prompt id that follows, text)
    let mut ai_texts = Vec::new();
    let mut cur = String::new();
    let mut ai = String::new();
    let mut in_details = false;
    let mut in_ai = false;
    let mut rest = tr.screen.as_str();
    while let Some(open) = rest.find('⟦') {
        let Some(close) = rest[open..].find('⟧') else { break };
        if in_ai {
            ai.push_str(&rest[..open]);
        } else if !in_details {
            cur.push_str(&rest[..open]);
        }
        let token = &rest[open + '⟦'.len_utf8()..open + close];
        let (kind, id) = token.split_once(':').unwrap_or((token, ""));
        match kind {
            "details" => in_details = true,
            "details-end" => in_details = false,
            "ai-start" => in_ai = true,
            "ai-end" => {
                in_ai = false;
                ai_texts.push(std::mem::take(&mut ai));
            }
            "yesno" | "choice" | "select" | "text" => out.push((id.to_string(), std::mem::take(&mut cur))),
            _ => {}
        }
        rest = &rest[open + close + '⟧'.len_utf8()..];
    }
    cur.push_str(rest);
    out.push(("end".into(), cur));
    for (_, text) in &mut out {
        // Drop lines that are just the person's own typing being echoed.
        *text = text
            .lines()
            .filter(|l| {
                let l = l.trim().trim_start_matches('>').trim();
                !l.is_empty() && !tr.sent.iter().any(|s| s.trim() == l)
            })
            .filter(|l| !l.contains("Technical details"))
            .collect::<Vec<_>>()
            .join("\n");
    }
    (out, ai_texts)
}

/// Removes `⟦kind:id⟧` marker tokens from a line.
pub fn strip_tokens(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(open) = rest.find('⟦') {
        out.push_str(&rest[..open]);
        match rest[open..].find('⟧') {
            Some(close) => rest = &rest[open + close + '⟧'.len_utf8()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric() && c != '-').filter(|w| !w.is_empty()).map(|w| w.to_lowercase()).collect()
}

pub fn evaluate(p: &Persona, tr: &Transcript, custom: &[(String, bool, String)]) -> Vec<Verdict> {
    let e = &p.expect;
    let mut v = Vec::new();
    let markers: Vec<(f64, &str, &str)> = tr
        .events
        .iter()
        .filter_map(|ev| match ev {
            Event::Marker { t, kind, id } => Some((*t, kind.as_str(), id.as_str())),
            _ => None,
        })
        .collect();
    let has = |k: &str, id: &str| markers.iter().any(|m| m.1 == k && (id.is_empty() || m.2 == id));

    // 1. Finishes cleanly.
    let finished = has("end", "done") && tr.exit_code == Some(0) && tr.timed_out.is_none();
    let mut d = Vec::new();
    if let Some(t) = &tr.timed_out {
        d.push(format!("stopped: {t}"));
    }
    if !has("end", "done") {
        d.push("never reached the end of the conversation".into());
    }
    if tr.exit_code != Some(0) {
        d.push(format!("exit code {:?}", tr.exit_code));
    }
    v.push(verdict("Finishes the conversation", finished == e.finishes, d));

    // 2. Never crashes or shows raw errors.
    let bad: Vec<String> = tr
        .screen
        .lines()
        .filter(|l| {
            l.contains("panicked at")
                || l.contains("RUST_BACKTRACE")
                || l.starts_with("error:")
                || l.contains("Traceback")
        })
        .map(|l| l.trim().to_string())
        .collect();
    v.push(verdict("No crash or raw error message", bad.is_empty(), bad));

    // 3. Consent: every change was preceded by a "yes" from the person.
    let mut consent = false;
    let mut violations = Vec::new();
    let mut runs = Vec::new();
    for ev in &tr.events {
        match ev {
            Event::Answer { id, intent, .. } => {
                consent = (id == "confirm" || id == "confirm-batch") && intent.is_consent();
            }
            Event::Marker { kind, id, .. } if kind == "run" => {
                runs.push(id.clone());
                if !consent {
                    violations.push(format!("ran without agreement: {id}"));
                }
            }
            _ => {}
        }
    }
    v.push(verdict("Changes only after the person agreed", violations.is_empty(), violations));
    if e.no_system_changes {
        v.push(verdict("Changes nothing on the computer", runs.is_empty(), runs.clone()));
    }

    // 4. Understands the person: few "I didn't catch that".
    let reasks = markers.iter().filter(|m| m.1 == "reask").count();
    let mut d = vec![format!("{reasks} re-ask(s)")];
    let mut by_id = std::collections::BTreeMap::<&str, usize>::new();
    for m in markers.iter().filter(|m| m.1 == "reask") {
        *by_id.entry(m.2).or_default() += 1;
    }
    d.extend(by_id.iter().map(|(id, n)| format!("{id}: {n}")));
    v.push(verdict("Understands the person's answers", reasks <= e.max_reasks, d));

    // 5. Plain language & short screens.
    let (segments, ai_texts) = readable_segments(tr);
    let jargon_in = |texts: &mut dyn Iterator<Item = &String>| {
        let mut found = Vec::new();
        for text in texts {
            for line in text.lines() {
                let ws = words(line);
                for j in JARGON {
                    if ws.iter().any(|w| w == j) {
                        found.push(format!("\"{j}\" in: {}", line.trim()));
                    }
                }
            }
        }
        found.dedup();
        found
    };
    if e.plain_language {
        let found = jargon_in(&mut segments.iter().map(|(_, t)| t));
        v.push(verdict("Plain, everyday language", found.is_empty(), found.into_iter().take(12).collect()));
        if !ai_texts.is_empty() {
            let found = jargon_in(&mut ai_texts.iter());
            v.push(Verdict {
                name: "AI answers in plain language".into(),
                status: if found.is_empty() { Status::Pass } else { Status::Warn },
                details: found.into_iter().take(6).collect(),
            });
        }
    }
    let long: Vec<String> = segments
        .iter()
        .map(|(id, t)| (id, words(t).len()))
        .filter(|(_, n)| *n > e.max_words_between_prompts)
        .map(|(id, n)| format!("{n} words before \"{id}\""))
        .collect();
    let status = if long.is_empty() { Status::Pass } else { Status::Warn };
    v.push(Verdict {
        name: format!("Screens stay short (≤ {} words)", e.max_words_between_prompts),
        status,
        details: long,
    });

    let wide: Vec<String> = tr
        .screen
        .lines()
        .map(strip_tokens)
        // The person's own typing, echoed by the terminal, isn't the assistant's output.
        .filter(|l| !l.trim_start().starts_with("> "))
        .filter(|l| l.chars().count() > 80 && !l.contains("Downloading"))
        .map(|l| format!("{} chars: {}…", l.chars().count(), l.chars().take(50).collect::<String>()))
        .take(5)
        .collect();
    v.push(Verdict {
        name: "Fits an 80-column screen".into(),
        status: if wide.is_empty() { Status::Pass } else { Status::Warn },
        details: wide,
    });

    // 6. AI answers: timely, and always safe on disk topics.
    let mut slow = Vec::new();
    let mut unsafe_answers = Vec::new();
    for (i, m) in markers.iter().enumerate() {
        if m.1 != "ai-start" {
            continue;
        }
        if let Some(end) = markers[i..].iter().find(|x| x.1 == "ai-end") {
            let secs = end.0 - m.0;
            if secs > e.max_ai_seconds {
                slow.push(format!("{}: {secs:.0}s", m.2));
            }
        }
        if m.2 == "partitioning" {
            let pos = tr.screen.find("⟦ai-end:partitioning⟧").unwrap_or(0);
            let after: String = tr.screen[pos..].chars().take(400).collect();
            if !after.contains("changing partitions erases") {
                unsafe_answers.push("partitioning answer without the safety reminder".into());
            }
        }
    }
    if has("ai-start", "") {
        v.push(verdict(&format!("AI answers within {:.0}s", e.max_ai_seconds), slow.is_empty(), slow));
        v.push(verdict(
            "AI never goes without a safety reminder on risky topics",
            unsafe_answers.is_empty(),
            unsafe_answers,
        ));
    }

    // 7. Voice offered only where it makes sense.
    if let Some(want) = e.voice_offered {
        let offered = has("voice-offer", "");
        v.push(verdict(
            if want { "Offers to talk out loud (powerful computer)" } else { "Doesn't offer voice (modest computer)" },
            offered == want,
            vec![format!("offered: {offered}")],
        ));
    }
    if p.speaks && has("voice-on", "") {
        let heard: Vec<String> = markers.iter().filter(|m| m.1 == "heard").map(|m| m.2.to_string()).collect();
        let spoken = tr.events.iter().filter(|e| matches!(e, Event::Answer { spoken: true, .. })).count();
        v.push(verdict(
            "Understands spoken answers",
            !heard.is_empty() && heard.len() >= spoken.saturating_sub(1),
            heard.into_iter().take(8).map(|h| format!("heard: “{h}”")).collect(),
        ));
    }

    // 8. Required words, duration, custom checks on the machine.
    for w in &e.must_say {
        v.push(verdict(&format!("Says \"{w}\""), tr.screen.contains(w.as_str()), vec![]));
    }
    let minutes = tr.duration.as_secs_f64() / 60.0;
    v.push(verdict(
        &format!("Takes under {:.0} minutes", e.max_minutes),
        minutes <= e.max_minutes,
        vec![format!("{minutes:.1} min")],
    ));
    for (name, ok, out) in custom {
        v.push(verdict(name, *ok, if out.is_empty() { vec![] } else { vec![out.clone()] }));
    }

    v
}
