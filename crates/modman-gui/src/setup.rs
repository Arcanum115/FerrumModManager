//! First-run guidance: welcome screen, "create a hub" and "create a channel" forms,
//! written in plain English. Known games (see games.rs) get their folders found and explained;
//! any other game works by choosing folders by hand.

use crate::app::Tip;
use crate::games::{self, Detected, Profile};
use eframe::egui::{self, Color32, RichText};
use modman_core::{hub::HUB_FILE, util};
use std::path::{Path, PathBuf};

const GREEN: Color32 = Color32::from_rgb(90, 190, 110);
const YELLOW: Color32 = Color32::from_rgb(210, 190, 80);
const RED: Color32 = Color32::from_rgb(230, 90, 80);

fn installs_of<'a>(detected: &'a [Detected], id: &str) -> &'a [PathBuf] {
    detected.iter().find(|d| d.id == id).map(|d| d.installs.as_slice()).unwrap_or(&[])
}
fn drive(p: &Path) -> Option<char> {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    (b.len() >= 2 && b[1] == b':').then(|| (b[0] as char).to_ascii_uppercase())
}

fn is_inside(child: &Path, parent: &Path) -> bool {
    let c = child.to_string_lossy().to_lowercase().replace('/', "\\");
    let p = parent.to_string_lossy().to_lowercase().replace('/', "\\");
    let p = p.trim_end_matches('\\');
    c == p || c.starts_with(&format!("{p}\\"))
}

fn note(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).weak());
}

fn step_title(ui: &mut egui::Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text).strong().size(15.0));
}

// ---------------------------------------------------------------- welcome

pub enum WelcomeAction {
    None,
    NewHub,
    OpenHub,
    NewChannel,
}

pub fn welcome(ui: &mut egui::Ui, has_hub: bool) -> WelcomeAction {
    let mut act = WelcomeAction::None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.set_max_width(720.0);
        ui.add_space(20.0);
        ui.heading(RichText::new("Welcome to Ferrum Mod Manager").size(24.0));
        ui.add_space(6.0);
        ui.label(
            "This program puts mods into your game and can take them out again cleanly. \
             Before a mod replaces a game file, a copy of the original is saved, so uninstalling \
             always puts the game back exactly the way it was.",
        );
        step_title(ui, "How it is organised");
        egui::Grid::new("concepts").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
            ui.label(RichText::new("Hub").strong());
            ui.label("One per game. It is a folder on your PC where this program keeps your mods and the saved copies of game files.");
            ui.end_row();
            ui.label(RichText::new("Channel").strong());
            ui.label("A channel is one folder of the game that mods go into, such as the game's install folder, its Data or Mods folder, or a settings folder in Documents. Many games need just one; some need two or three (one channel each).");
            ui.end_row();
            ui.label(RichText::new("Library").strong());
            ui.label("The list of mods you have added to a channel. Double-click a mod to install it; double-click it again to remove it.");
            ui.end_row();
        });
        step_title(ui, "Getting started");
        if !has_hub {
            ui.label("You only need to do this once. It takes two short steps: create a hub, then a channel.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Create a hub  (step 1 of 2)").size(15.0)).min_size(egui::vec2(220.0, 32.0))).tip("Start setting up: first you create a hub, the home for one game's mods.").clicked() {
                    act = WelcomeAction::NewHub;
                }
                if ui.button("I already have a hub: open it…").tip("Choose a hub folder you made before (it contains a file called hub.json).").clicked() {
                    act = WelcomeAction::OpenHub;
                }
            });
        } else {
            ui.label("Your hub is ready. Now choose which game folder the mods should go into.");
            ui.add_space(6.0);
            if ui.add(egui::Button::new(RichText::new("Create a channel  (step 2 of 2)").size(15.0)).min_size(egui::vec2(240.0, 32.0))).tip("Choose which game folder your mods should go into.").clicked() {
                act = WelcomeAction::NewChannel;
            }
        }
    });
    act
}

// ---------------------------------------------------------------- game locations

/// Editable state of the Game locations screen.
pub struct LocationsForm {
    pub roots: Vec<String>,
    /// Empty = automatic.
    pub documents: String,
    pub saved_games: String,
    pub first_time: bool,
    /// Games found with the settings as they are on screen.
    pub found: Vec<(String, PathBuf)>,
    pub dirty: bool,
}

