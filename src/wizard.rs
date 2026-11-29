//! The guided conversation. Each step asks before doing anything, can be
//! skipped, and adapts to how comfortable the person is with computers.

use crate::actions::{self, Action, Outcome};
use crate::advice::{self, Priority, SnapshotAnswers};
use crate::ai::embedded::EmbeddedLlm;
use crate::ai::models::{self, ModelPaths, ModelSpec};
use crate::ai::server::{LocalLlm, Probe};
use crate::ai::{self, Engine, Message};
use crate::catalog::{self, CATALOG, Weight};
use crate::config::Config;
use crate::disks::{self, Preferences};
use crate::platform::Kind;
use crate::system::{PackageManager, SystemProfile, find_binary, run_capture};
use crate::ui::{self, Level};
use crate::voice;
use crate::wifi::{self, Connectivity};
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::thread::JoinHandle;

/// State of the assistant's AI.
enum Ai {
    Off,
    /// The built-in model is loading in the background while we talk.
    Loading(JoinHandle<Result<EmbeddedLlm, String>>),
    Ready(Engine),
    /// The built-in model isn't on disk yet; we can fetch it once online.
    NotDownloaded(&'static ModelSpec),
}

impl Ai {
    fn available(&self) -> bool {
        matches!(self, Ai::Loading(_) | Ai::Ready(_))
    }

    fn engine(&mut self) -> Option<&mut Engine> {
        if matches!(self, Ai::Loading(_)) {
            let Ai::Loading(handle) = std::mem::replace(self, Ai::Off) else { unreachable!() };
            if !handle.is_finished() {
                ui::info(&ui::dim("(One moment, I'm still getting ready...)"));
            }
            match handle.join() {
                Ok(Ok(e)) => *self = Ai::Ready(Engine::Embedded(Box::new(e))),
                Ok(Err(e)) => ui::warn(&crate::i18n::tf(
                    "My built-in AI couldn't start ({v1}). I'll continue with my built-in guidance.",
                    &[("v1", (ui::sanitize(&e)).to_string().as_str())],
                )),
                Err(_) => ui::warn("My built-in AI stopped unexpectedly. I'll continue with my built-in guidance."),
            }
        }
        match self {
            Ai::Ready(e) => Some(e),
            _ => None,
        }
    }
}

/// Loads the model and pre-computes the system prompt in a background thread,
/// while the conversation goes on.
fn load_in_background(paths: ModelPaths, system: Message) -> Ai {
    Ai::Loading(std::thread::spawn(move || {
        let mut llm = EmbeddedLlm::load(&paths)?;
        llm.warm_up(&system)?;
        Ok(llm)
    }))
}

/// Voice conversation state.
#[derive(PartialEq, Eq)]
enum VoiceState {
    Off,
    /// The person wants to talk; we're waiting to be online to fetch what's missing.
    Wanted,
    On,
}

struct Ctx {
    cfg: Config,
    profile: SystemProfile,
    ai: Ai,
    voice: VoiceState,
    history: Vec<Message>,
    done: Vec<String>,
    wants_snapshots: bool,
    index_refreshed: bool,
}

/// Technical words a small model keeps using with beginners, and the words
/// the assistant itself uses for them.
const PLAIN_WORDS: &[(&str, &str)] = &[
    ("kernel", "system core"),
    ("kernels", "system cores"),
    ("snapshot", "save point"),
    ("snapshots", "save points"),
    ("snapper", "the save-point tool"),
    ("timeshift", "the save-point tool"),
    ("repository", "app source"),
    ("repositories", "app sources"),
    ("package", "program"),
    ("packages", "programs"),
    ("partition", "part of the disk"),
    ("partitions", "parts of the disk"),
    ("swap", "overflow memory"),
    ("zram", "memory compression"),
    ("earlyoom", "the freeze guard"),
    ("sudo", "the administrator password"),
    ("terminal", "command window"),
    ("filesystem", "disk format"),
    ("distribution", "system"),
    ("distro", "system"),
    ("ram", "memory"),
    ("cpu", "processor"),
    ("lts", "long-term"),
    ("rsync", "file-copy"),
];

/// Rewrites [`PLAIN_WORDS`] in a stream of characters, word by word.
/// Commands are left alone: anything in `backticks`, anything that looks like
/// a command or path (`mkfs.ext4`, `/dev/sda`, `--force`), and "sudo" when a
/// command follows it ("sudo apt install").
#[derive(Default)]
struct PlainWords {
    token: String,
    in_code: bool,
    /// A "sudo" waiting to see what follows it, and the spaces after it.
    pending: Option<(String, String)>,
    /// The rest of this line is a command ("sudo apt install timeshift").
    line_code: bool,
}

/// Programs an AI answer may show after "sudo".
const COMMANDS: &[&str] = &[
    "apt",
    "apt-get",
    "dnf",
    "pacman",
    "zypper",
    "flatpak",
    "snap",
    "systemctl",
    "nano",
    "vi",
    "vim",
    "rm",
    "cp",
    "mv",
    "mkdir",
    "chmod",
    "chown",
    "mount",
    "umount",
    "fdisk",
    "parted",
    "gparted",
    "timeshift",
    "snapper",
    "nixos-rebuild",
    "reboot",
    "ufw",
    "firewall-cmd",
    "nmcli",
    "swapon",
    "swapoff",
    "grub-mkconfig",
    "update-grub",
    "dd",
    "su",
    "-i",
    "-s",
];

fn looks_like_code(core: &str) -> bool {
    core.starts_with('-') || core.contains(['.', '/', '_', '=', '$', '~', '|', '>', '<'])
}

/// The word without the punctuation around it: ("(", "kernel", ").").
fn split_punct(token: &str) -> (&str, &str, &str) {
    let is_p = |c: char| !c.is_alphanumeric() && !matches!(c, '-' | '/' | '.' | '_' | '~' | '$');
    let start = token.find(|c: char| !is_p(c)).unwrap_or(token.len());
    let rest = &token[start..];
    // A sentence's final dot is punctuation, not part of a command.
    let core = rest.trim_end_matches(|c: char| is_p(c) || c == '.');
    (&token[..start], core, &rest[core.len()..])
}

fn plain_word(word: &str) -> String {
    let lower = word.to_lowercase();
    match PLAIN_WORDS.iter().find(|(w, _)| *w == lower) {
        // "Kernel" → "System core", but "RAM" (an acronym) → "memory".
        Some((_, plain))
            if word.chars().next().is_some_and(char::is_uppercase)
                && !(word.len() > 1 && word.chars().all(|c| !c.is_lowercase())) =>
        {
            let mut c = plain.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
        Some((_, plain)) => plain.to_string(),
        None => word.to_string(),
    }
}

/// Rewrites every word of a token ("long-term-support", "snapshots;").
fn plain_token(token: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for ch in token.chars() {
        if ch.is_alphanumeric() || ch == '-' && !word.is_empty() {
            word.push(ch);
        } else {
            out.push_str(&plain_word(&word));
            word.clear();
            out.push(ch);
        }
    }
    out.push_str(&plain_word(&word));
    out
}

impl PlainWords {
    fn feed(&mut self, ch: char, out: &mut dyn FnMut(&str)) {
        if ch == '`' {
            self.flush_token(out);
            self.resolve(true, out);
            self.in_code = !self.in_code;
            out("`");
        } else if ch.is_whitespace() {
            self.flush_token(out);
            if ch == '\n' {
                self.resolve(false, out);
                self.line_code = false;
            }
            match &mut self.pending {
                Some((_, gap)) => gap.push(ch),
                None => out(&ch.to_string()),
            }
        } else {
            self.token.push(ch);
        }
    }

    /// Decides what a waiting "sudo" becomes, now that we know what follows.
    fn resolve(&mut self, command_follows: bool, out: &mut dyn FnMut(&str)) {
        if let Some((sudo, gap)) = self.pending.take() {
            self.line_code = command_follows;
            out(&if command_follows { sudo } else { plain_token(&sudo) });
            out(&gap);
        }
    }

    fn flush_token(&mut self, out: &mut dyn FnMut(&str)) {
        if self.token.is_empty() {
            return;
        }
        let token = std::mem::take(&mut self.token);
        if self.in_code || self.line_code {
            out(&token);
            return;
        }
        let (_, core, after) = split_punct(&token);
        let code = looks_like_code(core);
        if self.pending.is_some() {
            self.resolve(code || COMMANDS.contains(&core.to_lowercase().as_str()), out);
            if self.line_code {
                out(&token);
                return;
            }
        }
        if code {
            out(&token);
        } else if core.eq_ignore_ascii_case("sudo") && after.is_empty() {
            self.pending = Some((token, String::new()));
        } else {
            out(&plain_token(&token));
        }
    }

    fn flush(&mut self, out: &mut dyn FnMut(&str)) {
        self.flush_token(out);
        self.resolve(false, out);
    }
}

/// Word-wraps streamed text to 78 columns (2 of indent), word by word: a
/// word that doesn't fit goes to the next line, so nothing passes column 80.
struct Wrap {
    col: usize,
    word: String,
    space: bool,
}

impl Wrap {
    const WIDTH: usize = 78;
    const INDENT: usize = 2;

    fn new() -> Self {
        Wrap { col: Self::INDENT, word: String::new(), space: false }
    }

    fn push(&mut self, ch: char, out: &mut String) {
        match ch {
            '\n' => {
                self.flush_word(out);
                out.push_str("\n  ");
                self.col = Self::INDENT;
                self.space = false;
            }
            ' ' => {
                self.flush_word(out);
                self.space = self.col > Self::INDENT;
            }
            _ => self.word.push(ch),
        }
    }

    fn flush_word(&mut self, out: &mut String) {
        let n = self.word.chars().count();
        if n == 0 {
            return;
        }
        let gap = usize::from(self.space);
        if self.col + gap + n > Self::WIDTH && self.col > Self::INDENT {
            out.push_str("\n  ");
            self.col = Self::INDENT;
        } else if gap == 1 {
            out.push(' ');
            self.col += 1;
        }
        out.push_str(&self.word);
        self.col += n;
        self.word.clear();
        self.space = false;
    }

    fn finish(&mut self, out: &mut String) {
        self.flush_word(out);
    }
}

const MAX_QUESTIONS_PER_TOPIC: usize = 3;

/// Is this a real question, or a way of saying "no question" ("no thanks",
/// "I don't know", "nothing", or nothing at all)?
fn is_a_question(answer: &str) -> bool {
    use crate::answers::{Reply, yes_no};
    !answer.trim().is_empty() && !matches!(yes_no(answer), Reply::No | Reply::DontKnow | Reply::Default)
}

/// Always added after AI answers on risky topics: a small model must never be
/// the only voice on something that can destroy data.
fn safety_note(topic: &str, reply: &str) -> Option<&'static str> {
    let r = reply.to_lowercase();
    if topic == "partitioning" {
        return Some(
            "Please remember: changing partitions erases the data on them. Back up your files first, \
             and change the disk your system runs from only with a USB installer.",
        );
    }
    ["format", "mkfs", "dd if", "fdisk", "wipe", "rm -rf", "delete", "erase"]
        .iter()
        .any(|w| r.contains(w))
        .then_some("Before running anything that formats, erases or deletes, make sure you have a backup.")
}

impl Ctx {
    fn beginner(&self) -> bool {
        ui::beginner()
    }

