//! `modman` — command-line front end, for scripting and batch use.

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use modman_core::ops::{self, Plan};
use modman_core::pack::{self, Compression, PackMeta};
use modman_core::{Channel, Hub, Progress, deploy, repo, util};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Parser)]
#[command(name = "ferrum", version, about = "Ferrum Mod Manager - command line")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a hub folder (one per game).
    NewHub {
        dir: PathBuf,
        #[arg(long)]
        name: String,
    },
    /// Create a channel inside a hub: a target folder + library + backups.
    NewChannel {
        hub: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long)]
        target: PathBuf,
    },
    /// List packages and their status.
    List { channel: PathBuf },
    /// Install packages (dependencies first).
    Install {
        channel: PathBuf,
        ids: Vec<String>,
        #[arg(short, long)]
        yes: bool,
    },
    /// Uninstall packages (mods on top are taken off and put back).
    Uninstall {
        channel: PathBuf,
        ids: Vec<String>,
        #[arg(short, long)]
        yes: bool,
    },
    /// Uninstall everything.
    Reset {
        channel: PathBuf,
        #[arg(short, long)]
        yes: bool,
    },
    /// Check installed files and backups. --deep compares hashes when recorded.
    Verify {
        channel: PathBuf,
        #[arg(long)]
        deep: bool,
    },
    /// Finish or roll back operations interrupted by a crash.
    Recover { channel: PathBuf },
    /// Show files provided by more than one package.
    Conflicts { channel: PathBuf },
    /// Apply a preset (install its mods, uninstall the rest), or save the current state as one.
    Preset {
        channel: PathBuf,
        name: String,
        #[arg(long)]
        save: bool,
        #[arg(short, long)]
        yes: bool,
    },
    /// Build a package from a folder.
    Pack {
        src: PathBuf,
        out: PathBuf,
        #[arg(long)]
        identity: Option<String>,
        #[arg(long, default_value = "")]
        description: String,
        #[arg(long, default_value = "")]
        category: String,
        #[arg(long)]
        dep: Vec<String>,
        #[arg(long)]
        thumbnail: Option<PathBuf>,
        /// store | deflate | zstd
        #[arg(long, default_value = "zstd")]
        method: String,
        #[arg(long, default_value_t = 3)]
        level: i64,
    },
    /// Write a repository index for a folder of packages.
    RepoBuild {
        folder: PathBuf,
        #[arg(long, default_value = "Mods")]
        title: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Show what the channel's repositories offer.
    RepoList { channel: PathBuf },
    /// Download new packages and updates from the channel's repositories.
    RepoSync {
        channel: PathBuf,
        #[arg(long)]
        only_updates: bool,
    },
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

/// Run work on a thread while printing a progress line.
fn with_progress<T: Send + 'static>(f: impl FnOnce(&Progress) -> T + Send + 'static) -> T {
    let p = Arc::new(Progress::new());
    let p2 = p.clone();
    let h = std::thread::spawn(move || f(&p2));
    while !h.is_finished() {
        print_progress(&p);
        std::thread::sleep(Duration::from_millis(200));
    }
    print_progress(&p);
    println!();
    h.join().expect("worker panicked")
}

fn print_progress(p: &Progress) {
    for l in p.drain_log() {
        println!("\r{l:<100}");
    }
    let stage = p.stage();
    let bytes = ["Installing", "Packing", "Downloading", "Copying"].iter().any(|s| stage.starts_with(s));
    let rate = if bytes { format!("{}/s", util::human_size(p.rate() as u64)) } else { String::new() };
    print!("\r{stage:<50} {:>5.1}%  {rate:<12}", p.fraction() * 100.0);
    let _ = std::io::stdout().flush();
}

fn confirm(plan: &Plan, ch: &Channel, yes: bool) -> Result<bool> {
    if plan.is_empty() {
        println!("Nothing to do.");
        return Ok(false);
    }
    println!("Plan:");
    for s in &plan.steps {
        println!("  - {s}");
    }
    let w = plan.warnings(ch);
    for x in &w {
        println!("  ! {x}");
    }
    if yes || w.is_empty() {
        return Ok(true);
    }
    print!("Continue? [y/N] ");
    std::io::stdout().flush()?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(s.trim().eq_ignore_ascii_case("y"))
}

fn open(dir: &PathBuf) -> Result<Channel> {
    let mut ch = Channel::open(dir)?;
    if ch.installed.iter().any(|m| m.status != modman_core::channel::InstallStatus::Installed) {
        for l in ops::recover(&mut ch, &Progress::new())? {
            println!("{l}");
        }
    }
    Ok(ch)
}

fn execute(ch: Channel, plan: Plan) -> Result<()> {
    let report = with_progress(move |p| {
        let mut ch = ch;
        ops::execute(&mut ch, &plan, p)
    });
    for k in &report.kept_changed {
        println!("kept (changed after install): {k}");
    }
    if let Some((s, e)) = report.failed {
        bail!("{s} failed: {e}");
    }
    println!("Done: {} step(s).", report.done.len());
    Ok(())
}

