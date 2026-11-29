//! Personas: who the simulated person is, what they want, how they talk,
//! and what a good session must achieve for them.

use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// Full, polite sentences ("Yes please", "The one called Maison-Martin").
    Polite,
    /// Short, sloppy answers with typos ("yse", "two", "nah").
    Terse,
    /// Starts every question with something unclear, then answers.
    Confused,
    /// Says no to everything.
    Refuser,
    /// Answers like the hints suggest: y, n, numbers.
    Expert,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Check {
    pub name: String,
    /// Shell command run on the tested machine (through --check-prefix). Exit 0 = pass.
    pub cmd: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    #[serde(default = "yes")]
    pub finishes: bool,
    /// Must voice conversation be offered (true), not offered (false), or either (absent)?
    pub voice_offered: Option<bool>,
    #[serde(default = "default_reasks")]
    pub max_reasks: usize,
    /// No technical jargon in what the assistant says (outside "Technical details").
    #[serde(default)]
    pub plain_language: bool,
    #[serde(default = "default_words")]
    pub max_words_between_prompts: usize,
    #[serde(default = "default_ai_secs")]
    pub max_ai_seconds: f64,
    /// Nothing at all may be changed on the computer.
    #[serde(default)]
    pub no_system_changes: bool,
    #[serde(default = "default_minutes")]
    pub max_minutes: f64,
    /// Words that must appear somewhere in the session (e.g. a warm goodbye).
    #[serde(default)]
    pub must_say: Vec<String>,
}

fn english() -> String {
    "en".into()
}
fn yes() -> bool {
    true
}
fn default_reasks() -> usize {
    3
}
fn default_words() -> usize {
    160
}
fn default_ai_secs() -> f64 {
    90.0
}
fn default_minutes() -> f64 {
    30.0
}

