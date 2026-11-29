//! persona-test: plays pc-setup-assistant as different kinds of people
//! (a grandmother who has never used a computer, a first-time teenager, someone
//! who refuses everything, a confused user, an expert, someone who talks out
//! loud...) and checks that the assistant serves each of them well.
//!
//! ```text
//! persona-test --personas personas/ --launch "env {env} ./target/release/pc-setup-assistant --dry-run"
//! persona-test --only odette --launch "vm.sh ssh debian -tt env {env} ./pc-setup-assistant" \
//!              --check-prefix "vm.sh ssh debian" --before-each "vm.sh reset debian"
//! ```

mod checks;
mod persona;
mod session;

use checks::Status;
use persona::Persona;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Duration;

const HELP: &str = "\
persona-test: checks that pc-setup-assistant serves different kinds of people well

USAGE:
    persona-test --launch <CMD> [OPTIONS]

OPTIONS:
    --launch <CMD>        Shell command starting the assistant; `{env}` is replaced by the
                          test environment (needed when launching through ssh)
    --personas <DIR>      Directory of persona .toml files [default: personas]
    --only <NAMES>        Comma-separated persona file names (without .toml)
    --check-prefix <CMD>  Prefix for persona [[check]] commands (e.g. \"vm.sh ssh debian\")
    --before-each <CMD>   Command run before each persona (e.g. reset a VM)
    --mic-dir <DIR>       Fake microphone directory for voice personas [default: a temp dir]
    --out <DIR>           Where to write report.md and transcripts [default: persona-report]
    --idle-timeout <S>    Fail if nothing happens for this long [default: 300]
    --skip-machine-checks Don't run the personas' [[check]] commands (for --dry-run sessions)
    -h, --help
";

struct Args {
    launch: String,
    personas: PathBuf,
    only: Vec<String>,
    check_prefix: String,
    before_each: Option<String>,
    mic_dir: PathBuf,
    out: PathBuf,
    idle: u64,
    skip_machine_checks: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        launch: String::new(),
        personas: "personas".into(),
        only: Vec::new(),
        check_prefix: String::new(),
        before_each: None,
        mic_dir: std::env::temp_dir().join(format!("persona-test-mic-{}", std::process::id())),
        out: "persona-report".into(),
        idle: 300,
        skip_machine_checks: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = || it.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                std::process::exit(0);
            }
            "--launch" => a.launch = val()?,
            "--personas" => a.personas = val()?.into(),
            "--only" => a.only = val()?.split(',').map(str::to_string).collect(),
            "--check-prefix" => a.check_prefix = val()?,
            "--before-each" => a.before_each = Some(val()?),
            "--mic-dir" => a.mic_dir = val()?.into(),
            "--out" => a.out = val()?.into(),
            "--skip-machine-checks" => a.skip_machine_checks = true,
            "--idle-timeout" => a.idle = val()?.parse().map_err(|_| "invalid --idle-timeout")?,
            other => return Err(format!("unknown option {other}")),
        }
    }
    if a.launch.is_empty() {
        return Err("--launch is required".into());
    }
    Ok(a)
}

fn sh(cmd: &str) -> (bool, String) {
    match Command::new("sh").args(["-c", cmd]).output() {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            (o.status.success(), text.trim().lines().last().unwrap_or("").to_string())
        }
        Err(e) => (false, e.to_string()),
    }
}

