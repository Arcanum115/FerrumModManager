//! Built-in game profiles: where a known game is installed and which of its folders mods go into.
//! They only guide the setup screens; any game works with "Another game" and folders chosen by hand.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// Where the user keeps games and game settings (from the Game locations screen).
#[derive(Default, Clone)]
pub struct Locations {
    pub documents: Option<PathBuf>,
    pub saved_games: Option<PathBuf>,
    pub roots: Vec<PathBuf>,
}

static LOCATIONS: RwLock<Option<Locations>> = RwLock::new(None);

pub fn set_locations(l: Locations) {
    *LOCATIONS.write().unwrap() = Some(l);
}

fn locations() -> Locations {
    LOCATIONS.read().unwrap().clone().unwrap_or_default()
}

/// Folders inside a drive or folder where games are commonly installed.
const ROOT_LAYOUTS: &[&str] = &[
    "",
    "Games",
    r"SteamLibrary\steamapps\common",
    r"steamapps\common",
    r"Steam\steamapps\common",
    r"Program Files (x86)\Steam\steamapps\common",
    r"Program Files",
    r"Program Files (x86)",
    "GOG Games",
    r"Games\GOG",
    "Epic Games",
];

/// Where one moddable folder of a game lives.
#[derive(Clone, Copy)]
pub enum Loc {
    /// Inside the install folder ("" = the install folder itself).
    Install(&'static str),
    /// Inside the user's Documents folder.
    Documents(&'static str),
    /// Inside the user's Saved Games folder.
    SavedGames(&'static str),
    /// Inside %LOCALAPPDATA%.
    LocalAppData(&'static str),
}

pub struct FolderSpec {
    pub title: &'static str,
    /// Suggested channel name.
    pub channel: &'static str,
    pub help: &'static str,
    pub loc: Loc,
    /// Hide this option when the folder does not exist (e.g. a beta branch most people don't have).
    pub optional: bool,
}

pub struct Profile {
    pub id: &'static str,
    pub name: &'static str,
    /// Folder names under steamapps\common.
    pub steam: &'static [&'static str],
    /// (registry key, value name) holding the install folder.
    pub registry: &'static [(&'static str, &'static str)],
    /// Other likely install folders.
    pub paths: &'static [&'static str],
    pub folders: &'static [FolderSpec],
    /// Extra advice shown when creating a channel.
    pub tip: &'static str,
}

const BETHESDA_TIP: &str = "Tip: most mods for this game go into the Data folder. Installing a plugin (.esp/.esm/.esl) puts its files in place; \
you may still need to switch it on in the game's launcher or your load-order tool.";

pub static PROFILES: &[Profile] = &[
    Profile {
        id: "dcs",
        name: "DCS World",
        steam: &["DCSWorld"],
        registry: &[
            (r"HKCU\Software\Eagle Dynamics\DCS World", "Path"),
            (r"HKCU\Software\Eagle Dynamics\DCS World OpenBeta", "Path"),
            (r"HKLM\SOFTWARE\Eagle Dynamics\DCS World", "Path"),
        ],
        paths: &[r"C:\Program Files\Eagle Dynamics\DCS World"],
        folders: &[
            FolderSpec {
                title: "Game folder",
                channel: "Game Folder",
                help: "For mods that change the game itself: textures, terrain, sounds, effects and other core files. \
                       Use this when a mod's instructions say \"copy into your DCS World install folder\" (paths starting with Bazar, CoreMods, Mods\\terrains, …).",
                loc: Loc::Install(""),
                optional: false,
            },
            FolderSpec {
                title: "Saved Games\\DCS",
                channel: "Saved Games",
                help: "For liveries, add-on aircraft (Mods\\aircraft), scripts, keybinds (Config\\Input) and missions. \
                       Use this when a mod's instructions say \"copy into Saved Games\\DCS\".",
                loc: Loc::SavedGames("DCS"),
                optional: false,
            },
            FolderSpec {
                title: "Saved Games\\DCS.openbeta",
                channel: "Saved Games (openbeta)",
                help: "The same as Saved Games\\DCS, for the old open beta version of the game.",
                loc: Loc::SavedGames("DCS.openbeta"),
                optional: true,
            },
        ],
        tip: "Tip: most DCS players make two channels, one for the game folder and one for Saved Games\\DCS.",
    },
    Profile {
        id: "fnv",
        name: "Fallout: New Vegas",
        steam: &["Fallout New Vegas"],
        registry: &[(r"HKLM\SOFTWARE\WOW6432Node\Bethesda Softworks\FalloutNV", "Installed Path")],
        paths: &[],
        folders: &[
            FolderSpec {
                title: "Data folder",
                channel: "Data",
                help: "Where most mods go: plugins (.esp/.esm), .bsa archives and folders such as meshes, textures and sounds. \
                       Use this when a mod's files start with those, or its instructions say \"copy into Data\".",
                loc: Loc::Install("Data"),
                optional: false,
            },
            FolderSpec {
                title: "Game folder",
                channel: "Game Folder",
                help: "For files that sit next to FalloutNV.exe: the script extender (NVSE), the 4GB patch, ENB and other .dll mods.",
                loc: Loc::Install(""),
                optional: false,
            },
            FolderSpec {
                title: "My Games\\FalloutNV",
                channel: "My Games",
                help: "Settings files (Fallout.ini, FalloutPrefs.ini) and saves. Only for mods that ask you to replace .ini files.",
                loc: Loc::Documents(r"My Games\FalloutNV"),
                optional: false,
            },
        ],
        tip: BETHESDA_TIP,
    },
    Profile {
        id: "fo3",
        name: "Fallout 3",
        steam: &["Fallout 3 goty", "Fallout 3"],
        registry: &[(r"HKLM\SOFTWARE\WOW6432Node\Bethesda Softworks\Fallout3", "Installed Path")],
        paths: &[],
        folders: &[
            FolderSpec {
                title: "Data folder",
                channel: "Data",
                help: "Where most mods go: plugins (.esp/.esm), .bsa archives and folders such as meshes, textures and sounds.",
                loc: Loc::Install("Data"),
                optional: false,
            },
            FolderSpec {
                title: "Game folder",
                channel: "Game Folder",
                help: "For files that sit next to Fallout3.exe: the script extender (FOSE), ENB and other .dll mods.",
                loc: Loc::Install(""),
                optional: false,
            },
            FolderSpec {
                title: "My Games\\Fallout3",
                channel: "My Games",
                help: "Settings files (.ini) and saves. Only for mods that ask you to replace .ini files.",
                loc: Loc::Documents(r"My Games\Fallout3"),
                optional: false,
            },
        ],
        tip: BETHESDA_TIP,
    },
    Profile {
        id: "fo4",
        name: "Fallout 4",
        steam: &["Fallout 4"],
        registry: &[(r"HKLM\SOFTWARE\WOW6432Node\Bethesda Softworks\Fallout4", "installed path")],
        paths: &[],
        folders: &[
            FolderSpec {
                title: "Data folder",
                channel: "Data",
                help: "Where most mods go: plugins (.esp/.esm/.esl), .ba2 archives and folders such as meshes, textures and sound.",
                loc: Loc::Install("Data"),
                optional: false,
            },
            FolderSpec {
                title: "Game folder",
                channel: "Game Folder",
                help: "For files that sit next to Fallout4.exe: the script extender (F4SE), ENB and other .dll mods.",
                loc: Loc::Install(""),
                optional: false,
            },
            FolderSpec {
                title: "My Games\\Fallout4",
                channel: "My Games",
                help: "Settings files (.ini) and saves. Only for mods that ask you to replace .ini files.",
                loc: Loc::Documents(r"My Games\Fallout4"),
                optional: false,
            },
        ],
        tip: BETHESDA_TIP,
    },
    Profile {
        id: "skyrimse",
        name: "Skyrim Special Edition",
        steam: &["Skyrim Special Edition"],
        registry: &[(r"HKLM\SOFTWARE\WOW6432Node\Bethesda Softworks\Skyrim Special Edition", "installed path")],
        paths: &[],
        folders: &[
            FolderSpec {
                title: "Data folder",
                channel: "Data",
                help: "Where most mods go: plugins (.esp/.esm/.esl), .bsa archives and folders such as meshes, textures and scripts.",
                loc: Loc::Install("Data"),
                optional: false,
            },
            FolderSpec {
                title: "Game folder",
                channel: "Game Folder",
                help: "For files that sit next to SkyrimSE.exe: the script extender (SKSE), ENB and other .dll mods.",
                loc: Loc::Install(""),
                optional: false,
            },
            FolderSpec {
                title: "My Games\\Skyrim Special Edition",
                channel: "My Games",
                help: "Settings files (.ini) and saves. Only for mods that ask you to replace .ini files.",
                loc: Loc::Documents(r"My Games\Skyrim Special Edition"),
                optional: false,
            },
        ],
        tip: BETHESDA_TIP,
    },
    Profile {
        id: "oblivion",
        name: "The Elder Scrolls IV: Oblivion",
        steam: &["Oblivion"],
        registry: &[(r"HKLM\SOFTWARE\WOW6432Node\Bethesda Softworks\Oblivion", "Installed Path")],
        paths: &[],
        folders: &[
            FolderSpec {
                title: "Data folder",
                channel: "Data",
                help: "Where most mods go: plugins (.esp/.esm), .bsa archives and folders such as meshes and textures.",
                loc: Loc::Install("Data"),
                optional: false,
            },
            FolderSpec {
                title: "Game folder",
                channel: "Game Folder",
                help: "For files that sit next to Oblivion.exe: the script extender (OBSE) and other .dll mods.",
                loc: Loc::Install(""),
                optional: false,
            },
            FolderSpec {
                title: "My Games\\Oblivion",
                channel: "My Games",
                help: "Settings files (.ini) and saves. Only for mods that ask you to replace .ini files.",
                loc: Loc::Documents(r"My Games\Oblivion"),
                optional: false,
            },
        ],
        tip: BETHESDA_TIP,
    },
    Profile {
        id: "cyberpunk",
        name: "Cyberpunk 2077",
        steam: &["Cyberpunk 2077"],
        registry: &[],
        paths: &[],
        folders: &[FolderSpec {
            title: "Game folder",
            channel: "Game Folder",
            help: "Cyberpunk mods come with folders such as archive\\pc\\mod, bin\\x64, r6 and red4ext; all of them go into the game folder.",
            loc: Loc::Install(""),
            optional: false,
        }],
        tip: "",
    },
    Profile {
        id: "stardew",
        name: "Stardew Valley",
        steam: &["Stardew Valley"],
        registry: &[],
        paths: &[],
        folders: &[
            FolderSpec {
                title: "Mods folder",
                channel: "Mods",
                help: "For SMAPI mods: each one is a folder containing a manifest.json. SMAPI itself must be installed.",
                loc: Loc::Install("Mods"),
                optional: false,
            },
            FolderSpec {
                title: "Game folder",
                channel: "Game Folder",
                help: "For mods that replace the game's own files (for example in Content), and for SMAPI itself.",
                loc: Loc::Install(""),
                optional: false,
            },
        ],
        tip: "",
    },
    Profile {
        id: "bg3",
        name: "Baldur's Gate 3",
        steam: &["Baldurs Gate 3"],
        registry: &[],
        paths: &[],
        folders: &[
            FolderSpec {
                title: "Mods folder (AppData)",
                channel: "Mods",
                help: "For .pak mods. After installing, the mod still has to be switched on in the game's mod manager or your load-order tool.",
                loc: Loc::LocalAppData(r"Larian Studios\Baldur's Gate 3\Mods"),
                optional: false,
            },
            FolderSpec {
                title: "Game folder",
                channel: "Game Folder",
                help: "For mods that go next to the game's program files, such as the Script Extender (bin folder).",
                loc: Loc::Install(""),
                optional: false,
            },
        ],
        tip: "",
    },
];

pub fn profile(id: &str) -> Option<&'static Profile> {
    PROFILES.iter().find(|p| p.id == id)
}

/// Profile for a hub: by its stored game id, or (for hubs made before profiles existed) by its name.
pub fn profile_for_hub(game: &str, hub_name: &str) -> Option<&'static Profile> {
    if !game.is_empty() {
        return profile(game);
    }
    let n = hub_name.to_lowercase();
    PROFILES.iter().find(|p| n.contains(&p.name.to_lowercase()) || n.contains(p.id))
}

