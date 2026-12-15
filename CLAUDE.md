# CLAUDE.md

Notes for AI coding assistants (and humans) working on Ferrum Mod Manager.

## What this is

A Windows mod manager in Rust, modelled on Open Mod Manager (OMM). It installs mods into game folders, backs up the originals, and restores them exactly on uninstall. It works with any game. Built-in profiles only guide setup.

- `crates/modman-core`: the engine (library). No UI code here.
- `crates/modman-cli`: `ferrum.exe`, the command line (clap).
- `crates/modman-gui`: `FerrumModManager.exe`, the desktop app (eframe/egui 0.38).
  - `app.rs`: main window, tabs, dialogs
  - `setup.rs`: plain-English first-run screens (Game locations, Create hub, Create channel)
  - `games.rs`: game profiles and detection (Steam libraries, registry, user-chosen game drives)

The crate names are still `modman-*`; the product name is **Ferrum Mod Manager**.

## Build and test

```
cargo build --release
cargo test --release -p modman-core
cargo test --release -p modman-gui -- --ignored --nocapture   # prints game detection on this PC
```

- On Windows, cargo may not be on PATH in a fresh shell. It is in `%USERPROFILE%\.cargo\bin`.
- If `FerrumModManager.exe` is running, the build fails with "failed to remove file". Ask the user to close the app. Don't kill it. `cargo check` works while it runs.
- Release builds link the C runtime statically (`.cargo/config.toml`), so the exes need no VC++ redistributable. Keep it that way.
- Run the core tests after any change to `deploy.rs`, `ops.rs` or `channel.rs`. Add a test in `crates/modman-core/tests/engine.rs` for new install, uninstall or restore behaviour.

## Engine rules (don't break these)

- The install manifest is also the crash journal: write it (status `Installing`) before touching the target. `ops::recover` rolls back unfinished work on start.
- Originals are moved into the backup store, never deleted. Uninstall restores them in reverse order.
- Files changed after install (size or mtime differ; for links, replaced by a real file) are kept on uninstall. That is game-update protection.
- Restacking: uninstalling a mod under others removes the upper mods and reinstalls them.
- Deploy modes: `Auto` (default; hard link on the same drive, else a symlink if Windows allows it, else copy), `Copy`, `HardLink`, `Symlink`. Archives are always extracted. Use `Channel::effective_deploy` for what really happens.
- Never follow symlinks when clearing attributes or moving backups (`util::clear_readonly`, `util::move_file`). Library files must never be modified.

## UI conventions (requested by the project owner)

- **Plain English.** Explain what things do and what the options are, for non-technical users.
- **Every control gets a hover tooltip.** Use the `Tip` trait: `.tip("…")` (it also shows on disabled controls, so say why a control is greyed out). The **File, Tools and View menus are the exception**: no tooltips there.
- **Game-neutral.** Don't write DCS-specific (or any one game's) text outside `games.rs` profiles. "Another game" must always work.
- **Don't promote Windows Developer Mode.** Symlinks need it; mention that only quietly (in the Symbolic link option's tooltip), and say it isn't recommended for everyday use.
- Text in the mod list is not selectable (clicking a name acts like clicking the row).
- Selection works like Explorer: click selects one, Ctrl+click toggles, Shift+click selects a range.
- Destructive actions need confirmation. Deleting a channel takes two warnings and is blocked while mods are installed.

## egui 0.38 notes

- `App::ui(&mut self, ui, frame)` instead of `update`. Panels: `egui::Panel::top/bottom/right("id").show(ui, …)`, `egui::CentralPanel::default_margins().show(ui, …)`.
- `egui::MenuBar::new().ui(ui, …)`; close a menu with `ui.close()`.
- `egui::Modal::new(Id::unique("…"))`. `Id::new` is deprecated, so use `Id::unique`.
- `egui::Button::selectable(selected, text)`. Right-click menus: `response.context_menu(|ui| …)`.

## zip 9.9 notes

- `ar.by_index_data(i)` reads entry metadata without decompressing. `ar.by_index(i)` gives a reader.
- Each extraction thread opens its own archive handle.

## Releases

- Version is in the root `Cargo.toml` (`[workspace.package]`).
- A release zip contains `FerrumModManager.exe`, `ferrum.exe`, `README.md` and `LICENSE`, named `FerrumModManager-<version>-windows-x64.zip`. Publish it as a GitHub release (beta releases are marked pre-release), and put the zip's SHA-256 in the release notes.
- Keep personal information (user names, local paths, emails) out of commits, docs and release notes.

## License

MIT (see `LICENSE`). This project is developed with AI assistance; the README says so, and that disclaimer should stay.
