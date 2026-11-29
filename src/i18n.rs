//! Translations.
//!
//! English sentences are the keys. `i18n/<lang>.txt` holds pairs:
//!
//! ```text
//! en: Shall I go ahead?
//! fr: Je m'en occupe ?
//! ```
//!
//! Sentences with variables use named placeholders (`{ssid}`), filled by
//! [`tf`]. Lookups are exact; a sentence without translation stays in
//! English, so a missing entry never breaks anything.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En = 0,
    Fr = 1,
}

static LANG: AtomicU8 = AtomicU8::new(Lang::En as u8);

pub fn set(l: Lang) {
    LANG.store(l as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    if LANG.load(Ordering::Relaxed) == Lang::Fr as u8 { Lang::Fr } else { Lang::En }
}

pub fn parse(code: &str) -> Option<Lang> {
    let c = code.trim().to_lowercase();
    if c.starts_with("fr") {
        Some(Lang::Fr)
    } else if c.starts_with("en") || c == "c" || c == "posix" {
        Some(Lang::En)
    } else {
        None
    }
}

/// The language of the user's session (LC_ALL, then LC_MESSAGES, then LANG).
pub fn from_env() -> Lang {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(var)
            && !v.is_empty()
        {
            return parse(&v).unwrap_or(Lang::En);
        }
    }
    Lang::En
}

fn unescape(s: &str) -> String {
    s.replace("\\n", "\n")
}

/// Parses `en:` / `fr:` pairs; `#` lines are comments.
pub fn parse_table(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut en: Option<String> = None;
    for line in text.lines() {
        if let Some(e) = line.strip_prefix("en: ") {
            en = Some(unescape(e.trim_end()));
        } else if let Some(f) = line.strip_prefix("fr: ")
            && let Some(e) = en.take()
        {
            map.insert(e, unescape(f.trim_end()));
        }
    }
    map
}

fn french() -> &'static HashMap<String, String> {
    static T: OnceLock<HashMap<String, String>> = OnceLock::new();
    T.get_or_init(|| parse_table(include_str!("../i18n/fr.txt")))
}

fn lookup(en: &str) -> Option<&'static str> {
    match current() {
        Lang::En => None,
        Lang::Fr => french().get(en).map(String::as_str),
    }
}

/// Translates a sentence (or each line of a multi-line message).
pub fn t(en: &str) -> String {
    if current() == Lang::En || en.contains('\x1b') {
        return en.to_string();
    }
    if let Some(tr) = lookup(en) {
        return tr.to_string();
    }
    if en.contains('\n') {
        return en.split('\n').map(t).collect::<Vec<_>>().join("\n");
    }
    // Keep surrounding spaces/bullets, translate the core.
    let core = en.trim();
    match lookup(core) {
        Some(tr) if core.len() != en.len() => en.replacen(core, tr, 1),
        _ => en.to_string(),
    }
}

/// Translates a template, then fills its `{name}` placeholders.
pub fn tf(template: &str, args: &[(&str, &str)]) -> String {
    let mut s = t(template);
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_and_lookup() {
        let m = parse_table("# comment\nen: Hello\\nthere\nfr: Bonjour\\nà vous\n\nen: Lonely\n");
        assert_eq!(m.get("Hello\nthere").map(String::as_str), Some("Bonjour\nà vous"));
        assert!(!m.contains_key("Lonely"));
        assert_eq!(parse("fr_FR.UTF-8"), Some(Lang::Fr));
        assert_eq!(parse("en_US.UTF-8"), Some(Lang::En));
    }

    #[test]
    fn french_file_is_well_formed() {
        let text = include_str!("../i18n/fr.txt");
        let pairs = parse_table(text);
        let ens = text.lines().filter(|l| l.starts_with("en: ")).count();
        assert_eq!(pairs.len(), ens, "every en: line needs exactly one fr: line (and no duplicates)");
        for (en, fr) in &pairs {
            // Placeholders must survive translation.
            for part in en.split('{').skip(1) {
                if let Some(name) = part.split('}').next()
                    && !name.is_empty()
                    && name.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                {
                    assert!(fr.contains(&format!("{{{name}}}")), "missing {{{name}}} in: {fr}");
                }
            }
        }
    }

    #[test]
    fn templates() {
        // English (default language in tests): placeholders filled, text unchanged.
        assert_eq!(tf("Hello {name}!", &[("name", "Odette")]), "Hello Odette!");
    }
}