/// A known game found on this PC.
#[derive(Clone)]
pub struct Detected {
    pub id: &'static str,
    pub installs: Vec<PathBuf>,
}

/// Folders a channel could use for one game.
pub struct FolderChoice {
    pub spec: &'static FolderSpec,
    pub path: PathBuf,
    pub exists: bool,
}

pub fn folder_choices(p: &'static Profile, installs: &[PathBuf]) -> Vec<FolderChoice> {
    let mut v = Vec::new();
    for spec in p.folders {
        let paths: Vec<PathBuf> = match spec.loc {
            Loc::Install(sub) => installs.iter().map(|i| if sub.is_empty() { i.clone() } else { i.join(sub) }).collect(),
            Loc::Documents(sub) => vec![documents().join(sub)],
            Loc::SavedGames(sub) => vec![saved_games().join(sub)],
            Loc::LocalAppData(sub) => vec![local_appdata().join(sub)],
        };
        for path in paths {
            let exists = path.is_dir();
            if spec.optional && !exists {
                continue;
            }
            v.push(FolderChoice { spec, path, exists });
        }
    }
    v
}

/// Look for every known game. Fast: registry reads and folder checks only.
pub fn detect_all() -> Vec<Detected> {
    detect_with(&locations())
}

/// Look for every known game using the given locations (used to preview unsaved changes).
pub fn detect_with(locs: &Locations) -> Vec<Detected> {
    let libs = steam_libraries();
    PROFILES
        .iter()
        .map(|p| {
            let mut installs: Vec<PathBuf> = Vec::new();
            let mut add = |c: PathBuf| {
                if c.is_dir() && !installs.iter().any(|x| same_path(x, &c)) {
                    installs.push(c);
                }
            };
            for (key, value) in p.registry {
                if let Some(s) = reg_string(key, value) {
                    add(PathBuf::from(s.trim_end_matches('\\')));
                }
            }
            for lib in &libs {
                for d in p.steam {
                    add(lib.join("steamapps").join("common").join(d));
                }
            }
            for x in p.paths {
                add(PathBuf::from(x));
            }
            // The drives/folders the user said their games are on.
            let mut names: Vec<&str> = p.steam.to_vec();
            names.push(p.name);
            for x in p.paths {
                if let Some(leaf) = Path::new(x).file_name().and_then(|n| n.to_str()) {
                    names.push(leaf);
                }
            }
            for root in &locs.roots {
                for layout in ROOT_LAYOUTS {
                    let base = if layout.is_empty() { root.clone() } else { root.join(layout) };
                    for n in &names {
                        add(base.join(n));
                        // Folder names without punctuation, e.g. "Baldurs Gate 3".
                        let plain: String = n.chars().filter(|c| c.is_alphanumeric() || *c == ' ').collect();
                        if plain != *n {
                            add(base.join(plain));
                        }
                    }
                }
            }
            Detected { id: p.id, installs }
        })
        .collect()
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase().trim_end_matches('\\') == b.to_string_lossy().to_lowercase().trim_end_matches('\\')
}

