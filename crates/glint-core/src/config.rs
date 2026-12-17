//! `~/.config/glint/config.toml`. Every field has a default, so an empty or
//! partial file is fine; unknown keys are ignored.

use std::path::PathBuf;

use serde::Deserialize;

use crate::paths;

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Global shortcut that summons Glint. To replace Spotlight on ⌘Space,
    /// first turn off Spotlight's shortcut in System Settings › Keyboard ›
    /// Keyboard Shortcuts › Spotlight, then set this to `"cmd+space"`.
    pub hotkey: String,
    pub files: FilesConfig,
    pub claude: ClaudeConfig,
    pub appearance: AppearanceConfig,
    pub update: UpdateConfig,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    /// Check GitHub for a new release twice a day; Homebrew installs upgrade
    /// themselves and restart when the panel is next hidden.
    pub auto: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self { auto: true }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct FilesConfig {
    /// Folders to index. `~` is expanded.
    pub roots: Vec<String>,
    /// Directory names never descended into (matched against each name).
    pub exclude: Vec<String>,
    /// Include dot-files and dot-folders.
    pub hidden: bool,
    /// Honour `.gitignore` / `.ignore` files (like `fd`).
    pub respect_gitignore: bool,
    /// Import directory frecency from zoxide's database on startup.
    pub import_zoxide: bool,
    /// Also index Dropbox folders (found via `~/.dropbox/info.json`), which
    /// often live outside the home folder.
    pub include_dropbox: bool,
    /// Keep the index live with FSEvents (new and renamed files show up
    /// within ~100 ms, without rescanning).
    pub watch: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct ClaudeConfig {
    /// Path to the `claude` binary. Empty = auto-detect.
    pub binary: String,
    /// Model alias or id (`"haiku"`, `"sonnet"`, `"opus"`, ...). Empty = Claude Code's default.
    pub model: String,
    /// Working directory for questions (unless a folder is selected).
    pub cwd: String,
    /// Passed as `--permission-mode` (e.g. `"acceptEdits"`, `"plan"`). Empty = default.
    pub permission_mode: String,
    /// Passed as `--allowed-tools`, e.g. `["Read", "Grep", "Bash(git status:*)"]`.
    pub allowed_tools: Vec<String>,
    /// Appended to Claude Code's system prompt.
    pub append_system_prompt: String,
    /// Terminal used by "Continue in Terminal": auto, Terminal, iTerm, Ghostty, WezTerm, kitty, Alacritty.
    pub terminal: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// `"terminal"`: monospace, your terminal's colors (default).
    /// `"glass"`: native macOS Liquid Glass / vibrancy.
    pub style: String,
    /// Terminal colors: `"ghostty"` follows your Ghostty config; or any
    /// Ghostty theme name, e.g. `"Catppuccin Mocha"`, `"Nord"`, `"Gruvbox Dark"`.
    pub theme: String,
    /// Font family. Empty = your Ghostty font, else SF Mono.
    pub font: String,
    pub font_size: f64,
    /// Background opacity 0–1. 0 = derive from Ghostty (but never below 0.85, for legibility).
    pub opacity: f64,
    /// Panel width in points.
    pub width: f64,
    /// Maximum visible result rows before scrolling.
    pub max_rows: usize,
    /// Use macOS 26 Liquid Glass when available (falls back to vibrancy).
    pub liquid_glass: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: "alt+space".into(),
            files: FilesConfig::default(),
            claude: ClaudeConfig::default(),
            appearance: AppearanceConfig::default(),
            update: UpdateConfig::default(),
        }
    }
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self {
            roots: vec!["~".into()],
            exclude: [
                "Library", "node_modules", "target", ".git", "__pycache__", ".venv", "venv",
                ".tox", ".mypy_cache", ".pytest_cache", "DerivedData", "Pods", ".Trash",
                ".cache", ".npm", ".cargo", ".rustup", "site-packages", ".gradle", ".next",
                "dist-newstyle", ".build", ".dropbox.cache",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            hidden: false,
            respect_gitignore: true,
            import_zoxide: true,
            include_dropbox: true,
            watch: true,
        }
    }
}

