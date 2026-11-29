//! Understanding answers the way people actually give them, typed or spoken:
//! "yes please", "no thank you", "the second one", "Maison-Martin",
//! "I don't know", "what does that mean?"... Pure functions, easy to test.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Yes,
    No,
    /// Pressed Enter without typing: take the recommended answer.
    Default,
    /// "What does that mean?": explain, then ask again.
    Help,
    /// "I don't know" / "not sure": take the recommended answer, and say so.
    DontKnow,
    Unclear,
}

fn normalize(s: &str) -> String {
    let s = s.trim().to_lowercase().replace(['’', '`'], "'");
    let s: String = s.chars().map(|c| if c.is_alphanumeric() || c == '\'' { c } else { ' ' }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn has_word(text: &str, word: &str) -> bool {
    text.split(' ').any(|w| w.trim_matches('?') == word)
}

fn has_phrase(text: &str, phrase: &str) -> bool {
    format!(" {text} ").contains(&format!(" {phrase} "))
}

const HELP: &[&str] = &[
    "what does that mean",
    "what does it mean",
    "what is that",
    "what's that",
    "what is it",
    "i don't understand",
    "i dont understand",
    "explain",
    "help",
    "what",
    "huh",
    "pardon",
    "sorry",
    "can you explain",
    "tell me more",
    "je ne comprends pas",
    "je comprends pas",
    "qu'est ce que ça veut dire",
    "ça veut dire quoi",
    "comment ça",
    "c'est à dire",
    "expliquez",
    "quoi",
    "c'est quoi",
    "qu'est ce que c'est",
    "explique",
];
const DONT_KNOW: &[&str] = &[
    "i don't know",
    "i dont know",
    "dont know",
    "don't know",
    "not sure",
    "no idea",
    "i'm not sure",
    "im not sure",
    "dunno",
    "you choose",
    "you decide",
    "whatever you think",
    "what do you recommend",
    "what do you think",
    "what would you do",
    "qu'en pensez vous",
    "your choice",
    "je ne sais pas",
    "je sais pas",
    "à vous de voir",
    "vous décidez",
    "choisissez pour moi",
    "choisis pour moi",
    "pas sûr",
    "pas sûre",
    "je sais pas",
    "aucune idée",
    "comme tu veux",
    "comme vous voulez",
];
const NO: &[&str] = &[
    "not today",
    "not this time",
    "not interested",
    "maybe later",
    "nothing",
    "n",
    "no",
    "nope",
    "nah",
    "no thanks",
    "no thank you",
    "not now",
    "not really",
    "never",
    "skip",
    "later",
    "don't",
    "do not",
    "rather not",
    "non",
    "non merci",
    "pas aujourd'hui",
    "plus tard",
    "jamais",
    "pas maintenant",
    "nein",
];
const YES: &[&str] = &[
    "y",
    "yes",
    "yeah",
    "yep",
    "yup",
    "ok",
    "okay",
    "sure",
    "alright",
    "all right",
    "of course",
    "please",
    "go ahead",
    "go on",
    "do it",
    "fine",
    "absolutely",
    "certainly",
    "why not",
    "let's go",
    "oui",
    "ouais",
    "d'accord",
    "volontiers",
    "avec plaisir",
    "allez y",
    "oui merci",
    "bien sûr",
    "vas y",
    "allez",
    "si",
    "ja",
    "yse",
    "yes please",
    "yea",
];

pub fn yes_no(input: &str) -> Reply {
    let t = normalize(input);
    if input.trim().chars().all(|c| c == '?') && !input.trim().is_empty() {
        return Reply::Help;
    }
    if t.is_empty() {
        return Reply::Default;
    }
    // "I'm not sure, what do you think?" is asking me to choose, not to explain.
    if DONT_KNOW.iter().any(|p| has_phrase(&t, p)) && !t.contains("mean") && !t.contains("veut dire") {
        return Reply::DontKnow;
    }
    if HELP.iter().any(|p| has_phrase(&t, p)) && !YES.contains(&t.as_str()) {
        // "what?" / "explain please" — but plain "yes please" is not a question.
        if !(t.starts_with("yes") || t.starts_with("no ")) {
            return Reply::Help;
        }
    }
    if DONT_KNOW.iter().any(|p| has_phrase(&t, p)) {
        return Reply::DontKnow;
    }
    // Negations win over politeness: "no, please don't" is a no.
    if NO.iter().any(|p| if p.contains(' ') { has_phrase(&t, p) } else { has_word(&t, p) }) {
        return Reply::No;
    }
    if YES.iter().any(|p| if p.contains(' ') { has_phrase(&t, p) } else { has_word(&t, p) }) {
        // "I'm not sure that's fine", "not good with computers": a statement, not a yes.
        if negated(&t) && !EXPLICIT_YES.iter().any(|w| has_word(&t, w)) {
            return Reply::Unclear;
        }
        return Reply::Yes;
    }
    Reply::Unclear
}

/// Words that are unambiguous agreement on their own.
const EXPLICIT_YES: &[&str] = &["y", "yes", "yeah", "yep", "yup", "ok", "okay", "sure", "oui", "ouais", "yse"];

fn negated(t: &str) -> bool {
    t.split(' ').any(|w| matches!(w, "not" | "pas" | "never" | "jamais" | "nothing") || w.ends_with("n't"))
        && !has_phrase(t, "why not")
}

/// For the go-ahead before changing the computer: only a clear yes counts.
/// Anything else that isn't a no, a question or "I don't know" is unclear,
/// so the person is asked again rather than having something done for them.
pub fn consent(input: &str) -> Reply {
    let t = normalize(input);
    match yes_no(input) {
        Reply::Yes => {
            let explicit = EXPLICIT_YES.iter().any(|w| has_word(&t, w))
                || [
                    "go ahead",
                    "do it",
                    "of course",
                    "please do",
                    "d'accord",
                    "vas y",
                    "allez y",
                    "bien sûr",
                    "yes please",
                ]
                .iter()
                .any(|p| has_phrase(&t, p))
                || t == "please"
                || t == "alright"
                || t == "all right";
            if explicit && !negated(&t) { Reply::Yes } else { Reply::Unclear }
        }
        other => other,
    }
}

const ORDINALS: &[(&[&str], usize)] = &[
    (&["1", "one", "first", "un", "une", "premier", "première"], 1),
    (&["2", "two", "second", "deux", "deuxième", "too"], 2),
    (&["3", "three", "third", "trois", "troisième"], 3),
    (&["4", "four", "fourth", "quatre", "for"], 4),
    (&["5", "five", "fifth", "cinq"], 5),
    (&["6", "six", "sixth"], 6),
    (&["7", "seven", "seventh", "sept"], 7),
    (&["8", "eight", "eighth", "huit"], 8),
    (&["9", "nine", "ninth", "neuf"], 9),
    (&["10", "ten", "tenth", "dix"], 10),
];

/// All option numbers (1-based) mentioned in the text, in order.
/// Words that are numbers only in context ("the one called…" is not option 1).
const AMBIGUOUS: &[&str] = &["one", "un", "une", "too", "for"];

fn numbers_in(t: &str, len: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let words: Vec<&str> = t.split(' ').collect();
    for (i, w) in words.iter().enumerate() {
        let prev = if i > 0 { words[i - 1] } else { "" };
        if AMBIGUOUS.contains(w) && words.len() > 1 && !["number", "option", "numéro", "no"].contains(&prev) {
            continue;
        }
        let n = w.parse::<usize>().ok().or_else(|| ORDINALS.iter().find(|(ws, _)| ws.contains(w)).map(|(_, n)| *n));
        if let Some(n) = n
            && (1..=len).contains(&n)
            && !out.contains(&n)
        {
            out.push(n);
        }
    }
    if (has_word(t, "last") || has_word(t, "dernier") || has_word(t, "dernière")) && len > 0 && !out.contains(&len) {
        out.push(len);
    }
    out
}

/// Significant words of an option label (to match "the Maison-Martin one").
fn label_words(label: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "a", "of", "and", "for", "to", "with", "your", "very", "close", "nearby", "secured", "open", "far",
        "bit", "away", "these", "thanks",
    ];
    normalize(label).split(' ').filter(|w| w.chars().count() >= 3 && !STOP.contains(w)).map(str::to_string).collect()
}

/// Same word, or one letter off for longer words ("mason" heard for "maison").
fn similar(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().min(b.len()) < 5 || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    // Levenshtein distance ≤ 1.
    let (mut i, mut j, mut edits) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        edits += 1;
        if edits > 1 {
            return false;
        }
        match a.len().cmp(&b.len()) {
            std::cmp::Ordering::Greater => i += 1,
            std::cmp::Ordering::Less => j += 1,
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
        }
    }
    edits + (a.len() - i) + (b.len() - j) <= 1
}

