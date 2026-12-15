//! Installing and restoring one package, with a journal that survives crashes.
//!
//! Install order of operations:
//! 1. Write the manifest (status `Installing`) listing every file and whether an original exists.
//! 2. Move originals into the backup store (a rename on the same volume: instant for any size).
//! 3. Extract / copy the package files in parallel.
//! 4. Record size + mtime (+ optional xxh3) and mark the manifest `Installed`.
//!
//! If anything fails or is cancelled, or the program dies, the manifest is enough to put every
//! original back. Uninstall uses the same restore routine.

use anyhow::{Context, Result, anyhow, bail};
use rayon::prelude::*;
use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::channel::{Channel, DeployMode, FileRecord, InstallManifest, InstallStatus, MANIFEST_FILE};
use crate::package::{ModPackage, SourceKind};
use crate::progress::Progress;
use crate::util::{self, join_rel};

const FILES_DIR: &str = "files";

/// Install one package on top of whatever is in the target.
pub fn install(ch: &Channel, pkg: &ModPackage, order: u64, as_dependency: bool, progress: &Progress) -> Result<InstallManifest> {
    if let Some(e) = &pkg.error {
        bail!("{}: {e}", pkg.identity);
    }
    if ch.is_installed(&pkg.identity) {
        bail!("{} is already installed", pkg.identity);
    }
    let target = ch.cfg.target.clone();
    if !target.is_dir() {
        bail!("target folder {} does not exist", target.display());
    }
    let store = ch.store_dir(&pkg.identity);
    if store.join(MANIFEST_FILE).exists() {
        bail!("backup data for {} already exists in {}", pkg.identity, store.display());
    }
    fs::create_dir_all(store.join(FILES_DIR))?;

    // ---- plan
    progress.begin(format!("Planning {}", pkg.identity), pkg.entries.len() as u64);
    let mut files = Vec::with_capacity(pkg.entries.len());
    let mut dirs: BTreeSet<String> = BTreeSet::new();
    let mut seen = HashSet::new();
    for e in &pkg.entries {
        if !seen.insert(util::key(&e.rel)) {
            continue; // duplicate names inside an archive: first one wins
        }
        let t = join_rel(&target, &e.rel);
        let existed = match fs::symlink_metadata(&t) {
            Ok(m) if m.is_dir() => bail!("{} is a folder in the target but a file in {}", e.rel, pkg.identity),
            Ok(_) => true,
            Err(_) => false,
        };
        for a in util::ancestors(&e.rel) {
            dirs.insert(a);
        }
        files.push(FileRecord { path: e.rel.clone(), backed_up: existed, size: 0, mtime: 0, hash: None, link: false });
    }
    // Folders that do not exist yet are ours to remove later (shallowest first).
    let mut created_dirs: Vec<String> = dirs.into_iter().filter(|d| !join_rel(&target, d).exists()).collect();
    created_dirs.sort_by_key(|d| d.matches('/').count());

    let mut manifest = InstallManifest {
        identity: pkg.identity.clone(),
        source: pkg.source.clone(),
        order,
        installed_at: util::now_secs(),
        status: InstallStatus::Installing,
        as_dependency,
        dependencies: pkg.dependencies.clone(),
        files,
        created_dirs,
        install_size: pkg.install_size,
    };
    util::write_json_atomic(&store.join(MANIFEST_FILE), &manifest)?;

    let result = (|| -> Result<()> {
        // ---- back up originals
        let to_backup: Vec<&FileRecord> = manifest.files.iter().filter(|f| f.backed_up).collect();
        progress.begin(format!("Backing up originals for {}", pkg.identity), to_backup.len() as u64);
        for f in to_backup {
            if progress.is_cancelled() {
                bail!("cancelled");
            }
            util::move_file(&join_rel(&target, &f.path), &join_rel(&store.join(FILES_DIR), &f.path))
                .with_context(|| format!("backing up {}", f.path))?;
            progress.add(1);
        }
        for d in &manifest.created_dirs {
            fs::create_dir_all(join_rel(&target, d))?;
        }
        // ---- deploy
        progress.begin(format!("Installing {}", pkg.identity), pkg.install_size);
        let results = deploy_files(ch, pkg, &manifest.files, &target, progress)?;
        for (rec, (_, hash)) in manifest.files.iter_mut().zip(results) {
            let t = join_rel(&target, &rec.path);
            if fs::symlink_metadata(&t)?.file_type().is_symlink() {
                // A link: its own timestamps mean nothing; it is "unchanged" as long as it is still a link.
                rec.link = true;
                rec.size = fs::metadata(&t)?.len();
                rec.mtime = 0;
            } else {
                let meta = fs::metadata(&t)?;
                rec.size = meta.len();
                rec.mtime = util::mtime_nanos(&meta);
            }
            rec.hash = hash;
        }
        Ok(())
    })();

    match result {
        Ok(()) => {
            manifest.status = InstallStatus::Installed;
            util::write_json_atomic(&store.join(MANIFEST_FILE), &manifest)?;
            progress.log(format!("Installed {} ({} files)", pkg.identity, manifest.files.len()));
            Ok(manifest)
        }
        Err(e) => {
            progress.log(format!("Install of {} failed: {e:#}. Rolling back.", pkg.identity));
            let rb = restore(&target, &store, &manifest, false, progress);
            match rb {
                Ok(_) => Err(e),
                Err(e2) => Err(anyhow!("{e:#}; rollback also failed: {e2:#}")),
            }
        }
    }
}