    fn record(&mut self, action: &Action, out: &Outcome) {
        if *out == Outcome::Done || *out == Outcome::DryRun {
            let suffix = if *out == Outcome::DryRun { crate::i18n::t(" (dry run)") } else { String::new() };
            self.done.push(format!("{}{suffix}", action.describe_for_user()));
        }
    }

    fn run(&mut self, action: &Action) -> bool {
        let out = self.run_outcome(action);
        out.ok() || out == Outcome::DryRun
    }

    fn run_outcome(&mut self, action: &Action) -> Outcome {
        let out = actions::execute(action, self.cfg.dry_run);
        self.record(action, &out);
        out
    }

    /// Runs related actions: one agreement for beginners, step by step otherwise.
    fn run_group(&mut self, intro: &str, list: &[Action]) {
        if list.is_empty() {
            return;
        }
        if self.beginner() || ui::level() == Level::Basics {
            let outs = actions::execute_batch(intro, list, self.cfg.dry_run);
            for (a, o) in list.iter().zip(&outs) {
                self.record(a, o);
            }
        } else {
            for a in list {
                if !self.run(a) {
                    break;
                }
            }
        }
    }

    /// Asks the AI and streams the answer. Returns None if unavailable.
    fn ask_llm(&mut self, question: &str, topic: &str) -> Option<String> {
        let engine = self.ai.engine()?;
        self.history.push(Message::user(question));
        ui::marker("ai-start", topic);
        print!("{} ", ui::cyan("◆"));
        let _ = std::io::stdout().flush();
        let plain = ui::beginner();
        let mut words = PlainWords::default();
        let mut wrap = Wrap::new();
        let mut shown = String::new();
        let emit = |text: &str, wrap: &mut Wrap, shown: &mut String| {
            shown.push_str(text);
            let mut out = String::new();
            for ch in text.chars() {
                wrap.push(ch, &mut out);
            }
            print!("{out}");
        };
        let result = engine.chat(&self.history, |tok| {
            for ch in tok.chars() {
                if plain {
                    words.feed(ch, &mut |t| emit(t, &mut wrap, &mut shown));
                } else {
                    emit(&ch.to_string(), &mut wrap, &mut shown);
                }
            }
            let _ = std::io::stdout().flush();
        });
        words.flush(&mut |t| emit(t, &mut wrap, &mut shown));
        let mut out = String::new();
        wrap.finish(&mut out);
        print!("{out}");
        println!();
        ui::marker("ai-end", topic);
        match result {
            Ok(reply) => {
                if ui::voice_on() {
                    // Printed already; speak what was shown, without printing twice.
                    ui::speak_only(&shown);
                }
                if let Some(note) = safety_note(topic, &reply) {
                    ui::warn(note);
                }
                self.history.push(Message::assistant(reply.clone()));
                Some(reply)
            }
            Err(e) => {
                self.history.pop();
                ui::warn(&crate::i18n::tf(
                    "Sorry, my AI ran into a problem ({v1}).",
                    &[("v1", (ui::sanitize(&e)).to_string().as_str())],
                ));
                None
            }
        }
    }

    /// Lets the user ask follow-up questions. `context` is what was just shown
    /// on screen; it is given to the AI with the first question so its answers
    /// stay grounded in the actual advice.
    fn offer_questions(&mut self, topic: &str, context: &str) {
        if !self.ai.available() {
            return;
        }
        let mut first = true;
        // A few follow-ups per topic: a misheard or confused answer must never
        // turn into an endless question-and-answer loop.
        for _ in 0..MAX_QUESTIONS_PER_TOPIC {
            let q = ui::ask_text(
                &format!("question-{topic}"),
                &format!(
                    "{} {}",
                    if first {
                        crate::i18n::tf(
                            "Do you have a question about {topic}?",
                            &[("topic", crate::i18n::t(topic).as_str())],
                        )
                    } else {
                        "Anything else you'd like to know?".to_string()
                    },
                    ui::dim("(ask in your own words, or just press Enter to continue)")
                ),
            );
            if !is_a_question(&q) {
                return;
            }
            let prompt = if first && !context.is_empty() {
                format!("[Topic: {topic}. What I was just shown:\n{context}]\n\n{q}")
            } else {
                format!("[Topic: {topic}] {q}")
            };
            first = false;
            if self.ask_llm(&prompt, topic).is_none() {
                return;
            }
        }
    }