fn run() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::NewHub { dir, name } => {
            Hub::create(&dir, &name)?;
            println!("Created hub {name} in {}", dir.display());
        }
        Cmd::NewChannel { hub, name, target } => {
            let mut h = Hub::open(&hub)?;
            let ch = h.add_channel(&name, &target)?;
            println!("Created channel in {}\n  library: {}\n  backups: {}", ch.dir.display(), ch.library_dir().display(), ch.backup_dir().display());
        }
        Cmd::List { channel } => {
            let ch = open(&channel)?;
            println!("{:<44} {:<10} {:<12} {:>11}  Status", "Package", "Version", "Category", "Size");
            for r in ch.rows() {
                println!("{:<44} {:<10} {:<12} {:>11}  {}", r.identity, r.version, r.category, util::human_size(r.size), r.status.label());
            }
        }
        Cmd::Install { channel, ids, yes } => {
            let ch = open(&channel)?;
            for id in &ids {
                if ch.package(id).is_none() && !ch.is_installed(id) {
                    bail!("{id} is not in the library");
                }
            }
            let plan = ops::plan_install(&ch, &ids);
            if confirm(&plan, &ch, yes)? {
                execute(ch, plan)?;
            }
        }
        Cmd::Uninstall { channel, ids, yes } => {
            let ch = open(&channel)?;
            let plan = ops::plan_uninstall(&ch, &ids);
            if confirm(&plan, &ch, yes)? {
                execute(ch, plan)?;
            }
        }
        Cmd::Reset { channel, yes } => {
            let ch = open(&channel)?;
            let ids: Vec<String> = ch.installed.iter().map(|m| m.identity.clone()).collect();
            let mut plan = ops::plan_uninstall(&ch, &ids);
            plan.steps.retain(|s| matches!(s, ops::Step::Uninstall(_)));
            if confirm(&plan, &ch, yes)? {
                execute(ch, plan)?;
            }
        }
        Cmd::Verify { channel, deep } => {
            let ch = open(&channel)?;
            let issues = with_progress(move |p| deploy::verify(&ch, deep, p));
            if issues.is_empty() {
                println!("All installed files are intact.");
            } else {
                for i in &issues {
                    println!("{i}");
                }
                bail!("{} issue(s) found", issues.len());
            }
        }
        Cmd::Recover { channel } => {
            let mut ch = Channel::open(&channel)?;
            let done = ops::recover(&mut ch, &Progress::new())?;
            if done.is_empty() {
                println!("Nothing to recover.");
            }
            for l in done {
                println!("{l}");
            }
        }
        Cmd::Conflicts { channel } => {
            let ch = open(&channel)?;
            for (path, ids) in ch.conflicts() {
                println!("{path}\n    {}", ids.join("  <  "));
            }
        }
        Cmd::Preset { channel, name, save, yes } => {
            let mut ch = open(&channel)?;
            if save {
                let mods: Vec<String> = ch.installed.iter().filter(|m| !m.as_dependency).map(|m| m.identity.clone()).collect();
                ch.cfg.presets.retain(|p| p.name != name);
                ch.cfg.presets.push(modman_core::Preset { name: name.clone(), mods });
                ch.save()?;
                println!("Saved preset {name}.");
            } else {
                let Some(p) = ch.cfg.presets.iter().find(|p| p.name.eq_ignore_ascii_case(&name)).cloned() else {
                    bail!("no preset named {name}");
                };
                let plan = ops::plan_preset(&ch, &p.mods);
                if confirm(&plan, &ch, yes)? {
                    execute(ch, plan)?;
                }
            }
        }
        Cmd::Pack { src, out, identity, description, category, dep, thumbnail, method, level } => {
            let identity = identity.unwrap_or_else(|| out.file_stem().unwrap_or_default().to_string_lossy().to_string());
            let comp = match method.to_ascii_lowercase().as_str() {
                "store" => Compression::Store,
                "deflate" => Compression::Deflate(level),
                "zstd" => Compression::Zstd(level),
                m => bail!("unknown method {m}"),
            };
            let meta = PackMeta { identity, description, category, dependencies: dep, thumbnail };
            with_progress(move |p| pack::create_package(&src, &out, &meta, comp, p))?;
        }
        Cmd::RepoBuild { folder, title, out } => {
            let out = out.unwrap_or_else(|| folder.join("repository.json"));
            let f2 = folder.clone();
            let idx = with_progress(move |p| repo::build_index(&f2, &title, p))?;
            util::write_json_atomic(&out, &idx)?;
            println!("Wrote {} ({} packages). Upload it next to the packages.", out.display(), idx.mods.len());
        }
        Cmd::RepoList { channel } => {
            let ch = open(&channel)?;
            for row in remote_rows(&ch) {
                println!("{:<44} {:>11}  {}", row.item.identity, util::human_size(row.item.size), row.status.label());
            }
        }
        Cmd::RepoSync { channel, only_updates } => {
            let ch = open(&channel)?;
            let rows: Vec<_> = remote_rows(&ch)
                .into_iter()
                .filter(|r| r.status == repo::RemoteStatus::Upgrade || (!only_updates && r.status == repo::RemoteStatus::New))
                .collect();
            if rows.is_empty() {
                println!("Library is up to date.");
            }
            for row in rows {
                let c = ch.clone();
                with_progress(move |p| repo::download_into_library(&c, &row, p))?;
            }
        }
    }
    Ok(())
}

fn remote_rows(ch: &Channel) -> Vec<repo::RemoteRow> {
    let mut idx = Vec::new();
    for r in ch.cfg.repositories.iter().filter(|r| r.enabled) {
        match repo::fetch_index(&r.url) {
            Ok(i) => idx.push((r.url.clone(), i)),
            Err(e) => eprintln!("{}: {e:#}", r.url),
        }
    }
    repo::compare(ch, &idx)
}
