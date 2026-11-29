//! Command-line and environment configuration.

pub const HELP: &str = "\
pc-setup-assistant: a friendly helper to set up your Linux computer

USAGE:
    pc-setup-assistant [OPTIONS]

OPTIONS:
    --dry-run           Show every command the assistant would run, but run nothing
    --no-llm            Don't use the AI at all (fastest on very old machines)
    --model <ID>        Built-in model: qwen2.5-0.5b (compact) or qwen2.5-1.5b (smarter)
                        [default: chosen from your RAM]
    --download-model    Download and verify the built-in model, then exit
    --llm-url <URL>     Use an external local OpenAI-compatible server instead of the
                        built-in AI (must be on localhost). --model is then its model name.
    --lang <en|fr>      Interface language [default: from your system settings]
    --allow-root        Allow running as root (not recommended)
    -h, --help          Show this help
    -V, --version       Show version

ENVIRONMENT:
    PCSA_MODELS_DIR            Where built-in model files are stored/searched
    PCSA_LLM_URL, PCSA_MODEL   Same as --llm-url / --model
    NO_COLOR                   Disable colored output
";

#[derive(Debug, Clone)]
pub struct Config {
    pub dry_run: bool,
    pub use_llm: bool,
    /// `Some` = external server; `None` = built-in AI.
    pub llm_url: Option<String>,
    pub model: Option<String>,
    pub allow_root: bool,
    /// Interface language (default: from the system locale).
    pub lang: Option<crate::i18n::Lang>,
}

#[derive(Debug)]
pub enum Parsed {
    Run(Config),
    DownloadModel(Config),
    /// Hidden developer option: measures the built-in AI's speed on this machine.
    BenchmarkAi(Config),
    /// Hidden developer option: transcribes a WAV file with the voice model.
    Transcribe(String),
    Help,
    Version,
}

impl Config {
    pub fn from_args<I: IntoIterator<Item = String>>(args: I) -> Result<Parsed, String> {
        let mut cfg = Config {
            dry_run: false,
            use_llm: true,
            llm_url: std::env::var("PCSA_LLM_URL").ok().filter(|s| !s.is_empty()),
            model: std::env::var("PCSA_MODEL").ok().filter(|s| !s.is_empty()),
            allow_root: false,
            lang: None,
        };
        let mut download = false;
        let mut bench = false;
        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "-h" | "--help" => return Ok(Parsed::Help),
                "-V" | "--version" => return Ok(Parsed::Version),
                "--dry-run" => cfg.dry_run = true,
                "--no-llm" => cfg.use_llm = false,
                "--allow-root" => cfg.allow_root = true,
                "--lang" => {
                    let v = it.next().ok_or("--lang needs a value (en or fr)")?;
                    cfg.lang = Some(crate::i18n::parse(&v).ok_or(format!("unsupported language '{v}' (en or fr)"))?);
                }
                "--download-model" => download = true,
                "--benchmark-ai" => bench = true,
                "--transcribe" => return Ok(Parsed::Transcribe(it.next().ok_or("--transcribe needs a WAV file")?)),
                "--llm-url" => cfg.llm_url = Some(it.next().ok_or("--llm-url needs a value")?),
                "--model" => cfg.model = Some(it.next().ok_or("--model needs a value")?),
                other => {
                    if let Some(v) = other.strip_prefix("--llm-url=") {
                        cfg.llm_url = Some(v.into());
                    } else if let Some(v) = other.strip_prefix("--model=") {
                        cfg.model = Some(v.into());
                    } else {
                        return Err(format!("unknown option '{other}'"));
                    }
                }
            }
        }
        if let Some(m) = &cfg.model
            && (m.is_empty() || m.len() > 128 || m.chars().any(char::is_control))
        {
            return Err("invalid model name".into());
        }
        if cfg.llm_url.is_none()
            && let Some(m) = &cfg.model
            && crate::ai::models::find(m).is_none()
        {
            let ids: Vec<_> = crate::ai::models::MODELS.iter().map(|m| m.id).collect();
            return Err(format!("unknown built-in model '{m}' (available: {})", ids.join(", ")));
        }
        Ok(if bench {
            Parsed::BenchmarkAi(cfg)
        } else if download {
            Parsed::DownloadModel(cfg)
        } else {
            Parsed::Run(cfg)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Parsed, String> {
        Config::from_args(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_flags() {
        let Parsed::Run(c) = parse(&["--dry-run", "--no-llm", "--model=qwen2.5-0.5b"]).unwrap() else { panic!() };
        assert!(c.dry_run && !c.use_llm);
        assert_eq!(c.model.as_deref(), Some("qwen2.5-0.5b"));
        assert!(matches!(parse(&["--download-model"]).unwrap(), Parsed::DownloadModel(_)));
    }

    #[test]
    fn model_names_depend_on_engine() {
        assert!(parse(&["--model", "llama3"]).is_err());
        assert!(parse(&["--llm-url", "http://127.0.0.1:1/v1", "--model", "llama3"]).is_ok());
    }

    #[test]
    fn rejects_unknown() {
        assert!(parse(&["--wat"]).is_err());
        assert!(parse(&["--model"]).is_err());
    }
}
