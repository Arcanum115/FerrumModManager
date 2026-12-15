//! The egui application.

use anyhow::Result;
use eframe::egui::{self, Color32, Id, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use modman_core::channel::{ChannelConfig, InstallStatus};
use modman_core::deploy::{self, VerifyIssue};
use modman_core::ops::{self, Plan, RunReport};
use modman_core::pack::{self, Compression, PackMeta};
use modman_core::package::SourceKind;
use modman_core::repo::{self, RemoteRow, RemoteStatus, RepoRef};
use modman_core::{AppSettings, Channel, DeployMode, Hub, ModStatus, Preset, Progress, Row, util};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Library,
    Network,
    Settings,
    Log,
    Dev,
}

/// What the Library tab shows.
#[derive(PartialEq, Clone, Copy)]
enum LibView {
    Mods,
    Presets,
}

/// What the Dev tab shows.
#[derive(PartialEq, Clone, Copy)]
enum DevView {
    Conflicts,
    Pack,
}

#[derive(PartialEq, Clone, Copy)]
enum Show {
    All,
    Installed,
    NotInstalled,
    Problems,
}

#[derive(PartialEq, Clone, Copy)]
enum SortKey {
    Name,
    Version,
    Category,
    Size,
    Status,
    Order,
}

enum JobOut {
    Ops(Channel, RunReport),
    Verify(Vec<VerifyIssue>),
    Message(Result<String>),
    Remote(Vec<RemoteRow>, Vec<String>),
    Recovered(Channel, Result<Vec<String>>),
}

struct Job {
    title: String,
    progress: Arc<Progress>,
    handle: Option<JoinHandle<JobOut>>,
}

enum Dialog {
    Confirm { plan: Plan, warnings: Vec<String> },
    NewHub { game: String, name: String, dir: String },
    NewChannel { name: String, target: String, use_existing: bool, library: String, hardlink: bool },
    Message { title: String, text: String },
    SavePreset { name: String },
    Discard { ids: Vec<String> },
    DeletePackages { ids: Vec<String> },
    /// Two-step channel deletion. `step` 1 = first warning, 2 = last warning.
    DeleteChannel(Box<DeleteChannelInfo>),
    Locations(Box<crate::setup::LocationsForm>),
}

struct DeleteChannelInfo {
    dir: PathBuf,
    name: String,
    step: u8,
    /// Identities of mods still installed (deleting is blocked until they are uninstalled).
    installed: Vec<String>,
    library: PathBuf,
    /// The library lives inside the channel folder, so its mods would be deleted too.
    library_inside: bool,
    library_mods: usize,
    library_bytes: u64,
    target: PathBuf,
}

#[derive(Default)]
struct PackForm {
    src: String,
    identity: String,
    description: String,
    category: String,
    deps: String,
    thumbnail: String,
    method: usize,
    level: i64,
    out_dir: String,
}

pub struct App {
    settings: AppSettings,
    hubs: Vec<Hub>,
    hub: Option<usize>,
    channel: Option<Channel>,
    rows: Vec<Row>,
    marked: BTreeSet<String>,
    /// Last clicked row, the starting point for Shift+click range selection.
    anchor: Option<String>,
    /// Windows lets this program create symbolic links (Developer Mode on, or run as admin).
    can_symlink: bool,
    focus: Option<String>,
    filter: String,
    category: String,
    show: Show,
    sort: SortKey,
    sort_asc: bool,
    tab: Tab,
    lib_view: LibView,
    dev_view: DevView,
    job: Option<Job>,
    log: Vec<String>,
    dialog: Option<Dialog>,
    cfg_edit: Option<ChannelConfig>,
    remote: Vec<RemoteRow>,
    remote_marked: BTreeSet<usize>,
    new_repo: String,
    pack: PackForm,
    verify: Vec<VerifyIssue>,
    conflict_filter: String,
    conflicts: Vec<(String, Vec<String>)>,
    preset_sel: Option<usize>,
    /// Known games found on this PC.
    detected: Vec<crate::games::Detected>,
    /// Channels of the current hub: (folder, display name, target folder).
    chan_list: Vec<(PathBuf, String, PathBuf)>,
}

/// Hover explanation that also shows when the control is greyed out.
pub(crate) trait Tip {
    fn tip(self, text: &str) -> Self;
}

impl Tip for egui::Response {
    fn tip(self, text: &str) -> Self {
        self.on_hover_text(text).on_disabled_hover_text(text)
    }
}

/// Up to this many channels are shown as buttons; more fall back to a dropdown.
const MAX_CHANNEL_BUTTONS: usize = 5;

const GREEN: Color32 = Color32::from_rgb(90, 190, 110);
const YELLOW: Color32 = Color32::from_rgb(210, 190, 80);
const ORANGE: Color32 = Color32::from_rgb(230, 150, 60);
const RED: Color32 = Color32::from_rgb(230, 90, 80);
const GREY: Color32 = Color32::from_rgb(150, 150, 150);

fn status_color(s: ModStatus) -> Color32 {
    match s {
        ModStatus::Installed => GREEN,
        ModStatus::InstalledCovered => YELLOW,
        ModStatus::NotInstalled => GREY,
        ModStatus::WouldOverlap => ORANGE,
        ModStatus::MissingDeps | ModStatus::Error => RED,
        ModStatus::SourceMissing => ORANGE,
    }
}

fn method_name(m: DeployMode) -> &'static str {
    match m {
        DeployMode::HardLink => "hard links",
        DeployMode::Symlink => "symbolic links",
        DeployMode::Copy => "copying",
        DeployMode::Auto => "automatic",
    }
}

fn status_help(s: ModStatus) -> &'static str {
    match s {
        ModStatus::Installed => "This mod is installed and all of its files are in the game.",
        ModStatus::InstalledCovered => "Installed, but a mod installed later replaced some of its files. See Conflicts for details.",
        ModStatus::NotInstalled => "Not installed. Double-click to install.",
        ModStatus::WouldOverlap => "Not installed. Installing it would replace files of a mod that is already installed.",
        ModStatus::MissingDeps => "Needs another mod that is not in your library. Click it to see which one.",
        ModStatus::SourceMissing => "Installed, but its file was removed from the library. You can still uninstall it.",
        ModStatus::Error => "This mod could not be read (damaged or unsupported file). Click it for details.",
    }
}

fn open_in_explorer(p: &Path) {
    let _ = std::process::Command::new("explorer").arg(p).spawn();
}