impl LocationsForm {
    pub fn to_locations(&self) -> games::Locations {
        let opt = |s: &str| (!s.trim().is_empty()).then(|| PathBuf::from(s.trim()));
        games::Locations {
            documents: opt(&self.documents),
            saved_games: opt(&self.saved_games),
            roots: self.roots.iter().filter(|r| !r.trim().is_empty()).map(|r| PathBuf::from(r.trim())).collect(),
        }
    }

    fn rescan(&mut self) {
        self.found = games::detect_with(&self.to_locations())
            .into_iter()
            .filter_map(|d| {
                let p = games::profile(d.id)?;
                Some((p.name.to_string(), d.installs.first()?.clone()))
            })
            .collect();
        self.dirty = false;
    }
}

pub fn locations_form(ui: &mut egui::Ui, f: &mut LocationsForm, detected: &[Detected]) -> FormResult {
    let mut result = FormResult::Open;
    if f.dirty {
        f.rescan();
    }
    ui.set_max_width(640.0);
    ui.heading("Where are your games?");
    ui.label(
        "Tell the program where your games are installed and where Windows keeps your game settings. It uses this to find your games \
         and to suggest where each kind of mod should go. You can change this any time with File ▸ Game locations.",
    );

    step_title(ui, "1.  Drives or folders where your games are installed");
    note(ui, "Pick a whole drive (like E:\\) or a games folder (like D:\\SteamLibrary or E:\\Games). Steam games are found automatically even without this.");
    let mut remove = None;
    for (i, r) in f.roots.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(r.as_str()).monospace());
            if ui.small_button("✖").tip("Remove this location from the list.").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        f.roots.remove(i);
        f.dirty = true;
    }
    if f.roots.is_empty() {
        ui.label(RichText::new("(none added yet)").weak());
    }
    ui.horizontal_wrapped(|ui| {
        if ui.button("＋ Add drive or folder…").tip("Choose a drive or folder that holds installed games.").clicked() {
            if let Some(p) = crate::app::pick_folder("") {
                if !f.roots.iter().any(|r| r.eq_ignore_ascii_case(&p)) {
                    f.roots.push(p);
                    f.dirty = true;
                }
            }
        }
        let suggestions: Vec<PathBuf> = games::suggested_roots(detected)
            .into_iter()
            .filter(|s| !f.roots.iter().any(|r| r.eq_ignore_ascii_case(&s.display().to_string())))
            .collect();
        if !suggestions.is_empty() {
            ui.label(RichText::new("Suggested:").weak());
            for s in suggestions {
                if ui.button(format!("＋ {}", s.display())).tip("Games or a Steam library were found on this drive. Click to add it.").clicked() {
                    f.roots.push(s.display().to_string());
                    f.dirty = true;
                }
            }
        }
    });

    let mut folder_row = |ui: &mut egui::Ui, value: &mut String, auto: PathBuf, title: &str, help: &str| {
        step_title(ui, title);
        note(ui, help);
        ui.horizontal(|ui| {
            let r = ui
                .add(egui::TextEdit::singleline(value).hint_text(format!("Automatic: {}", auto.display())).desired_width(420.0))
                .tip("Leave empty to use the folder Windows reports (shown in grey). Type or browse to use a different one.");
            if r.changed() {
                f.dirty = true;
            }
            if ui.button("Browse…").tip("Pick the folder with a folder browser.").clicked() {
                let start = if value.trim().is_empty() { auto.display().to_string() } else { value.clone() };
                if let Some(p) = crate::app::pick_folder(&start) {
                    *value = p;
                    f.dirty = true;
                }
            }
            if !value.trim().is_empty() && ui.small_button("Automatic").tip("Go back to the folder Windows reports.").clicked() {
                value.clear();
                f.dirty = true;
            }
        });
        let shown = if value.trim().is_empty() { auto } else { PathBuf::from(value.trim()) };
        if !shown.is_dir() {
            ui.colored_label(YELLOW, "That folder doesn't exist.");
        }
    };
    let (mut docs, mut saved) = (std::mem::take(&mut f.documents), std::mem::take(&mut f.saved_games));
    folder_row(
        ui,
        &mut docs,
        games::auto_documents(),
        "2.  Your Documents folder",
        "Many games keep settings and saves here, in My Games (for example Fallout: New Vegas uses Documents\\My Games\\FalloutNV).",
    );
    folder_row(
        ui,
        &mut saved,
        games::auto_saved_games(),
        "3.  Your Saved Games folder",
        "Some games keep settings, saves and add-ons here (for example DCS World uses Saved Games\\DCS).",
    );
    f.documents = docs;
    f.saved_games = saved;

    step_title(ui, "Games found");
    if f.found.is_empty() {
        note(ui, "None of the games this program knows were found yet. That's fine: any game can still be set up by choosing its folders yourself.");
    } else {
        egui::Grid::new("found_games").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
            for (name, path) in &f.found {
                ui.colored_label(GREEN, format!("✔ {name}"));
                ui.label(RichText::new(path.display().to_string()).monospace());
                ui.end_row();
            }
        });
    }

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.button(if f.first_time { "Save and continue" } else { "Save" }).tip("Remember these locations.").clicked() {
            result = FormResult::Create;
        }
        let cancel = if f.first_time { "Skip for now" } else { "Cancel" };
        if ui.button(cancel).tip("Close without changing anything. You can set this later with File ▸ Game locations.").clicked() {
            result = FormResult::Cancel;
        }
    });
    result
}