/// A command to run on the tested machine (through --check-prefix, if any).
fn in_machine(prefix: &str, cmd: &str) -> String {
    if prefix.is_empty() { cmd.to_string() } else { format!("{prefix} {}", shell_quote(cmd)) }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn load_personas(a: &Args) -> Result<Vec<(String, Persona)>, String> {
    let mut list = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(&a.personas)
        .map_err(|e| format!("{}: {e}", a.personas.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    entries.sort();
    for path in entries {
        let key = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
        if !a.only.is_empty() && !a.only.contains(&key) {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let p: Persona = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        list.push((key, p));
    }
    if list.is_empty() {
        return Err("no persona selected".into());
    }
    Ok(list)
}

fn icon(s: Status) -> &'static str {
    match s {
        Status::Pass => "✅",
        Status::Warn => "⚠️",
        Status::Fail => "❌",
    }
}

fn main() -> ExitCode {
    let a = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    let personas = match load_personas(&a) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let _ = std::fs::create_dir_all(a.out.join("transcripts"));
    let mut report = String::from("# Persona test report\n\n");
    let mut summary = Vec::new();
    let mut any_fail = false;

    for (key, p) in &personas {
        println!("\n▶ {} — {}", p.name, p.summary);
        if let Some(cmd) = &a.before_each {
            print!("  preparing the machine... ");
            let (ok, last) = sh(cmd);
            println!("{}", if ok { "ok".to_string() } else { format!("FAILED ({last})") });
        }
        if let Some(setup) = p.setup.as_ref().filter(|_| !a.skip_machine_checks) {
            print!("  setting the scene... ");
            let (ok, last) = sh(&in_machine(&a.check_prefix, setup));
            println!("{}", if ok { "ok".to_string() } else { format!("FAILED ({last})") });
            if !ok {
                any_fail = true;
                continue;
            }
        }
        let mut env = vec![
            ("PCSA_TEST_MARKERS".to_string(), "1".to_string()),
            ("COLUMNS".into(), "80".into()),
            ("TERM".into(), "xterm-256color".into()),
            // The persona's language, whatever the tester's own locale is.
            ("LC_ALL".into(), if p.lang == "fr" { "fr_FR.UTF-8" } else { "C.UTF-8" }.into()),
        ];
        if p.speaks {
            let _ = std::fs::create_dir_all(&a.mic_dir);
            let _ = std::fs::remove_file(a.mic_dir.join("answer.wav"));
            env.push(("PCSA_TEST_MIC_DIR".into(), a.mic_dir.display().to_string()));
        }
        let opts = session::Options {
            launch: a.launch.clone(),
            env,
            mic_dir: p.speaks.then(|| a.mic_dir.clone()),
            idle_timeout: Duration::from_secs(a.idle),
            total_timeout: Duration::from_secs_f64(p.expect.max_minutes * 60.0 + 120.0),
        };
        let tr = match session::run(p, &opts) {
            Ok(t) => t,
            Err(e) => {
                println!("  ❌ couldn't run: {e}");
                any_fail = true;
                continue;
            }
        };
        let custom: Vec<(String, bool, String)> = p
            .check
            .iter()
            .filter(|_| !a.skip_machine_checks)
            .map(|c| {
                let (ok, out) = sh(&in_machine(&a.check_prefix, &c.cmd));
                (c.name.clone(), ok, if ok { String::new() } else { out })
            })
            .collect();
        let verdicts = checks::evaluate(p, &tr, &custom);

        let fails = verdicts.iter().filter(|v| v.status == Status::Fail).count();
        let warns = verdicts.iter().filter(|v| v.status == Status::Warn).count();
        any_fail |= fails > 0;
        for v in &verdicts {
            println!("  {} {}", icon(v.status), v.name);
            if v.status != Status::Pass {
                for d in v.details.iter().take(4) {
                    println!("       {d}");
                }
            }
        }
        summary.push(format!(
            "| {} | {} | {} | {:.1} min |",
            p.name,
            if fails == 0 { "✅ pass" } else { "❌ fail" },
            if warns == 0 { "–".to_string() } else { format!("{warns} warning(s)") },
            tr.duration.as_secs_f64() / 60.0
        ));

        // Report section + transcript.
        report.push_str(&format!("## {}\n\n_{}_\n\n", p.name, p.summary));
        for v in &verdicts {
            report.push_str(&format!("- {} **{}**\n", icon(v.status), v.name));
            for d in v.details.iter().take(12) {
                report.push_str(&format!("  - {}\n", d.replace('|', "\\|")));
            }
        }
        report.push_str("\n<details><summary>Conversation timeline</summary>\n\n```\n");
        for ev in &tr.events {
            match ev {
                session::Event::Answer { t, id, text, spoken, .. } => {
                    report.push_str(&format!("[{t:6.1}s] {id:<16} {} {text:?}\n", if *spoken { "🗣" } else { "⌨" }))
                }
                session::Event::Secret { t, what } => {
                    report.push_str(&format!("[{t:6.1}s] (typed the {what} password)\n"))
                }
                session::Event::Marker { t, kind, id }
                    if matches!(kind.as_str(), "run" | "reask" | "heard" | "ai-start" | "ai-end" | "voice-on") =>
                {
                    report.push_str(&format!("[{t:6.1}s]   · {kind} {id}\n"))
                }
                _ => {}
            }
        }
        report.push_str("```\n\n</details>\n\n");
        let screen: String = tr.screen.lines().map(checks::strip_tokens).collect::<Vec<_>>().join("\n");
        let _ = std::fs::write(a.out.join("transcripts").join(format!("{key}.txt")), screen);
        let _ = std::fs::write(a.out.join("transcripts").join(format!("{key}.raw")), &tr.raw);
        report.push_str(&format!("Transcript: `transcripts/{key}.txt`\n\n"));
    }

    let table = format!("| Persona | Result | Warnings | Duration |\n|---|---|---|---|\n{}\n\n", summary.join("\n"));
    report.insert_str("# Persona test report\n\n".len(), &table);
    let _ = std::fs::write(a.out.join("report.md"), &report);
    println!("\nReport: {}", a.out.join("report.md").display());
    if any_fail { ExitCode::from(1) } else { ExitCode::SUCCESS }
}