/// Write every file of the package into the target, in parallel. Returns (size, hash) per record.
fn deploy_files(ch: &Channel, pkg: &ModPackage, records: &[FileRecord], target: &Path, progress: &Progress) -> Result<Vec<(u64, Option<u64>)>> {
    let hash = ch.cfg.hash_on_install;
    let pool = rayon::ThreadPoolBuilder::new().num_threads(ch.threads()).build()?;
    // Map record -> entry.
    let by_key: std::collections::HashMap<String, &crate::package::Entry> = pkg.entries.iter().map(|e| (util::key(&e.rel), e)).collect();
    let jobs: Vec<(usize, &crate::package::Entry)> = records
        .iter()
        .enumerate()
        .map(|(i, r)| (i, *by_key.get(&util::key(&r.path)).expect("record from package")))
        .collect();
    let out: Mutex<Vec<(u64, Option<u64>)>> = Mutex::new(vec![(0, None); records.len()]);

    match pkg.kind {
        SourceKind::Directory => {
            let mode = if hash { DeployMode::Copy } else { ch.effective_deploy(ch.cfg.deploy_mode != DeployMode::Copy && util::can_symlink()) };
            let hardlink = mode == DeployMode::HardLink;
            let symlink = mode == DeployMode::Symlink;
            let source = std::path::absolute(&pkg.source).unwrap_or_else(|_| pkg.source.clone());
            pool.install(|| {
                jobs.par_iter().try_for_each(|(i, e)| -> Result<()> {
                    let src = join_rel(&source, &e.rel);
                    let dst = join_rel(target, &e.rel);
                    let linked = (hardlink && fs::hard_link(&src, &dst).is_ok()) || (symlink && util::symlink_file(&src, &dst).is_ok());
                    let r = if linked {
                        progress.add(e.size);
                        (e.size, None)
                    } else {
                        util::copy_file(&src, &dst, progress, hash)?
                    };
                    out.lock().unwrap()[*i] = r;
                    Ok(())
                })
            })?;
        }
        SourceKind::Archive => {
            // Split into balanced chunks; each worker opens its own handle on the archive.
            let n = ch.threads().min(jobs.len().max(1));
            let mut sorted = jobs.clone();
            sorted.sort_by(|a, b| b.1.size.cmp(&a.1.size));
            let mut chunks: Vec<(u64, Vec<(usize, &crate::package::Entry)>)> = vec![(0, Vec::new()); n];
            for j in sorted {
                let c = chunks.iter_mut().min_by_key(|c| c.0).unwrap();
                c.0 += j.1.size;
                c.1.push(j);
            }
            for c in &mut chunks {
                c.1.sort_by_key(|(_, e)| e.zip_index); // read sequentially within the archive
            }
            pool.install(|| {
                chunks.par_iter().try_for_each(|(_, chunk)| -> Result<()> {
                    if chunk.is_empty() {
                        return Ok(());
                    }
                    let f = File::open(&pkg.source).with_context(|| format!("opening {}", pkg.source.display()))?;
                    let mut ar = zip::ZipArchive::new(BufReader::with_capacity(util::COPY_BUF, f))?;
                    for (i, e) in chunk {
                        let mut zf = ar.by_index(e.zip_index.expect("archive entry"))?;
                        let dst = join_rel(target, &e.rel);
                        let r = util::stream_to_file(&mut zf, &dst, progress, hash).with_context(|| format!("extracting {}", e.rel))?;
                        out.lock().unwrap()[*i] = r;
                    }
                    Ok(())
                })
            })?;
        }
    }
    Ok(out.into_inner().unwrap())
}

