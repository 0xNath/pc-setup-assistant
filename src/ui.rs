//! Terminal interaction: prompts, colors, wrapping, output sanitization, and
//! the optional voice channel.
//!
//! Every question has a stable id. With `PCSA_TEST_MARKERS=1` an invisible
//! terminal marker (an OSC sequence terminals ignore) announces each prompt,
//! so the persona tester can follow the conversation reliably. Real users
//! never get these markers.

use crate::answers::{self, Choice, Reply, Selection};
use crate::i18n::{t, tf};
use std::io::{self, BufRead, IsTerminal, Write};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- level

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Never or rarely used a computer: plain words, fewer and simpler questions.
    Beginner = 0,
    Basics = 1,
    Expert = 2,
}

static LEVEL: AtomicU8 = AtomicU8::new(Level::Basics as u8);

pub fn set_level(l: Level) {
    LEVEL.store(l as u8, Ordering::Relaxed);
}

pub fn level() -> Level {
    match LEVEL.load(Ordering::Relaxed) {
        0 => Level::Beginner,
        2 => Level::Expert,
        _ => Level::Basics,
    }
}

pub fn beginner() -> bool {
    level() == Level::Beginner
}

// ---------------------------------------------------------------- voice

/// Speech in and out. Implemented by [`crate::voice`].
pub trait VoiceIo: Send {
    fn speak(&mut self, text: &str);
    /// Records one spoken answer and returns its transcript.
    fn listen(&mut self) -> Option<String>;
}

static VOICE: Mutex<Option<Box<dyn VoiceIo>>> = Mutex::new(None);

pub fn set_voice(v: Option<Box<dyn VoiceIo>>) {
    *VOICE.lock().unwrap_or_else(|e| e.into_inner()) = v;
}

pub fn voice_on() -> bool {
    VOICE.lock().map(|v| v.is_some()).unwrap_or(false)
}

fn speak(text: &str) {
    let plain = strip_ansi(text);
    if plain.trim().is_empty() {
        return;
    }
    if let Ok(mut v) = VOICE.lock()
        && let Some(v) = v.as_mut()
    {
        v.speak(&plain);
    }
}

/// Speaks text that is already on screen (e.g. an AI answer streamed word by word).
pub fn speak_only(text: &str) {
    speak(text);
}

fn listen() -> Option<String> {
    marker("listen", "");
    VOICE.lock().ok()?.as_mut()?.listen()
}

// ---------------------------------------------------------------- markers

fn markers_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("PCSA_TEST_MARKERS").is_some_and(|v| v == "1"))
}

/// Invisible marker for the persona tester (no-op for real users).
pub fn marker(kind: &str, id: &str) {
    if markers_enabled() {
        print!("\x1b]7710;pcsa;{kind};{}\x07", id.replace([';', '\x07', '\x1b'], " "));
        let _ = io::stdout().flush();
    }
}

// ---------------------------------------------------------------- colors & text

fn color_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("NO_COLOR").is_none() && io::stdout().is_terminal())
}

fn paint(code: &str, s: &str) -> String {
    // Translated here: once colored, a sentence is no longer found by `t`.
    let s = t(s);
    if color_enabled() { format!("\x1b[{code}m{s}\x1b[0m") } else { s }
}

pub fn bold(s: &str) -> String {
    paint("1", s)
}
pub fn dim(s: &str) -> String {
    paint("2", s)
}
pub fn cyan(s: &str) -> String {
    paint("36", s)
}
pub fn green(s: &str) -> String {
    paint("32", s)
}
pub fn yellow(s: &str) -> String {
    paint("33", s)
}

/// Removes control characters (including ANSI escape introducers) from text that
/// does not come from us: Wi-Fi names, disk models, LLM output. This prevents a
/// malicious SSID or model reply from rewriting the terminal.
pub fn sanitize(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect()
}

pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn visible_len(s: &str) -> usize {
    strip_ansi(s).chars().count()
}

/// Terminal width for wrapping (COLUMNS if set, else 80), kept readable.
fn width() -> usize {
    std::env::var("COLUMNS").ok().and_then(|c| c.parse().ok()).unwrap_or(80).clamp(40, 100)
}

/// Word-wraps text to `width`, keeping existing line breaks.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            if !line.is_empty() && visible_len(&line) + 1 + visible_len(word) > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        lines.push(line);
    }
    lines
}

fn print_block(first_prefix: &str, rest_prefix: &str, msg: &str) {
    let prefix = visible_len(first_prefix).max(visible_len(rest_prefix));
    let w = width().saturating_sub(prefix + 1);
    for (i, line) in wrap(msg, w).iter().enumerate() {
        println!("{}{line}", if i == 0 { first_prefix } else { rest_prefix });
    }
}

