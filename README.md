# Ferrum Mod Manager

Ferrum Mod Manager is a Windows mod manager written in Rust (ferrum is Latin for iron). It puts mods into your games and takes them out again cleanly. Before a mod replaces a game file, the original is saved, so uninstalling always puts the game back exactly the way it was.

It is modelled on [Open Mod Manager](https://github.com/iquercorb/OpenModMan) and reads its packages, and it is built for games with very large mod files. It works with **any game**. Built-in profiles find these games automatically and explain where each kind of mod goes: DCS World, Fallout 3, Fallout: New Vegas, Fallout 4, Skyrim Special Edition, Oblivion, Cyberpunk 2077, Stardew Valley and Baldur's Gate 3.

> **Beta software.** Ferrum Mod Manager is new and still being tested. Back up anything important (for example your saves) before you use it on a game you care about, and please report problems in [Issues](../../issues).

## AI-assisted development

This project was written with substantial help from an AI coding assistant (Anthropic's Claude), working under the direction of the project owner, who reviewed and tested the results. The code is covered by automated tests of the install, backup and restore engine, but it has not had an independent security or code review. It is provided "as is", without warranty of any kind (see the [license](LICENSE)). Use it at your own risk.

## Download and install

1. Go to [Releases](../../releases) and download the latest `FerrumModManager-<version>-windows-x64.zip`.
2. Right-click the zip, choose **Extract All…**, and extract it to a folder of your choice (for example `C:\Programs\Ferrum Mod Manager`). There is no installer.
3. Double-click **`FerrumModManager.exe`**.
   - Windows may show "Windows protected your PC", because the program is new and not code-signed. Click **More info ▸ Run anyway**.
4. Follow the setup screens. Every button explains itself when you hover over it.

**Requirements:** Windows 10 or 11, 64-bit. Nothing else needs to be installed.

**To uninstall Ferrum Mod Manager:** first uninstall your mods in the program, so the game is put back the way it was. Then delete the program's folder, and optionally `%APPDATA%\FerrumModManager` (its settings) and your hub folders (your mod library and backups).

## Getting started

1. **Game locations.** On first start, tell the program which drives or folders your games are installed on. Your Documents and Saved Games folders are filled in automatically.
2. **Create a hub.** A hub is the home for one game's mods. Pick the game from the list (found games are shown first), or choose **Another game**.
3. **Create a channel.** A channel is one folder of the game that mods go into, such as the game folder, its `Data` or `Mods` folder, or a settings folder. The program offers the right folders for known games and explains each one. If you already keep your mods somewhere (for example an OVGME/JSGME folder), you can use that folder as it is.
4. **Add and install mods.** Drag mod zips or folders onto the window. Double-click a mod to install it, and double-click it again to uninstall it. You can select several mods with Ctrl+click or Shift+click.

## Concepts

| Term | Meaning |
|---|---|
| **Hub** | One game. A folder that contains channels (`hub.json`). |
| **Channel** | One target folder of the game. It has a **Library** (the mods you can install) and a **Backup** store (the original files that mods replaced). Stored in `channel.json`. |
| **Package** | A `.zip` or OMM `.ozp` archive, or a plain folder (JSGME style). Its contents mirror the target folder. |

A package's identity is its file name. `My_Mod_v1.2` means name `My_Mod`, version `1.2`.

## What it reads

- **OMM packages**: zip files with `modpack.xml`. It reads the install root, description, category, dependencies and base64 thumbnail. Zstandard-compressed packages work.
- **Legacy archives**: plain zips. A single top folder named after the package is treated as the root. You can override the root for each package in the details panel ("Install root").
- **Folder mods** (developer mode), with OMM sidecar files next to them: `<name>.txt/.md` (description), `<name>.png/.jpg` (thumbnail), `<name>.dep/.req` (one dependency per line), and `<name>.cat` (category).

## Features

Everything OMM does:
- Install and uninstall with backup and restore of the original files
- Overlap (conflict) detection and warnings
- Dependencies, installed first, with warnings about missing ones
- Dependent mods are uninstalled along with what they depend on
- Optional removal of dependencies that nothing uses any more
- Presets (switch to a set of mods), sorting, filtering and categories
- A package builder that writes `modpack.xml`, with Store, Deflate or Zstd compression
- Network repositories with resumable downloads and upgrade detection
- Per-channel warning switches, custom library and backup folders, and "discard backups" for emergencies

Where it goes further than OMM:
- **Large files**: originals are moved into the backup store with a rename, which is instant on the same drive. Folder mods are copied with the OS copy routine (CopyFileEx). Archives are extracted on several threads, each with its own file handle and 4 MiB buffers.
- **Automatic install method**: unzipped mods on the same drive as the game are installed with hard links, which is instant and takes no extra space. Otherwise files are copied. Symbolic links are used when Windows allows them.
- **Crash-safe journal**: every install writes its manifest before it touches anything. If the program, the PC or the power dies, the next start rolls the interrupted install back, or finishes an interrupted uninstall.
- **Restacking**: if you uninstall a mod that sits under other mods, the mods above it are taken off and put back automatically. Every file ends up exactly as if the removed mod had never been installed.
- **Game-update protection**: when you uninstall, files that changed after install (for example after a game update) are left in place. Old originals are never restored over new game files.
- **Verify**: checks that installed files and backups are intact. Deep mode compares xxh3 hashes, if hashing on install is turned on.
- **Conflicts view**: every file that more than one package provides, and which one wins.
- **Game profiles**: known games are found automatically (Steam libraries, the registry and your chosen game drives), with plain-English guidance on which folder each kind of mod belongs in.
- **Checksum-verified repository downloads** (xxh3).
- **Drag and drop** packages onto the window to add them to the library.
- **Full command line** (`ferrum --help`).

## Command line

`ferrum.exe` is included in the download for scripts and batch jobs.

```
ferrum new-hub "D:\Mods\MyGame" --name "My Game"
ferrum new-channel "D:\Mods\MyGame" --name Main --target "E:\Games\MyGame"
ferrum list "D:\Mods\MyGame\Main"
ferrum install "D:\Mods\MyGame\Main" My_Mod_v1.2 -y
ferrum uninstall "D:\Mods\MyGame\Main" My_Mod_v1.2 -y
ferrum verify "D:\Mods\MyGame\Main" --deep
ferrum conflicts "D:\Mods\MyGame\Main"
ferrum preset "D:\Mods\MyGame\Main" Campaign --save
ferrum pack .\MyModFolder .\My_Mod_v1.0.zip --method zstd --level 3 --category Textures
ferrum repo-build .\published --title "My mods"
ferrum repo-sync "D:\Mods\MyGame\Main"
```

## Repository format

A repository is a `repository.json` file on any web server, with the packages stored next to it. `ferrum repo-build` generates it:

```json
{ "format": 1, "title": "My mods", "mods": [
  { "identity": "My_Mod_v1.2", "file": "My_Mod_v1.2.zip", "size": 123456, "xxh3": "…",
    "category": "Textures", "description": "…", "dependencies": [] } ] }
```

## Building from source

You need Rust (MSVC toolchain) and Visual Studio Build Tools with the C++ workload.

```
cargo build --release
cargo test
```

The programs are written to `target\release\FerrumModManager.exe` and `target\release\ferrum.exe`.

### Layout

- `crates/modman-core`: the engine
  - `package`: scanning packages
  - `channel`: config, state and the library view
  - `deploy`: install, restore, verify and the journal
  - `ops`: planning, dependencies, restacking and presets
  - `pack`: the package builder
  - `repo`: repositories and downloads
  - `hub`: hubs and app settings
- `crates/modman-cli`: `ferrum.exe`
- `crates/modman-gui`: `FerrumModManager.exe` (`games.rs` holds the game profiles)

App settings are saved in `%APPDATA%\FerrumModManager\settings.json`.

## Not done yet

- Importing OMM hub and channel files (`.omx`/`.oml`), and taking over backups that OMM made. OMM packages themselves are fully supported.
- OMM's XML repository format. Repositories use the JSON format above.
- `.7z`/`.rar` packages. Re-pack them as zip with the package builder.
- Plugin load order for Bethesda games. Installing a plugin puts its files in place; turn it on in the game's launcher or your load-order tool.

## License

Ferrum Mod Manager is released under the [MIT License](LICENSE).