    /// One-shot classification that doesn't pollute the conversation history.
    fn classify_interests(&mut self, text: &str) -> Vec<&'static str> {
        let system = self.history[0].clone();
        let Some(engine) = self.ai.engine() else { return Vec::new() };
        let ids: Vec<&'static str> = CATALOG.iter().map(|c| c.id).collect();
        let menu = CATALOG.iter().map(|c| format!("{} = {}", c.id, c.title)).collect::<Vec<_>>().join("\n");
        // Same system prompt as the conversation, so its cached computation is reused.
        let msgs = [
            system,
            Message::user(format!(
                "Task: map what the user says to software categories. Reply ONLY with a JSON array \
                 of category ids, e.g. [\"web\",\"media\"].\nCategories:\n{menu}\n\nUser says: \"{text}\""
            )),
        ];
        engine.chat(&msgs, |_| {}).map(|r| ai::parse_id_list(&r, &ids)).unwrap_or_default()
    }

    /// Once online: fetch the built-in AI and the voice, if wanted and missing.
    fn offer_downloads(&mut self) {
        if self.cfg.dry_run || wifi::connectivity() != Connectivity::Full {
            return;
        }
        if self.voice == VoiceState::Wanted {
            enable_voice(self);
        }
        let Ai::NotDownloaded(spec) = self.ai else { return };
        let size = models::download_size(spec);
        ui::say(&if self.beginner() {
            crate::i18n::tf(
                "Now that you're online, I can get a little extra brain ({v1}), so you can ask me \
                 anything in your own words. It stays on this computer and works without the internet.",
                &[("v1", (ui::friendly_size(size)).to_string().as_str())],
            )
        } else {
            crate::i18n::tf(
                "Now that you're online, I can download my built-in AI ({v1}, one time only).\n\
                 It then runs entirely on this computer, offline, and lets you ask me anything in your own words.",
                &[("v1", (ui::human_bytes(size)).to_string().as_str())],
            )
        });
        if !ui::ask_yes_no(
            "download-ai",
            "Shall I download it now?",
            true,
            "It's a one-time download. Afterwards, you can ask me questions in your own words, and it never needs the internet again.",
        ) {
            ui::info("No problem. You can do it later with: pc-setup-assistant --download-model");
            return;
        }
        match download_with_progress(spec) {
            Ok(paths) => {
                ui::success("Downloaded and checked.");
                self.done.push(if self.beginner() {
                    "Gave me a little extra brain, so you can ask me questions".to_string()
                } else {
                    crate::i18n::tf("Installed the built-in AI ({v1})", &[("v1", (spec.label).to_string().as_str())])
                });
                self.ai = load_in_background(paths, self.history[0].clone());
            }
            Err(e) => ui::warn(&crate::i18n::tf(
                "The download didn't succeed: {v1}. We'll continue without it.",
                &[("v1", (ui::sanitize(&e)).to_string().as_str())],
            )),
        }
    }
}

/// Downloads the model with a progress line. Also used by `--download-model`.
pub fn download_with_progress(spec: &'static ModelSpec) -> Result<ModelPaths, String> {
    let mut progress = progress_printer();
    let result = models::download(spec, &mut |what, done, total| progress(what, done, total));
    finish_progress(result.is_ok());
    result
}

fn progress_printer() -> impl FnMut(&str, u64, u64) {
    let tty = std::io::stdout().is_terminal();
    let mut last_pct = u64::MAX;
    move |what, done, total| {
        let pct = done * 100 / total.max(1);
        if pct != last_pct {
            last_pct = pct;
            // Beginners don't need model names or MiB.
            let (what, size) = if ui::beginner() {
                (String::new(), format!("{} of {}", ui::friendly_size(done), ui::friendly_size(total)))
            } else {
                (format!(" {what}"), format!("{} of {}", ui::human_bytes(done), ui::human_bytes(total)))
            };
            if tty {
                print!("\r  Downloading{what}: {pct:>3}% ({size})   ");
                let _ = std::io::stdout().flush();
            } else if pct % 25 == 0 {
                println!("  Downloading{what}: {pct}%");
            }
        }
    }
}

fn finish_progress(ok: bool) {
    if std::io::stdout().is_terminal() {
        println!();
    }
    if ok {
        ui::info(&ui::dim("Integrity verified (SHA-256 matches the pinned value)."));
    }
}

fn ask_level() -> Level {
    let i = ui::choose(
        "level",
        "First, so I can explain things the right way: how comfortable are you with computers?",
        &[
            "I'm new to computers (or I've hardly ever used one)",
            "I know the basics",
            "I'm comfortable with technical things",
        ],
        Some(0),
        "There's no wrong answer! It just helps me choose simple words, or go faster. Pick the number that sounds most like you.",
    );
    [Level::Beginner, Level::Basics, Level::Expert][i]
}