pub(crate) fn pick_folder(start: &str) -> Option<String> {
    let mut d = rfd::FileDialog::new();
    if !start.is_empty() && Path::new(start).exists() {
        d = d.set_directory(start);
    }
    d.pick_folder().map(|p| p.display().to_string())
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let settings = AppSettings::load();
        crate::games::set_locations(crate::games::Locations {
            documents: settings.documents.clone(),
            saved_games: settings.saved_games.clone(),
            roots: settings.game_roots.clone(),
        });
        cc.egui_ctx.set_theme(if settings.dark_mode { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
        let mut app = App {
            hubs: Vec::new(),
            hub: None,
            channel: None,
            rows: Vec::new(),
            marked: BTreeSet::new(),
            anchor: None,
            can_symlink: util::can_symlink(),
            focus: None,
            filter: String::new(),
            category: String::new(),
            show: Show::All,
            sort: SortKey::Name,
            sort_asc: true,
            tab: Tab::Library,
            lib_view: LibView::Mods,
            dev_view: DevView::Conflicts,
            job: None,
            log: Vec::new(),
            dialog: None,
            cfg_edit: None,
            remote: Vec::new(),
            remote_marked: BTreeSet::new(),
            new_repo: String::new(),
            pack: PackForm { method: 2, level: 3, ..Default::default() },
            verify: Vec::new(),
            conflict_filter: String::new(),
            conflicts: Vec::new(),
            preset_sel: None,
            detected: crate::games::detect_all(),
            chan_list: Vec::new(),
            settings,
        };
        for h in app.settings.hubs.clone() {
            match Hub::open(&h) {
                Ok(hub) => app.hubs.push(hub),
                Err(e) => app.log.push(format!("Could not open hub {}: {e:#}", h.display())),
            }
        }
        let last_hub = app.settings.last_hub.clone();
        let hi = app.hubs.iter().position(|h| Some(&h.dir) == last_hub.as_ref()).or(if app.hubs.is_empty() { None } else { Some(0) });
        if let Some(hi) = hi {
            app.select_hub(hi);
        }
        if !app.settings.locations_done && app.dialog.is_none() {
            app.open_locations(true);
        }
        app
    }

    /// Open the Game locations screen with the saved values.
    fn open_locations(&mut self, first_time: bool) {
        let s = &self.settings;
        self.dialog = Some(Dialog::Locations(Box::new(crate::setup::LocationsForm {
            roots: s.game_roots.iter().map(|p| p.display().to_string()).collect(),
            documents: s.documents.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            saved_games: s.saved_games.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            first_time,
            found: Vec::new(),
            dirty: true,
        })));
    }

    // ------------------------------------------------------------------ state helpers

    fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn save_settings(&mut self) {
        self.settings.hubs = self.hubs.iter().map(|h| h.dir.clone()).collect();
        self.settings.last_hub = self.hub.map(|i| self.hubs[i].dir.clone());
        self.settings.last_channel = self.channel.as_ref().map(|c| c.dir.clone());
        if let Err(e) = self.settings.save() {
            self.log.push(format!("Could not save settings: {e:#}"));
        }
    }

    fn select_hub(&mut self, i: usize) {
        self.hub = Some(i);
        let _ = self.hubs[i].rescan();
        let last = self.settings.last_channel.clone();
        let chans = self.hubs[i].channels.clone();
        let pick = chans.iter().find(|c| Some(*c) == last.as_ref()).or(chans.first()).cloned();
        self.channel = None;
        self.rows.clear();
        self.refresh_chan_list();
        if let Some(c) = pick {
            self.open_channel(&c);
        }
        self.save_settings();
    }

    /// Gather what deleting a channel would affect and open the first warning.
    fn ask_delete_channel(&mut self, dir: &Path) {
        let fallback = dir.file_name().unwrap_or_default().to_string_lossy().to_string();
        let info = match Channel::open(dir) {
            Ok(ch) => {
                let library = ch.library_dir();
                let library_inside = library.starts_with(dir);
                let (mut library_mods, mut library_bytes) = (0, 0);
                if library_inside {
                    library_mods = std::fs::read_dir(&library).map(|rd| rd.filter_map(|e| e.ok()).count()).unwrap_or(0);
                    library_bytes = util::walk_files(&library, true).map(|v| v.iter().map(|w| w.size).sum()).unwrap_or(0);
                }
                DeleteChannelInfo {
                    dir: dir.to_path_buf(),
                    name: if ch.cfg.name.trim().is_empty() { fallback } else { ch.cfg.name.clone() },
                    step: 1,
                    installed: ch.installed.iter().map(|m| m.identity.clone()).collect(),
                    library,
                    library_inside,
                    library_mods,
                    library_bytes,
                    target: ch.cfg.target.clone(),
                }
            }
            Err(_) => DeleteChannelInfo {
                dir: dir.to_path_buf(),
                name: fallback,
                step: 1,
                installed: Vec::new(),
                library: dir.join("Library"),
                library_inside: true,
                library_mods: 0,
                library_bytes: 0,
                target: PathBuf::new(),
            },
        };
        self.dialog = Some(Dialog::DeleteChannel(Box::new(info)));
    }

    /// Delete a channel folder (only after both warnings). Refuses anything that does not look like a channel of this hub.
    fn delete_channel(&mut self, dir: &Path) {
        let in_hub = self.hub.is_some_and(|i| dir.parent() == Some(self.hubs[i].dir.as_path()));
        if !in_hub || !dir.join(modman_core::channel::CHANNEL_FILE).is_file() {
            self.message("Channel not deleted", format!("{} does not look like a channel of this hub, so nothing was deleted.", dir.display()));
            return;
        }
        if self.channel.as_ref().is_some_and(|c| c.dir == dir) {
            self.channel = None;
            self.cfg_edit = None;
            self.rows.clear();
            self.marked.clear();
            self.focus = None;
        }
        let mut r = std::fs::remove_dir_all(dir);
        if r.is_err() {
            // Read-only files block deletion on Windows: clear the flag and try again.
            if let Ok(files) = util::walk_files(dir, true) {
                for w in files {
                    util::clear_readonly(&w.path);
                }
            }
            r = std::fs::remove_dir_all(dir);
        }
        match r {
            Ok(()) => self.log.push(format!("Deleted channel folder {}", dir.display())),
            Err(e) => self.message("Could not delete the channel completely", format!("{}: {e}\nClose any program using files in that folder and try again.", dir.display())),
        }
        self.refresh_chan_list();
        if self.channel.is_none() {
            if let Some(first) = self.chan_list.first().map(|c| c.0.clone()) {
                self.open_channel(&first);
            }
        }
        self.save_settings();
    }

    /// Re-read the names and targets of the current hub's channels.
    fn refresh_chan_list(&mut self) {
        self.chan_list.clear();
        let Some(i) = self.hub else { return };
        let _ = self.hubs[i].rescan();
        for c in &self.hubs[i].channels {
            let cfg = util::read_json::<ChannelConfig>(&c.join(modman_core::channel::CHANNEL_FILE)).ok();
            let name = cfg
                .as_ref()
                .map(|x| x.name.clone())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| c.file_name().unwrap_or_default().to_string_lossy().to_string());
            let target = cfg.map(|x| x.target).unwrap_or_default();
            self.chan_list.push((c.clone(), name, target));
        }
    }

    fn open_channel(&mut self, dir: &Path) {
        self.refresh_chan_list();
        match Channel::open(dir) {
            Ok(ch) => {
                let pending = ch.installed.iter().any(|m| m.status != InstallStatus::Installed);
                self.cfg_edit = Some(ch.cfg.clone());
                self.channel = Some(ch);
                self.marked.clear();
                self.focus = None;
                self.remote.clear();
                self.verify.clear();
                self.preset_sel = None;
                self.rebuild();
                self.save_settings();
                if pending {
                    let mut ch = self.channel.clone().unwrap();
                    self.spawn("Recovering interrupted operation", move |p| {
                        let r = ops::recover(&mut ch, p);
                        JobOut::Recovered(ch, r)
                    });
                }
            }
            Err(e) => self.message("Cannot open channel", format!("{e:#}")),
        }
    }

    fn rebuild(&mut self) {
        if let Some(ch) = &self.channel {
            self.rows = ch.rows();
            self.conflicts = ch.conflicts();
            let ids: BTreeSet<String> = self.rows.iter().map(|r| r.identity.clone()).collect();
            self.marked.retain(|m| ids.contains(m));
        } else {
            self.rows.clear();
            self.conflicts.clear();
        }
        self.sort_rows();
    }

    fn refresh(&mut self) {
        if let Some(ch) = &mut self.channel {
            if let Err(e) = ch.refresh() {
                self.log.push(format!("Refresh failed: {e:#}"));
            }
        }
        self.rebuild();
    }

    fn sort_rows(&mut self) {
        let k = self.sort;
        self.rows.sort_by(|a, b| {
            let o = match k {
                SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortKey::Version => modman_core::textfmt::Version::parse(&a.version).cmp(&modman_core::textfmt::Version::parse(&b.version)),
                SortKey::Category => a.category.to_lowercase().cmp(&b.category.to_lowercase()),
                SortKey::Size => a.size.cmp(&b.size),
                SortKey::Status => a.status.label().cmp(b.status.label()),
                SortKey::Order => a.order.unwrap_or(u64::MAX).cmp(&b.order.unwrap_or(u64::MAX)),
            };
            o.then_with(|| a.identity.cmp(&b.identity))
        });
        if !self.sort_asc {
            self.rows.reverse();
        }
    }

    fn visible(&self) -> Vec<usize> {
        let f = self.filter.to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                (f.is_empty() || r.identity.to_lowercase().contains(&f) || r.name.to_lowercase().contains(&f) || r.category.to_lowercase().contains(&f))
                    && (self.category.is_empty() || r.category == self.category)
                    && match self.show {
                        Show::All => true,
                        Show::Installed => r.status.is_installed(),
                        Show::NotInstalled => !r.status.is_installed(),
                        Show::Problems => matches!(r.status, ModStatus::MissingDeps | ModStatus::Error | ModStatus::SourceMissing | ModStatus::InstalledCovered),
                    }
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn message(&mut self, title: &str, text: impl Into<String>) {
        self.dialog = Some(Dialog::Message { title: title.to_string(), text: text.into() });
    }

    fn spawn(&mut self, title: &str, f: impl FnOnce(&Progress) -> JobOut + Send + 'static) {
        let p = Arc::new(Progress::new());
        let p2 = p.clone();
        let handle = std::thread::spawn(move || f(&p2));
        self.log.push(format!("── {title}"));
        self.job = Some(Job { title: title.to_string(), progress: p, handle: Some(handle) });
    }

    fn poll_job(&mut self, ctx: &egui::Context) {
        let Some(job) = &mut self.job else { return };
        self.log.extend(job.progress.drain_log());
        if !job.handle.as_ref().is_some_and(|h| h.is_finished()) {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let title = job.title.clone();
        let out = job.handle.take().unwrap().join();
        self.log.extend(job.progress.drain_log());
        self.job = None;
        match out {
            Err(_) => self.message("Error", format!("{title}: the worker thread crashed")),
            Ok(JobOut::Ops(ch, report)) => {
                self.channel = Some(ch);
                self.refresh();
                if !report.kept_changed.is_empty() {
                    self.log.push(format!("{} file(s) changed after install were left in place.", report.kept_changed.len()));
                }
                if let Some((step, err)) = report.failed {
                    self.message("Operation stopped", format!("{step} failed:\n{err}\n\nThat step was rolled back; {} earlier step(s) were completed.", report.done.len()));
                } else {
                    self.log.push(format!("Done: {} step(s).", report.done.len()));
                }
            }
            Ok(JobOut::Verify(issues)) => {
                let n = issues.len();
                self.verify = issues;
                self.tab = Tab::Log;
                if n == 0 {
                    self.log.push("Verify: all installed files and backups are intact.".into());
                } else {
                    self.log.push(format!("Verify: {n} issue(s) found."));
                }
            }
            Ok(JobOut::Message(r)) => {
                match r {
                    Ok(m) => self.log.push(m),
                    Err(e) => self.message(&title, format!("{e:#}")),
                }
                self.refresh();
            }
            Ok(JobOut::Remote(rows, errors)) => {
                self.remote = rows;
                self.remote_marked.clear();
                for e in errors {
                    self.log.push(e);
                }
            }
            Ok(JobOut::Recovered(ch, r)) => {
                self.channel = Some(ch);
                match r {
                    Ok(lines) => {
                        let text = lines.join("\n");
                        self.log.extend(lines);
                        self.message("Recovered", format!("An operation was interrupted last time and has been cleaned up:\n\n{text}"));
                    }
                    Err(e) => self.message("Recovery failed", format!("{e:#}")),
                }
                self.refresh();
            }
        }
    }

    /// Show the plan for confirmation if there is anything to warn about, else run it.
    fn propose(&mut self, plan: Plan) {
        let Some(ch) = &self.channel else { return };
        if plan.is_empty() {
            self.log.push("Nothing to do.".into());
            return;
        }
        let warnings = plan.warnings(ch);
        if warnings.is_empty() {
            self.run_plan(plan);
        } else {
            self.dialog = Some(Dialog::Confirm { plan, warnings });
        }
    }

    fn run_plan(&mut self, plan: Plan) {
        let Some(ch) = self.channel.clone() else { return };
        let n = plan.steps.len();
        self.spawn(&format!("Applying {n} step(s)"), move |p| {
            let mut ch = ch;
            let r = ops::execute(&mut ch, &plan, p);
            JobOut::Ops(ch, r)
        });
    }

    fn install(&mut self, ids: Vec<String>) {
        if let Some(ch) = &self.channel {
            let ids: Vec<String> = ids.into_iter().filter(|i| ch.package(i).is_some() && !ch.is_installed(i)).collect();
            let plan = ops::plan_install(ch, &ids);
            self.propose(plan);
        }
    }

    fn uninstall(&mut self, ids: Vec<String>) {
        if let Some(ch) = &self.channel {
            let ids: Vec<String> = ids.into_iter().filter(|i| ch.is_installed(i)).collect();
            let plan = ops::plan_uninstall(ch, &ids);
            self.propose(plan);
        }
    }

    fn toggle(&mut self, id: String) {
        let installed = self.channel.as_ref().is_some_and(|c| c.is_installed(&id));
        if installed { self.uninstall(vec![id]) } else { self.install(vec![id]) }
    }

    fn import(&mut self, paths: Vec<PathBuf>) {
        let Some(ch) = &self.channel else { return };
        if self.busy() {
            return;
        }
        let lib = ch.library_dir();
        self.spawn("Adding to library", move |p| {
            let r = (|| -> Result<String> {
                let mut total = 0;
                let mut jobs: Vec<(PathBuf, PathBuf, u64)> = Vec::new();
                for src in &paths {
                    let name = src.file_name().unwrap_or_default();
                    if src.is_dir() {
                        for f in util::walk_files(src, true)? {
                            total += f.size;
                            jobs.push((f.path.clone(), util::join_rel(&lib.join(name), &f.rel), f.size));
                        }
                    } else {
                        let s = std::fs::metadata(src)?.len();
                        total += s;
                        jobs.push((src.clone(), lib.join(name), s));
                    }
                }
                p.begin("Copying into library", total);
                for (s, d, _) in &jobs {
                    util::copy_file(s, d, p, false)?;
                }
                Ok(format!("Added {} item(s) ({}) to the library.", paths.len(), util::human_size(total)))
            })();
            JobOut::Message(r)
        });
    }

    // ------------------------------------------------------------------ UI: chrome

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New hub…").clicked() {
                    self.dialog = Some(Dialog::NewHub { game: String::new(), name: String::new(), dir: String::new() });
                    ui.close();
                }
                if ui.button("Open hub…").clicked() {
                    ui.close();
                    self.open_hub_dialog();
                }
                if ui.button("Game locations…").clicked() {
                    ui.close();
                    self.open_locations(false);
                }
                if ui.add_enabled(self.hub.is_some(), egui::Button::new("Close hub")).clicked() {
                    if let Some(i) = self.hub {
                        self.hubs.remove(i);
                        self.hub = None;
                        self.channel = None;
                        self.rows.clear();
                        if !self.hubs.is_empty() {
                            self.select_hub(0);
                        }
                        self.save_settings();
                    }
                    ui.close();
                }
                ui.separator();
                if ui.add_enabled(self.hub.is_some(), egui::Button::new("New channel…")).clicked() {
                    self.dialog = Some(Dialog::NewChannel { name: String::new(), target: String::new(), use_existing: false, library: String::new(), hardlink: true });
                    ui.close();
                }
                ui.separator();
                if ui.button("Exit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Tools", |ui| {
                let ok = self.channel.is_some() && !self.busy();
                if ui.add_enabled(ok, egui::Button::new("Verify installed files")).clicked() {
                    self.verify_job(false);
                    ui.close();
                }
                if ui.add_enabled(ok, egui::Button::new("Verify (deep, hashes)")).clicked() {
                    self.verify_job(true);
                    ui.close();
                }
                if ui.add_enabled(ok, egui::Button::new("Uninstall everything")).clicked() {
                    if let Some(ch) = &self.channel {
                        let ids: Vec<String> = ch.installed.iter().map(|m| m.identity.clone()).collect();
                        let mut plan = ops::plan_uninstall(ch, &ids);
                        plan.steps.retain(|s| matches!(s, ops::Step::Uninstall(_)));
                        plan.restacked.clear();
                        self.propose(plan);
                    }
                    ui.close();
                }
                ui.separator();
                if ui.add_enabled(self.channel.is_some(), egui::Button::new("Open library folder")).clicked() {
                    if let Some(ch) = &self.channel {
                        open_in_explorer(&ch.library_dir());
                    }
                    ui.close();
                }
                if ui.add_enabled(self.channel.is_some(), egui::Button::new("Open target folder")).clicked() {
                    if let Some(ch) = &self.channel {
                        open_in_explorer(&ch.cfg.target);
                    }
                    ui.close();
                }
                if ui.add_enabled(self.channel.is_some(), egui::Button::new("Open backup folder")).clicked() {
                    if let Some(ch) = &self.channel {
                        open_in_explorer(&ch.backup_dir());
                    }
                    ui.close();
                }
            });
            ui.menu_button("View", |ui| {
                if ui.checkbox(&mut self.settings.dark_mode, "Dark mode").changed() {
                    ui.ctx().set_theme(if self.settings.dark_mode { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
                    self.save_settings();
                }
            });
        });
    }

    fn open_hub_dialog(&mut self) {
        let Some(d) = rfd::FileDialog::new().set_title("Select your hub folder (the one that contains hub.json)").pick_folder() else { return };
        match Hub::open(&d) {
            Ok(h) => {
                if !self.hubs.iter().any(|x| x.dir == h.dir) {
                    self.hubs.push(h);
                }
                let i = self.hubs.iter().position(|x| x.dir == d).unwrap();
                self.select_hub(i);
            }
            Err(_) => self.message(
                "That is not a hub folder",
                format!("{} does not contain a hub.\n\nA hub folder is the one you chose when you created the hub; it contains a file called hub.json. If you haven't made a hub yet, use File ▸ New hub.", d.display()),
            ),
        }
    }

    fn verify_job(&mut self, deep: bool) {
        let Some(ch) = self.channel.clone() else { return };
        self.spawn(if deep { "Deep verify" } else { "Verify" }, move |p| JobOut::Verify(deploy::verify(&ch, deep, p)));
    }

    fn selector_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Hub:").on_hover_text("A hub holds everything for one game: your mods and the saved copies of game files.");
            let hub_name = self.hub.map(|i| self.hubs[i].cfg.name.clone()).unwrap_or_else(|| "(none)".into());
            let mut pick_hub = None;
            egui::ComboBox::from_id_salt("hub").selected_text(hub_name).width(180.0).show_ui(ui, |ui| {
                for (i, h) in self.hubs.iter().enumerate() {
                    if ui.selectable_label(self.hub == Some(i), &h.cfg.name).tip(&format!("Switch to the hub \"{}\"", h.cfg.name)).clicked() {
                        pick_hub = Some(i);
                    }
                }
            })
            .response
            .tip("Choose which hub (game) you are working with.");
            if let Some(i) = pick_hub {
                if !self.busy() {
                    self.select_hub(i);
                }
            }
            if ui.small_button("＋").tip("Create a new hub, for example for another game.").clicked() && !self.busy() {
                self.dialog = Some(Dialog::NewHub { game: String::new(), name: String::new(), dir: String::new() });
            }
            ui.separator();
            ui.label("Channel:").on_hover_text("A channel is one folder of the game that mods are installed into, such as its install folder or its Data or Mods folder.");
            let mut pick_ch = None;
            let mut del_ch: Option<PathBuf> = None;
            let busy = self.busy();
            let current = self.channel.as_ref().map(|c| c.dir.clone());
            if self.chan_list.is_empty() {
                ui.label(RichText::new("(none yet)").weak());
            } else if self.chan_list.len() <= MAX_CHANNEL_BUTTONS {
                // One button per channel: switching is a single click.
                for (dir, name, target) in &self.chan_list {
                    let sel = current.as_ref() == Some(dir);
                    let text = if sel { RichText::new(name).strong() } else { RichText::new(name) };
                    let resp = ui
                        .add(egui::Button::selectable(sel, text).min_size(egui::vec2(0.0, 22.0)))
                        .tip(&format!("Switch to this channel. It installs mods into {}\nRight-click for more options.", target.display()));
                    if resp.clicked() && !sel {
                        pick_ch = Some(dir.clone());
                    }
                    resp.context_menu(|ui| {
                        if ui.add_enabled(!busy, egui::Button::new("Delete channel…")).tip("Remove this channel. You will be warned twice before anything is deleted.").clicked() {
                            del_ch = Some(dir.clone());
                            ui.close();
                        }
                    });
                }
            } else {
                let ch_name = self.channel.as_ref().map(|c| c.cfg.name.clone()).unwrap_or_else(|| "(none)".into());
                egui::ComboBox::from_id_salt("channel").selected_text(ch_name).width(180.0).show_ui(ui, |ui| {
                    for (dir, name, target) in &self.chan_list {
                        let sel = current.as_ref() == Some(dir);
                        let r = ui.selectable_label(sel, name).tip(&format!("Switch to this channel. It installs mods into {}\nRight-click for more options.", target.display()));
                        if r.clicked() {
                            pick_ch = Some(dir.clone());
                        }
                        r.context_menu(|ui| {
                            if ui.add_enabled(!busy, egui::Button::new("Delete channel…")).tip("Remove this channel. You will be warned twice before anything is deleted.").clicked() {
                                del_ch = Some(dir.clone());
                                ui.close();
                            }
                        });
                    }
                })
                .response
                .tip("Choose which channel (game folder) you are working with.");
            }
            if let Some(c) = pick_ch {
                if !self.busy() {
                    self.open_channel(&c);
                }
            }
            if let Some(c) = del_ch {
                self.ask_delete_channel(&c);
            }
            if ui.add_enabled(self.hub.is_some(), egui::Button::new("＋").small()).tip("Create a new channel: another folder of this game to install mods into.").clicked() && !self.busy() {
                self.dialog = Some(Dialog::NewChannel { name: String::new(), target: String::new(), use_existing: false, library: String::new(), hardlink: true });
            }
            if let Some(ch) = &self.channel {
                ui.label(RichText::new(format!("installs into  {}", ch.cfg.target.display())).weak())
                    .on_hover_text("Mods in this channel are copied into this folder when you install them.");
            }
        });
        ui.horizontal(|ui| {
            for (t, name, tip) in [
                (Tab::Library, "Library", "Your mods for this channel. Install and uninstall them here."),
                (Tab::Network, "Network", "Download mods and updates from online mod repositories."),
                (Tab::Settings, "Channel settings", "Options for this channel: game folder, where mods and backups are kept, and how installs behave."),
                (Tab::Log, "Log", "A record of everything the program has done, plus results of Verify."),
                (Tab::Dev, "Dev", "Tools for mod makers and troubleshooting: Conflicts (which mods change the same files) and the Package builder."),
            ] {
                ui.selectable_value(&mut self.tab, t, name).tip(tip);
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(job) = &self.job {
                let p = &job.progress;
                let total = p.total.load(std::sync::atomic::Ordering::Relaxed);
                let done = p.done.load(std::sync::atomic::Ordering::Relaxed);
                let stage = p.stage();
                let text = if stage.contains("Installing") || stage.contains("Download") || stage.contains("Copying") || stage.contains("Packing") {
                    format!("{stage} — {} / {}  ({}/s)", util::human_size(done), util::human_size(total), util::human_size(p.rate() as u64))
                } else {
                    format!("{stage} — {done} / {total}")
                };
                ui.add(egui::ProgressBar::new(p.fraction()).text(text).desired_width(ui.available_width() - 90.0));
                if ui.button("Cancel").tip("Stop the current operation. Anything half-done is undone so the game is left in a clean state.").clicked() {
                    p.request_cancel();
                }
            } else {
                let installed = self.channel.as_ref().map(|c| c.installed.len()).unwrap_or(0);
                ui.label(format!("{} packages · {} installed · {} marked", self.rows.len(), installed, self.marked.len()));
                if let Some(l) = self.log.last() {
                    ui.separator();
                    ui.label(RichText::new(l).weak());
                }
            }
        });
    }

    // ------------------------------------------------------------------ UI: library

    /// Offer the automatic (fastest) install method, or explain how to unlock it.
    fn hardlink_banner(&mut self, ui: &mut egui::Ui, busy: bool) {
        let Some(ch) = self.channel.as_mut() else { return };
        let mode = ch.cfg.deploy_mode;
        if ch.cfg.hardlink_hint_dismissed || !matches!(mode, DeployMode::Copy | DeployMode::Auto) {
            return;
        }
        let can_sym = self.can_symlink;
        let best = {
            let saved = ch.cfg.deploy_mode;
            ch.cfg.deploy_mode = DeployMode::Auto;
            let b = ch.effective_deploy(can_sym);
            ch.cfg.deploy_mode = saved;
            b
        };
        // Only suggest something that works right now; copying across drives is normal and needs no tip.
        if mode == DeployMode::Auto || best == DeployMode::Copy {
            return;
        }
        let mut turn_on = false;
        let mut dismiss = false;
        egui::Frame::group(ui.style()).fill(ui.visuals().selection.bg_fill.gamma_multiply(0.25)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            {
                ui.label(RichText::new("Tip: installs in this channel could be much faster").strong());
                ui.label(format!(
                    "This channel copies every file. Let the program choose the fastest method automatically: for this channel that is {}. \
                     Large mods then install in seconds and use no extra disk space.",
                    method_name(best)
                ));
            }
            ui.horizontal(|ui| {
                turn_on = ui
                    .add_enabled(!busy, egui::Button::new("Choose automatically"))
                    .tip("Switch this channel to Automatic. Applies to mods you install from now on; mods already installed stay as they are until you reinstall them.")
                    .clicked();
                dismiss = ui.button("No thanks").tip("Don't show this tip again for this channel.").clicked();
            });
        });
        ui.add_space(4.0);
        if turn_on || dismiss {
            if turn_on {
                ch.cfg.deploy_mode = DeployMode::Auto;
            }
            ch.cfg.hardlink_hint_dismissed = true;
            match ch.save() {
                Ok(()) => {
                    if turn_on {
                        self.log.push(format!("This channel now chooses the install method automatically ({}).", method_name(best)));
                    }
                }
                Err(e) => self.message("Could not save the channel", format!("{e:#}")),
            }
        }
    }

    fn dev_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.dev_view, DevView::Conflicts, RichText::new("Conflicts").strong())
                .tip("Files that more than one installed mod changes, and which mod wins.");
            ui.selectable_value(&mut self.dev_view, DevView::Pack, RichText::new("Package builder").strong())
                .tip("Turn a folder of files into a mod package (zip) you can share or keep.");
        });
        ui.separator();
        match self.dev_view {
            DevView::Conflicts => self.conflicts_tab(ui),
            DevView::Pack => self.pack_tab(ui),
        }
    }

    fn library(&mut self, ui: &mut egui::Ui) {
        if self.channel.is_none() {
            match crate::setup::welcome(ui, self.hub.is_some()) {
                crate::setup::WelcomeAction::NewHub => self.dialog = Some(Dialog::NewHub { game: String::new(), name: String::new(), dir: String::new() }),
                crate::setup::WelcomeAction::OpenHub => self.open_hub_dialog(),
                crate::setup::WelcomeAction::NewChannel => self.dialog = Some(Dialog::NewChannel { name: String::new(), target: String::new(), use_existing: false, library: String::new(), hardlink: true }),
                crate::setup::WelcomeAction::None => {}
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.lib_view, LibView::Mods, RichText::new("Mods").strong())
                .tip("All the mods in this channel's library. Install and uninstall them here.");
            let n = self.channel.as_ref().map(|c| c.cfg.presets.len()).unwrap_or(0);
            ui.selectable_value(&mut self.lib_view, LibView::Presets, RichText::new(format!("Presets ({n})")).strong())
                .tip("Saved sets of mods. Switch between them with one click (e.g. one set for multiplayer, one for single player).");
        });
        ui.separator();
        if self.lib_view == LibView::Presets {
            self.presets(ui);
            return;
        }
        let busy = self.busy();
        self.hardlink_banner(ui, busy);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter…").desired_width(200.0))
                .tip("Type part of a mod's name or category to show only matching mods.");
            egui::ComboBox::from_id_salt("show")
                .selected_text(match self.show {
                    Show::All => "All",
                    Show::Installed => "Installed",
                    Show::NotInstalled => "Not installed",
                    Show::Problems => "Problems",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.show, Show::All, "All").tip("Show every mod.");
                    ui.selectable_value(&mut self.show, Show::Installed, "Installed").tip("Show only mods that are installed.");
                    ui.selectable_value(&mut self.show, Show::NotInstalled, "Not installed").tip("Show only mods that are not installed.");
                    ui.selectable_value(&mut self.show, Show::Problems, "Problems").tip("Show only mods that need attention: missing dependencies, errors, or files overwritten by another mod.");
                })
                .response
                .tip("Choose which mods to show in the list.");
            let cats: BTreeSet<String> = self.rows.iter().map(|r| r.category.clone()).filter(|c| !c.is_empty()).collect();
            if !cats.is_empty() {
                egui::ComboBox::from_id_salt("cat")
                    .selected_text(if self.category.is_empty() { "All categories".to_string() } else { self.category.clone() })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.category, String::new(), "All categories");
                        for c in cats {
                            ui.selectable_value(&mut self.category, c.clone(), c);
                        }
                    })
                    .response
                    .tip("Show only mods of one category.");
            }
            ui.separator();
            let marked: Vec<String> = self.marked.iter().cloned().collect();
            if ui.add_enabled(!busy && !marked.is_empty(), egui::Button::new("▶ Install marked")).tip("Install every ticked mod (and anything they need). Tick mods with the boxes on the left.").clicked() {
                self.install(marked.clone());
            }
            if ui.add_enabled(!busy && !marked.is_empty(), egui::Button::new("■ Uninstall marked")).tip("Remove every ticked mod and put the original game files back.").clicked() {
                self.uninstall(marked.clone());
            }
            if ui.add_enabled(!busy, egui::Button::new("⟳ Refresh")).tip("Re-read the library folder, e.g. after you copied mods into it with Explorer.").clicked() {
                self.refresh();
            }
            if ui.add_enabled(!busy, egui::Button::new("＋ Add to library…")).tip("Choose mod zip files to copy into this channel's library. You can also drag files onto the window.").clicked() {
                if let Some(files) = rfd::FileDialog::new().add_filter("Mod packages", &["zip", "ozp"]).pick_files() {
                    self.import(files);
                }
            }
            if ui
                .add_enabled(!busy, egui::Button::new("＋ Folders…"))
                .tip("Add mods that are plain folders (not zipped). You can select several at once: hold Ctrl and click each folder, or Shift-click a range. Each folder's contents must match the game folder's layout.")
                .clicked()
            {
                if let Some(dirs) = rfd::FileDialog::new().set_title("Select one or more mod folders (Ctrl+click to pick several)").pick_folders() {
                    if !dirs.is_empty() {
                        self.import(dirs);
                    }
                }
            }
            ui.menu_button("More", |ui| {
                if ui.button("Mark all shown").tip("Tick every mod currently shown in the list.").clicked() {
                    for i in self.visible() {
                        self.marked.insert(self.rows[i].identity.clone());
                    }
                    ui.close();
                }
                if ui.button("Unmark all").tip("Untick all mods.").clicked() {
                    self.marked.clear();
                    ui.close();
                }
                if ui.add_enabled(!busy && !self.marked.is_empty(), egui::Button::new("Delete marked from library…")).tip("Delete the ticked mods' files from the library. Installed mods are skipped. You will be asked to confirm.").clicked() {
                    self.dialog = Some(Dialog::DeletePackages { ids: self.marked.iter().cloned().collect() });
                    ui.close();
                }
                if ui.add_enabled(!busy && !self.marked.is_empty(), egui::Button::new("Discard backups of marked (emergency)…")).tip("Emergency only: forget the saved original files of the ticked mods without restoring them. Use after reinstalling or repairing the game.").clicked() {
                    self.dialog = Some(Dialog::Discard { ids: self.marked.iter().cloned().collect() });
                    ui.close();
                }
            });
        });
        ui.separator();

        let view = self.visible();
        let mut toggle: Option<String> = None;
        let mut resort: Option<SortKey> = None;
        // Shift+click: (row position in the view, tick or untick) applied from the anchor after the table is drawn.
        let mut range_to: Option<(usize, bool)> = None;
        let mut new_anchor: Option<String> = None;
        let header = |ui: &mut egui::Ui, label: &str, key: SortKey, cur: SortKey, asc: bool, resort: &mut Option<SortKey>| {
            let arrow = if cur == key { if asc { " ↑" } else { " ↓" } } else { "" };
            if ui
                .add(egui::Label::new(RichText::new(format!("{label}{arrow}")).strong()).sense(Sense::click()))
                .tip(&format!("Click to sort by {}. Click again to reverse the order.", if label == "#" { "install order" } else { label }))
                .clicked()
            {
                *resort = Some(key);
            }
        };
        let (cur, asc) = (self.sort, self.sort_asc);
        // Text in the mod list is not selectable: clicking a name acts like clicking the row (normal arrow cursor).
        ui.style_mut().interaction.selectable_labels = false;
        TableBuilder::new(ui)
            .id_salt("library")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .auto_shrink(false)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(22.0))
            .column(Column::initial(330.0).at_least(120.0).clip(true))
            .column(Column::initial(70.0).clip(true))
            .column(Column::initial(110.0).clip(true))
            .column(Column::initial(85.0))
            .column(Column::initial(180.0).clip(true))
            .column(Column::remainder().at_least(40.0))
            .header(22.0, |mut h| {
                h.col(|_| {});
                h.col(|ui| header(ui, "Name", SortKey::Name, cur, asc, &mut resort));
                h.col(|ui| header(ui, "Version", SortKey::Version, cur, asc, &mut resort));
                h.col(|ui| header(ui, "Category", SortKey::Category, cur, asc, &mut resort));
                h.col(|ui| header(ui, "Size", SortKey::Size, cur, asc, &mut resort));
                h.col(|ui| header(ui, "Status", SortKey::Status, cur, asc, &mut resort));
                h.col(|ui| header(ui, "#", SortKey::Order, cur, asc, &mut resort));
            })
            .body(|body| {
                body.rows(22.0, view.len(), |mut row| {
                    let pos = row.index();
                    let r = &self.rows[view[pos]];
                    let mut m = self.marked.contains(&r.identity);
                    // Ticked mods are highlighted the same way as the clicked one.
                    row.set_selected(m || self.focus.as_deref() == Some(r.identity.as_str()));
                    row.col(|ui| {
                        let cb = ui.checkbox(&mut m, "").tip("Tick to include this mod when you click Install marked or Uninstall marked.\nShift+click another box to tick (or untick) every mod in between.");
                        if cb.changed() {
                            if ui.input(|i| i.modifiers.shift) {
                                range_to = Some((pos, m));
                            } else {
                                if m {
                                    self.marked.insert(r.identity.clone());
                                } else {
                                    self.marked.remove(&r.identity);
                                }
                                new_anchor = Some(r.identity.clone());
                            }
                        }
                    });
                    row.col(|ui| {
                        ui.label(&r.name).on_hover_text(format!("{}\n\nClick to select only this mod and see its details on the right.\nDouble-click to {}.\nCtrl+click to add it to (or remove it from) the selection.\nShift+click to select every mod from the last one you clicked to this one.", r.identity, if r.status.is_installed() { "uninstall it" } else { "install it" }));
                    });
                    row.col(|ui| {
                        ui.label(&r.version);
                    });
                    row.col(|ui| {
                        ui.label(&r.category);
                    });
                    row.col(|ui| {
                        ui.label(util::human_size(r.size));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(r.status.label()).color(status_color(r.status))).on_hover_text(status_help(r.status));
                    });
                    row.col(|ui| {
                        if let Some(o) = r.order {
                            ui.label(RichText::new(o.to_string()).weak());
                        }
                    });
                    let resp = row.response();
                    if resp.double_clicked() {
                        toggle = Some(r.identity.clone());
                    } else if resp.clicked() {
                        let (ctrl, shift) = resp.ctx.input(|i| (i.modifiers.command, i.modifiers.shift));
                        if shift {
                            range_to = Some((pos, true));
                        } else {
                            if ctrl {
                                // Ctrl+click: add or remove just this mod.
                                if !self.marked.remove(&r.identity) {
                                    self.marked.insert(r.identity.clone());
                                }
                            } else {
                                // Plain click: select only this mod.
                                self.marked.clear();
                                self.marked.insert(r.identity.clone());
                            }
                            new_anchor = Some(r.identity.clone());
                        }
                        self.focus = Some(r.identity.clone());
                    }
                });
            });
        if let Some((pos, tick)) = range_to {
            let start = self
                .anchor
                .as_ref()
                .and_then(|a| view.iter().position(|&i| self.rows[i].identity == *a))
                .unwrap_or(pos);
            let (a, b) = (start.min(pos), start.max(pos));
            for &i in &view[a..=b] {
                let id = self.rows[i].identity.clone();
                if tick {
                    self.marked.insert(id);
                } else {
                    self.marked.remove(&id);
                }
            }
            if self.anchor.is_none() {
                new_anchor = Some(self.rows[view[pos]].identity.clone());
            }
        }
        if let Some(a) = new_anchor {
            self.anchor = Some(a);
        }
        if let Some(k) = resort {
            if self.sort == k {
                self.sort_asc = !self.sort_asc;
            } else {
                self.sort = k;
                self.sort_asc = true;
            }
            self.sort_rows();
        }
        if let Some(id) = toggle {
            if !self.busy() {
                self.toggle(id);
            }
        }
    }

    fn details(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.focus.clone() else { return };
        let Some(ch) = &self.channel else { return };
        let Some(row) = self.rows.iter().find(|r| r.identity == id).cloned() else { return };
        let pkg = row.package.map(|i| ch.packages[i].clone());
        let man = row.installed.map(|i| ch.installed[i].clone());
        let owners = ch.owners();
        let busy = self.busy();
        let mut action: Option<bool> = None;
        let mut new_root: Option<Option<String>> = None;
        // When several mods are selected (and this one is among them), the buttons act on all of them.
        let group: Vec<String> = if self.marked.len() > 1 && self.marked.contains(&id) { self.marked.iter().cloned().collect() } else { vec![id.clone()] };
        let to_install: Vec<String> = group.iter().filter(|g| ch.package(g).is_some_and(|p| p.error.is_none()) && !ch.is_installed(g)).cloned().collect();
        let to_remove: Vec<String> = group.iter().filter(|g| ch.is_installed(g)).cloned().collect();
        let multi = group.len() > 1;

        egui::ScrollArea::vertical().id_salt("details").show(ui, |ui| {
            ui.heading(&row.name);
            ui.label(RichText::new(&row.identity).weak());
            ui.label(RichText::new(row.status.label()).color(status_color(row.status)).strong());
            if multi {
                ui.label(RichText::new(format!("{} mods selected: the buttons below act on all of them.", group.len())).color(YELLOW));
            }
            ui.horizontal(|ui| {
                if !to_install.is_empty() {
                    let label = if multi { format!("▶ Install {} selected", to_install.len()) } else { "▶ Install".to_string() };
                    let tip = if multi {
                        "Install all the selected mods that are not installed yet (and anything they need). Original files are saved first."
                    } else {
                        "Install this mod (and anything it needs) into the game folder. Original files are saved first."
                    };
                    if ui.add_enabled(!busy, egui::Button::new(label)).tip(tip).clicked() {
                        action = Some(true);
                    }
                }
                if !to_remove.is_empty() {
                    let label = if multi { format!("■ Uninstall {} selected", to_remove.len()) } else { "■ Uninstall".to_string() };
                    let tip = if multi {
                        "Remove all the selected mods that are installed and put the original game files back."
                    } else {
                        "Remove this mod and put the original game files back."
                    };
                    if ui.add_enabled(!busy, egui::Button::new(label)).tip(tip).clicked() {
                        action = Some(false);
                    }
                }
                if let Some(p) = &pkg {
                    if ui.button("Show in folder").tip("Open the folder that contains this mod in Explorer.").clicked() {
                        let target = if p.kind == SourceKind::Directory { p.source.clone() } else { p.source.parent().map(Path::to_path_buf).unwrap_or_default() };
                        open_in_explorer(&target);
                    }
                }
            });
            if let Some(p) = &pkg {
                if let Some(bytes) = &p.thumbnail {
                    ui.add(egui::Image::from_bytes(format!("bytes://thumb/{}", p.identity), bytes.clone()).max_height(180.0).max_width(ui.available_width()));
                }
                if let Some(e) = &p.error {
                    ui.colored_label(RED, e);
                }
                egui::Grid::new("meta").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                    ui.label("Version");
                    ui.label(p.version_string());
                    ui.end_row();
                    ui.label("Category");
                    ui.label(&p.category);
                    ui.end_row();
                    ui.label("Type");
                    ui.label(match p.kind {
                        SourceKind::Archive if p.has_definition => "Package (OMM definition)",
                        SourceKind::Archive => "Archive",
                        SourceKind::Directory => "Folder",
                    });
                    ui.end_row();
                    ui.label("Files");
                    ui.label(p.entries.len().to_string());
                    ui.end_row();
                    ui.label("Install size");
                    ui.label(util::human_size(p.install_size));
                    ui.end_row();
                    ui.label("On disk");
                    ui.label(util::human_size(p.disk_size));
                    ui.end_row();
                });
                if p.kind == SourceKind::Archive && p.root_candidates.len() > 1 {
                    ui.horizontal(|ui| {
                        ui.label("Install root:");
                        let cur = if p.root_prefix.is_empty() { "(archive root)".to_string() } else { p.root_prefix.clone() };
                        egui::ComboBox::from_id_salt("root").selected_text(cur).show_ui(ui, |ui| {
                            for c in &p.root_candidates {
                                let label = if c.is_empty() { "(archive root)".to_string() } else { c.clone() };
                                if ui.selectable_label(*c == p.root_prefix, label).tip("Treat this folder inside the zip as the game folder.").clicked() && *c != p.root_prefix {
                                    new_root = Some(Some(c.clone()));
                                }
                            }
                            if ui.button("Automatic").tip("Let the program decide (the default).").clicked() {
                                new_root = Some(None);
                            }
                        });
                    })
                    .response
                    .on_hover_text("Which folder inside the archive corresponds to the target folder.");
                }
                if !p.dependencies.is_empty() {
                    ui.separator();
                    ui.strong("Dependencies");
                    for d in &p.dependencies {
                        match ch.resolve_dep(d) {
                            Some(r) if ch.is_installed(&r) => ui.colored_label(GREEN, format!("✔ {d}  ({r}, installed)")),
                            Some(r) => ui.colored_label(YELLOW, format!("● {d}  ({r}, not installed)")),
                            None => ui.colored_label(RED, format!("✖ {d}  (missing)")),
                        };
                    }
                }
                if !p.description.is_empty() {
                    ui.separator();
                    ui.strong("Description");
                    ui.label(&p.description);
                }
            }
            if let Some(m) = &man {
                ui.separator();
                ui.strong("Installation");
                ui.label(format!("Install #{}{}", m.order, if m.as_dependency { " (as dependency)" } else { "" }));
                let backed = m.files.iter().filter(|f| f.backed_up).count();
                ui.label(format!("{} files, {} originals backed up, {} new folders", m.files.len(), backed, m.created_dirs.len()));
                let covered: BTreeSet<String> = m.files.iter().filter_map(|f| owners.get(&util::key(&f.path))).filter(|o| **o != m.identity).cloned().collect();
                if !covered.is_empty() {
                    ui.colored_label(YELLOW, format!("Some files are overwritten by: {}", covered.into_iter().collect::<Vec<_>>().join(", ")));
                }
            } else if let Some(p) = &pkg {
                let mut over: BTreeSet<String> = BTreeSet::new();
                for e in &p.entries {
                    if let Some(o) = owners.get(&util::key(&e.rel)) {
                        over.insert(o.clone());
                    }
                }
                if !over.is_empty() {
                    ui.separator();
                    ui.colored_label(ORANGE, format!("Would overwrite files of: {}", over.into_iter().collect::<Vec<_>>().join(", ")));
                }
            }
            if let Some(p) = &pkg {
                ui.separator();
                egui::CollapsingHeader::new(format!("Files ({})", p.entries.len())).id_salt("files").show(ui, |ui| {
                    for e in p.entries.iter().take(2000) {
                        let o = owners.get(&util::key(&e.rel));
                        let line = format!("{}  ({})", e.rel, util::human_size(e.size));
                        match o {
                            Some(o) if *o != p.identity => ui.colored_label(ORANGE, line).on_hover_text(format!("live version from {o}")),
                            _ => ui.label(line),
                        };
                    }
                    if p.entries.len() > 2000 {
                        ui.label(format!("… and {} more", p.entries.len() - 2000));
                    }
                });
            }
        });

        if let Some(a) = action {
            if a { self.install(to_install) } else { self.uninstall(to_remove) }
        }
        if let Some(r) = new_root {
            if let Some(ch) = &mut self.channel {
                match r {
                    Some(prefix) => ch.cfg.root_overrides.insert(id.clone(), prefix),
                    None => ch.cfg.root_overrides.remove(&id),
                };
                let _ = ch.save();
                self.cfg_edit = Some(ch.cfg.clone());
            }
            self.refresh();
        }
    }

    // ------------------------------------------------------------------ UI: other tabs

    fn network(&mut self, ui: &mut egui::Ui) {
        let Some(ch) = &mut self.channel else { return };
        let busy = self.job.is_some();
        ui.heading("Repositories");
        ui.label("A repository is a repository.json index on any web server (create one with `modman repo-build`). Downloads resume and are checksum-verified.");
        let mut remove = None;
        let mut changed = false;
        for (i, r) in ch.cfg.repositories.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                changed |= ui.checkbox(&mut r.enabled, "").tip("Untick to ignore this repository without removing it.").changed();
                ui.label(&r.url);
                if ui.small_button("Remove").tip("Remove this repository from the list.").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            ch.cfg.repositories.remove(i);
            changed = true;
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new_repo).hint_text("https://example.com/mods/repository.json").desired_width(420.0))
                .tip("Paste the web address of a repository.json file given to you by a mod author.");
            if ui.button("Add").tip("Add this repository address to the list.").clicked() && !self.new_repo.trim().is_empty() {
                ch.cfg.repositories.push(RepoRef { url: self.new_repo.trim().to_string(), enabled: true });
                self.new_repo.clear();
                changed = true;
            }
        });
        if changed {
            let _ = ch.save();
            self.cfg_edit = Some(ch.cfg.clone());
        }
        let mut check = false;
        let mut fetch: Option<Vec<RemoteRow>> = None;
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy, egui::Button::new("⟳ Check repositories")).tip("Look online for new mods and updates in the repositories above.").clicked() {
                check = true;
            }
            let marked: Vec<RemoteRow> = self.remote_marked.iter().filter_map(|i| self.remote.get(*i).cloned()).collect();
            if ui.add_enabled(!busy && !marked.is_empty(), egui::Button::new("⬇ Download marked")).tip("Download the ticked mods into your library. Interrupted downloads resume where they stopped.").clicked() {
                fetch = Some(marked);
            }
            let ups: Vec<RemoteRow> = self.remote.iter().filter(|r| r.status == RemoteStatus::Upgrade).cloned().collect();
            if ui.add_enabled(!busy && !ups.is_empty(), egui::Button::new(format!("⬇ Download all updates ({})", ups.len()))).tip("Download a newer version of every mod that has one.").clicked() {
                fetch = Some(ups);
            }
        });
        if check {
            let c = ch.clone();
            self.remote_check(c);
        }
        if let Some(rows) = fetch {
            self.download(rows);
        }
        ui.separator();
        let n = self.remote.len();
        ui.style_mut().interaction.selectable_labels = false;
        TableBuilder::new(ui)
            .id_salt("remote")
            .striped(true)
            .resizable(true)
            .auto_shrink(false)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(22.0))
            .column(Column::initial(320.0).clip(true))
            .column(Column::initial(90.0))
            .column(Column::initial(140.0))
            .column(Column::remainder().clip(true))
            .header(22.0, |mut h| {
                h.col(|_| {});
                h.col(|ui| {
                    ui.strong("Package");
                });
                h.col(|ui| {
                    ui.strong("Size");
                });
                h.col(|ui| {
                    ui.strong("Status");
                });
                h.col(|ui| {
                    ui.strong("Description");
                });
            })
            .body(|body| {
                body.rows(22.0, n, |mut row| {
                    let i = row.index();
                    let r = &self.remote[i];
                    let mut m = self.remote_marked.contains(&i);
                    row.col(|ui| {
                        if ui.checkbox(&mut m, "").tip("Tick to include this mod when you click Download marked.").changed() {
                            if m {
                                self.remote_marked.insert(i);
                            } else {
                                self.remote_marked.remove(&i);
                            }
                        }
                    });
                    row.col(|ui| {
                        ui.label(&r.item.identity);
                    });
                    row.col(|ui| {
                        ui.label(util::human_size(r.item.size));
                    });
                    row.col(|ui| {
                        let c = match r.status {
                            RemoteStatus::New => GREEN,
                            RemoteStatus::Upgrade => ORANGE,
                            _ => GREY,
                        };
                        let txt = match &r.replaces {
                            Some(o) => format!("{} (from {o})", r.status.label()),
                            None => r.status.label().to_string(),
                        };
                        ui.label(RichText::new(txt).color(c));
                    });
                    row.col(|ui| {
                        ui.label(r.item.description.lines().next().unwrap_or(""));
                    });
                });
            });
    }

    fn remote_check(&mut self, ch: Channel) {
        self.spawn("Checking repositories", move |p| {
            let repos: Vec<String> = ch.cfg.repositories.iter().filter(|r| r.enabled).map(|r| r.url.clone()).collect();
            p.begin("Checking repositories", repos.len() as u64);
            let mut idx = Vec::new();
            let mut errors = Vec::new();
            for url in repos {
                match repo::fetch_index(&url) {
                    Ok(i) => idx.push((url, i)),
                    Err(e) => errors.push(format!("{url}: {e:#}")),
                }
                p.add(1);
            }
            JobOut::Remote(repo::compare(&ch, &idx), errors)
        });
    }

    fn download(&mut self, rows: Vec<RemoteRow>) {
        let Some(ch) = self.channel.clone() else { return };
        self.spawn("Downloading", move |p| {
            let mut ok = 0;
            for r in &rows {
                if let Err(e) = repo::download_into_library(&ch, r, p) {
                    return JobOut::Message(Err(e.context(format!("{} (downloaded {ok} of {})", r.item.identity, rows.len()))));
                }
                ok += 1;
            }
            JobOut::Message(Ok(format!("Downloaded {ok} package(s).")))
        });
    }

    fn presets(&mut self, ui: &mut egui::Ui) {
        let Some(ch) = &mut self.channel else { return };
        let busy = self.job.is_some();
        let mut apply: Option<Vec<String>> = None;
        let mut changed = false;
        ui.horizontal(|ui| {
            if ui.button("Save current mods as preset…").tip("Remember the mods that are installed right now as a named set.").clicked() {
                self.dialog = Some(Dialog::SavePreset { name: String::new() });
            }
            ui.label(RichText::new("A preset switches the channel to exactly its mods (plus dependencies), in order.").weak());
        });
        ui.separator();
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            ui.strong("Presets");
            let mut delete = None;
            for (i, p) in ch.cfg.presets.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.selectable_label(self.preset_sel == Some(i), format!("{}  ({} mods)", p.name, p.mods.len())).tip("Show and edit the mods in this preset.").clicked() {
                        self.preset_sel = Some(i);
                    }
                    if ui.add_enabled(!busy, egui::Button::new("Apply").small()).tip("Switch to this preset: install its mods and uninstall all others. You will see the steps first.").clicked() {
                        apply = Some(p.mods.clone());
                    }
                    if ui.small_button("Delete").tip("Delete this preset. Your mods are not affected.").clicked() {
                        delete = Some(i);
                    }
                });
            }
            if let Some(i) = delete {
                ch.cfg.presets.remove(i);
                self.preset_sel = None;
                changed = true;
            }
            let ui = &mut cols[1];
            if let Some(i) = self.preset_sel.filter(|i| *i < ch.cfg.presets.len()) {
                ui.strong(format!("Mods in “{}” (install order)", ch.cfg.presets[i].name));
                let mods = ch.cfg.presets[i].mods.clone();
                let mut mv: Option<(usize, isize)> = None;
                let mut rm = None;
                for (j, m) in mods.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.small_button("↑").tip("Move up: install earlier.").clicked() && j > 0 {
                            mv = Some((j, -1));
                        }
                        if ui.small_button("↓").tip("Move down: install later. Later mods win when two mods change the same file.").clicked() && j + 1 < mods.len() {
                            mv = Some((j, 1));
                        }
                        if ui.small_button("✖").tip("Remove this mod from the preset.").clicked() {
                            rm = Some(j);
                        }
                        let color = if ch.package(m).is_some() { GREY } else { RED };
                        ui.label(RichText::new(m).color(if ch.is_installed(m) { GREEN } else { color }));
                    });
                }
                let list = &mut ch.cfg.presets[i].mods;
                if let Some((j, d)) = mv {
                    list.swap(j, (j as isize + d) as usize);
                    changed = true;
                }
                if let Some(j) = rm {
                    list.remove(j);
                    changed = true;
                }
                let marked: Vec<String> = self.marked.iter().cloned().collect();
                if ui.add_enabled(!marked.is_empty(), egui::Button::new(format!("Add {} marked mod(s)", marked.len()))).tip("Add the mods ticked in Library ▸ Mods to this preset.").clicked() {
                    for m in marked {
                        if !list.contains(&m) {
                            list.push(m);
                        }
                    }
                    changed = true;
                }
            }
        });
        if changed {
            let _ = ch.save();
            self.cfg_edit = Some(ch.cfg.clone());
        }
        if let Some(mods) = apply {
            let plan = ops::plan_preset(ch, &mods);
            self.propose(plan);
        }
    }

    fn conflicts_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.conflict_filter).hint_text("Filter paths or mods…").desired_width(300.0))
                .tip("Type part of a file path or mod name to narrow the list.");
            ui.label(RichText::new("Files provided by more than one package. Installed mods are listed first, in install order; the last installed one wins.").weak());
        });
        ui.separator();
        let f = self.conflict_filter.to_lowercase();
        let view: Vec<&(String, Vec<String>)> = self
            .conflicts
            .iter()
            .filter(|(p, ids)| f.is_empty() || p.to_lowercase().contains(&f) || ids.iter().any(|i| i.to_lowercase().contains(&f)))
            .collect();
        ui.label(format!("{} conflicting file(s)", view.len()));
        TableBuilder::new(ui)
            .id_salt("conflicts")
            .striped(true)
            .resizable(true)
            .auto_shrink(false)
            .column(Column::initial(520.0).clip(true))
            .column(Column::remainder().clip(true))
            .header(20.0, |mut h| {
                h.col(|ui| {
                    ui.strong("File");
                });
                h.col(|ui| {
                    ui.strong("Provided by");
                });
            })
            .body(|body| {
                body.rows(20.0, view.len(), |mut row| {
                    let (p, ids) = view[row.index()];
                    row.col(|ui| {
                        ui.label(p);
                    });
                    row.col(|ui| {
                        ui.label(ids.join("  ‹  "));
                    });
                });
            });
    }

    fn pack_tab(&mut self, ui: &mut egui::Ui) {
        let busy = self.busy();
        let lib = self.channel.as_ref().map(|c| c.library_dir().display().to_string()).unwrap_or_default();
        if self.pack.out_dir.is_empty() {
            self.pack.out_dir = lib.clone();
        }
        let f = &mut self.pack;
        ui.heading("Build a package from a folder");
        ui.label(RichText::new("The folder's contents must mirror the target folder. Output is a zip with an OMM-compatible modpack.xml.").weak());
        egui::Grid::new("pack").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label("Source folder");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut f.src).desired_width(420.0))
                    .tip("The folder that holds the mod's files, laid out exactly like the game folder.");
                if ui.button("…").tip("Browse for the folder.").clicked() {
                    if let Some(d) = pick_folder(&f.src) {
                        if f.identity.is_empty() {
                            f.identity = Path::new(&d).file_name().unwrap_or_default().to_string_lossy().replace(' ', "_");
                        }
                        f.src = d;
                    }
                }
            });
            ui.end_row();
            ui.label("Identity");
            ui.add(egui::TextEdit::singleline(&mut f.identity).hint_text("My_Mod_v1.0").desired_width(300.0))
                .tip("The package name. End it with _v and a version number (e.g. _v1.2) so updates can be recognised.");
            ui.end_row();
            ui.label("Category");
            ui.add(egui::TextEdit::singleline(&mut f.category).desired_width(200.0))
                .tip("Optional group name, e.g. Textures or Liveries. Used to filter the library.");
            ui.end_row();
            ui.label("Dependencies");
            ui.add(egui::TextEdit::singleline(&mut f.deps).hint_text("Other_Mod_v1.2, Base_Pack").desired_width(420.0))
                .tip("Other mods this one needs, separated by commas. They will be installed first automatically.");
            ui.end_row();
            ui.label("Thumbnail");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut f.thumbnail).desired_width(420.0))
                    .tip("Optional picture (PNG or JPG) shown next to the mod.");
                if ui.button("…").tip("Browse for a picture.").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Image", &["png", "jpg", "jpeg"]).pick_file() {
                        f.thumbnail = p.display().to_string();
                    }
                }
            });
            ui.end_row();
            ui.label("Compression");
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("method").selected_text(["Store (none)", "Deflate", "Zstandard"][f.method]).show_ui(ui, |ui| {
                    ui.selectable_value(&mut f.method, 0, "Store (none)").tip("No compression: fastest to build and install, biggest file.");
                    ui.selectable_value(&mut f.method, 1, "Deflate").tip("Standard zip compression: opens in any zip program.");
                    ui.selectable_value(&mut f.method, 2, "Zstandard").tip("Best choice: small files and very fast to install. Some old zip programs can't open it.");
                })
                .response
                .tip("How the package is compressed.");
                if f.method > 0 {
                    let max = if f.method == 1 { 9 } else { 19 };
                    ui.add(egui::Slider::new(&mut f.level, 1..=max).text("level"))
                        .tip("Higher = smaller file but slower to build. Installing speed is barely affected.");
                }
            });
            ui.end_row();
            ui.label("Output folder");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut f.out_dir).desired_width(420.0))
                    .tip("Where the finished package is saved.");
                if ui.button("…").tip("Browse for the output folder.").clicked() {
                    if let Some(d) = pick_folder(&f.out_dir) {
                        f.out_dir = d;
                    }
                }
                if !lib.is_empty() && ui.small_button("Library").tip("Save it straight into this channel's library so it is ready to install.").clicked() {
                    f.out_dir = lib.clone();
                }
            });
            ui.end_row();
            ui.label("Description");
            ui.add(egui::TextEdit::multiline(&mut f.description).desired_rows(8).desired_width(520.0))
                .tip("Optional text shown when someone clicks the mod: what it does, credits, notes.");
            ui.end_row();
        });
        let ready = !f.src.is_empty() && !f.identity.trim().is_empty() && !f.out_dir.is_empty();
        if ui.add_enabled(ready && !busy, egui::Button::new("Build package")).tip("Create the package zip. Needs a source folder, a name and an output folder.").clicked() {
            let meta = PackMeta {
                identity: f.identity.trim().to_string(),
                description: f.description.clone(),
                category: f.category.trim().to_string(),
                dependencies: f.deps.split([',', ';']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
                thumbnail: if f.thumbnail.trim().is_empty() { None } else { Some(PathBuf::from(f.thumbnail.trim())) },
            };
            let comp = match f.method {
                0 => Compression::Store,
                1 => Compression::Deflate(f.level.min(9)),
                _ => Compression::Zstd(f.level),
            };
            let src = PathBuf::from(&f.src);
            let out = PathBuf::from(&f.out_dir).join(format!("{}.zip", util::safe_name(&meta.identity)));
            self.spawn("Building package", move |p| {
                JobOut::Message(pack::create_package(&src, &out, &meta, comp, p).map(|_| format!("Package written to {}", out.display())))
            });
        }
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        let Some(c) = &mut self.cfg_edit else {
            ui.label("No channel open.");
            return;
        };
        let mut save = false;
        let mut revert = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("cfg").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut c.name).tip("The label shown on this channel's button at the top.");
                ui.end_row();
                ui.label("Target folder");
                ui.horizontal(|ui| {
                    let mut s = c.target.display().to_string();
                    if ui.add(egui::TextEdit::singleline(&mut s).desired_width(420.0)).tip("The game folder that mods in this channel are installed into.").changed() {
                        c.target = PathBuf::from(&s);
                    }
                    if ui.button("…").tip("Browse for the game folder.").clicked() {
                        if let Some(d) = pick_folder(&s) {
                            c.target = PathBuf::from(d);
                        }
                    }
                });
                ui.end_row();
                for (label, slot) in [("Library folder", &mut c.library), ("Backup folder", &mut c.backup)] {
                    ui.label(label);
                    ui.horizontal(|ui| {
                        let mut s = slot.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                        if ui.add(egui::TextEdit::singleline(&mut s).hint_text("(default, inside the channel folder)").desired_width(420.0)).tip(if label.starts_with("Library") { "Where this channel's mods are kept. Leave empty for the default." } else { "Where the saved original game files are kept. Leave empty for the default. Can't be changed while mods are installed." }).changed() {
                            *slot = if s.trim().is_empty() { None } else { Some(PathBuf::from(s.trim())) };
                        }
                        if ui.button("…").tip("Browse for a folder.").clicked() {
                            if let Some(d) = pick_folder(&s) {
                                *slot = Some(PathBuf::from(d));
                            }
                        }
                        if ui.small_button("Default").tip("Go back to the default folder inside the channel.").clicked() {
                            *slot = None;
                        }
                    });
                    ui.end_row();
                    if label.starts_with("Library") {
                        ui.label("");
                        ui.label(
                            RichText::new(
                                "Already keep your mods somewhere (e.g. an OVGME mods folder)? Choose that folder here and Save. \
                                 The mods are used where they are; nothing is copied into this program. Add new mods by putting \
                                 them in that folder and clicking Refresh.",
                            )
                            .weak(),
                        );
                        ui.end_row();
                    }
                }
                ui.label("Deploy mode");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut c.deploy_mode, DeployMode::Auto, "Automatic (recommended)").tip(
                        "Let the program pick the fastest method that works: hard links when your mods and the game are on the same drive, \
                         symbolic links when they are on different drives (if Windows allows it), otherwise copying.",
                    );
                    ui.radio_value(&mut c.deploy_mode, DeployMode::Copy, "Copy").tip("Always copy mod files into the game folder. Slowest, but the installed files are completely separate from your mods folder.");
                    ui.radio_value(&mut c.deploy_mode, DeployMode::HardLink, "Hard link (same drive only)")
                        .tip("For unzipped (folder) mods on the same drive as the game: the file appears in both places without using extra space, and installs instantly. Zipped mods are always copied.");
                    let can_sym = self.can_symlink;
                    ui.add_enabled_ui(can_sym || c.deploy_mode == DeployMode::Symlink, |ui| {
                        ui.radio_value(&mut c.deploy_mode, DeployMode::Symlink, "Symbolic link (any drive)").tip(if can_sym {
                            "For unzipped (folder) mods on any drive: the game gets a shortcut-like link to the file in your mods folder. \
                             Installs instantly and uses no extra space. Keep your mods folder in place while mods are installed. Zipped mods are always copied."
                        } else {
                            "Not available on this PC. Windows only allows symbolic links when its Developer Mode is on, which is meant for software \
                             developers and is not recommended for everyday use. You don't need it: Automatic and Copy work fine without it."
                        });
                    });
                });
                ui.end_row();
                {
                    let lib = c.library.clone().unwrap_or_else(|| PathBuf::from("?"));
                    let lib_drive = if c.library.is_some() { util::drive_letter(&lib) } else { util::drive_letter(&self.channel.as_ref().map(|ch| ch.dir.clone()).unwrap_or_default()) };
                    let game_drive = util::drive_letter(&c.target);
                    ui.label("");
                    let can_sym = self.can_symlink;
                    let lib_dir = c.library.clone().unwrap_or_else(|| self.channel.as_ref().map(|ch| ch.dir.join("Library")).unwrap_or_default());
                    let used = modman_core::channel::effective_deploy(c.deploy_mode, &lib_dir, &c.target, can_sym);
                    let _ = (lib_drive, game_drive);
                    let mut txt = format!("Unzipped mods will be installed with {}.", method_name(used));
                    let col = if used == DeployMode::Copy && c.deploy_mode != DeployMode::Copy { YELLOW } else { GREEN };
                    if c.deploy_mode == DeployMode::HardLink && used == DeployMode::Copy {
                        txt.push_str(" Hard links only work when your mods and the game folder are on the same drive.");
                    } else if matches!(c.deploy_mode, DeployMode::Symlink | DeployMode::Auto) && used == DeployMode::Copy && !can_sym {
                        txt.push_str(" That is normal when your mods and the game folder are on different drives.");
                    }
                    txt.push_str(" Zipped mods are always unpacked.");
                    ui.label(RichText::new(txt).color(col));
                    ui.end_row();
                }
                ui.label("Worker threads");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut c.threads).range(0..=64)).tip("How many files are copied at the same time. 0 lets the program choose. Drag or type a number.");
                    ui.label(RichText::new("0 = automatic. Use 1–2 for a hard disk, more for SSD/NVMe.").weak());
                });
                ui.end_row();
            });
            ui.separator();
            ui.checkbox(&mut c.dev_mode, "Folders in the library are packages (developer mode / JSGME style)")
                .tip("Treat unzipped folders in the library as mods. Handy for mods you are making or JSGME-style mods.");
            ui.checkbox(&mut c.show_hidden, "Include hidden files").tip("Also install files that Windows marks as hidden. Usually leave this off.");
            ui.checkbox(&mut c.restack, "When uninstalling a mod that is under other mods, re-install those mods afterwards")
                .tip("If a later mod overwrote some of this mod's files, it is taken off and put back automatically so it keeps working (recommended).");
            ui.checkbox(&mut c.clean_unused_deps, "Remove automatically installed dependencies when no longer needed")
                .tip("When you uninstall a mod, also remove mods that were only installed because it needed them.");
            ui.checkbox(&mut c.hash_on_install, "Hash installed files for deep verification (slower installs)")
                .tip("Record a fingerprint of every installed file so Verify (deep) can detect any change. Makes installing slower.");
            ui.checkbox(&mut c.upgrade_keep_old, "On repository update, keep the old package as .old")
                .tip("When a newer version is downloaded, keep the old file (renamed .old) instead of deleting it.");
            ui.separator();
            ui.strong("Warn before");
            ui.checkbox(&mut c.warn_overlaps, "installing mods that overwrite other mods").tip("Ask before installing a mod that changes files another installed mod already changed.");
            ui.checkbox(&mut c.warn_extra_install, "installing extra dependencies").tip("Ask before also installing mods that the chosen mod needs.");
            ui.checkbox(&mut c.warn_missing_deps, "installing mods with missing dependencies").tip("Warn when a mod needs another mod that is not in your library.");
            ui.checkbox(&mut c.warn_extra_uninstall, "uninstalling extra (dependent or overlapping) mods").tip("Ask before also removing mods that depend on, or sit on top of, the one you are uninstalling.");
            ui.separator();
            ui.horizontal(|ui| {
                save = ui.button("Save settings").tip("Save the changes on this page.").clicked();
                revert = ui.button("Revert").tip("Undo the changes on this page that haven't been saved.").clicked();
            });
        });
        if revert {
            self.cfg_edit = self.channel.as_ref().map(|c| c.cfg.clone());
        }
        if save {
            let Some(cfg) = self.cfg_edit.clone() else { return };
            if let Some(ch) = &mut self.channel {
                let moved_backup = ch.cfg.backup != cfg.backup && !ch.installed.is_empty();
                if moved_backup {
                    self.message("Not saved", "The backup folder cannot be changed while mods are installed. Uninstall everything first.");
                    return;
                }
                ch.cfg = cfg;
                if let Err(e) = ch.save() {
                    self.message("Save failed", format!("{e:#}"));
                    return;
                }
            }
            self.refresh();
            self.refresh_chan_list();
            self.log.push("Channel settings saved.".into());
        }
    }

    fn log_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Clear").tip("Empty the log and the Verify results.").clicked() {
                self.log.clear();
                self.verify.clear();
            }
        });
        if !self.verify.is_empty() {
            ui.colored_label(ORANGE, format!("Verify found {} issue(s):", self.verify.len()));
            egui::ScrollArea::vertical().id_salt("verify").max_height(200.0).show(ui, |ui| {
                for i in &self.verify {
                    ui.label(i.to_string());
                }
            });
            ui.separator();
        }
        egui::ScrollArea::vertical().id_salt("log").stick_to_bottom(true).auto_shrink(false).show(ui, |ui| {
            for l in &self.log {
                ui.label(RichText::new(l).monospace());
            }
        });
    }

    // ------------------------------------------------------------------ dialogs

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.dialog.take() else { return };
        let mut close = false;
        let mut after: Option<Box<dyn FnOnce(&mut App)>> = None;
        let detected = self.detected.clone();
        let hub_game = self.hub.map(|i| (self.hubs[i].cfg.game.clone(), self.hubs[i].cfg.name.clone())).unwrap_or_default();
        let profile = crate::games::profile_for_hub(&hub_game.0, &hub_game.1);
        let installs: Vec<PathBuf> = profile.and_then(|p| detected.iter().find(|d| d.id == p.id)).map(|d| d.installs.clone()).unwrap_or_default();
        let can_symlink = self.can_symlink;
        let resp = egui::Modal::new(Id::unique("dialog")).show(ctx, |ui| {
            ui.set_max_width(if matches!(d, Dialog::NewHub { .. } | Dialog::NewChannel { .. } | Dialog::Locations(_)) { 680.0 } else { 560.0 });
            match &mut d {
                Dialog::Message { title, text } => {
                    ui.heading(title.as_str());
                    ui.label(text.as_str());
                    if ui.button("OK").tip("Close this message.").clicked() {
                        close = true;
                    }
                }
                Dialog::Confirm { plan, warnings } => {
                    ui.heading("Please confirm");
                    for w in warnings.iter() {
                        ui.colored_label(ORANGE, format!("⚠ {w}"));
                    }
                    ui.separator();
                    ui.label("Steps:");
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for s in &plan.steps {
                            ui.label(format!("• {s}"));
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Continue").tip("Carry out the steps listed above.").clicked() {
                            let p = plan.clone();
                            after = Some(Box::new(move |a: &mut App| a.run_plan(p)));
                            close = true;
                        }
                        if ui.button("Cancel").tip("Close this window without changing anything.").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::NewHub { game, name, dir } => match crate::setup::hub_form(ui, game, name, dir, &detected) {
                    crate::setup::FormResult::Create => {
                        let path = PathBuf::from(dir.trim()).join(util::safe_name(name.trim()));
                        let n = name.trim().to_string();
                        let g = game.clone();
                        after = Some(Box::new(move |a: &mut App| match Hub::create(&path, &n) {
                            Ok(mut h) => {
                                h.cfg.game = g;
                                if let Err(e) = h.save() {
                                    a.log.push(format!("Could not save the hub's game: {e:#}"));
                                }
                                a.hubs.push(h);
                                let i = a.hubs.len() - 1;
                                a.select_hub(i);
                                a.dialog = Some(Dialog::NewChannel { name: String::new(), target: String::new(), use_existing: false, library: String::new(), hardlink: true });
                            }
                            Err(e) => a.message("Could not create the hub", format!("{e:#}")),
                        }));
                        close = true;
                    }
                    crate::setup::FormResult::Cancel => close = true,
                    crate::setup::FormResult::Open => {}
                },
                Dialog::NewChannel { name, target, use_existing, library, hardlink } => {
                    let Some(hi) = self.hub else {
                        close = true;
                        return;
                    };
                    let hub_dir = self.hubs[hi].dir.clone();
                    let existing: Vec<PathBuf> = self.hubs[hi]
                        .channels
                        .iter()
                        .filter_map(|c| modman_core::util::read_json::<ChannelConfig>(&c.join(modman_core::channel::CHANNEL_FILE)).ok())
                        .map(|c| c.target)
                        .collect();
                    let form = egui::ScrollArea::vertical()
                        .max_height(ui.ctx().content_rect().height() * 0.8)
                        .show(ui, |ui| crate::setup::channel_form(ui, name, target, use_existing, library, hardlink, can_symlink, &hub_dir, &existing, profile, &installs))
                        .inner;
                    match form {
                        crate::setup::FormResult::Create => {
                            let n = name.trim().to_string();
                            let t = PathBuf::from(target.trim());
                            let own_lib = if *use_existing { Some(PathBuf::from(library.trim())) } else { None };
                            let hl = *hardlink;
                            let can_sym = can_symlink;
                            let other = profile.map(|p| crate::games::folder_choices(p, &installs).iter().filter(|c| c.exists).count()).unwrap_or(0) > existing.len() + 1;
                            after = Some(Box::new(move |a: &mut App| {
                                let Some(hi) = a.hub else { return };
                                match a.hubs[hi].add_channel(&n, &t) {
                                    Ok(mut ch) => {
                                        if let Some(lib) = &own_lib {
                                            // Use the existing mods folder as is; drop the empty default one.
                                            let _ = std::fs::remove_dir(ch.library_dir());
                                            ch.cfg.library = Some(lib.clone());
                                        }
                                        let _ = can_sym;
                                        {
                                            if hl {
                                                ch.cfg.deploy_mode = DeployMode::Auto;
                                            } else {
                                                ch.cfg.deploy_mode = DeployMode::Copy;
                                                // They already decided; don't nag in the Library tab.
                                                ch.cfg.hardlink_hint_dismissed = true;
                                            }
                                        }
                                        {
                                            if let Err(e) = ch.save() {
                                                a.message("Could not save the channel", format!("{e:#}"));
                                                return;
                                            }
                                        }
                                        let dir = ch.dir.clone();
                                        a.open_channel(&dir);
                                        a.tab = Tab::Library;
                                        a.lib_view = LibView::Mods;
                                        a.log.push(format!("Channel \"{n}\" created; mods go into {}", t.display()));
                                        a.message("You're all set", crate::setup::next_steps(&n, &ch.library_dir(), own_lib.is_some(), other));
                                    }
                                    Err(e) => a.message("Could not create the channel", format!("{e:#}")),
                                }
                            }));
                            close = true;
                        }
                        crate::setup::FormResult::Cancel => close = true,
                        crate::setup::FormResult::Open => {}
                    }
                }
                Dialog::SavePreset { name } => {
                    ui.heading("Save preset");
                    ui.label("Saves the currently installed mods (not automatic dependencies) in install order.");
                    ui.text_edit_singleline(name);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!name.trim().is_empty(), egui::Button::new("Save")).tip("Save the preset with this name. An existing preset with the same name is replaced.").clicked() {
                            let n = name.trim().to_string();
                            after = Some(Box::new(move |a: &mut App| {
                                if let Some(ch) = &mut a.channel {
                                    let mods = ch.installed.iter().filter(|m| !m.as_dependency).map(|m| m.identity.clone()).collect();
                                    ch.cfg.presets.retain(|p| p.name != n);
                                    ch.cfg.presets.push(Preset { name: n, mods });
                                    let _ = ch.save();
                                    a.cfg_edit = Some(ch.cfg.clone());
                                }
                            }));
                            close = true;
                        }
                        if ui.button("Cancel").tip("Close this window without changing anything.").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Locations(form) => match egui::ScrollArea::vertical()
                    .max_height(ui.ctx().content_rect().height() * 0.8)
                    .show(ui, |ui| crate::setup::locations_form(ui, form, &detected))
                    .inner
                {
                    crate::setup::FormResult::Create => {
                        let l = form.to_locations();
                        after = Some(Box::new(move |a: &mut App| {
                            a.settings.documents = l.documents.clone();
                            a.settings.saved_games = l.saved_games.clone();
                            a.settings.game_roots = l.roots.clone();
                            a.settings.locations_done = true;
                            crate::games::set_locations(l);
                            a.detected = crate::games::detect_all();
                            a.save_settings();
                        }));
                        close = true;
                    }
                    crate::setup::FormResult::Cancel => {
                        if form.first_time {
                            after = Some(Box::new(|a: &mut App| {
                                a.settings.locations_done = true;
                                a.save_settings();
                            }));
                        }
                        close = true;
                    }
                    crate::setup::FormResult::Open => {}
                },
                Dialog::DeleteChannel(info) => {
                    let lib_line = if info.library_inside {
                        if info.library_mods > 0 {
                            format!("{} item(s) in its Library folder ({}) will be PERMANENTLY deleted: {}", info.library_mods, util::human_size(info.library_bytes), info.library.display())
                        } else {
                            "Its Library folder is empty.".to_string()
                        }
                    } else {
                        format!("Your mods folder is NOT touched: {}", info.library.display())
                    };
                    if !info.installed.is_empty() {
                        ui.heading(format!("Channel \"{}\" can't be deleted yet", info.name));
                        ui.label(format!(
                            "{} mod(s) from this channel are still installed in the game. Deleting the channel now would throw away the saved original game files, \
                             so the game could not be put back the way it was.",
                            info.installed.len()
                        ));
                        ui.label("Uninstall them first, then delete the channel.");
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button("Uninstall all mods in this channel…").tip("Switch to this channel and uninstall all its mods. You will see the steps first.").clicked() {
                                let (dir, ids) = (info.dir.clone(), info.installed.clone());
                                after = Some(Box::new(move |a: &mut App| {
                                    if a.channel.as_ref().map(|c| c.dir.as_path()) != Some(dir.as_path()) {
                                        a.open_channel(&dir);
                                    }
                                    a.tab = Tab::Library;
                                    a.uninstall(ids);
                                }));
                                close = true;
                            }
                            if ui.button("Cancel").tip("Close this window without changing anything.").clicked() {
                                close = true;
                            }
                        });
                    } else if info.step == 1 {
                        ui.heading(format!("Delete channel \"{}\"?", info.name));
                        ui.label("This removes the channel from this hub. What happens:");
                        ui.label(format!("• Its settings and backup folder are deleted ({}).", info.dir.display()));
                        if info.library_inside && info.library_mods > 0 {
                            ui.colored_label(RED, format!("• {lib_line}"));
                        } else {
                            ui.label(format!("• {lib_line}"));
                        }
                        if !info.target.as_os_str().is_empty() {
                            ui.label(format!("• The game folder is NOT touched: {}", info.target.display()));
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button("Continue…").tip("Go to the last warning. Nothing has been deleted yet.").clicked() {
                                info.step = 2;
                            }
                            if ui.button("Cancel").tip("Keep the channel.").clicked() {
                                close = true;
                            }
                        });
                    } else {
                        ui.heading(RichText::new("Last warning").color(RED));
                        ui.label(RichText::new(format!("Are you sure you want to delete the channel \"{}\"? This cannot be undone.", info.name)).strong());
                        if info.library_inside && info.library_mods > 0 {
                            ui.colored_label(RED, lib_line);
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui
                                .button(RichText::new(format!("Yes, delete \"{}\"", info.name)).color(RED))
                                .tip("Delete the channel now. This cannot be undone.")
                                .clicked()
                            {
                                let dir = info.dir.clone();
                                after = Some(Box::new(move |a: &mut App| a.delete_channel(&dir)));
                                close = true;
                            }
                            if ui.button("No, keep it").tip("Keep the channel. Nothing is deleted.").clicked() {
                                close = true;
                            }
                        });
                    }
                }
                Dialog::Discard { ids } => {
                    ui.heading("Discard backups?");
                    ui.colored_label(RED, "The saved original files of these mods will be deleted WITHOUT being restored. Their files stay in the game folder. Only do this if the game was reinstalled or repaired.");
                    for i in ids.iter() {
                        ui.label(format!("• {i}"));
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Discard").tip("Forget the saved original files of these mods. This cannot be undone.").clicked() {
                            let ids = ids.clone();
                            after = Some(Box::new(move |a: &mut App| {
                                if let Some(ch) = &a.channel {
                                    for i in ids.iter().filter(|i| ch.is_installed(i)) {
                                        match deploy::discard(ch, i) {
                                            Ok(()) => a.log.push(format!("Discarded backup of {i}")),
                                            Err(e) => a.log.push(format!("{i}: {e:#}")),
                                        }
                                    }
                                }
                                a.refresh();
                            }));
                            close = true;
                        }
                        if ui.button("Cancel").tip("Close this window without changing anything.").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::DeletePackages { ids } => {
                    ui.heading("Delete from library?");
                    ui.label("These package files/folders will be deleted from the library. Installed mods are skipped.");
                    for i in ids.iter() {
                        ui.label(format!("• {i}"));
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Delete").tip("Permanently delete these mod files from the library.").clicked() {
                            let ids = ids.clone();
                            after = Some(Box::new(move |a: &mut App| {
                                if let Some(ch) = &a.channel {
                                    for i in &ids {
                                        if ch.is_installed(i) {
                                            a.log.push(format!("{i} is installed; not deleted"));
                                            continue;
                                        }
                                        if let Some(p) = ch.package(i) {
                                            let r = if p.source.is_dir() { std::fs::remove_dir_all(&p.source) } else { std::fs::remove_file(&p.source) };
                                            match r {
                                                Ok(()) => a.log.push(format!("Deleted {}", p.source.display())),
                                                Err(e) => a.log.push(format!("{i}: {e}")),
                                            }
                                        }
                                    }
                                }
                                a.refresh();
                            }));
                            close = true;
                        }
                        if ui.button("Cancel").tip("Close this window without changing anything.").clicked() {
                            close = true;
                        }
                    });
                }
            }
        });
        if resp.should_close() && !matches!(d, Dialog::Confirm { .. } | Dialog::NewHub { .. } | Dialog::NewChannel { .. } | Dialog::DeleteChannel(_) | Dialog::Locations(_)) {
            close = true;
        }
        if !close {
            self.dialog = Some(d);
        }
        if let Some(f) = after {
            f(self);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_job(&ctx);

        // Drag & drop packages onto the window to add them to the library.
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if !dropped.is_empty() && self.channel.is_some() && !self.busy() {
            self.import(dropped);
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::top("selector").show(ui, |ui| self.selector_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        if self.tab == Tab::Library && self.lib_view == LibView::Mods && self.focus.is_some() {
            egui::Panel::right("details").resizable(true).default_size(380.0).min_size(260.0).show(ui, |ui| self.details(ui));
        }
        egui::CentralPanel::default_margins().show(ui, |ui| match self.tab {
            Tab::Library => self.library(ui),
            Tab::Network => self.network(ui),
            Tab::Dev => self.dev_tab(ui),
            Tab::Settings => self.settings_tab(ui),
            Tab::Log => self.log_tab(ui),
        });
        self.dialogs(&ctx);
    }

    fn on_exit(&mut self) {
        if let Some(j) = &self.job {
            j.progress.request_cancel();
        }
        self.save_settings();
    }
}
