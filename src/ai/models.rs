//! Built-in model registry, model file lookup, and the verified one-time download.
//!
//! Model weights are too large to live inside the executable (hundreds of MB),
//! so they are stored next to it:
//! * shipped by a distribution package in `/usr/share/pc-setup-assistant/models`, or
//! * downloaded once into `~/.local/share/pc-setup-assistant/models`.
//!
//! Every file is pinned to an exact repository revision, size and SHA-256.
//! A download that doesn't match bit for bit is deleted and never loaded.

use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct FileSpec {
    pub name: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub struct ModelSpec {
    pub id: &'static str,
    pub label: &'static str,
    /// Below this, the model would make the machine swap heavily.
    pub min_ram_mb: u64,
    pub weights: FileSpec,
}

/// Qwen2.5 tokenizer (shared by the 0.5B and 1.5B models), pinned revision.
pub const TOKENIZER: FileSpec = FileSpec {
    name: "qwen2.5-tokenizer.json",
    url: "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct/resolve/7ae557604adf67be50417f59c2c2f167def9a775/tokenizer.json",
    size: 7_031_645,
    sha256: "c0382117ea329cdf097041132f6d735924b697924d6f6fc3945713e96ce87539",
};

pub static MODELS: &[ModelSpec] = &[
    ModelSpec {
        id: "qwen2.5-0.5b",
        label: "Qwen2.5 0.5B (built-in, compact)",
        min_ram_mb: 1536,
        weights: FileSpec {
            name: "qwen2.5-0.5b-instruct-q4_k_m.gguf",
            url: "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/9217f5db79a29953eb74d5343926648285ec7e67/qwen2.5-0.5b-instruct-q4_k_m.gguf",
            size: 491_400_032,
            sha256: "74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db",
        },
    },
    ModelSpec {
        id: "qwen2.5-1.5b",
        label: "Qwen2.5 1.5B (built-in, smarter)",
        min_ram_mb: 4096,
        weights: FileSpec {
            name: "qwen2.5-1.5b-instruct-q4_k_m.gguf",
            url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/91cad51170dc346986eccefdc2dd33a9da36ead9/qwen2.5-1.5b-instruct-q4_k_m.gguf",
            size: 1_117_320_736,
            sha256: "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e",
        },
    },
];

/// Speech recognition (Whisper base.en), used only for voice conversations.
pub static WHISPER_FILES: [FileSpec; 3] = [
    FileSpec {
        name: "whisper-base.en-config.json",
        url: "https://huggingface.co/openai/whisper-base.en/resolve/911407f4214e0e1d82085af863093ec0b66f9cd6/config.json",
        size: 1_937,
        sha256: "160c1df40a60d4ef5a6014d536fd845c33aabfd1f318458ac7f87cfe91ebbe76",
    },
    FileSpec {
        name: "whisper-base.en-tokenizer.json",
        url: "https://huggingface.co/openai/whisper-base.en/resolve/911407f4214e0e1d82085af863093ec0b66f9cd6/tokenizer.json",
        size: 2_405_679,
        sha256: "5eb60cec1e77aeeb6869a2bb5a8e01a84c3fe5d072d75369343021fe6f5310d0",
    },
    FileSpec {
        name: "whisper-base.en.safetensors",
        url: "https://huggingface.co/openai/whisper-base.en/resolve/911407f4214e0e1d82085af863093ec0b66f9cd6/model.safetensors",
        size: 290_401_888,
        sha256: "d4dd5542fd6a1d35639e21384238f3bfe6c557c849d392b5905d33ee29e71db5",
    },
];

/// Multilingual speech recognition (Whisper base), for languages other than English.
pub static WHISPER_MULTI_FILES: [FileSpec; 3] = [
    FileSpec {
        name: "whisper-small-config.json",
        url: "https://huggingface.co/openai/whisper-small/resolve/973afd24965f72e36ca33b3055d56a652f456b4d/config.json",
        size: 1_967,
        sha256: "e6a2b489da1b5aed65a8eb8d1e7466fa867ad5643a8bc138ba708bd56b2875c4",
    },
    FileSpec {
        name: "whisper-small-tokenizer.json",
        url: "https://huggingface.co/openai/whisper-small/resolve/973afd24965f72e36ca33b3055d56a652f456b4d/tokenizer.json",
        size: 2_480_466,
        sha256: "27fc476bfe7f17299480be2273fc0608e4d5a99aba2ab5dec5374b4482d1a566",
    },
    FileSpec {
        name: "whisper-small.safetensors",
        url: "https://huggingface.co/openai/whisper-small/resolve/973afd24965f72e36ca33b3055d56a652f456b4d/model.safetensors",
        size: 966_995_080,
        sha256: "1d7734884874f1a1513ed9aa760a4f8e97aaa02fd6d93a3a85d27b2ae9ca596b",
    },
];

/// The speech model for the interface language, and its language token
/// (None for the English-only model).
pub fn whisper_for_language() -> (&'static [FileSpec; 3], Option<&'static str>) {
    match crate::i18n::current() {
        crate::i18n::Lang::En => (&WHISPER_FILES, None),
        crate::i18n::Lang::Fr => (&WHISPER_MULTI_FILES, Some("<|fr|>")),
    }
}

/// Finds all `files` in one of the search directories.
pub fn locate_files(files: &[FileSpec]) -> Option<Vec<PathBuf>> {
    search_dirs().into_iter().find_map(|d| files.iter().map(|f| has_file(&d, f)).collect())
}

pub fn missing_size(files: &[FileSpec]) -> u64 {
    let missing = |f: &FileSpec| download_dir().and_then(|d| has_file(&d, f)).is_none();
    files.iter().filter(|f| missing(f)).map(|f| f.size).sum()
}

/// Downloads and verifies `files` (skipping those already present).
pub fn download_files(
    files: &[FileSpec],
    label: &str,
    progress: &mut dyn FnMut(&str, u64, u64),
) -> Result<Vec<PathBuf>, String> {
    let dir = prepare_download_dir(missing_size(files))?;
    let agent = download_agent();
    files.iter().map(|f| fetch(&agent, f, &dir, &mut |d, t| progress(label, d, t))).collect()
}

pub fn find(id: &str) -> Option<&'static ModelSpec> {
    MODELS.iter().find(|m| m.id == id)
}

