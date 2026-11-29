//! Copying files from Windows (or to an external disk), safely:
//! * resumable: a file already copied (same size, not older) is skipped,
//! * never overwrites a different file: a name clash gets " (2)",
//! * copies to a temporary name, then renames, so an interruption never
//!   leaves a half file under the real name,
//! * optional verification (SHA-256 of both copies) before an original may be deleted.

use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub copied: u64,
    pub skipped: u64,
    pub bytes: u64,
    pub failed: Vec<(PathBuf, String)>,
    /// (source, destination) of every file now present at the destination.
    pub pairs: Vec<(PathBuf, PathBuf)>,
}

fn files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(it) = fs::read_dir(root) else { return };
    let mut entries: Vec<_> = it.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            files(&e.path(), out);
        } else if t.is_file() {
            out.push(e.path());
        }
        // Symlinks and special files are not copied.
    }
}

pub fn list_files(root: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    files(root, &mut v);
    v
}

/// Same file already there? (Same size, destination not older.)
fn already_copied(src: &fs::Metadata, dst: &Path) -> bool {
    fs::metadata(dst)
        .is_ok_and(|d| d.len() == src.len() && matches!((d.modified(), src.modified()), (Ok(a), Ok(b)) if a >= b))
}

/// A free name next to `dst` when a *different* file already uses it.
fn free_name(dst: &Path) -> PathBuf {
    let stem = dst.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = dst.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..).map(|n| dst.with_file_name(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap_or(dst.to_path_buf())
}

fn copy_one(src: &Path, dst: &Path, progress: &mut dyn FnMut(u64)) -> std::io::Result<u64> {
    if let Some(dir) = dst.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = dst.with_file_name(format!(".{}.pcsa-part", dst.file_name().unwrap_or_default().to_string_lossy()));
    let mut input = File::open(src)?;
    let mut output = File::create(&tmp)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        output.write_all(&buf[..n])?;
        total += n as u64;
        progress(n as u64);
    }
    output.sync_all()?;
    drop(output);
    if let Ok(m) = fs::metadata(src).and_then(|m| m.modified()) {
        let _ = File::options().write(true).open(&tmp).and_then(|f| f.set_modified(m));
    }
    fs::rename(&tmp, dst)?;
    Ok(total)
}

/// Copies the tree `src` into `dst`. `progress(bytes_just_copied)`.
pub fn copy_tree(src: &Path, dst: &Path, progress: &mut dyn FnMut(u64)) -> Report {
    let mut r = Report::default();
    for file in list_files(src) {
        let Ok(rel) = file.strip_prefix(src) else { continue };
        let Ok(meta) = fs::metadata(&file) else { continue };
        let mut target = dst.join(rel);
        if already_copied(&meta, &target) {
            r.skipped += 1;
            progress(meta.len());
            r.pairs.push((file, target));
            continue;
        }
        if target.exists() {
            target = free_name(&target);
        }
        match copy_one(&file, &target, progress) {
            Ok(n) => {
                r.copied += 1;
                r.bytes += n;
                r.pairs.push((file, target));
            }
            Err(e) => r.failed.push((file, e.to_string())),
        }
    }
    r
}

pub fn sha256(path: &Path) -> std::io::Result<[u8; 32]> {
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
    Ok(h.finalize().into())
}

/// The originals whose copy is byte-for-byte identical (safe to delete).
pub fn verified(pairs: &[(PathBuf, PathBuf)]) -> Vec<PathBuf> {
    pairs
        .iter()
        .filter(|(s, d)| matches!((sha256(s), sha256(d)), (Ok(a), Ok(b)) if a == b))
        .map(|(s, _)| s.clone())
        .collect()
}

/// The user's folder for documents, pictures... (xdg-user-dirs), or ~/<Name>.
pub fn user_dir(kind: &str) -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let key = match kind {
        "Desktop" => "XDG_DESKTOP_DIR",
        "Documents" => "XDG_DOCUMENTS_DIR",
        "Pictures" => "XDG_PICTURES_DIR",
        "Music" => "XDG_MUSIC_DIR",
        "Videos" => "XDG_VIDEOS_DIR",
        "Downloads" => "XDG_DOWNLOAD_DIR",
        _ => return Some(home.join(kind)),
    };
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let from_file = fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|text| {
        text.lines().find_map(|l| {
            let v = l.strip_prefix(key)?.strip_prefix('=')?.trim().trim_matches('"');
            let p = v.replace("$HOME", &home.to_string_lossy());
            let p = PathBuf::from(p);
            (p.is_absolute() && p.starts_with(&home)).then_some(p)
        })
    });
    Some(from_file.unwrap_or_else(|| home.join(kind)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pcsa-transfer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn copies_resumes_and_never_overwrites() {
        let src = tmp("src");
        let dst = tmp("dst");
        fs::create_dir_all(src.join("Vacances")).unwrap();
        fs::write(src.join("Vacances/a.jpg"), b"photo a").unwrap();
        fs::write(src.join("b.txt"), b"letter").unwrap();
        let r = copy_tree(&src, &dst, &mut |_| {});
        assert_eq!((r.copied, r.skipped), (2, 0));
        assert_eq!(fs::read(dst.join("Vacances/a.jpg")).unwrap(), b"photo a");
        // Second run: nothing to do.
        let r = copy_tree(&src, &dst, &mut |_| {});
        assert_eq!((r.copied, r.skipped), (0, 2));
        // A different file with the same name is kept; the copy gets " (2)".
        fs::write(dst.join("b.txt"), b"another, longer letter").unwrap();
        let r = copy_tree(&src, &dst, &mut |_| {});
        assert_eq!(r.copied, 1);
        assert_eq!(fs::read(dst.join("b (2).txt")).unwrap(), b"letter");
        assert_eq!(fs::read(dst.join("b.txt")).unwrap(), b"another, longer letter");
        // Only identical copies count as verified.
        let v = verified(&r.pairs);
        assert!(v.iter().all(|p| p.starts_with(&src)) && !v.is_empty());
        assert!(!list_files(&dst).iter().any(|p| p.to_string_lossy().contains("pcsa-part")));
        let _ = (fs::remove_dir_all(&src), fs::remove_dir_all(&dst));
    }
}
