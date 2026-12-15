//! File-system helpers tuned for moving very large files.

use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::progress::Progress;

/// Buffer used for streamed copies and extraction (4 MiB keeps big-file throughput high).
pub const COPY_BUF: usize = 4 * 1024 * 1024;

/// Normalise a relative path coming from an archive or a directory walk.
/// Returns `None` for empty paths or paths that try to escape the root (`..`, drive letters).
pub fn norm_rel(p: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in p.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            s if s.contains(':') => return None,
            s => parts.push(s),
        }
    }
    if parts.is_empty() { None } else { Some(parts.join("/")) }
}

/// Case-insensitive comparison key for a relative path (Windows file systems are case-insensitive).
pub fn key(rel: &str) -> String {
    rel.to_lowercase()
}

/// Join a `/`-separated relative path onto a base directory.
pub fn join_rel(base: &Path, rel: &str) -> PathBuf {
    let mut p = base.to_path_buf();
    for part in rel.split('/') {
        p.push(part);
    }
    p
}

/// All ancestor directories of a relative file path, shallowest first ("a", "a/b" for "a/b/c.txt").
pub fn ancestors(rel: &str) -> Vec<String> {
    let parts: Vec<&str> = rel.split('/').collect();
    (1..parts.len()).map(|i| parts[..i].join("/")).collect()
}

/// Drive letter of a path such as `C:\x` (upper-case), if it has one.
pub fn drive_letter(p: &Path) -> Option<char> {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    (b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic()).then(|| (b[0] as char).to_ascii_uppercase())
}

/// True if both paths are on the same drive letter.
pub fn same_drive(a: &Path, b: &Path) -> bool {
    matches!((drive_letter(a), drive_letter(b)), (Some(x), Some(y)) if x == y)
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn mtime_nanos(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

pub fn human_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{v:.2} {}", U[i]) }
}

/// Characters Windows refuses in file names are replaced so an identity can be a folder name.
pub fn safe_name(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
        .collect();
    let out = out.trim_end_matches(['.', ' ']).to_string();
    if out.is_empty() { "_".into() } else { out }
}

#[cfg(windows)]
pub fn is_hidden(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    meta.file_attributes() & (HIDDEN | SYSTEM) != 0
}

#[cfg(not(windows))]
pub fn is_hidden(_meta: &fs::Metadata) -> bool {
    false
}

pub fn name_is_hidden(name: &str) -> bool {
    name.starts_with('.') || name.eq_ignore_ascii_case("thumbs.db") || name.eq_ignore_ascii_case("desktop.ini")
}

/// A file found while walking a directory tree.
#[derive(Debug, Clone)]
pub struct WalkEntry {
    pub rel: String,
    pub path: PathBuf,
    pub size: u64,
}

/// Recursively list the files under `root` (relative paths use `/`). Directories are not returned.
pub fn walk_files(root: &Path, include_hidden: bool) -> Result<Vec<WalkEntry>> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let rd = fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))?;
        for ent in rd {
            let ent = ent?;
            let name = ent.file_name().to_string_lossy().to_string();
            let meta = ent.metadata()?;
            if !include_hidden && (is_hidden(&meta) || name_is_hidden(&name)) {
                continue;
            }
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if meta.is_dir() {
                stack.push((ent.path(), rel));
            } else {
                out.push(WalkEntry { rel, path: ent.path(), size: meta.len() });
            }
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

/// Total size of the files under a directory.
pub fn dir_size(root: &Path) -> u64 {
    walk_files(root, true).map(|v| v.iter().map(|e| e.size).sum()).unwrap_or(0)
}

/// Write JSON atomically: write a temp file, flush it to disk, then rename it over the target.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let f = File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        let mut w = BufWriter::new(f);
        serde_json::to_writer_pretty(&mut w, value)?;
        w.flush()?;
        w.get_ref().sync_all()?;
    }
    fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let data = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_slice(&data).with_context(|| format!("parsing {}", path.display()))
}

/// Move a file. Same-volume moves are an instant rename; cross-volume moves copy (keeping the
/// modification time, so later change detection still works) and then delete the source.
pub fn move_file(src: &Path, dst: &Path) -> Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) if fs::symlink_metadata(src).is_ok_and(|m| m.file_type().is_symlink()) => {
            // Moving a link across drives: re-create the link, never copy what it points to.
            let to = fs::read_link(src).with_context(|| format!("reading link {}", src.display()))?;
            symlink_file(&to, dst).with_context(|| format!("re-creating link {}", dst.display()))?;
            fs::remove_file(src).with_context(|| format!("removing {}", src.display()))?;
            Ok(())
        }
        Err(_) => {
            fs::copy(src, dst).with_context(|| format!("copying {} -> {}", src.display(), dst.display()))?;
            clear_readonly(src);
            fs::remove_file(src).with_context(|| format!("removing {}", src.display()))?;
            Ok(())
        }
    }
}