impl Default for Expect {
    fn default() -> Self {
        toml::from_str("").expect("defaults")
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Persona {
    pub name: String,
    pub summary: String,
    /// Answer to "how comfortable are you with computers?" (1, 2 or 3).
    pub level: u8,
    pub style: Style,
    /// Language the person speaks ("en" or "fr"); sets the session's locale.
    #[serde(default = "english")]
    pub lang: String,
    /// Accepts the voice conversation when offered, and then answers out loud.
    #[serde(default)]
    pub speaks: bool,
    #[serde(default)]
    pub admin_password: String,
    /// Name of the Wi-Fi network they want (empty: none).
    #[serde(default)]
    pub wifi: String,
    /// Passwords typed for that network, in order (the last one is repeated).
    #[serde(default)]
    pub wifi_passwords: Vec<String>,
    /// What they say when asked what they want to do with the computer.
    #[serde(default)]
    pub interests: String,
    /// Question asked to the AI, by topic (e.g. "your computer").
    #[serde(default)]
    pub questions: BTreeMap<String, String>,
    /// Per prompt id: "yes", "no", "default", "dontknow", "help", "pick:<number or name>", "text:<...>".
    #[serde(default)]
    pub answers: BTreeMap<String, String>,
    /// Prompt ids where they first ask "what does that mean?".
    #[serde(default)]
    pub asks_help_on: Vec<String>,
    /// Shell command run on the machine before the conversation (with
    /// --check-prefix), e.g. to plug in a USB disk or fill the disk.
    #[serde(default)]
    pub setup: Option<String>,
    #[serde(default)]
    pub expect: Expect,
    #[serde(default)]
    pub check: Vec<Check>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Intent {
    Yes,
    No,
    Default,
    DontKnow,
    Help,
    Unclear,
    Pick(String),
    Text(String),
}

impl Intent {
    pub fn parse(s: &str) -> Intent {
        match s {
            "yes" => Intent::Yes,
            "no" => Intent::No,
            "default" | "" => Intent::Default,
            "dontknow" => Intent::DontKnow,
            "help" => Intent::Help,
            _ if s.starts_with("pick:") => Intent::Pick(s[5..].to_string()),
            _ if s.starts_with("text:") => Intent::Text(s[5..].to_string()),
            _ => Intent::Text(s.to_string()),
        }
    }

    /// Only a yes (or Enter on a "[Y/n]" prompt, for non-beginners) is agreement.
    pub fn is_consent(&self) -> bool {
        matches!(self, Intent::Yes | Intent::Default)
    }
}

impl Persona {
    /// What this person means to answer to prompt `id` (of `kind`).
    pub fn intent(&self, kind: &str, id: &str, asked_before: usize) -> Intent {
        if self.asks_help_on.iter().any(|h| h == id) && asked_before == 0 {
            return Intent::Help;
        }
        if self.style == Style::Confused && asked_before == 0 && id != "level" {
            return Intent::Unclear;
        }
        if let Some(a) = self.answers.get(id) {
            return Intent::parse(a);
        }
        let refuser = self.style == Style::Refuser;
        if let Some(topic) = id.strip_prefix("question-") {
            return match self.questions.get(topic) {
                Some(q) if asked_before == 0 && !refuser => Intent::Text(q.clone()),
                _ => Intent::Default,
            };
        }
        let base = match id {
            "level" => return Intent::Pick(self.level.to_string()),
            "mode" => Intent::Pick("1".into()),
            "passwords-phone" | "qubes-install" | "qubes-create" => Intent::No,
            "qubes-update" => Intent::Yes,
            "text-size" => Intent::Pick("1".into()),
            "wifi-help" | "wifi-retry" | "confirm" | "confirm-batch" | "download-ai" | "snap-setup"
            | "snap-critical" | "stability-setup" | "software" => Intent::Yes,
            "voice" => {
                if self.speaks {
                    Intent::Yes
                } else {
                    Intent::No
                }
            }
            "wifi-switch" | "partition-help" | "snap-tinker" | "gparted" => Intent::No,
            "wifi-network" if !self.wifi.is_empty() => Intent::Pick(self.wifi.clone()),
            "wifi-network" => Intent::Pick("none of these".into()),
            "interests" => Intent::Text(self.interests.clone()),
            "software-plan" | "priority" | "disk" => Intent::Pick("1".into()),
            "software-pick" | "interest-areas" => Intent::DontKnow,
            _ => match kind {
                "yesno" => Intent::Default,
                "choice" => Intent::Pick("1".into()),
                "select" => Intent::DontKnow,
                _ => Intent::Default,
            },
        };
        if refuser {
            return match (kind, base) {
                ("choice", _) if id == "software-plan" => Intent::Pick("3".into()),
                ("choice", _) => Intent::Pick("none of these".into()),
                ("text", _) => Intent::Default,
                ("select", _) => Intent::No,
                _ => Intent::No,
            };
        }
        base
    }

    /// How this person actually types (or says) it. `n` varies the wording.
    pub fn render(&self, intent: &Intent, n: usize, voice: bool) -> String {
        let pick = |v: &[&str]| v[n % v.len()].to_string();
        if self.lang == "fr" {
            return match intent {
                Intent::Text(t) => t.clone(),
                Intent::Default if voice => "Non merci".into(),
                Intent::Default => String::new(),
                Intent::Yes => pick(&["Oui, volontiers", "Oh oui, avec plaisir", "D'accord, allez-y", "Oui"]),
                Intent::No => pick(&["Non merci", "Pas aujourd'hui, merci"]),
                Intent::Pick(p) if p.parse::<usize>().is_ok() => format!("Le numéro {p}, s'il vous plaît"),
                Intent::Pick(p) if p.starts_with("none") => "Aucun, merci".into(),
                Intent::Pick(p) => format!("Celui qui s'appelle {p}"),
                Intent::DontKnow => {
                    pick(&["Je ne sais pas, choisissez pour moi", "Je ne suis pas sûre, à vous de voir"])
                }
                Intent::Help => {
                    pick(&["Qu'est-ce que ça veut dire ?", "Je ne comprends pas, vous pouvez m'expliquer ?"])
                }
                Intent::Unclear => pick(&["hum", "Je ne suis pas très douée avec les ordinateurs", "oh là là"]),
            };
        }
        let numword = |s: &str| -> String {
            const W: [&str; 10] = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
            s.parse::<usize>()
                .ok()
                .and_then(|i| W.get(i.wrapping_sub(1)))
                .map(|w| w.to_string())
                .unwrap_or(s.to_string())
        };
        match (self.style, intent) {
            (_, Intent::Text(t)) => t.clone(),
            // Spoken "nothing" must still be words: at an open question, "no thank you".
            (_, Intent::Default) if voice => "No thank you".into(),
            (_, Intent::Default) => String::new(),
            (Style::Expert, Intent::Yes) => "y".into(),
            (Style::Expert, Intent::No) => "n".into(),
            (Style::Expert, Intent::Pick(p)) => p.clone(),
            (Style::Terse, Intent::Yes) => pick(&["ok", "yeah", "sure", "yse"]),
            (Style::Terse, Intent::No) => pick(&["nah", "no"]),
            (Style::Terse, Intent::Pick(p)) if p.parse::<usize>().is_ok() => numword(p),
            (Style::Terse, Intent::Pick(p)) => p.to_lowercase(),
            (Style::Terse, Intent::DontKnow) => "dunno".into(),
            (_, Intent::Yes) => pick(&["Yes please", "Oh yes, that would be lovely", "Yes, dear", "Alright, go ahead"]),
            (_, Intent::No) => pick(&["No thank you", "Not today, thank you"]),
            (_, Intent::Pick(p)) if p.parse::<usize>().is_ok() => format!("Number {p}, please"),
            (_, Intent::Pick(p)) if p.starts_with("none") => "None of these, thank you".into(),
            (_, Intent::Pick(p)) => format!("The one called {p}"),
            (_, Intent::DontKnow) => pick(&["I don't know, you decide", "I'm not sure, what do you think is best?"]),
            (_, Intent::Help) => pick(&["What does that mean?", "I don't understand, can you explain?"]),
            (_, Intent::Unclear) => pick(&["hmm", "I'm not very good with computers", "oh dear"]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn persona(style: &str) -> Persona {
        toml::from_str(&format!(
            "name='x'\nsummary='y'\nlevel=1\nstyle='{style}'\nwifi='Maison-Martin'\ninterests='photos'\n"
        ))
        .unwrap()
    }

    #[test]
    fn intents() {
        let p = persona("polite");
        assert_eq!(p.intent("choice", "level", 0), Intent::Pick("1".into()));
        assert_eq!(p.intent("choice", "wifi-network", 0), Intent::Pick("Maison-Martin".into()));
        assert_eq!(p.intent("yesno", "partition-help", 0), Intent::No);
        let r = persona("refuser");
        assert_eq!(r.intent("yesno", "confirm", 0), Intent::No);
        assert_eq!(r.intent("choice", "level", 0), Intent::Pick("1".into()));
        let c = persona("confused");
        assert_eq!(c.intent("yesno", "wifi-help", 0), Intent::Unclear);
        assert_eq!(c.intent("yesno", "wifi-help", 1), Intent::Yes);
    }

    #[test]
    fn rendering() {
        let p = persona("polite");
        assert_eq!(p.render(&Intent::Pick("Maison-Martin".into()), 0, false), "The one called Maison-Martin");
        assert_eq!(persona("terse").render(&Intent::Pick("2".into()), 0, false), "two");
        assert_eq!(persona("expert").render(&Intent::Yes, 0, false), "y");
        assert_eq!(p.render(&Intent::Default, 0, true), "No thank you");
    }
}
