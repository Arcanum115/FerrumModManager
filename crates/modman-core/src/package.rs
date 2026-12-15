//! Mod packages: zip / OMM `.ozp` archives and plain folders (JSGME / OMM developer mode).

use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use crate::textfmt::{Version, decode_data_uri, parse_identity, xml_all, xml_first, xml_text};
use crate::util::{self, norm_rel};

/// File extensions accepted as package archives.
pub const ARCHIVE_EXTS: [&str; 2] = ["zip", "ozp"];
/// Name of the definition file inside an OMM package.
pub const DEF_FILE: &str = "modpack.xml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SourceKind {
    Directory,
    Archive,
}

/// One file the package installs.
#[derive(Debug, Clone)]
pub struct Entry {
    /// Path relative to the target folder, `/`-separated.
    pub rel: String,
    pub size: u64,
    /// Index inside the archive (archives only).
    pub zip_index: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct ModPackage {
    /// File name without extension, e.g. `My_Mod_v1.2`. Unique key within a library.
    pub identity: String,
    /// Identity without the version part.
    pub core: String,
    pub version: Option<Version>,
    pub source: PathBuf,
    pub kind: SourceKind,
    /// Folder inside the archive whose contents mirror the target (e.g. `My_Mod/`), may be empty.
    pub root_prefix: String,
    /// Candidate install roots, for the "install root" picker (always starts with "").
    pub root_candidates: Vec<String>,
    pub description: String,
    pub category: String,
    pub dependencies: Vec<String>,
    pub thumbnail: Option<Vec<u8>>,
    pub entries: Vec<Entry>,
    /// Sum of uncompressed file sizes.
    pub install_size: u64,
    /// Size of the package on disk (archive size, or folder size).
    pub disk_size: u64,
    /// True if it carries an OMM `modpack.xml`.
    pub has_definition: bool,
    pub error: Option<String>,
}

impl ModPackage {
    pub fn display_name(&self) -> String {
        self.core.replace('_', " ")
    }

    pub fn version_string(&self) -> String {
        self.version.as_ref().map(|v| v.to_string()).unwrap_or_default()
    }

    /// Lower-cased relative paths of every file this package installs.
    pub fn keys(&self) -> HashSet<String> {
        self.entries.iter().map(|e| util::key(&e.rel)).collect()
    }

