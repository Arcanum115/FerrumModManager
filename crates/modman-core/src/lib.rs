//! Ferrum Mod Manager core engine.
//!
//! Concepts (same as Open Mod Manager):
//! - **Hub**: one game; a folder holding channels.
//! - **Channel**: one target folder (where mods go) + a library (available mods) + a backup store.
//! - **Package**: a zip/`.ozp` archive or a folder whose tree mirrors the target.

pub mod channel;
pub mod deploy;
pub mod hub;
pub mod ops;
pub mod pack;
pub mod package;
pub mod progress;
pub mod repo;
pub mod textfmt;
pub mod util;

pub use channel::{Channel, ChannelConfig, DeployMode, InstallManifest, ModStatus, Preset, Row};
pub use hub::{AppSettings, Hub};
pub use ops::{Plan, Step};
pub use package::ModPackage;
pub use progress::Progress;