/// Outcome of restoring one package.
#[derive(Debug, Default)]
pub struct RestoreReport {
    /// Files that changed after install (e.g. a game update); they were left as they are.
    pub kept_changed: Vec<String>,
}

/// Put the target back the way it was before `manifest` was installed, then delete the store.
/// `check_changes`: leave files that were modified after install alone (game updates).
/// Idempotent, so an interrupted uninstall can simply be run again.
pub fn restore(target: &Path, store: &Path, manifest: &InstallManifest, check_changes: bool, progress: &Progress) -> Result<RestoreReport> {
    let mut report = RestoreReport::default();
    let files_dir = store.join(FILES_DIR);
    progress.begin(format!("Restoring {}", manifest.identity), manifest.files.len() as u64);
    for rec in manifest.files.iter().rev() {
        let t = join_rel(target, &rec.path);
        let b = join_rel(&files_dir, &rec.path);
        let changed = check_changes
            && if rec.link {
                // Replaced by a real file (e.g. a game update) = changed.
                fs::symlink_metadata(&t).is_ok_and(|m| !m.file_type().is_symlink())
            } else {
                rec.mtime != 0
                    && match fs::metadata(&t) {
                        Ok(m) => m.len() != rec.size || util::mtime_nanos(&m) != rec.mtime,
                        Err(_) => false,
                    }
            };
        if changed {
            report.kept_changed.push(rec.path.clone());
            if b.exists() {
                util::remove_file_force(&b)?;
            }
        } else if rec.backed_up {
            if b.exists() {
                util::remove_file_force(&t)?;
                util::move_file(&b, &t).with_context(|| format!("restoring {}", rec.path))?;
            }
        } else {
            util::remove_file_force(&t)?;
        }
        progress.add(1);
    }
    for d in manifest.created_dirs.iter().rev() {
        let _ = fs::remove_dir(join_rel(target, d)); // only succeeds when empty
    }
    // Remove the store (its files/ tree is empty now, unless something odd is left).
    remove_store(store)?;
    for p in &report.kept_changed {
        progress.log(format!("  kept {p}: changed after install (game update?)"));
    }
    Ok(report)
}

fn remove_store(store: &Path) -> Result<()> {
    let leftover = util::walk_files(&store.join(FILES_DIR), true).map(|v| v.len()).unwrap_or(0);
    if leftover > 0 {
        // Should not happen; keep the data rather than delete someone's originals.
        let dest = store.with_extension(format!("orphaned-{}", util::now_secs()));
        let _ = fs::remove_file(store.join(MANIFEST_FILE));
        fs::rename(store, &dest)?;
        bail!("{leftover} backup files could not be restored; kept in {}", dest.display());
    }
    fs::remove_dir_all(store).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })?;
    Ok(())
}

