//! Hubs (one per game) group channels; app settings remember which hubs are open.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::channel::{CHANNEL_FILE, Channel};
use crate::util;

pub const HUB_FILE: &str = "hub.json";
/// Folder in %APPDATA% holding the app settings.
pub const SETTINGS_DIR: &str = "FerrumModManager";
/// Settings folder used before the program was named Ferrum Mod Manager.
const OLD_SETTINGS_DIR: &str = "ModManagerRust";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct HubConfig {
    pub name: String,
    pub notes: String,
    /// Built-in game profile id (empty = another game).
    pub game: String,
}

#[derive(Debug, Clone)]
pub struct Hub {
    pub dir: PathBuf,
    pub cfg: HubConfig,
    /// Channel folders found under the hub folder, sorted by name.
    pub channels: Vec<PathBuf>,
}

impl Hub {
    pub fn create(dir: &Path, name: &str) -> Result<Hub> {
        if dir.join(HUB_FILE).exists() {
            bail!("a hub already exists in {}", dir.display());
        }
        fs::create_dir_all(dir)?;
        let cfg = HubConfig { name: name.to_string(), ..Default::default() };
        util::write_json_atomic(&dir.join(HUB_FILE), &cfg)?;
        Hub::open(dir)
    }

    pub fn open(dir: &Path) -> Result<Hub> {
        let cfg: HubConfig = util::read_json(&dir.join(HUB_FILE))?;
        let mut hub = Hub { dir: dir.to_path_buf(), cfg, channels: Vec::new() };
        hub.rescan()?;
        Ok(hub)
    }

    pub fn save(&self) -> Result<()> {
        util::write_json_atomic(&self.dir.join(HUB_FILE), &self.cfg)
    }

    /// Channels are discovered as sub-folders holding a `channel.json`.
    pub fn rescan(&mut self) -> Result<()> {
        let mut v = Vec::new();
        for ent in fs::read_dir(&self.dir)? {
            let ent = ent?;
            if ent.path().join(CHANNEL_FILE).exists() {
                v.push(ent.path());
            }
        }
        v.sort();
        self.channels = v;
        Ok(())
    }

    pub fn add_channel(&mut self, name: &str, target: &Path) -> Result<Channel> {
        let dir = self.dir.join(util::safe_name(name));
        let ch = Channel::create(&dir, name, target)?;
        self.rescan()?;
        Ok(ch)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub hubs: Vec<PathBuf>,
    pub last_hub: Option<PathBuf>,
    pub last_channel: Option<PathBuf>,
    pub dark_mode: bool,
    pub ui_scale: f32,
    /// The user's own folders for game settings and saves. None = found automatically.
    pub documents: Option<PathBuf>,
    pub saved_games: Option<PathBuf>,
    /// Drives or folders where the user's games are installed (searched for known games).
    pub game_roots: Vec<PathBuf>,
    /// The Game locations screen has been confirmed once.
    pub locations_done: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            hubs: Vec::new(),
            last_hub: None,
            last_channel: None,
            dark_mode: true,
            ui_scale: 1.0,
            documents: None,
            saved_games: None,
            game_roots: Vec::new(),
            locations_done: false,
        }
    }
}

impl AppSettings {
    pub fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        base.join(SETTINGS_DIR).join("settings.json")
    }

    pub fn load() -> AppSettings {
        let path = Self::path();
        if !path.exists() {
            // Settings from before the program was renamed: carry them over once.
            if let Some(base) = std::env::var_os("APPDATA").map(PathBuf::from) {
                let old = base.join(OLD_SETTINGS_DIR).join("settings.json");
                if let Ok(s) = util::read_json::<AppSettings>(&old) {
                    let _ = s.save();
                    return s;
                }
            }
        }
        util::read_json(&path).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        util::write_json_atomic(&Self::path(), self)
    }
}