pub fn run(cfg: Config) -> ExitCode {
    println!();
    ui::say(&ui::bold("Hello, and welcome! I'm your PC Setup Assistant."));
    ui::info("I'll help you get this computer comfortable, fast and safe, one step at a time.");
    ui::info("I'll always explain what I'm about to do and ask before changing anything.");
    if cfg.dry_run {
        ui::info(&ui::yellow("Practice mode: I'll show you every step, but won't change anything."));
    }
    println!();
    let level = ask_level();
    ui::set_level(level);
    if level == Level::Beginner {
        ui::say(
            "Wonderful, we'll go gently. I'll ask a few simple questions. You can answer in your own \
             words, like \"yes please\" or \"no thank you\". If something isn't clear, just ask \
             \"what does that mean?\".",
        );
    }

    ui::heading(if level == Level::Beginner { "Your computer" } else { "Getting to know your computer" });
    let profile = SystemProfile::detect();
    if level == Level::Beginner {
        ui::info(&profile.friendly_summary());
    } else {
        for line in profile.summary().lines() {
            ui::info(line);
        }
    }
    if profile.is_low_end() {
        ui::say(if level == Level::Beginner {
            "It's a modest computer, so I'll choose programs that keep it quick."
        } else {
            "This is a modest machine, so I'll favor lightweight choices that keep it snappy."
        });
    }

    match profile.platform.kind {
        Kind::NixOS => ui::say(if level == Level::Beginner {
            "Your computer uses NixOS, which can always go back to an earlier version. That makes it very safe to change."
        } else {
            "NixOS detected: I'll declare changes in /etc/nixos/pc-setup-assistant.nix and apply them with nixos-rebuild."
        }),
        Kind::Atomic => ui::say(if level == Level::Beginner {
            "Your computer's system is locked against accidents. I'll add programs from the Flathub app store."
        } else {
            "Atomic system detected (read-only image): apps will come from Flathub, per user."
        }),
        Kind::QubesQube { template } => crate::qubes::qube_notice(template),
        _ => {}
    }
    if let Some(name) = profile.platform.gaming {
        ui::say(&crate::i18n::tf(
            "You're on {name}, a system made for gaming. I'll include games and gaming tools in my suggestions.",
            &[("name", (name).to_string().as_str())],
        ));
    }

    let system = Message::system(ai::system_prompt(&profile.summary(), level == Level::Beginner));
    let ai = start_ai(&cfg, &profile, &system);
    let history = vec![system];
    let mut ctx = Ctx {
        cfg,
        profile,
        ai,
        voice: VoiceState::Off,
        history,
        done: Vec::new(),
        wants_snapshots: false,
        index_refreshed: false,
    };
    offer_voice(&mut ctx);

    if ctx.profile.platform.kind == Kind::QubesDom0 {
        ui::heading("Qubes OS");
        crate::qubes::dom0_step(ctx.cfg.dry_run, &mut ctx.done);
        return finish(&mut ctx);
    }

    let windows_here = !crate::windows::detect(&ctx.profile).is_empty();
    let mut options = vec![
        "Set up my computer, step by step",
        "My computer is already set up: add useful extras (passwords, phone, email, WhatsApp...)",
        "Both: set up first, then the extras",
    ];
    if windows_here {
        options.push("I'm moving from Windows: make room for Linux, bring my files over");
    }
    options.push("Nothing today, thank you");
    let mut mode = ui::choose(
        "mode",
        "What would you like to do today?",
        &options,
        Some(0),
        "The step-by-step setup covers the internet, safety and programs. The extras are handy additions for daily life.",
    );
    if windows_here && mode == 3 {
        ui::heading("Moving from Windows");
        crate::migration::run(&ctx.profile, ctx.cfg.dry_run, &mut ctx.done);
        return finish(&mut ctx);
    }
    if windows_here && mode == 4 {
        mode = 3;
    }
    if mode == 3 {
        ui::say("That's perfectly fine. I'm here whenever you need me.");
        return finish(&mut ctx);
    }
    if mode == 1 {
        ui::heading("Useful extras");
        crate::extras::run(&ctx.profile, ctx.cfg.dry_run, &mut ctx.done);
        return finish(&mut ctx);
    }

    let qube = matches!(ctx.profile.platform.kind, Kind::QubesQube { .. });
    ui::heading("Wi-Fi");
    if qube {
        ui::info("On Qubes, Wi-Fi is handled by the network box (sys-net): use the network icon at the top right.");
    } else if ui::ask_yes_no(
        "wifi-help",
        "Do you need any help setting up your Wi-Fi?",
        true,
        "Wi-Fi is how your computer connects to the internet without a cable. I can show you the networks nearby and help you join yours.",
    ) {
        wifi_step(&mut ctx);
    }
    ctx.offer_downloads();

    if level != Level::Beginner && !ctx.profile.platform.is_qubes() {
        ui::heading("Drives & partitions");
        if ui::ask_yes_no(
            "partition-help",
            "Would you like help planning how to partition your drives?",
            false,
            "Partitioning means dividing a disk into sections, usually when installing a system. If your computer already works, you don't need it.",
        ) {
            partition_step(&mut ctx);
        }
    }

    ui::heading(if level == Level::Beginner { "Save points" } else { "Snapshots" });
    snapshot_step(&mut ctx);

    ui::heading(if level == Level::Beginner { "Keeping it quick and steady" } else { "Stability & performance" });
    stability_step(&mut ctx);

    ui::heading(if level == Level::Beginner { "Programs" } else { "Software" });
    software_step(&mut ctx);

    if mode == 2 {
        ui::heading("Useful extras");
        crate::extras::run(&ctx.profile, ctx.cfg.dry_run, &mut ctx.done);
    }
    finish(&mut ctx)
}

fn finish(ctx: &mut Ctx) -> ExitCode {
    if ctx.ai.available() {
        ui::heading("Anything else?");
        ctx.offer_questions("your computer", "");
    }

    ui::heading("All set");
    if ctx.done.is_empty() {
        ui::say("We didn't change anything today, and that's perfectly fine.");
    } else {
        ui::say("Here's what we did together:");
        for d in &ctx.done {
            ui::success(d);
        }
    }
    ui::say("Thank you for your trust. Enjoy your computer, and come back any time you need a hand!");
    ui::marker("end", "done");
    ui::set_voice(None);
    ExitCode::SUCCESS
}

fn start_ai(cfg: &Config, profile: &SystemProfile, system: &Message) -> Ai {
    if !cfg.use_llm {
        return Ai::Off;
    }
    if let Some(url) = &cfg.llm_url {
        return start_server(url, cfg.model.as_deref().unwrap_or("qwen2.5:1.5b"));
    }
    let spec = cfg.model.as_deref().and_then(models::find).unwrap_or_else(|| models::recommended(profile.ram_mb));
    if profile.ram_mb > 0 && profile.ram_mb < spec.min_ram_mb {
        if !ui::beginner() {
            ui::info(&ui::dim(&crate::i18n::tf(
                "(This computer has too little memory for my built-in AI ({v1} needs {v2} MB of RAM), so I'll use my built-in guidance.)",
                &[("v1", (spec.label).to_string().as_str()), ("v2", (spec.min_ram_mb).to_string().as_str())],
            )));
        }
        return Ai::Off;
    }
    match models::locate(spec) {
        Some(paths) => {
            if !ui::beginner() {
                ui::success(&crate::i18n::tf(
                    "My built-in AI ({v1}) runs entirely on this computer. Nothing leaves it.",
                    &[("v1", (spec.label).to_string().as_str())],
                ));
            }
            load_in_background(paths, system.clone())
        }
        None => {
            if !ui::beginner() {
                ui::info(&ui::dim(&crate::i18n::tf(
                    "(My built-in AI isn't downloaded yet ({v1}). Once you're online I can fetch it for you.)",
                    &[("v1", (ui::human_bytes(models::download_size(spec))).to_string().as_str())],
                )));
            }
            Ai::NotDownloaded(spec)
        }
    }
}

fn start_server(url: &str, model: &str) -> Ai {
    let llm = match LocalLlm::new(url, model) {
        Ok(l) => l,
        Err(e) => {
            ui::warn(&crate::i18n::tf(
                "{e}. I'll continue with my built-in guidance.",
                &[("e", (e).to_string().as_str())],
            ));
            return Ai::Off;
        }
    };
    match llm.probe() {
        Probe::Ready => {
            ui::success(&crate::i18n::tf(
                "Local AI server ready with model '{v1}'.",
                &[("v1", (ui::sanitize(&llm.model)).to_string().as_str())],
            ));
            Ai::Ready(Engine::Server(llm))
        }
        Probe::ModelMissing(available) => {
            let available: Vec<String> = available.into_iter().map(|s| ui::sanitize(&s)).take(8).collect();
            ui::warn(&crate::i18n::tf(
                "The local AI server is running, but model '{v1}' isn't installed.",
                &[("v1", (ui::sanitize(model)).to_string().as_str())],
            ));
            if available.is_empty() {
                return Ai::Off;
            }
            let mut opts: Vec<&str> = available.iter().map(String::as_str).collect();
            opts.push("Continue without AI");
            let i = ui::choose("server-model", "Which installed model would you like me to use?", &opts, None, "");
            if i == available.len() {
                return Ai::Off;
            }
            LocalLlm::new(url, &available[i]).map(|l| Ai::Ready(Engine::Server(l))).unwrap_or(Ai::Off)
        }
        Probe::Unreachable(reason) => {
            ui::warn(&crate::i18n::tf(
                "I couldn't reach the AI server at {v1} ({v2}). I'll continue with my built-in guidance.",
                &[
                    ("v1", (ui::sanitize(url)).to_string().as_str()),
                    ("v2", (ui::sanitize(&reason)).to_string().as_str()),
                ],
            ));
            Ai::Off
        }
    }
}