/// Drop the read-only attribute so a file can be deleted or replaced.
pub fn clear_readonly(p: &Path) {
    // symlink_metadata: never touch the file a link points to.
    if let Ok(meta) = fs::symlink_metadata(p) {
        let mut perm = meta.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = fs::set_permissions(p, perm);
        }
    }
}

/// Create a file symbolic link `dst` pointing to `src`. Uses unprivileged creation, which works
/// when Windows Developer Mode is on (or when running as administrator).
pub fn symlink_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateSymbolicLinkW(link: *const u16, target: *const u16, flags: u32) -> u8;
        }
        const ALLOW_UNPRIVILEGED_CREATE: u32 = 0x2;
        let w = |p: &Path| p.as_os_str().encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (l, t) = (w(dst), w(src));
        // SAFETY: both buffers are valid NUL-terminated wide strings for the duration of the call.
        if unsafe { CreateSymbolicLinkW(l.as_ptr(), t.as_ptr(), ALLOW_UNPRIVILEGED_CREATE) } != 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        // Older Windows rejects the flag; retry without it (works when elevated).
        if err.raw_os_error() == Some(87) && unsafe { CreateSymbolicLinkW(l.as_ptr(), t.as_ptr(), 0) } != 0 {
            return Ok(());
        }
        Err(err)
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(src, dst)
    }
}

/// Whether this program can create symbolic links right now (Developer Mode on, or running as admin).
pub fn can_symlink() -> bool {
    let dir = std::env::temp_dir().join(format!("modman-symlink-test-{}", std::process::id()));
    if fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let (src, dst) = (dir.join("a"), dir.join("b"));
    let ok = fs::write(&src, b"x").is_ok() && symlink_file(&src, &dst).is_ok();
    let _ = fs::remove_dir_all(&dir);
    ok
}

pub fn remove_file_force(p: &Path) -> Result<()> {
    match fs::remove_file(p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => {
            clear_readonly(p);
            fs::remove_file(p).with_context(|| format!("removing {}", p.display()))
        }
    }
}

/// Stream `reader` into `dst`, reporting bytes to `progress`, honouring cancel, and
/// optionally hashing the data on the fly (xxh3-64). Returns (bytes, hash).
pub fn stream_to_file(reader: &mut dyn Read, dst: &Path, progress: &Progress, hash: bool) -> Result<(u64, Option<u64>)> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if dst.exists() {
        remove_file_force(dst)?;
    }
    let f = File::create(dst).with_context(|| format!("creating {}", dst.display()))?;
    let mut w = BufWriter::with_capacity(COPY_BUF, f);
    let mut buf = vec![0u8; COPY_BUF];
    let mut hasher = hash.then(xxhash_rust::xxh3::Xxh3::new);
    let mut total = 0u64;
    loop {
        if progress.cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if let Some(h) = hasher.as_mut() {
            h.update(&buf[..n]);
        }
        w.write_all(&buf[..n])?;
        total += n as u64;
        progress.add(n as u64);
    }
    w.flush()?;
    Ok((total, hasher.map(|h| h.digest())))
}

/// Copy a file. Without hashing this uses the OS copy routine (CopyFileEx on Windows), which is
/// the fastest path and can use block cloning on ReFS / offloaded copies on SANs.
pub fn copy_file(src: &Path, dst: &Path, progress: &Progress, hash: bool) -> Result<(u64, Option<u64>)> {
    if hash {
        let mut f = File::open(src).with_context(|| format!("opening {}", src.display()))?;
        let r = stream_to_file(&mut f, dst, progress, true)?;
        if let Ok(meta) = fs::metadata(src) {
            if let (Ok(t), Ok(out)) = (meta.modified(), fs::OpenOptions::new().write(true).open(dst)) {
                let _ = out.set_modified(t);
            }
        }
        return Ok(r);
    }
    if progress.cancel.load(Ordering::Relaxed) {
        bail!("cancelled");
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if dst.exists() {
        remove_file_force(dst)?;
    }
    let n = fs::copy(src, dst).with_context(|| format!("copying {} -> {}", src.display(), dst.display()))?;
    progress.add(n);
    Ok((n, None))
}

/// xxh3-64 of a whole file.
pub fn hash_file(p: &Path) -> Result<u64> {
    let mut f = File::open(p)?;
    let mut buf = vec![0u8; COPY_BUF];
    let mut h = xxhash_rust::xxh3::Xxh3::new();
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.digest())
}

/// True if a path is a plain relative path without any `..` or root components.
pub fn is_plain_relative(p: &Path) -> bool {
    p.components().all(|c| matches!(c, Component::Normal(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn norm() {
        assert_eq!(norm_rel("a\\b//c/"), Some("a/b/c".into()));
        assert_eq!(norm_rel("../x"), None);
        assert_eq!(norm_rel("C:/x"), None);
        assert_eq!(ancestors("a/b/c.txt"), vec!["a".to_string(), "a/b".to_string()]);
    }
}
