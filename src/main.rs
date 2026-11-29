//! PC Setup Assistant: a warm, local-LLM-assisted setup companion for
//! low-end Linux computers.
//!
//! Security model, in short:
//! * The LLM only ever *talks*. It never produces commands that get executed.
//! * Every change to the system is one of a small set of typed [`actions::Action`]s,
//!   built from validated data, shown to the user verbatim, and executed only
//!   after explicit confirmation, without a shell, using binaries from trusted
//!   system directories.
//! * The AI runs in-process (or, optionally, on a loopback server): nothing leaves the machine.
//! * Disk partitioning is advisory only: the assistant never writes to a disk.

#[cfg(not(target_os = "linux"))]
compile_error!("pc-setup-assistant only supports Linux.");

mod actions;
mod advice;
mod ai;
mod answers;
mod catalog;
mod config;
mod disks;
mod extras;
mod i18n;
mod install;
mod migration;
mod nixos;
mod platform;
mod qubes;
mod system;
mod transfer;
mod ui;
mod voice;
mod wifi;
mod windows;
mod wizard;

use std::process::ExitCode;

fn main() -> ExitCode {
    i18n::set(i18n::from_env());
    let cfg = match config::Config::from_args(std::env::args().skip(1)) {
        Ok(config::Parsed::Run(cfg)) => cfg,
        Ok(config::Parsed::DownloadModel(cfg)) => return download_model(&cfg),
        Ok(config::Parsed::BenchmarkAi(cfg)) => return benchmark_ai(&cfg),
        Ok(config::Parsed::Transcribe(path)) => return transcribe(&path),
        Ok(config::Parsed::Help) => {
            print!("{}", config::HELP);
            return ExitCode::SUCCESS;
        }
        Ok(config::Parsed::Version) => {
            println!("pc-setup-assistant {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("error: {e}\n\n{}", config::HELP);
            return ExitCode::from(2);
        }
    };

    i18n::set(cfg.lang.unwrap_or_else(i18n::from_env));
    if system::is_root() && !cfg.allow_root {
        eprintln!(
            "Please run the assistant as your normal user, not as root.\n\
             It will ask for your password (via sudo) only for the specific steps that need it.\n\
             (Use --allow-root if you really know what you are doing.)"
        );
        return ExitCode::from(1);
    }

    wizard::run(cfg)
}

fn download_model(cfg: &config::Config) -> ExitCode {
    let ram = system::SystemProfile::detect().ram_mb;
    let spec = cfg.model.as_deref().and_then(ai::models::find).unwrap_or_else(|| ai::models::recommended(ram));
    if let Some(p) = ai::models::locate(spec) {
        println!("{} is already installed: {}", spec.label, p.weights.display());
        return ExitCode::SUCCESS;
    }
    println!("Downloading {} ({}).", spec.label, ui::human_bytes(ai::models::download_size(spec)));
    match wizard::download_with_progress(spec) {
        Ok(p) => {
            println!("Ready: {}", p.weights.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

/// Loads the built-in model and times a typical exchange: prompt processing
/// (time to first word) and generation speed.
fn benchmark_ai(cfg: &config::Config) -> ExitCode {
    let profile = system::SystemProfile::detect();
    let spec =
        cfg.model.as_deref().and_then(ai::models::find).unwrap_or_else(|| ai::models::recommended(profile.ram_mb));
    let Some(paths) = ai::models::locate(spec) else {
        eprintln!("{} is not installed (use --download-model)", spec.label);
        return ExitCode::from(1);
    };
    let t = std::time::Instant::now();
    let mut llm = match ai::embedded::EmbeddedLlm::load(&paths) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    println!("model: {}  load: {:.1}s  threads: {}", spec.label, t.elapsed().as_secs_f64(), profile.cpu_threads);
    let mut history = vec![ai::Message::system(ai::system_prompt(&profile.summary(), false))];
    let t = std::time::Instant::now();
    if let Err(e) = llm.warm_up(&history[0]) {
        eprintln!("error: {e}");
        return ExitCode::from(1);
    }
    println!("system prompt (background in real use): {:.1}s", t.elapsed().as_secs_f64());
    for q in ["What is a swap partition for?", "And is zram better for me?"] {
        history.push(ai::Message::user(q));
        let t = std::time::Instant::now();
        let mut first = None;
        let mut pieces = 0usize;
        let reply = llm.chat(&history, |_| {
            first.get_or_insert_with(|| t.elapsed());
            pieces += 1;
        });
        let total = t.elapsed().as_secs_f64();
        let ttft = first.map(|d| d.as_secs_f64()).unwrap_or(total);
        match reply {
            Ok(r) => {
                println!(
                    "q: {q:?}\n  first word after {ttft:.1}s, {pieces} pieces in {:.1}s ({:.1}/s), total {total:.1}s",
                    total - ttft,
                    pieces as f64 / (total - ttft).max(0.001)
                );
                println!("  answer: {}", r.replace('\n', " ").chars().take(240).collect::<String>());
                history.push(ai::Message::assistant(r));
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(1);
            }
        }
    }
    ExitCode::SUCCESS
}

fn transcribe(path: &str) -> ExitCode {
    let (spec, language) = ai::models::whisper_for_language();
    let Some(files) = ai::models::locate_files(spec) else {
        eprintln!("the speech model is not installed");
        return ExitCode::from(1);
    };
    let t = std::time::Instant::now();
    let result = voice::stt::SpeechToText::load(&files, language).and_then(|mut stt| {
        let load = t.elapsed();
        let samples = voice::audio::read_wav_16k(&std::fs::read(path).map_err(|e| e.to_string())?)?;
        let t = std::time::Instant::now();
        let text = stt.transcribe(&samples)?;
        eprintln!(
            "(load {:.1}s, {:.1}s of audio transcribed in {:.1}s)",
            load.as_secs_f64(),
            samples.len() as f64 / 16000.0,
            t.elapsed().as_secs_f64()
        );
        Ok(text)
    });
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}