/// The smarter model when there is comfortable headroom, otherwise the compact one.
pub fn recommended(ram_mb: u64) -> &'static ModelSpec {
    if ram_mb >= 8192 { &MODELS[1] } else { &MODELS[0] }
}

#[derive(Debug, Clone)]
pub struct ModelPaths {
    pub weights: PathBuf,
    pub tokenizer: PathBuf,
}

fn user_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("pc-setup-assistant/models"))
}

/// Where we look for model files, in order. `PCSA_MODELS_DIR` overrides everything.
pub fn search_dirs() -> Vec<PathBuf> {
    if let Some(d) = std::env::var_os("PCSA_MODELS_DIR") {
        return vec![PathBuf::from(d)];
    }
    let mut dirs: Vec<PathBuf> = user_dir().into_iter().collect();
    dirs.push("/usr/local/share/pc-setup-assistant/models".into());
    dirs.push("/usr/share/pc-setup-assistant/models".into());
    dirs
}

/// Directory where downloads go.
pub fn download_dir() -> Option<PathBuf> {
    std::env::var_os("PCSA_MODELS_DIR").map(PathBuf::from).or_else(user_dir)
}

fn has_file(dir: &Path, f: &FileSpec) -> Option<PathBuf> {
    let p = dir.join(f.name);
    let meta = fs::metadata(&p).ok()?;
    (meta.is_file() && meta.len() == f.size).then_some(p)
}

/// Finds an installed copy of the model (exact sizes; hashes were checked at download/packaging time).
pub fn locate(spec: &ModelSpec) -> Option<ModelPaths> {
    search_dirs()
        .into_iter()
        .find_map(|d| Some(ModelPaths { weights: has_file(&d, &spec.weights)?, tokenizer: has_file(&d, &TOKENIZER)? }))
}