// ---------------------------------------------------------------- voice

fn offer_voice(ctx: &mut Ctx) {
    let voice::Assessment::Possible { .. } = voice::assess(&ctx.profile) else { return };
    ui::marker("voice-offer", "");
    if !ui::ask_yes_no(
        "voice",
        "Your computer is powerful enough for us to talk out loud. Would you like to speak with me \
         instead of typing?",
        false,
        "I'd read my questions aloud, and you'd answer with your voice using the microphone. \
         Everything stays on this computer. You can still type whenever you prefer.",
    ) {
        return;
    }
    ctx.voice = VoiceState::Wanted;
    enable_voice(ctx);
}

/// Installs what's missing (if online), loads speech recognition, switches voice on.
fn enable_voice(ctx: &mut Ctx) {
    let voice::Assessment::Possible { needs_speech_synth, needs_model } = voice::assess(&ctx.profile) else { return };
    let online = wifi::connectivity() == Connectivity::Full;
    if (needs_speech_synth || needs_model) && !online {
        ui::say("I'll set up our voice chat as soon as we're connected to the internet. Let's type for now.");
        return;
    }
    if needs_speech_synth {
        let list = crate::install::system_packages(&ctx.profile, &["espeak-ng"]);
        if list.is_empty() {
            return;
        }
        ctx.run_group("To speak out loud, I need a voice:", &list);
        if find_binary("espeak-ng").is_none() && !ctx.cfg.dry_run {
            return;
        }
    }
    if needs_model && !ctx.cfg.dry_run {
        ui::say(&crate::i18n::tf(
            "To understand your voice, I need a speech-recognition file ({v1}, one time only, it stays on this computer).",
            &[("v1", (ui::friendly_size(models::missing_size(models::whisper_for_language().0))).to_string().as_str())],
        ));
        let mut progress = progress_printer();
        let r = models::download_files(models::whisper_for_language().0, "speech recognition", &mut progress);
        finish_progress(r.is_ok());
        if let Err(e) = r {
            ui::warn(&crate::i18n::tf(
                "The download didn't succeed ({v1}). Let's keep typing.",
                &[("v1", (ui::sanitize(&e)).to_string().as_str())],
            ));
            return;
        }
    }
    let (spec, language) = models::whisper_for_language();
    let Some(files) = models::locate_files(spec) else { return };
    let mut stt = None;
    ui::spinner("Getting my ears ready", || {
        stt = Some(voice::stt::SpeechToText::load(&files, language));
        true
    });
    match stt {
        Some(Ok(stt)) => {
            ui::set_voice(Some(Box::new(voice::Voice::new(stt))));
            ctx.voice = VoiceState::On;
            ui::marker("voice-on", "");
            ui::say("Lovely, I can hear you now. When I ask something, press Enter, then speak.");
        }
        Some(Err(e)) => ui::warn(&crate::i18n::tf(
            "Voice couldn't start ({v1}). Let's keep typing.",
            &[("v1", (ui::sanitize(&e)).to_string().as_str())],
        )),
        None => {}
    }
}

// ---------------------------------------------------------------- Wi-Fi

/// Can this user change network settings? ("yes", "auth" = after a password, "no")
fn network_permission() -> Option<String> {
    let out = run_capture("nmcli", &["-t", "-f", "PERMISSION,VALUE", "general", "permissions"])?;
    out.lines()
        .find(|l| l.starts_with("org.freedesktop.NetworkManager.network-control:"))
        .and_then(|l| l.rsplit(':').next())
        .map(str::to_string)
}

