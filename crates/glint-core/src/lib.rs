//! Glint's search engine.
//!
//! Everything in this crate is UI-agnostic: it knows how to find things
//! (applications, files, folders, settings, commands), rank them, do quick
//! math, remember what you open (frecency, zoxide-style), and talk to the
//! Claude Code CLI. The macOS front end lives in `glint-app`.

pub mod address;
pub mod apps;
pub mod bookmarks;
pub mod calc;
pub mod claude;
pub mod clipboard;
pub mod commands;
pub mod config;
pub mod dictionary;
pub mod files;
pub mod frecency;
pub mod history;
pub mod hotkey;
pub mod item;
pub mod learn;
pub mod rankspec;
pub mod paths;
pub mod search;
pub mod setup;
pub mod shortcuts;
pub mod textactions;
pub mod theme;
pub mod typo;
pub mod update;
pub mod vim;
pub mod watch;

pub use config::Config;
pub use item::{Action, Item, Kind};
pub use search::{Engine, Results, Section};