/// A message from the assistant, in its own voice (also spoken in voice mode).
// All of these translate what they show (see `i18n`).
pub fn say(msg: &str) {
    let msg = t(msg);
    print_block(&format!("{} ", cyan("◆")), "  ", &msg);
    speak(&msg);
}

pub fn heading(title: &str) {
    println!("\n{}", bold(&cyan(&format!("── {} ", t(title)))));
}

pub fn info(msg: &str) {
    print_block("  ", "  ", &t(msg));
}

/// A bullet point with a hanging indent.
pub fn bullet(msg: &str) {
    print_block("  • ", "    ", &t(msg));
}

pub fn success(msg: &str) {
    print_block(&format!("  {} ", green("✔")), "    ", &t(msg));
}

pub fn warn(msg: &str) {
    let msg = t(msg);
    print_block(&format!("  {} ", yellow("!")), "    ", &msg);
    speak(&msg);
}

/// Technical details: shown for transparency, phrased for a helper, not spoken.
pub fn details(msg: &str) {
    marker("details", "");
    print_block(&format!("  {}", dim(&t("Technical details: "))), "    ", &dim(msg));
    marker("details-end", "");
}

// ---------------------------------------------------------------- input

/// Reads one line. On end of input (Ctrl-D) we leave politely: nothing is ever
/// done "by default" when the user is no longer there.
fn read_line() -> String {
    let _ = io::stdout().flush();
    let mut buf = String::new();
    match io::stdin().lock().read_line(&mut buf) {
        Ok(0) | Err(_) => {
            println!();
            say("No problem, we can stop here. Take care, and come back any time!");
            marker("end", "eof");
            std::process::exit(0);
        }
        Ok(_) => buf.trim().to_string(),
    }
}

/// Shows the answer cursor and returns what the user typed or said.
fn read_answer(kind: &str, id: &str) -> String {
    if voice_on() {
        print!("  {} {} ", dim(&t("(press Enter and speak, or type your answer)")), bold(">"));
        marker(kind, id);
        let typed = read_line();
        if !typed.is_empty() {
            return typed;
        }
        println!("  {}", cyan(&t("🎤 I'm listening...")));
        match listen() {
            Some(heard) if !heard.trim().is_empty() => {
                let heard = sanitize(heard.trim());
                print_block(&format!("  {} ", dim(&t("You said:"))), "    ", &format!("“{heard}”"));
                marker("heard", &heard);
                heard
            }
            _ => {
                info("I didn't hear anything. You can also type your answer.");
                String::new()
            }
        }
    } else {
        print!("  {} ", bold(">"));
        marker(kind, id);
        read_line()
    }
}

fn ask_header(question: &str) {
    say(question);
}

const MAX_UNCLEAR: usize = 3;

fn reask(id: &str, n: usize, msg: &str) {
    marker("reask", id);
    if n < MAX_UNCLEAR {
        info(msg);
    }
}