pub fn download_size(spec: &ModelSpec) -> u64 {
    let missing = |f: &FileSpec| download_dir().and_then(|d| has_file(&d, f)).is_none();
    [&spec.weights, &TOKENIZER].into_iter().filter(|f| missing(f)).map(|f| f.size).sum()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn free_space(dir: &Path) -> Option<u64> {
    let out = crate::system::run_capture("df", &["--output=avail", "-B1", &dir.to_string_lossy()])?;
    out.lines().nth(1)?.trim().parse().ok()
}

/// Downloads (or resumes) one file, then verifies size and SHA-256 before
/// moving it into place. `progress(done, total)` is called as data arrives.
fn fetch(agent: &ureq::Agent, f: &FileSpec, dir: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, String> {
    if let Some(p) = has_file(dir, f) {
        return Ok(p);
    }
    if !f.url.starts_with("https://huggingface.co/") {
        return Err("model URL is not on the trusted host".into());
    }
    let dest = dir.join(f.name);
    let part = dir.join(format!("{}.part", f.name));
    let mut start = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if start > f.size {
        let _ = fs::remove_file(&part);
        start = 0;
    }

    if start < f.size {
        let mut req = agent.get(f.url);
        if start > 0 {
            req = req.set("Range", &format!("bytes={start}-"));
        }
        let resp = req.call().map_err(|e| format!("download failed: {e}"))?;
        let resuming = start > 0 && resp.status() == 206;
        if !resuming {
            start = 0;
        }
        let mut out = OpenOptions::new()
            .create(true)
            .write(true)
            .append(resuming)
            .truncate(!resuming)
            .open(&part)
            .map_err(|e| format!("cannot write {}: {e}", part.display()))?;
        // Never accept more than the expected size, whatever the server sends.
        let mut body = resp.into_reader().take(f.size - start);
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = start;
        loop {
            let n = body.read(&mut buf).map_err(|e| format!("download interrupted: {e} (run me again to resume)"))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            progress(done, f.size);
        }
        out.sync_all().map_err(|e| e.to_string())?;
        if done != f.size {
            return Err("download incomplete (run me again to resume)".into());
        }
    }

    let digest = sha256_file(&part).map_err(|e| e.to_string())?;
    if digest != f.sha256 {
        let _ = fs::remove_file(&part);
        return Err(format!("{} failed its integrity check and was deleted", f.name));
    }
    fs::rename(&part, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

fn prepare_download_dir(need: u64) -> Result<PathBuf, String> {
    let dir = download_dir().ok_or("cannot find your home directory")?;
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    if let Some(free) = free_space(&dir)
        && free < need + 256 * 1024 * 1024
    {
        return Err(format!(
            "not enough free disk space ({} free, {} needed)",
            crate::ui::human_bytes(free),
            crate::ui::human_bytes(need)
        ));
    }
    Ok(dir)
}

fn download_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .https_only(true)
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .user_agent(concat!("pc-setup-assistant/", env!("CARGO_PKG_VERSION")))
        .build()
}

pub fn download(spec: &ModelSpec, progress: &mut dyn FnMut(&str, u64, u64)) -> Result<ModelPaths, String> {
    let dir = prepare_download_dir(download_size(spec))?;
    let agent = download_agent();
    let tokenizer = fetch(&agent, &TOKENIZER, &dir, &mut |d, t| progress("tokenizer", d, t))?;
    let weights = fetch(&agent, &spec.weights, &dir, &mut |d, t| progress(spec.label, d, t))?;
    Ok(ModelPaths { weights, tokenizer })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_is_well_formed() {
        for f in MODELS
            .iter()
            .map(|m| &m.weights)
            .chain(std::iter::once(&TOKENIZER))
            .chain(WHISPER_FILES.iter())
            .chain(WHISPER_MULTI_FILES.iter())
        {
            assert!(f.url.starts_with("https://huggingface.co/"));
            assert!(f.url.contains("/resolve/") && !f.url.contains("/main/"), "pin a revision: {}", f.url);
            assert_eq!(f.sha256.len(), 64);
            assert!(f.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(f.size > 0);
        }
        assert_eq!(recommended(2048).id, "qwen2.5-0.5b");
        assert_eq!(recommended(16384).id, "qwen2.5-1.5b");
        assert!(find("qwen2.5-1.5b").is_some() && find("gpt").is_none());
    }

    #[test]
    fn sha256_known_value() {
        let dir = std::env::temp_dir().join(format!("pcsa-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("abc");
        fs::write(&p, b"abc").unwrap();
        assert_eq!(sha256_file(&p).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        fs::remove_dir_all(&dir).unwrap();
    }
}