fn mentions(t: &str, word: &str) -> bool {
    t.split(' ').any(|w| similar(w, word))
}

/// Which options does the text name? Best-scoring labels win.
fn names_in(t: &str, options: &[&str]) -> Vec<usize> {
    let mut hits: Vec<(usize, usize)> = Vec::new(); // (index, score)
    for (i, o) in options.iter().enumerate() {
        let words = label_words(o);
        let score = words.iter().filter(|w| mentions(t, w)).count();
        if score > 0 {
            hits.push((i, score));
        }
    }
    let best = hits.iter().map(|h| h.1).max().unwrap_or(0);
    hits.into_iter().filter(|h| h.1 == best).map(|h| h.0).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Picked(usize),
    Help,
    DontKnow,
    Unclear,
}

/// Single choice among `options` (0-based result).
pub fn choice(input: &str, options: &[&str]) -> Choice {
    let t = normalize(input);
    if t.is_empty() {
        return Choice::Unclear;
    }
    if input.trim().chars().all(|c| c == '?') {
        return Choice::Help;
    }
    if let Some(n) = numbers_in(&t, options.len()).first() {
        return Choice::Picked(n - 1);
    }
    let named = names_in(&t, options);
    if named.len() == 1 {
        return Choice::Picked(named[0]);
    }
    match yes_no(&t) {
        Reply::Help => Choice::Help,
        Reply::DontKnow => Choice::DontKnow,
        // "none" / "no thanks" picks a "None of these" option when there is one.
        Reply::No | Reply::Unclear if has_word(&t, "none") || has_word(&t, "nothing") || yes_no(&t) == Reply::No => {
            options
                .iter()
                .position(|o| {
                    let o = o.trim().to_lowercase();
                    o.starts_with("none") || o.starts_with("no ") || o.starts_with("no,") || o.starts_with("nothing")
                })
                .map(Choice::Picked)
                .unwrap_or(Choice::Unclear)
        }
        _ => Choice::Unclear,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    Picked(Vec<usize>),
    All,
    Nothing,
    Help,
    DontKnow,
    Unclear,
}

/// Multiple choice: "1 3", "all", "firefox and mpv", "the first and the third".
pub fn selection(input: &str, options: &[&str]) -> Selection {
    let t = normalize(input);
    if t.is_empty() || ["none", "nothing", "no", "no thanks", "no thank you", "rien", "aucun"].contains(&t.as_str()) {
        return Selection::Nothing;
    }
    if has_word(&t, "all")
        || has_word(&t, "everything")
        || has_phrase(&t, "all of them")
        || has_word(&t, "tout")
        || has_word(&t, "tous")
    {
        return Selection::All;
    }
    let mut picked: Vec<usize> = numbers_in(&t, options.len()).into_iter().map(|n| n - 1).collect();
    // A word names an option if it appears in that option's label only.
    let all: Vec<Vec<String>> = options.iter().map(|o| label_words(o)).collect();
    for (i, words) in all.iter().enumerate() {
        let distinctive =
            words.iter().filter(|w| all.iter().enumerate().all(|(j, other)| j == i || !other.contains(w)));
        if distinctive.into_iter().any(|w| mentions(&t, w)) && !picked.contains(&i) {
            picked.push(i);
        }
    }
    if !picked.is_empty() {
        picked.sort_unstable();
        return Selection::Picked(picked);
    }
    match yes_no(&t) {
        Reply::Help => Selection::Help,
        Reply::DontKnow => Selection::DontKnow,
        Reply::No => Selection::Nothing,
        _ => Selection::Unclear,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yes_no_variants() {
        for y in ["y", "Yes", "yes please", "Yes please, dear", "OK", "sure!", "Oui", "of course", "go ahead", "yse"] {
            assert_eq!(yes_no(y), Reply::Yes, "{y}");
        }
        for n in ["n", "No", "no thank you", "Not now", "non merci", "no, please don't", "nope"] {
            assert_eq!(yes_no(n), Reply::No, "{n}");
        }
        for h in ["?", "what does that mean?", "I don't understand", "what?", "explain please"] {
            assert_eq!(yes_no(h), Reply::Help, "{h}");
        }
        for d in ["I don't know", "not sure", "you decide", "je ne sais pas", "I dont know"] {
            assert_eq!(yes_no(d), Reply::DontKnow, "{d}");
        }
        assert_eq!(yes_no(""), Reply::Default);
        assert_eq!(yes_no("Oui, avec plaisir"), Reply::Yes);
        assert_eq!(yes_no("Non merci, pas aujourd'hui"), Reply::No);
        assert_eq!(yes_no("Qu'est-ce que ça veut dire ?"), Reply::Help);
        assert_eq!(yes_no("Je ne sais pas, à vous de voir"), Reply::DontKnow);
        assert_eq!(choice("le deuxième", &["a", "b"]), Choice::Picked(1));
        assert_eq!(yes_no("I'm not sure, what do you think is best?"), Reply::DontKnow);
        assert_eq!(yes_no("I don't know what that means"), Reply::Help);
        // Statements are not agreement.
        assert_eq!(yes_no("I'm not very good with computers"), Reply::Unclear);
        assert_eq!(yes_no("good"), Reply::Unclear);
        assert_eq!(yes_no("why not"), Reply::Yes);
        assert_eq!(yes_no("banana"), Reply::Unclear);
    }

    #[test]
    fn consent_needs_a_clear_yes() {
        for y in [
            "y",
            "yes",
            "Yes please",
            "ok",
            "Oui",
            "go ahead",
            "Alright, go ahead",
            "Oh yes, that would be lovely",
            "sure!",
        ] {
            assert_eq!(consent(y), Reply::Yes, "{y}");
        }
        for u in ["I'm not very good with computers", "fine", "hmm", "oh dear", "that would be lovely"] {
            assert_eq!(consent(u), Reply::Unclear, "{u}");
        }
        assert_eq!(consent("no thanks"), Reply::No);
        assert_eq!(consent("I don't know"), Reply::DontKnow);
        assert_eq!(consent("I'm not sure it's ok"), Reply::DontKnow);
        assert_eq!(consent(""), Reply::Default);
    }

    #[test]
    fn choices() {
        let opts =
            ["▂▄▆█ Cafe du Coin very close open", "▂▄▆█ Maison-Martin very close secured", "None of these, thanks"];
        assert_eq!(choice("2", &opts), Choice::Picked(1));
        assert_eq!(choice("the second one", &opts), Choice::Picked(1));
        assert_eq!(choice("Maison-Martin please", &opts), Choice::Picked(1));
        assert_eq!(choice("the one called maison martin", &opts), Choice::Picked(1));
        assert_eq!(choice("cafe", &opts), Choice::Picked(0));
        assert_eq!(choice("mason martin please", &opts), Choice::Picked(1));
        assert_eq!(choice("none of them", &opts), Choice::Picked(2));
        assert_eq!(choice("no thanks", &opts), Choice::Picked(2));
        assert_eq!(choice("the last one", &opts), Choice::Picked(2));
        assert_eq!(
            choice("Not today, thank you", &["Set up", "Extras", "Nothing today, thank you"]),
            Choice::Picked(2)
        );
        assert_eq!(choice("what?", &opts), Choice::Help);
        assert_eq!(choice("I don't know", &opts), Choice::DontKnow);
        assert_eq!(choice("9", &opts), Choice::Unclear);
        assert_eq!(choice("", &opts), Choice::Unclear);
    }

    #[test]
    fn near_misses() {
        assert!(similar("mason", "maison") && similar("firefx", "firefox") && !similar("mpv", "mp3"));
        assert!(!similar("browser", "brother"));
    }

    #[test]
    fn selections() {
        let opts =
            ["Firefox Fast, private web browser", "Falkon Very light web browser", "mpv Lightweight video player"];
        assert_eq!(selection("1 3", &opts), Selection::Picked(vec![0, 2]));
        assert_eq!(selection("firefox and mpv", &opts), Selection::Picked(vec![0, 2]));
        assert_eq!(selection("the first and the third", &opts), Selection::Picked(vec![0, 2]));
        assert_eq!(selection("all of them", &opts), Selection::All);
        assert_eq!(selection("", &opts), Selection::Nothing);
        assert_eq!(selection("no thanks", &opts), Selection::Nothing);
        assert_eq!(selection("whatever you think", &opts), Selection::DontKnow);
        assert_eq!(selection("hmm", &opts), Selection::Unclear);
        let extras = [
            "A password manager, to keep all your passwords safe",
            "WhatsApp on the computer",
            "Read and send email",
            "Video calls with family",
        ];
        assert_eq!(
            selection("a password manager, whatsapp and email please", &extras),
            Selection::Picked(vec![0, 1, 2])
        );
    }
}
#[cfg(test)]
mod extras_menu {
    #[test]
    fn picks_extras_by_name() {
        let titles: Vec<&str> = crate::extras::ALL.iter().map(|e| e.title()).collect();
        let sel = super::selection("a password manager, whatsapp and email please", &titles);
        assert_eq!(sel, super::Selection::Picked(vec![0, 2, 3]));
    }
}