/// Yes/no question. `help` explains it when the user asks "what does that mean?".
pub fn ask_yes_no(id: &str, question: &str, default_yes: bool, help: &str) -> bool {
    let (question, help) = (t(question), t(help));
    let hint = match (beginner(), default_yes) {
        (true, _) => t("(yes or no)"),
        (false, true) => t("[Y/n]"),
        (false, false) => t("[y/N]"),
    };
    let recommended = t(if default_yes { "yes" } else { "no" });
    let is_consent = id.starts_with("confirm");
    ask_header(&format!("{question} {}", dim(&hint)));
    for n in 1.. {
        let answer = read_answer("yesno", id);
        // The go-ahead before changing the computer needs a clear yes.
        let reply = if is_consent { answers::consent(&answer) } else { answers::yes_no(&answer) };
        match reply {
            Reply::Yes => return true,
            Reply::No => return false,
            Reply::Default if !beginner() => return default_yes,
            Reply::Help if !help.is_empty() => {
                say(&help);
                ask_header(&tf("So, {question}", &[("question", &lower_first(&question))]));
            }
            // Uncertainty about changing the computer means: don't, unless they say yes.
            Reply::DontKnow | Reply::Default if is_consent => {
                say(
                    "That's alright. I'll only do it if you tell me \"yes\". Otherwise just say \"no\" and I'll skip it.",
                );
            }
            _ if is_consent && n >= MAX_UNCLEAR => {
                say("Let's leave this for now. We can do it another time.");
                return false;
            }
            Reply::DontKnow => {
                say(&tf("That's alright. I recommend {choice}, so let's go with that.", &[("choice", &recommended)]));
                return default_yes;
            }
            _ if n >= MAX_UNCLEAR => {
                say(&tf(
                    "Let's keep it simple: I'll go with my recommendation, which is {choice}.",
                    &[("choice", &recommended)],
                ));
                return default_yes;
            }
            _ => reask(id, n, "Just say yes or no. If you're unsure, say \"I don't know\" and I'll choose for you."),
        }
    }
    unreachable!()
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn print_options(options: &[&str]) {
    for (i, o) in options.iter().enumerate() {
        let n = format!("{})", i + 1);
        let indent = " ".repeat(5 + n.len());
        print_block(&format!("    {} ", bold(&n)), &indent, o);
    }
    if voice_on() {
        let spoken: Vec<String> = options
            .iter()
            .enumerate()
            .map(|(i, o)| format!("{}: {}", i + 1, strip_ansi(o).replace(['▂', '▄', '▆', '█', '_'], "")))
            .collect();
        speak(&spoken.join(". "));
    }
}

/// Single choice. `recommended` is used for "I don't know" (and after repeated unclear answers).
pub fn choose(id: &str, question: &str, options: &[&str], recommended: Option<usize>, help: &str) -> usize {
    let (question, help) = (t(question), t(help));
    let translated: Vec<String> = options.iter().map(|o| t(o)).collect();
    let options: Vec<&str> = translated.iter().map(String::as_str).collect();
    let options = options.as_slice();
    ask_header(&question);
    print_options(options);
    let plain: Vec<String> = options.iter().map(|o| strip_ansi(o)).collect();
    let plain: Vec<&str> = plain.iter().map(String::as_str).collect();
    for n in 1.. {
        let answer = read_answer("choice", id);
        match answers::choice(&answer, &plain) {
            Choice::Picked(i) => return i,
            Choice::Help if !help.is_empty() => {
                say(&help);
                print_options(options);
            }
            Choice::DontKnow if recommended.is_some() => {
                let r = recommended.unwrap_or(0);
                let (num, label) = ((r + 1).to_string(), plain[r].trim().to_string());
                say(&tf("No problem. I suggest number {number}: {choice}.", &[("number", &num), ("choice", &label)]));
                return r;
            }
            _ if n >= MAX_UNCLEAR && recommended.is_some() => {
                let r = recommended.unwrap_or(0);
                let (num, label) = ((r + 1).to_string(), plain[r].trim().to_string());
                say(&tf(
                    "Let's go with my suggestion, number {number}: {choice}.",
                    &[("number", &num), ("choice", &label)],
                ));
                return r;
            }
            _ => reask(
                id,
                n,
                &tf(
                    if recommended.is_some() {
                        "Type the number in front of your choice (from 1 to {max}), then press Enter. If you're unsure, say \"I don't know\"."
                    } else {
                        "Type the number in front of your choice (from 1 to {max}), then press Enter."
                    },
                    &[("max", &options.len().to_string())],
                ),
            ),
        }
    }
    unreachable!()
}

/// Multiple choice; prints the options. `recommended` is used for "I don't know".
pub fn ask_selection(id: &str, question: &str, options: &[&str], recommended: &[usize]) -> Vec<usize> {
    let translated: Vec<String> = options.iter().map(|o| t(o)).collect();
    let options: Vec<&str> = translated.iter().map(String::as_str).collect();
    let options = options.as_slice();
    ask_header(question);
    print_options(options);
    info(&dim(&t(if beginner() {
        "(type the numbers you want, like 1 3, or say \"I don't know\" and I'll pick)"
    } else {
        "(numbers separated by spaces, 'all', or press Enter for none)"
    })));
    let plain: Vec<String> = options.iter().map(|o| strip_ansi(o)).collect();
    let plain: Vec<&str> = plain.iter().map(String::as_str).collect();
    for n in 1.. {
        let answer = read_answer("select", id);
        match answers::selection(&answer, &plain) {
            Selection::Picked(v) => return v,
            Selection::All => return (0..options.len()).collect(),
            Selection::Nothing => return Vec::new(),
            Selection::DontKnow => {
                say("No problem, I'll pick what suits you best.");
                return recommended.to_vec();
            }
            _ if n >= MAX_UNCLEAR => {
                say("Let's go with my suggestions.");
                return recommended.to_vec();
            }
            _ => reask(
                id,
                n,
                &tf("Type the numbers you want, from 1 to {max}, like: 1 3", &[("max", &options.len().to_string())]),
            ),
        }
    }
    unreachable!()
}

/// Asks for a secret (a Wi-Fi password) without showing it. Returns None if
/// the person cancels (Ctrl-C, or an empty answer). The terminal is always
/// restored, because Ctrl-C is read as a character instead of a signal.
pub fn ask_secret(id: &str, prompt: &str) -> Option<String> {
    say(prompt);
    print!("  {} ", bold("🔒"));
    let _ = io::stdout().flush();
    marker("secret", id);
    let fd = libc::STDIN_FILENO;
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: tcgetattr only writes into `saved`; fd 0 is our stdin.
    let tty = unsafe { libc::isatty(fd) == 1 && libc::tcgetattr(fd, &mut saved) == 0 };
    if tty {
        let mut quiet = saved;
        quiet.c_lflag &= !(libc::ECHO | libc::ISIG);
        quiet.c_lflag |= libc::ICANON;
        // SAFETY: applies a copy of the current settings with echo/signals off.
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &quiet) };
    }
    let mut buf = String::new();
    let read = io::stdin().lock().read_line(&mut buf);
    if tty {
        // SAFETY: restores exactly what we saved above.
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &saved) };
    }
    println!();
    match read {
        Ok(0) | Err(_) => None,
        Ok(_) if buf.contains('\x03') => None,
        Ok(_) => {
            let secret = buf.trim_end_matches(['\r', '\n']).to_string();
            (!secret.is_empty()).then_some(secret)
        }
    }
}