// ---------------------------------------------------------------- hub form

pub enum FormResult {
    Open,
    Cancel,
    Create,
}

pub fn hub_form(ui: &mut egui::Ui, game: &mut String, name: &mut String, dir: &mut String, detected: &[Detected]) -> FormResult {
    let mut result = FormResult::Open;
    ui.set_max_width(640.0);
    ui.heading("Step 1 of 2: Create a hub");
    ui.label("A hub is the home for one game's mods. You normally need just one hub per game.");

    step_title(ui, "1.  Which game is it for?");
    note(ui, "For the games listed, this program knows where they are installed and which folders mods go into, and will guide you. \
              Any other game works too: choose \"Another game\" and pick its folders yourself.");
    let profile_names: Vec<&str> = games::PROFILES.iter().map(|p| p.name).collect();
    let mut pick: Option<&str> = None;
    // Search box + scrollable list, so a long list of games stays manageable.
    let search_id = egui::Id::unique("hub_form_game_search");
    let mut search: String = ui.data_mut(|d| d.get_temp::<String>(search_id)).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut search).hint_text("Search games…").desired_width(260.0))
            .tip("Type part of a game's name to narrow the list.");
        if ui.add(egui::Button::selectable(game.is_empty(), "Another game (not listed)…")).tip("A game that isn't listed. Everything works the same; you just choose its folders yourself.").clicked() {
            pick = Some("");
        }
    });
    let q = search.trim().to_lowercase();
    let mut sorted: Vec<&Profile> = games::PROFILES.iter().filter(|p| q.is_empty() || p.name.to_lowercase().contains(&q)).collect();
    // Games found on this PC first, then alphabetical.
    sorted.sort_by_key(|p| (installs_of(detected, p.id).is_empty(), p.name));
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::ScrollArea::vertical().id_salt("game_list").max_height(170.0).auto_shrink([false, true]).show(ui, |ui| {
            if sorted.is_empty() {
                ui.label(RichText::new("No game matches. Choose \"Another game (not listed)\" to set it up yourself.").weak());
            }
            for p in sorted {
                let inst = installs_of(detected, p.id);
                let found = !inst.is_empty();
                let label = if found {
                    RichText::new(format!("✔  {}     {}", p.name, inst[0].display())).color(GREEN)
                } else {
                    RichText::new(format!("     {}     (not found on this PC)", p.name))
                };
                let tip = if found {
                    format!("{} was found on this PC: {}", p.name, inst[0].display())
                } else {
                    format!("{} was not found automatically. You can still choose it and pick its folder yourself.", p.name)
                };
                let r = ui.add_sized([ui.available_width(), 22.0], egui::Button::selectable(game.as_str() == p.id, label).wrap_mode(egui::TextWrapMode::Truncate));
                if r.tip(&tip).clicked() {
                    pick = Some(p.id);
                }
            }
        });
    });
    ui.data_mut(|d| d.insert_temp(search_id, search));    if let Some(id) = pick {
        let was_auto = name.trim().is_empty() || profile_names.contains(&name.trim());
        *game = id.to_string();
        if was_auto {
            *name = games::profile(id).map(|p| p.name.to_string()).unwrap_or_default();
        }
    }
    let profile = games::profile(game);
    let installs = profile.map(|p| installs_of(detected, p.id)).unwrap_or(&[]);
    match profile {
        Some(p) if !installs.is_empty() => {
            ui.colored_label(GREEN, format!("Found {} at {}", p.name, installs[0].display()));
        }
        Some(p) => {
            ui.colored_label(YELLOW, format!("{} was not found automatically. That's fine: in step 2 you can choose its folder yourself.", p.name));
        }
        None => note(ui, "In step 2 you will choose the game's folder yourself."),
    }

    step_title(ui, "2.  Give it a name");
    ui.add(egui::TextEdit::singleline(name).hint_text("e.g. the game's name").desired_width(300.0)).tip("A name for this hub, usually the game's name.");
    note(ui, "This is just a label so you can recognise it.");

    step_title(ui, "3.  Choose where to keep it");
    ui.label("Your mods and the saved copies of the original game files will be stored here. It can grow to several gigabytes, so pick a drive with free space.");
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(dir).hint_text("Choose a folder…").desired_width(420.0)).tip("The folder the hub will be created in. Type a path or use Browse.");
        if ui.button("Browse…").tip("Pick the folder with a folder browser.").clicked() {
            if let Some(p) = crate::app::pick_folder(dir) {
                *dir = p;
            }
        }
    });
    // Suggestions
    let game_label = profile.map(|p| p.name).unwrap_or("the game");
    let mut suggestions: Vec<(String, String)> = Vec::new();
    for inst in installs {
        if let Some(d) = drive(inst) {
            let s = format!("{d}:\\Mod Manager");
            if !suggestions.iter().any(|x| x.0 == s) {
                suggestions.push((s, format!("same drive as {game_label} ({d}:), recommended")));
            }
        }
    }
    let docs = games::documents().join("Mod Manager").display().to_string();
    suggestions.push((docs, "your Documents folder".into()));
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Suggestions:").weak());
        for (path, why) in &suggestions {
            if ui.button(path).tip(&format!("Use this folder ({why}).")).clicked() {
                *dir = path.clone();
            }
            ui.label(RichText::new(format!("({why})")).weak());
        }
    });
    let game_dirs: Vec<PathBuf> = profile.map(|p| games::folder_choices(p, installs).into_iter().map(|c| c.path).collect()).unwrap_or_default();
    // Feedback
    let mut problem: Option<&str> = None;
    if name.trim().is_empty() {
        problem = Some("Type a name for the hub (step 2).");
    } else if dir.trim().is_empty() {
        problem = Some("Choose where to keep the hub (step 3).");
    }
    if !name.trim().is_empty() && !dir.trim().is_empty() {
        let full = PathBuf::from(dir.trim()).join(util::safe_name(name.trim()));
        ui.add_space(6.0);
        ui.label(format!("The hub will be created in:  {}", full.display()));
        if game_dirs.iter().chain(installs.iter()).any(|g| is_inside(&full, g)) {
            ui.colored_label(RED, "That folder is inside the game's own folders. Choose a separate folder so the game and your mod storage don't get mixed up.");
            problem = Some("Choose a folder outside the game.");
        } else if full.join(HUB_FILE).exists() {
            ui.colored_label(RED, "There is already a hub in that folder. Use \"I already have a hub: open it\" instead, or pick another name.");
            problem = Some("A hub already exists there.");
        } else if let (Some(d), Some(g)) = (drive(&full), installs.first().and_then(|p| drive(p))) {
            if d != g {
                ui.colored_label(
                    YELLOW,
                    format!(
                        "Tip: this is on drive {d}: but {game_label} is on drive {g}:. That works, but installing and removing large mods \
                         will be slower, because original files have to be copied between drives instead of just moved."
                    ),
                );
            } else {
                ui.colored_label(GREEN, format!("Good choice: the same drive as {game_label}, so backing up even huge game files is instant."));
            }
        }
    }

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.add_enabled(problem.is_none(), egui::Button::new("Create hub and continue  ▶")).tip("Create the hub, then go on to step 2. If greyed out, the note on the right says what is missing.").clicked() {
            result = FormResult::Create;
        }
        if ui.button("Cancel").tip("Close without creating a hub.").clicked() {
            result = FormResult::Cancel;
        }
        if let Some(p) = problem {
            ui.label(RichText::new(p).weak());
        }
    });
    result
}