    fn empty(identity: String, source: PathBuf, kind: SourceKind) -> Self {
        let (core, version) = parse_identity(&identity);
        Self {
            identity,
            core,
            version,
            source,
            kind,
            root_prefix: String::new(),
            root_candidates: vec![String::new()],
            description: String::new(),
            category: String::new(),
            dependencies: Vec::new(),
            thumbnail: None,
            entries: Vec::new(),
            install_size: 0,
            disk_size: 0,
            has_definition: false,
            error: None,
        }
    }
}

/// Scan a library folder. Archives are read in parallel (only their central directory is read,
/// so even multi-gigabyte packages scan quickly).
pub fn scan_library(
    library: &Path,
    dev_mode: bool,
    show_hidden: bool,
    root_overrides: &BTreeMap<String, String>,
) -> Result<Vec<ModPackage>> {
    if !library.exists() {
        return Ok(Vec::new());
    }
    let mut candidates = Vec::new();
    for ent in fs::read_dir(library).with_context(|| format!("reading library {}", library.display()))? {
        let ent = ent?;
        let meta = ent.metadata()?;
        let name = ent.file_name().to_string_lossy().to_string();
        if !show_hidden && (util::is_hidden(&meta) || util::name_is_hidden(&name)) {
            continue;
        }
        if meta.is_dir() {
            if dev_mode {
                candidates.push((ent.path(), true));
            }
        } else if let Some(ext) = ent.path().extension().and_then(|e| e.to_str()) {
            if ARCHIVE_EXTS.iter().any(|x| ext.eq_ignore_ascii_case(x)) {
                candidates.push((ent.path(), false));
            }
        }
    }
    let mut pkgs: Vec<ModPackage> = candidates
        .par_iter()
        .map(|(p, is_dir)| {
            let r = if *is_dir {
                load_dir(p, library, show_hidden)
            } else {
                let ident = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
                load_archive(p, library, root_overrides.get(&ident).map(String::as_str))
            };
            r.unwrap_or_else(|e| {
                let ident = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
                let kind = if *is_dir { SourceKind::Directory } else { SourceKind::Archive };
                let mut m = ModPackage::empty(ident, p.clone(), kind);
                m.error = Some(format!("{e:#}"));
                m
            })
        })
        .collect();
    pkgs.sort_by_key(|p| p.identity.to_lowercase());
    Ok(pkgs)
}

/// Load a folder package: the folder itself mirrors the target tree.
pub fn load_dir(dir: &Path, library: &Path, show_hidden: bool) -> Result<ModPackage> {
    let ident = dir.file_name().unwrap_or_default().to_string_lossy().to_string();
    let mut m = ModPackage::empty(ident, dir.to_path_buf(), SourceKind::Directory);
    for f in util::walk_files(dir, show_hidden)? {
        m.install_size += f.size;
        m.entries.push(Entry { rel: f.rel, size: f.size, zip_index: None });
    }
    m.disk_size = m.install_size;
    load_sidecars(&mut m, library);
    Ok(m)
}

/// Load an archive package (OMM `.ozp`, or any `.zip`).
pub fn load_archive(path: &Path, library: &Path, root_override: Option<&str>) -> Result<ModPackage> {
    let ident = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let mut m = ModPackage::empty(ident, path.to_path_buf(), SourceKind::Archive);
    m.disk_size = fs::metadata(path)?.len();
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut ar = zip::ZipArchive::new(BufReader::new(file)).with_context(|| format!("reading archive {}", path.display()))?;

    // Gather (normalised name, is_dir, size, index).
    let mut files: Vec<(String, u64, usize)> = Vec::with_capacity(ar.len());
    let mut def_index = None;
    let mut readme_index = None;
    for i in 0..ar.len() {
        let e = ar.by_index_data(i)?;
        let raw = e.name()?.to_string();
        let Some(rel) = norm_rel(&raw) else { continue };
        if e.is_dir() {
            continue;
        }
        if !rel.contains('/') {
            if rel.eq_ignore_ascii_case(DEF_FILE) {
                def_index = Some(i);
                continue;
            }
            if rel.eq_ignore_ascii_case("readme.txt") {
                readme_index = Some(i);
            }
        }
        files.push((rel, e.size(), i));
    }

    let mut prefix: Option<String> = None;
    if let Some(i) = def_index {
        let mut xml = String::new();
        ar.by_index(i)?.read_to_string(&mut xml)?;
        m.has_definition = true;
        if let Some(inst) = xml_first(&xml, "install") {
            let inst = xml_text(&inst);
            if let Some(n) = norm_rel(&inst) {
                prefix = Some(format!("{n}/"));
            }
        }
        if let Some(d) = xml_first(&xml, "description") {
            m.description = xml_text(&d).replace("\r\n", "\n");
        }
        if let Some(c) = xml_first(&xml, "category") {
            m.category = xml_text(&c);
        }
        if let Some(deps) = xml_first(&xml, "dependencies") {
            m.dependencies = xml_all(&deps, "ident").iter().map(|s| xml_text(s)).filter(|s| !s.is_empty()).collect();
        }
        if let Some(t) = xml_first(&xml, "thumbnail") {
            m.thumbnail = decode_data_uri(&xml_text(&t));
        }
    } else if let Some(i) = readme_index {
        let mut s = String::new();
        if ar.by_index(i)?.read_to_string(&mut s).is_ok() {
            m.description = s.replace("\r\n", "\n");
        }
    }

    // Candidate roots: follow the chain of single top-level folders.
    let mut cands = vec![String::new()];
    let mut cur = String::new();
    loop {
        let mut tops: HashSet<String> = HashSet::new();
        let mut has_loose_file = false;
        for (rel, _, _) in &files {
            let Some(rest) = rel.strip_prefix(&cur) else { continue };
            if cur.is_empty() && !rest.contains('/') && rest.eq_ignore_ascii_case("readme.txt") {
                continue;
            }
            match rest.split_once('/') {
                Some((top, _)) => {
                    tops.insert(top.to_string());
                }
                None => has_loose_file = true,
            }
        }
        if has_loose_file || tops.len() != 1 {
            break;
        }
        cur = format!("{cur}{}/", tops.into_iter().next().unwrap());
        cands.push(cur.clone());
        if cands.len() > 8 {
            break;
        }
    }
    m.root_candidates = cands;

    let prefix = match (root_override, prefix) {
        (Some(o), _) => o.to_string(),
        (None, Some(p)) => p,
        (None, None) => {
            // OMM / JSGME legacy rule: a single top folder named like the package is the root.
            let first = m.root_candidates.get(1).cloned().unwrap_or_default();
            let top = first.trim_end_matches('/');
            let matches_name = |s: &str| {
                let s = s.to_lowercase().replace(' ', "_");
                s == m.identity.to_lowercase().replace(' ', "_") || s == m.core.to_lowercase().replace(' ', "_")
            };
            if !top.is_empty() && matches_name(top) { first } else { String::new() }
        }
    };
    m.root_prefix = prefix.clone();
    let plow = prefix.to_lowercase();
    for (rel, size, idx) in files {
        if !rel.to_lowercase().starts_with(&plow) {
            continue;
        }
        let inner = &rel[prefix.len()..];
        if inner.is_empty() {
            continue;
        }
        if prefix.is_empty() && !m.has_definition && inner.eq_ignore_ascii_case("readme.txt") && readme_index == Some(idx) {
            // A loose readme at the root of a legacy archive is documentation, not a game file.
            if m.root_candidates.len() > 1 {
                continue;
            }
        }
        m.install_size += size;
        m.entries.push(Entry { rel: inner.to_string(), size, zip_index: Some(idx) });
    }
    if m.entries.is_empty() {
        bail!("archive has no files under install root '{}'", prefix);
    }
    load_sidecars(&mut m, library);
    Ok(m)
}

/// OMM developer-mode sidecar files next to a package: description, thumbnail, dependencies.
fn load_sidecars(m: &mut ModPackage, library: &Path) {
    let names = [m.identity.clone(), m.core.clone()];
    if m.description.is_empty() {
        'd: for n in &names {
            for ext in ["md", "txt"] {
                if let Ok(s) = fs::read_to_string(library.join(format!("{n}.{ext}"))) {
                    m.description = s.replace("\r\n", "\n");
                    break 'd;
                }
            }
        }
    }
    if m.thumbnail.is_none() {
        't: for n in &names {
            for ext in ["png", "jpg", "jpeg", "gif", "bmp"] {
                if let Ok(b) = fs::read(library.join(format!("{n}.{ext}"))) {
                    m.thumbnail = Some(b);
                    break 't;
                }
            }
        }
    }
    if m.dependencies.is_empty() {
        'p: for n in &names {
            for ext in ["dep", "req"] {
                if let Ok(s) = fs::read_to_string(library.join(format!("{n}.{ext}"))) {
                    m.dependencies = s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect();
                    break 'p;
                }
            }
        }
    }
    if m.category.is_empty() {
        for n in &names {
            if let Ok(s) = fs::read_to_string(library.join(format!("{n}.cat"))) {
                m.category = s.trim().to_string();
                break;
            }
        }
    }
}

/// Find the package satisfying a dependency reference.
/// `Name_v1.2` matches the same core name at version >= 1.2 (highest wins); `Name` matches any version.
pub fn resolve_dependency<'a>(dep: &str, pkgs: impl Iterator<Item = &'a ModPackage>) -> Option<&'a ModPackage> {
    let (core, ver) = parse_identity(dep);
    let core_l = core.to_lowercase();
    let mut best: Option<&ModPackage> = None;
    for p in pkgs {
        if p.error.is_some() {
            continue;
        }
        if p.identity.eq_ignore_ascii_case(dep) {
            return Some(p);
        }
        if p.core.to_lowercase() != core_l {
            continue;
        }
        if let (Some(req), Some(have)) = (&ver, &p.version) {
            if have < req {
                continue;
            }
        } else if ver.is_some() {
            continue;
        }
        if best.is_none_or(|b| p.version > b.version) {
            best = Some(p);
        }
    }
    best
}