/// Uninstall an installed package.
pub fn uninstall(ch: &Channel, identity: &str, progress: &Progress) -> Result<RestoreReport> {
    let mut m = ch.manifest(identity).cloned().ok_or_else(|| anyhow!("{identity} is not installed"))?;
    let store = ch.store_dir(&m.identity);
    let check = m.status == InstallStatus::Installed || m.status == InstallStatus::Uninstalling;
    m.status = InstallStatus::Uninstalling;
    util::write_json_atomic(&store.join(MANIFEST_FILE), &m)?;
    let r = restore(&ch.cfg.target, &store, &m, check, progress)?;
    progress.log(format!("Uninstalled {}", m.identity));
    Ok(r)
}

/// Delete the backup data of an installed mod without restoring anything. For emergencies,
/// e.g. after the game was reinstalled and the originals are stale.
pub fn discard(ch: &Channel, identity: &str) -> Result<()> {
    let store = ch.store_dir(identity);
    fs::remove_dir_all(&store).with_context(|| format!("removing {}", store.display()))
}

#[derive(Debug, Clone)]
pub enum VerifyIssue {
    Missing { identity: String, path: String },
    Modified { identity: String, path: String },
    BackupMissing { identity: String, path: String },
}

impl std::fmt::Display for VerifyIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VerifyIssue::Missing { identity, path } => write!(f, "[{identity}] missing: {path}"),
            VerifyIssue::Modified { identity, path } => write!(f, "[{identity}] modified: {path}"),
            VerifyIssue::BackupMissing { identity, path } => write!(f, "[{identity}] backup of original missing: {path}"),
        }
    }
}

/// Check that installed files are still what we installed and that backups are intact.
/// Only the live (top-most) owner of each file is checked against the target.
pub fn verify(ch: &Channel, deep: bool, progress: &Progress) -> Vec<VerifyIssue> {
    let owners = ch.owners();
    let total: u64 = ch.installed.iter().map(|m| m.files.len() as u64).sum();
    progress.begin("Verifying", total);
    let issues = Mutex::new(Vec::new());
    for m in &ch.installed {
        let store = ch.store_dir(&m.identity).join(FILES_DIR);
        m.files.par_iter().for_each(|rec| {
            progress.add(1);
            if rec.backed_up && !join_rel(&store, &rec.path).exists() {
                issues.lock().unwrap().push(VerifyIssue::BackupMissing { identity: m.identity.clone(), path: rec.path.clone() });
            }
            if owners.get(&util::key(&rec.path)) != Some(&m.identity) {
                return;
            }
            let t = join_rel(&ch.cfg.target, &rec.path);
            if rec.link {
                match fs::symlink_metadata(&t) {
                    Err(_) => issues.lock().unwrap().push(VerifyIssue::Missing { identity: m.identity.clone(), path: rec.path.clone() }),
                    Ok(lm) if !lm.file_type().is_symlink() => issues.lock().unwrap().push(VerifyIssue::Modified { identity: m.identity.clone(), path: rec.path.clone() }),
                    // Link is there, but the file it points to (in the library) is gone.
                    Ok(_) if fs::metadata(&t).is_err() => issues.lock().unwrap().push(VerifyIssue::Missing { identity: m.identity.clone(), path: rec.path.clone() }),
                    Ok(_) => {}
                }
                return;
            }
            match fs::metadata(&t) {
                Err(_) => issues.lock().unwrap().push(VerifyIssue::Missing { identity: m.identity.clone(), path: rec.path.clone() }),
                Ok(meta) => {
                    let mut bad = meta.len() != rec.size || (rec.mtime != 0 && util::mtime_nanos(&meta) != rec.mtime);
                    if !bad && deep {
                        if let Some(h) = rec.hash {
                            bad = util::hash_file(&t).map(|x| x != h).unwrap_or(true);
                        }
                    }
                    if bad {
                        issues.lock().unwrap().push(VerifyIssue::Modified { identity: m.identity.clone(), path: rec.path.clone() });
                    }
                }
            }
        });
    }
    let mut v = issues.into_inner().unwrap();
    v.sort_by_key(|i| i.to_string());
    v
}

/// Path of the stored original of a file (for previews / diagnostics).
pub fn backup_path(ch: &Channel, identity: &str, rel: &str) -> PathBuf {
    join_rel(&ch.store_dir(identity).join(FILES_DIR), rel)
}