/// Steam library folders (each contains steamapps\common).
pub fn steam_libraries() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(s) = reg_string(r"HKCU\Software\Valve\Steam", "SteamPath") {
        let mut s = s.replace('/', "\\");
        // Steam stores "e:/steam"; show drive letters the usual way.
        if s.as_bytes().get(1) == Some(&b':') {
            s = s[..1].to_uppercase() + &s[1..];
        }
        roots.push(PathBuf::from(s));
    }
    if let Some(s) = reg_string(r"HKLM\SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath") {
        roots.push(PathBuf::from(s));
    }
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
    let mut libs: Vec<PathBuf> = Vec::new();
    for r in roots {
        if !r.is_dir() {
            continue;
        }
        if !libs.iter().any(|x| same_path(x, &r)) {
            libs.push(r.clone());
        }
        // libraryfolders.vdf lists the other libraries as  "path"  "D:\\SteamLibrary"
        if let Ok(text) = std::fs::read_to_string(r.join("steamapps").join("libraryfolders.vdf")) {
            for line in text.lines() {
                let parts: Vec<&str> = line.split('"').collect();
                if parts.len() >= 4 && parts[1].eq_ignore_ascii_case("path") {
                    let p = PathBuf::from(parts[3].replace("\\\\", "\\"));
                    if p.is_dir() && !libs.iter().any(|x| same_path(x, &p)) {
                        libs.push(p);
                    }
                }
            }
        }
    }
    libs
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default()
}