/// Returns true when the computer is online at the end.
fn wifi_step(ctx: &mut Ctx) -> bool {
    if !ctx.profile.has_nmcli {
        ui::say(if ctx.beginner() {
            "I can't manage the Wi-Fi on this computer: a tool it needs is missing. \
             A network cable plugged into your internet box works in the meantime."
        } else {
            "I manage Wi-Fi through NetworkManager, which doesn't seem to be installed here.\n\
             Most desktop distributions include it; you can also connect with an Ethernet cable for now."
        });
        return false;
    }
    let online = wifi::connectivity() == Connectivity::Full;
    if online {
        ui::success("Good news: you're already connected to the internet.");
        if !ui::ask_yes_no(
            "wifi-switch",
            "Would you still like to see nearby networks (to switch, for example)?",
            false,
            "You're online already, so you don't need to do anything. Say yes only if you want to change to another network.",
        ) {
            return true;
        }
    }
    if wifi::radio_enabled() == Some(false) {
        ui::say("Your Wi-Fi is currently switched off.");
        if !ctx.run(&Action::WifiRadioOn) {
            return online;
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    if !wifi::networkmanager_has_wifi() {
        if wifi::hardware_present() {
            wifi_plugin_missing(ctx, online);
        } else {
            ui::say(
                "I can't find a Wi-Fi adapter in this computer (or its driver isn't loaded).\n\
                 An Ethernet cable is a good way to get online in the meantime.",
            );
        }
        return online;
    }

    ui::info("Looking for networks around you...");
    let nets = wifi::scan();
    if nets.is_empty() {
        ui::say(
            "Your Wi-Fi works, but I can't see any network right now. If you're far from the router, \
             try moving closer, then run me again.",
        );
        return online;
    }

    let shown: Vec<_> = nets.iter().take(10).collect();
    ui::say(if ctx.beginner() {
        "Here are the Wi-Fi networks I can see. The closest ones are at the top. Yours usually has the \
         name written on a sticker on your internet box."
    } else {
        "Here are the networks I can see, closest (strongest signal) first:"
    });
    let labels: Vec<String> = shown
        .iter()
        .map(|n| {
            format!(
                "{} {:<26} {:<10} {}{}",
                n.bars(),
                ui::sanitize(&n.ssid),
                crate::i18n::t(n.proximity()),
                if n.is_open() { ui::yellow(&crate::i18n::t("open")) } else { crate::i18n::t("secured") },
                if n.in_use { ui::green(&crate::i18n::t("  ← connected")) } else { String::new() }
            )
        })
        .collect();
    let mut opts: Vec<&str> = labels.iter().map(String::as_str).collect();
    opts.push("None of these, thanks");
    let i = ui::choose(
        "wifi-network",
        "Which one would you like to join?",
        &opts,
        None,
        "Each line is a Wi-Fi network. \"Secured\" ones need a password; \"open\" ones don't, but are less private. \
         Type the number of your network, or its name.",
    );
    if i == shown.len() {
        return online;
    }
    let net = shown[i];
    match network_permission().as_deref() {
        Some("no") => {
            ui::warn(
                "Your account isn't allowed to change the network on this computer. Ask the person who set it up to help.",
            );
            return online;
        }
        Some("auth") => ui::explain_password(
            "Your computer may first ask for your own password (the one you use to log in), to allow the change.",
        ),
        _ => {}
    }
    if net.is_open() {
        ui::warn(
            "This network is open: people nearby could see what you do on it. Prefer websites starting with https.",
        );
    }
    let security = actions::WifiSecurity::from_nmcli(&net.security);
    if security == actions::WifiSecurity::Enterprise {
        ui::say(
            "This network needs a username and special certificates (it's a work or school network). \
             The people who run it can help you connect.",
        );
        return online;
    }
    ui::info(&ui::dim("Connecting can take up to 30 seconds."));
    match ctx.run_outcome(&Action::WifiConnect { ssid: net.ssid.clone(), security }) {
        Outcome::Done => {
            ui::info("Checking the internet connection...");
            let ok = wifi::wait_for_internet(10);
            if ok {
                ui::success("You're online!");
            } else {
                ui::warn(
                    "You're connected to the network, but the internet isn't reachable yet. \
                     Some networks (cafés, hotels) show a login page first: open your web browser to see it.",
                );
            }
            ok
        }
        _ => online,
    }
}

/// The computer has Wi-Fi hardware but NetworkManager can't use it.
fn wifi_plugin_missing(ctx: &mut Ctx, online: bool) {
    let plugin = match ctx.profile.pkg_manager {
        Some(PackageManager::Dnf) | Some(PackageManager::Zypper) => Some("NetworkManager-wifi"),
        _ => None,
    };
    ui::say("Your computer does have Wi-Fi, but it isn't set up to use it yet.");
    match (plugin, ctx.profile.pkg_manager) {
        (Some(pkg), Some(pm)) if online => {
            ui::info(&crate::i18n::tf(
                "Its Wi-Fi support comes in a separate package ({pkg}). Since you're online, I can add it.",
                &[("pkg", (pkg).to_string().as_str())],
            ));
            let list = [
                Action::InstallPackages { pm, packages: vec![pkg.into()] },
                Action::RestartService("NetworkManager.service".into()),
            ];
            ctx.run_group("Here's what I'd like to do:", &list);
        }
        (Some(pkg), _) => ui::info(&crate::i18n::tf(
            "Its Wi-Fi support comes in a separate package ({pkg}). Connect an Ethernet cable once, \
             run me again, and I'll install it for you.",
            &[("pkg", (pkg).to_string().as_str())],
        )),
        (None, _) => {
            ui::info("Its Wi-Fi driver may be missing. An Ethernet cable is a good way to get online meanwhile.")
        }
    }
}

// ---------------------------------------------------------------- disks

fn partition_step(ctx: &mut Ctx) {
    let disks: Vec<_> = ctx.profile.disks.iter().filter(|d| d.size > 0).cloned().collect();
    if disks.is_empty() {
        ui::warn("I couldn't read your disks (lsblk is missing or returned nothing).");
        return;
    }
    ui::say(
        "Let's plan this carefully. To keep your data safe, I never modify disks myself: I'll prepare \
         a clear plan that you can apply in your installer or with GParted.",
    );
    let labels: Vec<String> = disks
        .iter()
        .map(|d| {
            format!(
                "/dev/{}: {} {}{}{}",
                d.name,
                ui::human_bytes(d.size),
                d.kind(),
                d.model.as_deref().map(|m| format!(" ({m})")).unwrap_or_default(),
                if d.holds_root() { ui::yellow("  ← your current system") } else { String::new() }
            )
        })
        .collect();
    let opts: Vec<&str> = labels.iter().map(String::as_str).collect();
    let disk = &disks[ui::choose("disk", "Which drive would you like to plan?", &opts, Some(0), "")];

    ui::say(
        "Snapshots are like save points for your system: if an update or a setting breaks something, \
         you can go back in a minute.",
    );
    let snapshots = ui::ask_yes_no(
        "disk-snapshots",
        "Would you like your layout to support instant snapshots (Btrfs)?",
        !disk.rotational,
        "Btrfs is a way of organizing the disk that can take instant save points of the system. ext4 is simpler and very robust.",
    );
    let hibernate = ui::ask_yes_no(
        "disk-hibernate",
        "Do you want to hibernate (save everything and power off completely, e.g. on a laptop)?",
        false,
        "Hibernation saves your open work to the disk so the computer can switch off completely and resume later. It needs more disk space.",
    );
    ctx.wants_snapshots = snapshots;
    let plan = disks::plan_for(disk, &ctx.profile, &Preferences { snapshots, hibernate });
    println!();
    for line in disks::render_plan(&plan, disk).lines() {
        ui::info(line);
    }
    println!();
    for t in &plan.tips {
        ui::bullet(t);
    }
    println!();
    let mut warnings = Vec::new();
    if !disk.partitions.is_empty() {
        ui::info("Current contents of this drive:");
        for p in &disk.partitions {
            ui::info(&format!(
                "  {:<12} {:>10}  {:<6} {}",
                p.name,
                ui::human_bytes(p.size),
                p.fstype.as_deref().unwrap_or("-"),
                p.mountpoint.as_deref().unwrap_or("")
            ));
        }
        warnings.push(crate::i18n::tf(
            "/dev/{v1} already has {v2} partition(s). Applying a new layout ERASES them: back up first!",
            &[("v1", (disk.name).to_string().as_str()), ("v2", (disk.partitions.len()).to_string().as_str())],
        ));
    }
    if disk.holds_root() {
        warnings.push(
            "This drive holds the running system: it is NOT safe to re-partition it while using it; \
             it must be done from a USB installer, and it erases the system."
                .into(),
        );
    }
    for w in &warnings {
        ui::warn(w);
    }
    ui::info("Simplest path: choose \"manual partitioning\" in your distribution's installer and enter these values.");
    ctx.done
        .push(crate::i18n::tf("Prepared a partition plan for /dev/{v1}", &[("v1", (disk.name).to_string().as_str())]));

    let gparted = crate::install::system_packages(&ctx.profile, &["gparted"]);
    if !gparted.is_empty()
        && find_binary("gparted").is_none()
        && ui::ask_yes_no(
            "gparted",
            "Would you like me to install GParted, a friendly visual partition editor?",
            false,
            "",
        )
    {
        ctx.run_group("Here's what I'll do:", &gparted);
    }
    let context =
        format!("{}{}\nWarnings:\n{}", disks::render_plan(&plan, disk), plan.tips.join("\n"), warnings.join("\n"));
    ctx.offer_questions("partitioning", &context);
}

// ---------------------------------------------------------------- snapshots

fn snapshot_step(ctx: &mut Ctx) {
    if let Some(tool) = ["snapper", "timeshift"].into_iter().find(|t| find_binary(t).is_some()) {
        ui::success(&if ctx.beginner() {
            "Your computer already takes save points. Nicely done!".to_string()
        } else {
            crate::i18n::tf(
                "You already have {tool} installed for snapshots. Nicely done!",
                &[("tool", (tool).to_string().as_str())],
            )
        });
        ctx.offer_questions(
            "save points",
            &crate::i18n::tf("{tool} is already installed for snapshots.", &[("tool", (tool).to_string().as_str())]),
        );
        return;
    }
    let (tinkers, data_critical) = if ctx.beginner() {
        (true, true)
    } else {
        ui::say("Now let's see whether system snapshots (\"save points\") would be useful for you.");
        let tinkers = ctx.wants_snapshots
            || ui::ask_yes_no(
                "snap-tinker",
                "Do you often install new software, try settings, or update frequently?",
                false,
                "Snapshots are most useful when things change often on your computer.",
            );
        let critical = ui::ask_yes_no(
            "snap-critical",
            "Would it be a real problem if an update broke your system for a day (work, school...)?",
            true,
            "If you rely on this computer every day, a way to undo a bad update is worth it.",
        );
        (tinkers, critical)
    };
    let mut context = String::new();
    match advice::snapshots(&ctx.profile, &SnapshotAnswers { tinkers, data_critical }) {
        None if ctx.profile.pkg_manager.is_none() => {
            ui::say("I couldn't detect your package manager, so I can't set up snapshots automatically.");
        }
        None => {
            ui::say(
                "Then you can safely skip snapshots for now: they'd mostly use disk space. You can always add them later.",
            );
        }
        Some(rec) => {
            for e in rec.for_user() {
                ui::bullet(e);
            }
            context = rec.explanation.join("\n");
            if !rec.actions.is_empty()
                && ui::ask_yes_no(
                    "snap-setup",
                    if ctx.beginner() {
                        "Shall I set up these save points for you?"
                    } else {
                        "Shall I set this up for you?"
                    },
                    true,
                    "Save points are copies of the computer's settings and programs from earlier days. If something breaks, \
                 the computer can go back to one of them. Your own files are not touched.",
                )
            {
                ctx.run_group("Here's what I'll do:", &rec.actions);
            }
        }
    }
    ctx.offer_questions(if ctx.beginner() { "save points" } else { "snapshots" }, &context);
}

// ---------------------------------------------------------------- stability

fn stability_step(ctx: &mut Ctx) {
    let p = if ctx.beginner() {
        Priority::Stability
    } else {
        match ui::choose(
            "priority",
            "What matters most to you?",
            &["Rock-solid stability: it should just work", "A balance of both", "The newest features and software"],
            Some(0),
            "Stability means fewer surprises; the newest features means getting improvements sooner, with a bit more risk.",
        ) {
            0 => Priority::Stability,
            1 => Priority::Balanced,
            _ => Priority::Latest,
        }
    };
    let rec = advice::stability(&ctx.profile, p);
    if ctx.beginner() && !rec.actions.is_empty() {
        ui::say("I can make your computer less likely to freeze, and a bit quicker:");
    }
    for e in rec.for_user() {
        ui::bullet(e);
    }
    if !rec.actions.is_empty()
        && ui::ask_yes_no(
            "stability-setup",
            if ctx.beginner() { "Would you like me to do that?" } else { "Shall we go through them?" },
            true,
            "These are small, safe improvements that work quietly in the background. You won't notice them, except that the computer copes better.",
        )
    {
        ctx.run_group("Here's what I'll do:", &rec.actions);
    }
    ctx.offer_questions("stability and performance", &rec.explanation.join("\n"));
}

// ---------------------------------------------------------------- software

/// Picks a sensible default selection: the lightest good choice per interest.
/// Apps that answer a specific need the person named.
fn named_needs(label: &str) -> &'static [&'static str] {
    match label {
        "Ristretto" => &["photo", "picture", "image"],
        "Audacious" => &["music", "song", "radio", "musique", "chanson"],
        "mpv" => &["video", "vidéo", "film", "movie", "dvd"],
        "Thunderbird" => &["email", "e-mail", "mail", "courriel"],
        "AbiWord" | "LibreOffice" => {
            &["letter", "write", "writing", "document", "homework", "lettre", "écrire", "devoirs"]
        }
        "Gnumeric" => &["spreadsheet", "budget", "accounts", "excel", "tableur", "comptes"],
        "Zathura (PDF)" => &["pdf"],
        "Geany" => &["code", "coding", "programming", "program", "python", "developer", "script"],
        "Python 3" => &["python"],
        "Git" => &["code", "coding", "programming", "developer", "git"],
        _ => &[],
    }
}

/// Picks a sensible default selection: everything matching a need the person
/// named, otherwise the lightest good choice per interest.
fn recommend(offers: &[(&catalog::Package, &'static str, &'static str)], low_end: bool, said: &str) -> Vec<usize> {
    let said = said.to_lowercase();
    let fits = |p: &catalog::Package| !(low_end && p.weight == Weight::Heavy);
    let mut out: Vec<usize> = Vec::new();
    let mut covered: Vec<&str> = Vec::new();
    for (i, (p, _, cat)) in offers.iter().enumerate() {
        if fits(p) && named_needs(p.label).iter().any(|w| said.contains(w)) {
            // "video" in "video calls" means the browser, not a video player.
            let call = ["video call", "appel vidéo", "appels vidéo", "visio"].iter().any(|c| said.contains(c));
            let films = ["watch", "film", "movie", "dvd", "série"].iter().any(|w| said.contains(w));
            if p.label == "mpv" && call && !films {
                continue;
            }
            out.push(i);
            covered.push(cat);
        }
    }
    for (i, (p, _, cat)) in offers.iter().enumerate() {
        if !covered.contains(cat) && fits(p) && !out.contains(&i) {
            covered.push(cat);
            out.push(i);
        }
    }
    out.sort_unstable();
    out
}

fn software_step(ctx: &mut Ctx) {
    let pm = ctx.profile.pkg_manager;
    if pm.is_none() && !ctx.profile.platform.prefers_flatpak() {
        ui::say(
            "I couldn't detect a supported package manager (pacman, apt, dnf, zypper or NixOS), so I can't install software here.",
        );
        return;
    }
    if !ui::ask_yes_no(
        "software",
        "Would you like me to suggest and install some useful programs?",
        true,
        "Programs are the things you use on a computer: to visit websites, make video calls, look at photos, write letters...",
    ) {
        return;
    }
    let text = ui::ask_text(
        "interests",
        "Tell me in a few words what you'd like to do with this computer\n\
         (for example: \"video calls with my family, look at photos, write letters\").",
    );
    let mut ids = catalog::match_keywords(&text);
    if ctx.profile.platform.gaming.is_some() && !ids.contains(&"games") {
        ids.push("games");
    }
    if !text.is_empty() && ctx.ai.available() {
        ui::info(&ui::dim("Thinking about what would suit you..."));
        for id in ctx.classify_interests(&text) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    if ids.is_empty() {
        let titles: Vec<String> = CATALOG.iter().map(|c| crate::i18n::t(c.title)).collect();
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        let sel = ui::ask_selection(
            "interest-areas",
            "Let's pick from this list instead. Which of these interest you?",
            &titles,
            &[0],
        );
        ids = sel.into_iter().map(|i| CATALOG[i].id).collect();
    }
    if ids.is_empty() {
        ui::say("No problem. You can always come back later.");
        return;
    }

    // Concrete apps installable here (native, NixOS or Flathub), with their category.
    let mut offers: Vec<(&'static catalog::Package, &'static str, &'static str)> = Vec::new();
    for id in &ids {
        let Some(cat) = catalog::category(id) else { continue };
        for p in cat.packages {
            let native = pm.and_then(|pm| p.name_for(pm)).filter(|_| !ctx.profile.platform.prefers_flatpak());
            let Some(key) = native.or_else(|| catalog::flatpak_for(p.label)) else { continue };
            if !offers.iter().any(|(o, _, _)| o.label == p.label) {
                offers.push((p, key, cat.id));
            }
        }
    }
    if ids.contains(&"games") && ctx.profile.is_low_end() {
        ui::info(&ui::yellow(
            "Note: this computer is modest, so recent games may be slow. Older or lighter games, and cloud gaming in the web browser, work best.",
        ));
    }
    let low_end = ctx.profile.is_low_end();
    let recommended = recommend(&offers, low_end, &text);
    let labels: Vec<String> = offers
        .iter()
        .map(|(p, _, _)| {
            let tag = match (p.weight, low_end) {
                (Weight::Light, true) => ui::green(&crate::i18n::t(" ★ great for this computer")),
                (Weight::Heavy, true) => ui::yellow(&crate::i18n::t(" (heavy for this computer)")),
                _ => String::new(),
            };
            if ctx.beginner() {
                format!("{} — {}{}", p.label, crate::i18n::t(p.description), tag)
            } else {
                format!(
                    "{:<14} {} {}{}",
                    p.label,
                    crate::i18n::t(p.description),
                    ui::dim(&format!("[{}]", p.weight.label())),
                    tag
                )
            }
        })
        .collect();

    let sel = if ctx.beginner() {
        ui::say("Here's what I suggest for you:");
        for &i in &recommended {
            ui::bullet(&format!("{} — {}", offers[i].0.label, crate::i18n::t(offers[i].0.description)));
        }
        match ui::choose(
            "software-plan",
            "Shall I install these?",
            &["Yes, please install them", "Let me choose myself", "No, thank you"],
            Some(0),
            "These are free programs, chosen to run well on this computer. Installing them takes a few minutes.",
        ) {
            0 => recommended.clone(),
            1 => {
                let opts: Vec<&str> = labels.iter().map(String::as_str).collect();
                ui::ask_selection("software-pick", "Which ones would you like?", &opts, &recommended)
            }
            _ => Vec::new(),
        }
    } else {
        let opts: Vec<&str> = labels.iter().map(String::as_str).collect();
        ui::ask_selection(
            "software-pick",
            "Here's what I'd suggest. Which ones would you like to install?",
            &opts,
            &recommended,
        )
    };
    if sel.is_empty() {
        ui::say("Alright, nothing to install for now.");
        return;
    }
    let picks: Vec<&'static catalog::Package> = sel.iter().map(|&i| offers[i].0).collect();

    // Installing needs the internet: help get online first.
    if ctx.profile.has_nmcli && wifi::connectivity() != Connectivity::Full {
        ui::say("To download these programs we need the internet, and you don't seem to be online yet.");
        ui::say("Let me show you the Wi-Fi networks closest to you.");
        if !wifi_step(ctx) && !ctx.cfg.dry_run {
            ui::say(
                "Without a connection I can't download programs. Plug in a cable or join a network, then run me again.",
            );
            return;
        }
        ctx.offer_downloads();
    }

    let plan = crate::install::apps(&ctx.profile, &picks);
    for u in &plan.unavailable {
        ui::warn(&crate::i18n::tf(
            "{u} isn't available on this system, so I'll skip it.",
            &[("u", (u).to_string().as_str())],
        ));
    }
    let mut list = Vec::new();
    let native = plan.actions.iter().any(|a| matches!(a, Action::InstallPackages { .. }));
    if native
        && !ctx.index_refreshed
        && let Some(pm @ (PackageManager::Apt | PackageManager::Pacman)) = pm
    {
        list.push(Action::RefreshPackageIndex(pm));
        ctx.index_refreshed = true;
    }
    list.extend(plan.actions);
    if list.is_empty() {
        ui::say("Everything you picked is already on this computer. Nice!");
        return;
    }
    ctx.run_group(
        if ctx.beginner() { "Here's what I'll do (it can take a few minutes):" } else { "Here's what I'll do:" },
        &list,
    );
    if plan.needs_nix_import {
        ui::say(&crate::nixos::import_hint());
    }
    let context = sel
        .iter()
        .map(|&i| format!("{}: {}", offers[i].0.label, offers[i].0.description))
        .collect::<Vec<_>>()
        .join("\n");
    ctx.offer_questions("the programs we just picked", &context);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beginners_get_plain_words_from_the_ai() {
        let mut out = String::new();
        let mut w = PlainWords::default();
        for ch in "Keep a long-term-support kernel. Snapper takes snapshots; check your RAM.".chars() {
            w.feed(ch, &mut |t| out.push_str(t));
        }
        w.flush(&mut |t| out.push_str(t));
        assert_eq!(
            out,
            "Keep a long-term-support system core. The save-point tool takes save points; check your memory."
        );
        let mut out = String::new();
        for ch in "Use the LTS version, or timeshift in rsync mode.".chars() {
            w.feed(ch, &mut |t| out.push_str(t));
        }
        w.flush(&mut |t| out.push_str(t));
        assert_eq!(out, "Use the long-term version, or the save-point tool in file-copy mode.");
        // Commands stay commands.
        let plain = |text: &str| {
            let mut out = String::new();
            let mut w = PlainWords::default();
            for ch in text.chars() {
                w.feed(ch, &mut |t| out.push_str(t));
            }
            w.flush(&mut |t| out.push_str(t));
            out
        };
        assert_eq!(plain("Run sudo mkfs.ext4 /dev/sdXn now."), "Run sudo mkfs.ext4 /dev/sdXn now.");
        assert_eq!(plain("Type `sudo snapper list` to see them."), "Type `sudo snapper list` to see them.");
        assert_eq!(plain("Then sudo apt install timeshift."), "Then sudo apt install timeshift.");
        assert_eq!(
            plain("It asks for sudo, then your kernel."),
            "It asks for the administrator password, then your system core."
        );
        assert_eq!(plain("You need sudo rights"), "You need the administrator password rights");
    }

    #[test]
    fn ai_answers_never_pass_80_columns() {
        let text = "Popular ones are Zoom, Jitsi, and Google Meet. Audacious is also very easy to use for music, \
                    and OneDrive offers secure storage that allows you to back up your pictures.\nShort line.";
        let mut w = Wrap::new();
        let mut out = String::from("◆ ");
        for ch in text.chars() {
            w.push(ch, &mut out);
        }
        w.finish(&mut out);
        for line in out.lines() {
            assert!(line.chars().count() <= 80, "{line:?}");
        }
        let words = |s: &str| s.split_whitespace().filter(|w| *w != "◆").collect::<Vec<_>>().join(" ");
        assert_eq!(words(&out), words(text));
        assert!(out.ends_with("\n  Short line."), "{out:?}");
    }

    #[test]
    fn saying_no_ends_the_questions() {
        for no in ["", "no thanks", "I don't know", "Je ne sais pas", "non merci", "nothing"] {
            assert!(!is_a_question(no), "{no}");
        }
        assert!(is_a_question("How do I make the text bigger?"));
    }

    #[test]
    fn partitioning_answers_always_carry_a_warning() {
        assert!(safety_note("partitioning", "Yes, it is safe.").is_some());
        assert!(safety_note("your computer", "You can format the USB stick").is_some());
        assert!(safety_note("your computer", "Firefox is a web browser.").is_none());
    }

    #[test]
    fn recommendations_prefer_light_and_one_per_interest() {
        let cat = catalog::category("web").unwrap();
        let offers: Vec<_> =
            cat.packages.iter().map(|p| (p, p.name_for(PackageManager::Pacman).unwrap(), "web")).collect();
        let rec = recommend(&offers, true, "browse the web");
        assert_eq!(rec.len(), 1);
        assert_eq!(offers[rec[0]].0.label, "Firefox");
    }

    #[test]
    fn programmers_get_an_editor() {
        let cat = catalog::category("dev").unwrap();
        let offers: Vec<_> =
            cat.packages.iter().filter_map(|p| Some((p, p.name_for(PackageManager::Dnf)?, "dev"))).collect();
        let labels: Vec<&str> =
            recommend(&offers, false, "programming in python, music").iter().map(|&i| offers[i].0.label).collect();
        assert!(labels.contains(&"Geany") && labels.contains(&"Python 3"), "{labels:?}");
    }

    #[test]
    fn recommendations_follow_what_was_said() {
        let mut offers = Vec::new();
        for id in ["communication", "media"] {
            let cat = catalog::category(id).unwrap();
            for p in cat.packages {
                if let Some(n) = p.name_for(PackageManager::Pacman)
                    && !offers.iter().any(|(o, _, _): &(&catalog::Package, &str, &str)| o.label == p.label)
                {
                    offers.push((p, n, cat.id));
                }
            }
        }
        let said = "I'd like to see my grandchildren on video calls and look at the photos they send me";
        let labels: Vec<&str> = recommend(&offers, true, said).iter().map(|&i| offers[i].0.label).collect();
        assert!(labels.contains(&"Firefox") && labels.contains(&"Ristretto"), "{labels:?}");
        assert!(!labels.contains(&"mpv"), "{labels:?}");
    }
}
