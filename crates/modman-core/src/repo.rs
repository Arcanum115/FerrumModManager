//! Network repositories: a JSON index served over HTTP(S), resumable verified downloads,
//! and update detection against the local library.

use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::channel::Channel;
use crate::package;
use crate::progress::Progress;
use crate::textfmt::parse_identity;
use crate::util;

pub const INDEX_FORMAT: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RepoRef {
    /// URL of the repository index (`.json`).
    pub url: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RepoIndex {
    pub format: u32,
    pub title: String,
    pub description: String,
    pub mods: Vec<RepoMod>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RepoMod {
    pub identity: String,
    /// File name in the library once downloaded.
    pub file: String,
    /// Full download URL; if empty, `file` relative to the index URL.
    pub url: String,
    pub size: u64,
    /// xxh3-64 of the file, lower-case hex.
    pub xxh3: String,
    pub category: String,
    pub description: String,
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteStatus {
    New,
    /// A newer version of a package already in the library.
    Upgrade,
    /// The same identity is already in the library.
    Local,
    /// The library has a newer version.
    Older,
}

impl RemoteStatus {
    pub fn label(&self) -> &'static str {
        match self {
            RemoteStatus::New => "New",
            RemoteStatus::Upgrade => "Update available",
            RemoteStatus::Local => "In library",
            RemoteStatus::Older => "Older than library",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RemoteRow {
    pub repo_url: String,
    pub item: RepoMod,
    pub status: RemoteStatus,
    /// Library identity this would replace, for upgrades.
    pub replaces: Option<String>,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().user_agent("FerrumModManager/0.1").build().into()
}

pub fn fetch_index(url: &str) -> Result<RepoIndex> {
    let mut resp = agent().get(url).call().with_context(|| format!("requesting {url}"))?;
    let text = resp.body_mut().read_to_string().with_context(|| format!("reading {url}"))?;
    let idx: RepoIndex = serde_json::from_str(&text).with_context(|| format!("{url} is not a repository index"))?;
    Ok(idx)
}

/// Download URL of an item, resolving `file` relative to the index URL.
pub fn item_url(index_url: &str, item: &RepoMod) -> String {
    if !item.url.is_empty() {
        return item.url.clone();
    }
    let base = match index_url.rfind('/') {
        Some(i) => &index_url[..=i],
        None => "",
    };
    format!("{base}{}", item.file.replace(' ', "%20"))
}

/// Compare remote items with the library.
pub fn compare(ch: &Channel, indexes: &[(String, RepoIndex)]) -> Vec<RemoteRow> {
    let mut rows = Vec::new();
    for (url, idx) in indexes {
        for item in &idx.mods {
            let (core, ver) = parse_identity(&item.identity);
            let mut status = RemoteStatus::New;
            let mut replaces = None;
            if ch.package(&item.identity).is_some() {
                status = RemoteStatus::Local;
            } else {
                for p in ch.packages.iter().filter(|p| p.core.eq_ignore_ascii_case(&core)) {
                    match (&ver, &p.version) {
                        (Some(r), Some(l)) if r > l => {
                            status = RemoteStatus::Upgrade;
                            replaces = Some(p.identity.clone());
                        }
                        (Some(r), Some(l)) if r < l => {
                            if status != RemoteStatus::Upgrade {
                                status = RemoteStatus::Older;
                            }
                        }
                        _ => {}
                    }
                }
            }
            rows.push(RemoteRow { repo_url: url.clone(), item: item.clone(), status, replaces });
        }
    }
    rows
}

/// Download with resume support (`.part` file + HTTP Range) and verify size and xxh3.
pub fn download(url: &str, dest: &Path, expected_size: u64, expected_hash: &str, progress: &Progress) -> Result<PathBuf> {
    let part = dest.with_extension(format!("{}.part", dest.extension().and_then(|e| e.to_str()).unwrap_or("")));
    if let Some(p) = dest.parent() {
        fs::create_dir_all(p)?;
    }
    let mut have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if expected_size > 0 && have > expected_size {
        fs::remove_file(&part)?;
        have = 0;
    }
    progress.begin(format!("Downloading {}", dest.file_name().unwrap_or_default().to_string_lossy()), expected_size);
    progress.add(have);
    if expected_size == 0 || have < expected_size {
        let mut req = agent().get(url);
        if have > 0 {
            req = req.header("Range", format!("bytes={have}-"));
        }
        let resp = req.call().with_context(|| format!("requesting {url}"))?;
        let status = resp.status().as_u16();
        let append = have > 0 && status == 206;
        if !append {
            progress.begin(format!("Downloading {}", dest.file_name().unwrap_or_default().to_string_lossy()), expected_size);
        }
        let mut file = OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(&part)?;
        let mut reader = resp.into_body().into_reader();
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            if progress.is_cancelled() {
                file.flush()?;
                bail!("cancelled (partial download kept, it will resume)");
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            progress.add(n as u64);
        }
        file.flush()?;
    }
    let size = fs::metadata(&part)?.len();
    if expected_size > 0 && size != expected_size {
        bail!("download incomplete: {size} of {expected_size} bytes (run again to resume)");
    }
    if !expected_hash.is_empty() {
        progress.begin("Verifying download", 0);
        let h = format!("{:016x}", util::hash_file(&part)?);
        if !h.eq_ignore_ascii_case(expected_hash) {
            fs::remove_file(&part)?;
            bail!("checksum mismatch (got {h}, expected {expected_hash}); the file was deleted");
        }
    }
    if dest.exists() {
        fs::remove_file(dest)?;
    }
    fs::rename(&part, dest)?;
    Ok(dest.to_path_buf())
}

/// Download a remote item into the channel library, retiring the version it replaces.
pub fn download_into_library(ch: &Channel, row: &RemoteRow, progress: &Progress) -> Result<PathBuf> {
    let url = item_url(&row.repo_url, &row.item);
    let file = if row.item.file.is_empty() { format!("{}.zip", row.item.identity) } else { row.item.file.clone() };
    let dest = ch.library_dir().join(util::safe_name(&file));
    let path = download(&url, &dest, row.item.size, &row.item.xxh3, progress)?;
    if let Some(old) = &row.replaces {
        if let Some(p) = ch.package(old) {
            if ch.is_installed(old) {
                progress.log(format!("{old} is installed; the old package is kept so it can be uninstalled"));
            } else if ch.cfg.upgrade_keep_old {
                let mut o = p.source.clone().into_os_string();
                o.push(".old");
                fs::rename(&p.source, PathBuf::from(o))?;
            } else if p.source.is_dir() {
                fs::remove_dir_all(&p.source)?;
            } else {
                fs::remove_file(&p.source)?;
            }
        }
    }
    progress.log(format!("Downloaded {}", row.item.identity));
    Ok(path)
}

/// Build a repository index for a folder of packages (for people hosting mods).
pub fn build_index(folder: &Path, title: &str, progress: &Progress) -> Result<RepoIndex> {
    let pkgs = package::scan_library(folder, false, false, &Default::default())?;
    progress.begin("Hashing packages", pkgs.len() as u64);
    let mods: Vec<RepoMod> = pkgs
        .par_iter()
        .filter(|p| p.error.is_none())
        .map(|p| -> Result<RepoMod> {
            let hash = util::hash_file(&p.source)?;
            progress.add(1);
            Ok(RepoMod {
                identity: p.identity.clone(),
                file: p.source.file_name().unwrap_or_default().to_string_lossy().to_string(),
                url: String::new(),
                size: p.disk_size,
                xxh3: format!("{hash:016x}"),
                category: p.category.clone(),
                description: p.description.clone(),
                dependencies: p.dependencies.clone(),
            })
        })
        .collect::<Result<_>>()?;
    Ok(RepoIndex { format: INDEX_FORMAT, title: title.to_string(), description: String::new(), mods })
}