/// Drives that hold a Steam library or a game found automatically: good starting suggestions.
pub fn suggested_roots(detected: &[Detected]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    let paths = steam_libraries().into_iter().chain(detected.iter().flat_map(|d| d.installs.clone()));
    for p in paths {
        let s = p.to_string_lossy().to_string();
        if s.len() >= 2 && s.as_bytes()[1] == b':' {
            let root = PathBuf::from(format!("{}\\", &s[..2].to_uppercase()));
            if !v.iter().any(|x| same_path(x, &root)) {
                v.push(root);
            }
        }
    }
    v.sort();
    v
}

/// The user's Documents folder: the one set on the Game locations screen, or found automatically.
pub fn documents() -> PathBuf {
    locations().documents.unwrap_or_else(auto_documents)
}

/// The user's Saved Games folder: the one set on the Game locations screen, or found automatically.
pub fn saved_games() -> PathBuf {
    locations().saved_games.unwrap_or_else(auto_saved_games)
}

/// Documents as Windows reports it (follows OneDrive / moved folders).
pub fn auto_documents() -> PathBuf {
    reg_string(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders", "Personal")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| home().join("Documents"))
}

/// Saved Games as Windows reports it.
pub fn auto_saved_games() -> PathBuf {
    reg_string(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders", "{4C5C32FF-BB9D-43b0-B5B4-2D72E54EAAA4}")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| home().join("Saved Games"))
}

fn local_appdata() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home().join(r"AppData\Local"))
}