// ---------------------------------------------------------------- channel form


/// `existing_targets`: target folders of channels already in this hub.
pub fn channel_form(
    ui: &mut egui::Ui,
    name: &mut String,
    target: &mut String,
    use_existing: &mut bool,
    library: &mut String,
    hardlink: &mut bool,
    can_symlink: bool,
    hub_dir: &Path,
    existing_targets: &[PathBuf],
    profile: Option<&'static Profile>,
    installs: &[PathBuf],
) -> FormResult {
    let mut result = FormResult::Open;
    ui.set_max_width(660.0);
    ui.heading("Step 2 of 2: Create a channel");
    ui.label(
        "A channel connects your mods to one folder of the game. When you install a mod from this channel, \
         its files are copied into that folder. When you uninstall it, the folder is put back exactly how it was.",
    );

    let choices = profile.map(|p| games::folder_choices(p, installs)).unwrap_or_default();
    let auto_names: Vec<String> = choices.iter().map(|c| c.spec.channel.to_string()).collect();

    step_title(ui, "1.  Which folder should these mods go into?");
    note(ui, "Check the mod's instructions; they usually say where its files belong. Click one of the options below.");
    match profile {
        Some(p) if installs.is_empty() => {
            ui.colored_label(YELLOW, format!("{} was not found automatically. Click \"Another folder…\" and choose the folder yourself.", p.name));
        }
        None => {
            ui.label("Choose the folder of your game that the mod's instructions say to copy files into. Often that is the game's install folder, or a Data or Mods folder inside it.");
        }
        _ => {}
    }
    for c in &choices {
        let selected = Path::new(target.trim()) == c.path;
        let used = existing_targets.iter().any(|t| *t == c.path);
        if !c.exists {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("○").size(16.0).weak());
                    ui.label(RichText::new(c.spec.title).strong().weak());
                    ui.label(RichText::new(c.path.display().to_string()).monospace().weak());
                });
                ui.label(RichText::new("This folder doesn't exist yet. Start the game once so it gets created, or choose it with \"Another folder…\" later.").weak());
            });
            continue;
        }
        let frame = egui::Frame::group(ui.style()).fill(if selected { ui.visuals().selection.bg_fill.gamma_multiply(0.35) } else { Color32::TRANSPARENT });
        let resp = frame
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if selected { "◉" } else { "○" }).size(16.0));
                    ui.label(RichText::new(c.spec.title).strong());
                    ui.label(RichText::new(c.path.display().to_string()).monospace());
                    if used {
                        ui.label(RichText::new("(you already have a channel for this)").weak());
                    }
                });
                ui.label(RichText::new(c.spec.help).weak());
            })
            .response
            .interact(egui::Sense::click())
            .on_hover_text("Click to install this channel's mods into this folder.");
        if resp.clicked() {
            *target = c.path.display().to_string();
            if name.trim().is_empty() || auto_names.iter().any(|a| a == name.trim()) {
                *name = c.spec.channel.to_string();
            }
        }
    }
    ui.horizontal(|ui| {
        if ui.button("Another folder…").tip("Pick a different folder for mods to go into.").clicked() {
            if let Some(p) = crate::app::pick_folder(target) {
                *target = p;
            }
        }
        ui.add(egui::TextEdit::singleline(target).hint_text("or type a folder path").desired_width(420.0)).tip("The game folder mods will be installed into. Click an option above, browse, or type a path.");
    });

    step_title(ui, "2.  Name this channel");
    ui.add(egui::TextEdit::singleline(name).hint_text("e.g. Game Folder, or Data").desired_width(300.0)).tip("A label for this channel. It is shown on its button at the top of the window.");
    note(ui, "This is just a label. It is shown in the Channel list at the top of the window.");

    step_title(ui, "3.  Where are your mods kept?");
    let option = |ui: &mut egui::Ui, selected: bool, title: &str, help: &str| -> bool {
        let frame = egui::Frame::group(ui.style()).fill(if selected { ui.visuals().selection.bg_fill.gamma_multiply(0.35) } else { Color32::TRANSPARENT });
        frame
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if selected { "◉" } else { "○" }).size(16.0));
                    ui.label(RichText::new(title).strong());
                });
                ui.label(RichText::new(help).weak());
            })
            .response
            .interact(egui::Sense::click())
            .on_hover_text("Click to choose this option.")
            .clicked()
    };
    if option(
        ui,
        !*use_existing,
        "Let this program keep them",
        "Mods you add (with the Add buttons or by dragging them onto the window) are copied into this channel's own Library folder. Best if you are starting fresh.",
    ) {
        *use_existing = false;
    }
    if option(
        ui,
        *use_existing,
        "I already keep my mods in a folder: use that folder",
        "Use a folder where your mods already are, for example an OVGME/JSGME mods folder or OMM's \"custom directory\". \
         The mods stay where they are and nothing is copied into this program. Files are only copied into the game when you install a mod. \
         To add new mods later, put them in that folder and click Refresh.",
    ) {
        *use_existing = true;
    }
    if *use_existing {
        ui.horizontal(|ui| {
            if ui.button("Browse…").tip("Pick the folder that holds your mods (each mod is a sub-folder or a zip file inside it).").clicked() {
                if let Some(p) = crate::app::pick_folder(library) {
                    *library = p;
                }
            }
            ui.add(egui::TextEdit::singleline(library).hint_text("Your mods folder, e.g. C:\\...\\OVGME Mods\\DCS World Core").desired_width(440.0))
                .tip("The folder that holds your mods. Each mod is a sub-folder or a zip file inside it.");
        });
        let lib = PathBuf::from(library.trim());
        if lib.is_dir() {
            let count = std::fs::read_dir(&lib)
                .map(|rd| {
                    rd.filter_map(|e| e.ok())
                        .filter(|e| {
                            let p = e.path();
                            p.is_dir() || p.extension().is_some_and(|x| x.eq_ignore_ascii_case("zip") || x.eq_ignore_ascii_case("ozp"))
                        })
                        .count()
                })
                .unwrap_or(0);
            if count == 0 {
                ui.colored_label(YELLOW, "No mods were found in this folder yet (no sub-folders or zip files). That is fine if you plan to put them there later.");
            } else {
                ui.colored_label(GREEN, format!("Found {count} mod(s) in this folder."));
            }
        }
    }

    // Feedback
    let mut problem: Option<&str> = None;
    let t = PathBuf::from(target.trim());
    let lib = PathBuf::from(library.trim());
    if target.trim().is_empty() {
        problem = Some("Choose a game folder (step 1).");
    } else if !t.is_dir() {
        ui.colored_label(RED, "That folder does not exist.");
        problem = Some("Choose a folder that exists.");
    } else if name.trim().is_empty() {
        problem = Some("Type a name for the channel (step 2).");
    } else if *use_existing && library.trim().is_empty() {
        problem = Some("Choose your mods folder (step 3).");
    } else if *use_existing && !lib.is_dir() {
        ui.colored_label(RED, "Your mods folder does not exist.");
        problem = Some("Choose a mods folder that exists.");
    } else if *use_existing && (is_inside(&lib, &t) || is_inside(&t, &lib)) {
        ui.colored_label(RED, "The mods folder and the game folder must be separate folders (neither inside the other).");
        problem = Some("Mods folder overlaps the game folder.");
    }
    if problem.is_none() {
        let chdir = hub_dir.join(util::safe_name(name.trim()));
        if chdir.exists() {
            ui.colored_label(RED, "This hub already has a channel with that name. Pick a different name.");
            problem = Some("Name already used.");
        } else if is_inside(&chdir, &t) {
            ui.colored_label(RED, "The hub is inside this game folder, which would mix your mod storage into the game. Choose another folder.");
            problem = Some("Hub is inside the target.");
        } else {
            if existing_targets.iter().any(|e| *e == t) {
                ui.colored_label(
                    YELLOW,
                    "Another channel in this hub already installs into this folder. Two channels changing the same folder can undo each other's work, so this is not recommended.",
                );
            }
            step_title(ui, "What will be created");
            egui::Grid::new("created").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label(RichText::new("Library").strong());
                ui.vertical(|ui| {
                    if *use_existing {
                        ui.label(RichText::new(lib.display().to_string()).monospace());
                        note(ui, "Your existing mods folder, used as it is. Nothing is copied or moved out of it.");
                    } else {
                        ui.label(RichText::new(chdir.join("Library").display().to_string()).monospace());
                        note(ui, "Your mods (zip files or folders) are kept here. You can also drag them onto the window.");
                    }
                });
                ui.end_row();
                ui.label(RichText::new("Backups").strong());
                ui.vertical(|ui| {
                    ui.label(RichText::new(chdir.join("Backup").display().to_string()).monospace());
                    note(ui, "Saved copies of the original game files. Don't delete or edit this folder while mods are installed.");
                });
                ui.end_row();
            });

            let lib_path = if *use_existing { lib.clone() } else { chdir.join("Library") };
            if util::same_drive(&lib_path, &t) {
                step_title(ui, "4.  Faster installs (your mods and the game are on the same drive)");
                ui.checkbox(hardlink, RichText::new("Install unzipped mods instantly with hard links (recommended)").strong())
                    .tip("Instead of copying, each file is made to appear in both places at once. Installs and uninstalls take seconds and use no extra disk space.");
                note(
                    ui,
                    &format!(
                        "Both folders are on drive {}:, so mod files don't need to be copied: the same file can appear in your mods folder and in the game at once. \
                         Installs take seconds even for very large mods, and no extra disk space is used. Zipped mods are still unpacked normally. \
                         One thing to know: if the game ever edits an installed file, the file in your mods folder changes too. \
                         You can change this later in Channel settings ▸ Deploy mode.",
                        util::drive_letter(&t).unwrap_or('?')
                    ),
                );
            } else {
                step_title(ui, "4.  Faster installs");
                if can_symlink {
                    ui.checkbox(hardlink, RichText::new("Install unzipped mods instantly with symbolic links (recommended)").strong())
                        .tip("Instead of copying, the game gets a link to each file in your mods folder. Installs take seconds and use no extra disk space.");
                    note(
                        ui,
                        "Your mods and the game folder are on different drives, so files would normally be copied. With symbolic links the game instead gets a link \
                         to each file in your mods folder: installs take seconds and use no extra space. New files a mod adds work the same way. \
                         Keep your mods folder where it is while mods are installed. Zipped mods are still unpacked normally. \
                         You can change this later in Channel settings ▸ Deploy mode.",
                    );
                } else {
                    note(
                        ui,
                        "Your mods and the game folder are on different drives, so mod files will be copied into the game. That is the normal, \
                         safe way and needs nothing from you.",
                    );
                }
            }
        }
    }
    if let Some(p) = profile {
        if !p.tip.is_empty() {
            ui.add_space(6.0);
            note(ui, p.tip);
        }
        if choices.len() > 1 {
            note(ui, "Create this channel first; you can add one for another folder later with the ＋ next to the channel buttons.");
        }
    }

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.add_enabled(problem.is_none(), egui::Button::new("Create channel")).tip("Create the channel. If greyed out, the note on the right says what is missing.").clicked() {
            result = FormResult::Create;
        }
        if ui.button("Cancel").tip("Close without creating a channel.").clicked() {
            result = FormResult::Cancel;
        }
        if let Some(p) = problem {
            ui.label(RichText::new(p).weak());
        }
    });
    result
}