pub fn ask_text(id: &str, question: &str) -> String {
    ask_header(question);
    read_answer("text", id)
}

/// Shown just before another program (sudo, NetworkManager) asks for a password.
pub fn explain_password(what: &str) {
    if beginner() {
        say(&t(what));
        info(
            "For your safety, nothing appears on the screen while you type a password. That's normal: type it, then press Enter.",
        );
    } else {
        info(&dim(&t(what)));
    }
}

pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", UNITS[u]) }
}

/// "16 GB" style sizes for beginners (decimal, rounded).
/// "Videos, Music and Downloads" (in the person's language).
pub fn and_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} {} {last}", rest.join(", "), t("and")),
    }
}

/// A size people understand ("1.6 GB"), with a non-breaking space so the
/// number and its unit never end up on different lines.
pub fn friendly_size(bytes: u64) -> String {
    let fr = crate::i18n::current() == crate::i18n::Lang::Fr;
    let (tb, gb, mb) = if fr { ("To", "Go", "Mo") } else { ("TB", "GB", "MB") };
    let g = bytes as f64 / 1e9;
    if g >= 1000.0 {
        format!("{:.0}\u{a0}{tb}", g / 1000.0)
    } else if g >= 10.0 {
        format!("{g:.0}\u{a0}{gb}")
    } else if g >= 1.0 {
        // One decimal under 10 GB ("1.6 GB", not "2 GB"), but "2 GB", not "2.0 GB".
        let v = format!("{g:.1}");
        let v = v.strip_suffix(".0").unwrap_or(&v);
        format!("{}\u{a0}{gb}", if fr { v.replace('.', ",") } else { v.to_string() })
    } else {
        format!("{:.0}\u{a0}{mb}", bytes as f64 / 1e6)
    }
}

/// A one-line progress indicator for long steps. Returns when `done()` is true.
pub fn spinner(label: &str, mut done: impl FnMut() -> bool) {
    let label = t(label);
    let frames = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
    let start = std::time::Instant::now();
    let tty = io::stdout().is_terminal();
    if !tty {
        println!("  {label}...");
    }
    let mut i = 0;
    while !done() {
        if tty {
            let secs = start.elapsed().as_secs();
            let elapsed = if secs >= 60 { format!("{}m {:02}s", secs / 60, secs % 60) } else { format!("{secs}s") };
            print!("\r  {} {label}... {}   ", cyan(&frames[i % frames.len()].to_string()), dim(&elapsed));
            let _ = io::stdout().flush();
        }
        i += 1;
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    if tty {
        print!("\r{}\r", " ".repeat(width()));
        let _ = io::stdout().flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_escapes() {
        assert_eq!(sanitize("evil\x1b[2Jnet\x07"), "evil[2Jnet");
        assert_eq!(sanitize("a\nb"), "a\nb");
        assert_eq!(strip_ansi("\x1b[1mhi\x1b[0m"), "hi");
    }

    #[test]
    fn wrapping() {
        let w = wrap("one two three four five", 9);
        assert_eq!(w, vec!["one two", "three", "four five"]);
        assert_eq!(wrap("a\nb", 10), vec!["a", "b"]);
        // Color codes don't count toward the width.
        assert_eq!(wrap(&format!("{} b", "\x1b[1maaaa\x1b[0m"), 6).len(), 1);
    }

    #[test]
    fn bytes() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(8 * 1024 * 1024 * 1024), "8.0 GiB");
        assert_eq!(friendly_size(16_000_000_000), "16\u{a0}GB");
        assert_eq!(friendly_size(1_572_864_000), "1.6\u{a0}GB");
        assert_eq!(friendly_size(2_010_000_000), "2\u{a0}GB");
        assert_eq!(friendly_size(28_491_000_000_000), "28\u{a0}TB");
    }
}