impl Default for ClaudeConfig {
    fn default() -> Self {
        Self {
            binary: String::new(),
            model: String::new(),
            cwd: "~".into(),
            permission_mode: String::new(),
            allowed_tools: Vec::new(),
            append_system_prompt: "You are answering inside Glint, a compact macOS launcher panel. \
                Keep answers short and skimmable; prefer a direct answer, then brief detail. \
                Use Markdown sparingly."
                .into(),
            terminal: "auto".into(),
        }
    }
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            style: "terminal".into(),
            theme: "ghostty".into(),
            font: String::new(),
            font_size: 14.0,
            opacity: 0.0,
            width: 760.0,
            max_rows: 9,
            liquid_glass: true,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        paths::config_dir().join("config.toml")
    }

    /// Load the config, writing a commented default file on first run.
    /// A malformed file falls back to defaults and returns the error message
    /// so the UI can surface it.
    pub fn load() -> (Self, Option<String>) {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(text) => match toml::from_str(&text) {
                Ok(cfg) => (cfg, None),
                Err(e) => (Self::default(), Some(format!("{}: {e}", path.display()))),
            },
            Err(_) => {
                let _ = std::fs::create_dir_all(paths::config_dir());
                let _ = std::fs::write(&path, DEFAULT_CONFIG);
                (Self::default(), None)
            }
        }
    }

    pub fn file_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = self.files.roots.iter().map(|r| paths::expand(r)).collect();
        if self.files.include_dropbox {
            let dropbox = dropbox_roots();
            paths::set_aliases(dropbox.iter().map(|d| (d.clone(), "Dropbox".to_string())).collect());
            for d in dropbox {
                if !roots.iter().any(|r| d.starts_with(r)) {
                    roots.push(d);
                }
            }
        }
        roots
    }
}

/// Dropbox writes its sync roots (personal and/or business) to `~/.dropbox/info.json`.
pub fn dropbox_roots() -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(paths::home().join(".dropbox/info.json")) else { return vec![] };
    let Ok(serde_json::Value::Object(accounts)) = serde_json::from_str(&text) else { return vec![] };
    accounts
        .values()
        .filter_map(|a| a.get("path")?.as_str().map(PathBuf::from))
        .filter(|p| p.is_dir())
        .collect()
}

pub const DEFAULT_CONFIG: &str = r#"# Glint configuration. Delete a line to fall back to its default.

# Global shortcut. To take over ⌘Space, first disable Spotlight's shortcut in
# System Settings › Keyboard › Keyboard Shortcuts › Spotlight.
hotkey = "alt+space"

[files]
roots = ["~"]
hidden = false
respect_gitignore = true
import_zoxide = true
include_dropbox = true   # index Dropbox even when it lives on another volume
watch = true             # pick up new files instantly via FSEvents
# exclude = ["Library", "node_modules", "target", ...]

[claude]
binary = ""            # auto-detect
model = ""             # e.g. "haiku" for snappy answers
cwd = "~"
permission_mode = ""   # e.g. "acceptEdits" or "plan"
allowed_tools = []     # e.g. ["Read", "Grep", "Glob", "WebSearch"]
terminal = "auto"      # auto, Terminal, iTerm, Ghostty, WezTerm, kitty, Alacritty

[appearance]
style = "terminal"     # "terminal" (monospace, your terminal's colors) or "glass" (native Liquid Glass)
theme = "ghostty"      # follow your Ghostty config, or a Ghostty theme name like "Nord"
font = ""              # empty = your Ghostty font, else SF Mono
font_size = 14
opacity = 0            # 0 = from Ghostty (min 0.85); or 0.0–1.0
width = 760
max_rows = 9
liquid_glass = true    # glass style only

[update]
auto = true            # check GitHub twice a day; Homebrew installs upgrade themselves
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_file_parses() {
        let cfg: Config = toml::from_str(DEFAULT_CONFIG).unwrap();
        assert_eq!(cfg.hotkey, "alt+space");
        assert!(!cfg.files.exclude.is_empty(), "missing keys fall back to defaults");
        crate::hotkey::parse(&cfg.hotkey).unwrap();
    }
}