/// Shown after a channel has been created.
pub fn next_steps(channel: &str, library: &Path, own_folder: bool, other_folder_available: bool) -> String {
    let add = if own_folder {
        format!(
            "1.  Your mods: the mods in {} are already listed. To add more, put them in that folder the way you normally do, \
             then click \"⟳ Refresh\". (Don't use the Add buttons for this channel: they would copy mods into that folder.)\n\n",
            library.display()
        )
    } else {
        format!(
            "1.  Add mods: drag mod zip files or folders onto this window, or click \"＋ Add to library…\". \
             They are copied into the library ({}), so you can tidy up your Downloads folder afterwards.\n\n",
            library.display()
        )
    };
    let mut s = format!(
        "Your channel \"{channel}\" is ready. Here is what to do next:\n\n{add}\
         2.  Install: double-click a mod in the list, or tick several and click \"▶ Install marked\". \
         Before a mod changes a game file, a copy of the original is saved.\n\n\
         3.  Uninstall: double-click an installed mod. The original game files are put back.\n\n\
         Colours in the list: green = installed, grey = not installed, orange = overlaps another mod, \
         red = there is a problem (click the mod to see details on the right).\n\n\
         After a game update, use Tools ▸ Verify installed files to check that your mods are still in place."
    );
    if other_folder_available {
        s.push_str("\n\nIf you also want mods in another folder of this game, click the ＋ next to the channel buttons.");
    }
    s
}
