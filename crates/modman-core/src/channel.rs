//! A channel ties one target folder (the game folder) to a mod library and a backup store.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::package::{self, ModPackage};
use crate::repo::RepoRef;
use crate::util;

pub const CHANNEL_FILE: &str = "channel.json";
pub const MANIFEST_FILE: &str = "manifest.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DeployMode {
    /// Pick the best method per install: hard links when the library and the target share a
    /// drive, otherwise symbolic links when Windows allows them, otherwise copying.
    #[default]
    Auto,
    /// Copy files into the target (safest).
    Copy,
    /// Hard-link folder-package files into the target when on the same volume (instant, no extra
    /// disk space). Falls back to copying. Archives are always extracted.
    HardLink,
    /// Symbolic-link folder-package files into the target (instant, works across drives). Needs
    /// Windows Developer Mode or admin rights. Falls back to copying. Archives are always extracted.
    Symlink,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Preset {
    pub name: String,
    /// Identities in install order.
    pub mods: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelConfig {
    pub name: String,
    /// Folder the mods are installed into (e.g. the game root, or Saved Games\DCS).
    pub target: PathBuf,
    /// Custom library folder; default `<channel>/Library`.
    pub library: Option<PathBuf>,
    /// Custom backup folder; default `<channel>/Backup`.
    pub backup: Option<PathBuf>,
    /// Treat folders in the library as packages.
    pub dev_mode: bool,
    pub show_hidden: bool,
    pub deploy_mode: DeployMode,
    /// When uninstalling a mod that sits under other mods, re-install those mods afterwards.
    pub restack: bool,
    /// Remove dependencies that were pulled in automatically once nothing needs them.
    pub clean_unused_deps: bool,
    pub warn_overlaps: bool,
    pub warn_extra_install: bool,
    pub warn_missing_deps: bool,
    pub warn_extra_uninstall: bool,
    /// Hash installed files (xxh3) for deep verification. Slower installs.
    pub hash_on_install: bool,
    /// Worker threads for extraction/copy; 0 = automatic.
    pub threads: usize,
    /// Per-package override of the folder inside an archive that maps to the target root.
    pub root_overrides: BTreeMap<String, String>,
    pub presets: Vec<Preset>,
    pub repositories: Vec<RepoRef>,
    /// On upgrade from a repository, keep the old package renamed `.old` instead of deleting it.
    pub upgrade_keep_old: bool,
    /// The user dismissed the "use hard links, they are on the same drive" suggestion.
    pub hardlink_hint_dismissed: bool,
}

impl Default for ChannelConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            target: PathBuf::new(),
            library: None,
            backup: None,
            dev_mode: true,
            show_hidden: false,
            deploy_mode: DeployMode::Auto,
            restack: true,
            clean_unused_deps: false,
            warn_overlaps: true,
            warn_extra_install: true,
            warn_missing_deps: true,
            warn_extra_uninstall: true,
            hash_on_install: false,
            threads: 0,
            root_overrides: BTreeMap::new(),
            presets: Vec::new(),
            repositories: Vec::new(),
            upgrade_keep_old: false,
            hardlink_hint_dismissed: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallStatus {
    /// Changes in progress; if found at startup the install is rolled back.
    Installing,
    Installed,
    /// Uninstall in progress; if found at startup the uninstall is completed.
    Uninstalling,
}

/// The method `mode` really uses for folder mods kept in `library` and installed into `target`.
pub fn effective_deploy(mode: DeployMode, library: &Path, target: &Path, can_symlink: bool) -> DeployMode {
    let same = util::same_drive(library, target);
    match mode {
        DeployMode::Auto if same => DeployMode::HardLink,
        DeployMode::Auto if can_symlink => DeployMode::Symlink,
        DeployMode::Auto => DeployMode::Copy,
        DeployMode::HardLink if !same => DeployMode::Copy,
        DeployMode::Symlink if !can_symlink => DeployMode::Copy,
        m => m,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRecord {
    pub path: String,
    /// The target already had a file here; the original is kept in the backup store.
    pub backed_up: bool,
    /// Size and modification time after install, used to detect later changes (e.g. game updates).
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub mtime: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<u64>,
    /// Installed as a symbolic link to the file in the library (not a copy).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub link: bool,
}

/// Record of one installed package; it doubles as the crash-recovery journal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallManifest {
    pub identity: String,
    pub source: PathBuf,
    /// Install sequence number: higher = installed later (sits on top).
    pub order: u64,
    pub installed_at: u64,
    pub status: InstallStatus,
    /// Installed automatically to satisfy another package's dependency.
    #[serde(default)]
    pub as_dependency: bool,
    #[serde(default)]
    pub dependencies: Vec<String>,
    pub files: Vec<FileRecord>,
    /// Folders created by this install, removed again on uninstall if empty.
    pub created_dirs: Vec<String>,
    #[serde(default)]
    pub install_size: u64,
}

impl InstallManifest {
    pub fn keys(&self) -> HashSet<String> {
        self.files.iter().map(|f| util::key(&f.path)).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModStatus {
    Installed,
    /// Installed, but some of its files were overwritten by a mod installed later.
    InstalledCovered,
    NotInstalled,
    /// Not installed; installing would overwrite files of installed mods.
    WouldOverlap,
    MissingDeps,
    /// Installed but the package is no longer in the library.
    SourceMissing,
    Error,
}

impl ModStatus {
    pub fn label(&self) -> &'static str {
        match self {
            ModStatus::Installed => "Installed",
            ModStatus::InstalledCovered => "Installed (partly overwritten)",
            ModStatus::NotInstalled => "Not installed",
            ModStatus::WouldOverlap => "Overlaps installed",
            ModStatus::MissingDeps => "Missing dependency",
            ModStatus::SourceMissing => "Installed (package gone)",
            ModStatus::Error => "Error",
        }
    }

    pub fn is_installed(&self) -> bool {
        matches!(self, ModStatus::Installed | ModStatus::InstalledCovered | ModStatus::SourceMissing)
    }
}

/// One line of the library view: a package, an installed mod, or both.
#[derive(Debug, Clone)]
pub struct Row {
    pub identity: String,
    pub name: String,
    pub version: String,
    pub category: String,
    pub size: u64,
    pub status: ModStatus,
    pub package: Option<usize>,
    pub installed: Option<usize>,
    /// Install order when installed.
    pub order: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct Channel {
    pub dir: PathBuf,
    pub cfg: ChannelConfig,
    pub packages: Vec<ModPackage>,
    /// Installed mods, sorted by install order.
    pub installed: Vec<InstallManifest>,
}

impl Channel {
    /// Create a new channel folder.
    pub fn create(dir: &Path, name: &str, target: &Path) -> Result<Channel> {
        if dir.join(CHANNEL_FILE).exists() {
            bail!("a channel already exists in {}", dir.display());
        }
        fs::create_dir_all(dir)?;
        let cfg = ChannelConfig { name: name.to_string(), target: target.to_path_buf(), ..Default::default() };
        let ch = Channel { dir: dir.to_path_buf(), cfg, packages: Vec::new(), installed: Vec::new() };
        fs::create_dir_all(ch.library_dir())?;
        fs::create_dir_all(ch.backup_dir())?;
        ch.save()?;
        Ok(ch)
    }

    /// Open a channel and load its library and install state (without crash recovery; call
    /// [`crate::ops::recover`] for that).
    pub fn open(dir: &Path) -> Result<Channel> {
        let cfg: ChannelConfig = util::read_json(&dir.join(CHANNEL_FILE))?;
        let mut ch = Channel { dir: dir.to_path_buf(), cfg, packages: Vec::new(), installed: Vec::new() };
        ch.refresh()?;
        Ok(ch)
    }

    pub fn save(&self) -> Result<()> {
        util::write_json_atomic(&self.dir.join(CHANNEL_FILE), &self.cfg)
    }

    pub fn library_dir(&self) -> PathBuf {
        self.cfg.library.clone().unwrap_or_else(|| self.dir.join("Library"))
    }

    pub fn backup_dir(&self) -> PathBuf {
        self.cfg.backup.clone().unwrap_or_else(|| self.dir.join("Backup"))
    }

    pub fn store_dir(&self, identity: &str) -> PathBuf {
        self.backup_dir().join(util::safe_name(identity))
    }

    /// True when the library and the target folder are on the same drive, so folder mods could be
    /// hard-linked instead of copied.
    pub fn same_drive(&self) -> bool {
        util::same_drive(&self.library_dir(), &self.cfg.target)
    }

    /// The method an install will really use for folder mods, given the drives and what Windows allows.
    pub fn effective_deploy(&self, can_symlink: bool) -> DeployMode {
        effective_deploy(self.cfg.deploy_mode, &self.library_dir(), &self.cfg.target, can_symlink)
    }

    pub fn threads(&self) -> usize {
        if self.cfg.threads > 0 {
            self.cfg.threads
        } else {
            std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8)
        }
    }

    pub fn refresh(&mut self) -> Result<()> {
        self.refresh_library()?;
        self.refresh_installed()
    }

    pub fn refresh_library(&mut self) -> Result<()> {
        self.packages = package::scan_library(&self.library_dir(), self.cfg.dev_mode, self.cfg.show_hidden, &self.cfg.root_overrides)?;
        Ok(())
    }

    pub fn refresh_installed(&mut self) -> Result<()> {
        let mut v = Vec::new();
        let bdir = self.backup_dir();
        if bdir.exists() {
            for ent in fs::read_dir(&bdir).with_context(|| format!("reading {}", bdir.display()))? {
                let ent = ent?;
                let mf = ent.path().join(MANIFEST_FILE);
                if mf.exists() {
                    match util::read_json::<InstallManifest>(&mf) {
                        Ok(m) => v.push(m),
                        Err(e) => eprintln!("skipping broken manifest {}: {e:#}", mf.display()),
                    }
                }
            }
        }
        v.sort_by_key(|m| m.order);
        self.installed = v;
        Ok(())
    }

    pub fn package(&self, identity: &str) -> Option<&ModPackage> {
        self.packages.iter().find(|p| p.identity.eq_ignore_ascii_case(identity))
    }

    pub fn manifest(&self, identity: &str) -> Option<&InstallManifest> {
        self.installed.iter().find(|m| m.identity.eq_ignore_ascii_case(identity))
    }

    pub fn is_installed(&self, identity: &str) -> bool {
        self.manifest(identity).is_some()
    }

    pub fn next_order(&self) -> u64 {
        self.installed.iter().map(|m| m.order).max().unwrap_or(0) + 1
    }

    /// For each installed file (lower-case key), the identity of the mod whose version is live.
    pub fn owners(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for m in &self.installed {
            for f in &m.files {
                map.insert(util::key(&f.path), m.identity.clone());
            }
        }
        map
    }

    /// Resolve a dependency reference against the library, falling back to installed mods.
    pub fn resolve_dep(&self, dep: &str) -> Option<String> {
        if let Some(p) = package::resolve_dependency(dep, self.packages.iter()) {
            return Some(p.identity.clone());
        }
        let (core, _) = crate::textfmt::parse_identity(dep);
        self.installed
            .iter()
            .find(|m| m.identity.eq_ignore_ascii_case(dep) || crate::textfmt::parse_identity(&m.identity).0.eq_ignore_ascii_case(&core))
            .map(|m| m.identity.clone())
    }

    /// Build the library view.
    pub fn rows(&self) -> Vec<Row> {
        let owners = self.owners();
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for (pi, p) in self.packages.iter().enumerate() {
            let inst = self.installed.iter().position(|m| m.identity.eq_ignore_ascii_case(&p.identity));
            let status = if let Some(ii) = inst {
                let m = &self.installed[ii];
                if m.files.iter().any(|f| owners.get(&util::key(&f.path)).is_some_and(|o| o != &m.identity)) {
                    ModStatus::InstalledCovered
                } else {
                    ModStatus::Installed
                }
            } else if p.error.is_some() {
                ModStatus::Error
            } else if p.dependencies.iter().any(|d| self.resolve_dep(d).is_none()) {
                ModStatus::MissingDeps
            } else if p.entries.iter().any(|e| owners.contains_key(&util::key(&e.rel))) {
                ModStatus::WouldOverlap
            } else {
                ModStatus::NotInstalled
            };
            seen.insert(p.identity.to_lowercase());
            rows.push(Row {
                identity: p.identity.clone(),
                name: p.display_name(),
                version: p.version_string(),
                category: p.category.clone(),
                size: p.install_size,
                status,
                package: Some(pi),
                installed: inst,
                order: inst.map(|i| self.installed[i].order),
            });
        }
        for (ii, m) in self.installed.iter().enumerate() {
            if seen.contains(&m.identity.to_lowercase()) {
                continue;
            }
            let (core, ver) = crate::textfmt::parse_identity(&m.identity);
            rows.push(Row {
                identity: m.identity.clone(),
                name: core.replace('_', " "),
                version: ver.map(|v| v.to_string()).unwrap_or_default(),
                category: String::new(),
                size: m.install_size,
                status: ModStatus::SourceMissing,
                package: None,
                installed: Some(ii),
                order: Some(m.order),
            });
        }
        rows
    }

    /// Every file path provided by more than one package (library or installed), with the
    /// identities providing it. Installed mods are listed in install order.
    pub fn conflicts(&self) -> Vec<(String, Vec<String>)> {
        let mut map: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
        for m in &self.installed {
            for f in &m.files {
                let e = map.entry(util::key(&f.path)).or_insert_with(|| (f.path.clone(), Vec::new()));
                e.1.push(m.identity.clone());
            }
        }
        for p in &self.packages {
            if self.is_installed(&p.identity) {
                continue;
            }
            for f in &p.entries {
                let e = map.entry(util::key(&f.rel)).or_insert_with(|| (f.rel.clone(), Vec::new()));
                if !e.1.contains(&p.identity) {
                    e.1.push(p.identity.clone());
                }
            }
        }
        map.into_values().filter(|(_, v)| v.len() > 1).collect()
    }
}