/// Read a string value from the registry (REG_EXPAND_SZ values come back expanded).
#[cfg(windows)]
fn reg_string(key: &str, value: &str) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(hkey: isize, sub: *const u16, value: *const u16, flags: u32, ty: *mut u32, data: *mut u16, len: *mut u32) -> i32;
    }
    const HKCU: isize = 0x8000_0001u32 as i32 as isize;
    const HKLM: isize = 0x8000_0002u32 as i32 as isize;
    const RRF_RT_REG_SZ: u32 = 0x2;
    let (root, sub) = if let Some(s) = key.strip_prefix(r"HKCU\") {
        (HKCU, s)
    } else if let Some(s) = key.strip_prefix(r"HKLM\") {
        (HKLM, s)
    } else {
        return None;
    };
    let w = |s: &str| std::ffi::OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (sub, value) = (w(sub), w(value));
    let mut buf = vec![0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: all pointers are valid for the given lengths for the duration of the call.
    let rc = unsafe { RegGetValueW(root, sub.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr(), &mut len) };
    if rc != 0 {
        return None;
    }
    let n = (len as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]);
    let s = s.trim_end_matches('\0').trim().to_string();
    (!s.is_empty()).then_some(s)
}

#[cfg(not(windows))]
fn reg_string(_: &str, _: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run with: cargo test -p modman-gui -- --ignored --nocapture
    #[test]
    #[ignore]
    fn show_detection_on_this_pc() {
        println!("Documents:   {}", auto_documents().display());
        println!("Saved Games: {}", auto_saved_games().display());
        println!("Steam libraries: {:?}", steam_libraries());
        let found = detect_all();
        println!("Suggested roots: {:?}", suggested_roots(&found));
        for d in &found {
            let p = profile(d.id).unwrap();
            println!("{:32} {:?}", p.name, d.installs);
            for c in folder_choices(p, &d.installs) {
                println!("      {:28} {} {}", c.spec.title, c.path.display(), if c.exists { "" } else { "(missing)" });
            }
        }
        // Same again with the user's game drives added as roots.
        set_locations(Locations { roots: vec![PathBuf::from(r"C:\"), PathBuf::from(r"E:\")], ..Default::default() });
        for d in detect_all().iter().filter(|d| !d.installs.is_empty()) {
            println!("with roots C:\\ E:\\ -> {} {:?}", d.id, d.installs);
        }
    }
}
