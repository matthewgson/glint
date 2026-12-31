//! `~/.config/glint/config.toml`. Every field has a default, so an empty or
//! partial file is fine; unknown keys are ignored.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
    pub clipboard: ClipboardConfig,
    pub history: HistoryConfig,
    pub dictionary: DictionaryConfig,
    pub vim: VimConfig,
    /// Extra search shortcuts (`keyword = "https://…{query}"`), see `shortcuts.rs`.
    pub shortcuts: BTreeMap<String, crate::shortcuts::ShortcutConfig>,
    /// Favorite sites (`bfss = "https://…"`): type the name, ↩ opens it.
    pub sites: BTreeMap<String, crate::shortcuts::ShortcutConfig>,
    pub web: WebConfig,
    /// Extra Claude actions on selected text, see `textactions.rs`.
    pub text_actions: Vec<crate::textactions::TextAction>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct VimConfig {
    /// Vim keys: esc → Normal mode (j/k, gg/G, yy, dd, :, ?), i → Insert.
    pub enabled: bool,
}

impl Default for VimConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct WebConfig {
    /// Search shortcuts (by keyword) offered under every query; ⌘G, ⇧⌘G
    /// and ⌘Y run the first three right away. Empty = none.
    pub fallback: Vec<String>,
    /// Whose favorites to find next to `[sites]`: `"default"` (your default
    /// browser), a browser (see `bookmarks.rs`), or `""` for none.
    pub bookmarks: String,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self { fallback: vec!["ga".into(), "g".into(), "yt".into()], bookmarks: "default".into() }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct DictionaryConfig {
    /// Offer a definition when the query is a single word.
    pub inline: bool,
}

impl Default for DictionaryConfig {
    fn default() -> Self {
        Self { inline: true }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct ClipboardConfig {
    /// Keep a history of what you copy (text, files, images).
    pub enabled: bool,
    /// Shortcut that opens the history directly ("" for none).
    pub hotkey: String,
    pub max_items: usize,
    pub keep_days: u64,
    /// Apps (bundle ids) whose copies are never recorded. Password managers
    /// that mark copies as concealed are skipped anyway.
    pub ignore_apps: Vec<String>,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hotkey: "ctrl+cmd+v".into(),
            max_items: 500,
            keep_days: 30,
            ignore_apps: vec![
                "com.1password.1password".into(),
                "com.agilebits.onepassword7".into(),
                "com.bitwarden.desktop".into(),
                "com.apple.keychainaccess".into(),
                "com.apple.Passwords".into(),
            ],
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct HistoryConfig {
    /// How long questions to Claude and web searches are remembered.
    pub keep: crate::history::Keep,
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
    /// Model for actions on selected text. Empty = `model`.
    pub text_model: String,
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
            clipboard: ClipboardConfig::default(),
            history: HistoryConfig::default(),
            dictionary: DictionaryConfig::default(),
            vim: VimConfig::default(),
            shortcuts: BTreeMap::new(),
            sites: BTreeMap::new(),
            web: WebConfig::default(),
            text_actions: Vec::new(),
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
            text_model: "sonnet".into(),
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
        Self::load_from(&Self::path())
    }

    fn load_from(path: &Path) -> (Self, Option<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => match toml::from_str(&text) {
                Ok(cfg) => (cfg, None),
                Err(e) => (Self::default(), Some(format!("{}: {e}", path.display()))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let _ = path.parent().map(std::fs::create_dir_all);
                let _ = std::fs::write(path, DEFAULT_CONFIG);
                (Self::default(), None)
            }
            // It is there, so it is yours: not a reason to write a new one.
            Err(e) => (Self::default(), Some(format!("{}: {e}", path.display()))),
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

/// Set `key` in `[table]` of the config file (`""`: above the first table) to
/// `value`, written as in TOML. Everything else stays as it is, comments too.
/// A file that wouldn't be read back as meant is left alone.
pub fn set_value(file: &Path, table: &str, key: &str, value: &str) -> Result<(), String> {
    let text = match std::fs::read_to_string(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DEFAULT_CONFIG.to_string(),
        read => read.map_err(|e| format!("{}: {e}", file.display()))?,
    };
    let out = with_value(&text, table, key, value);
    let read = |t: &str| t.parse::<toml::Table>().map_err(|e| format!("{}: {e}", file.display()));
    let (new, wanted) = (read(&out)?, read(&format!("{key} = {value}"))?);
    let found = if table.is_empty() { new.get(key) } else { new.get(table).and_then(|t| t.get(key)) };
    if found != wanted.get(key) {
        return Err(format!("{}: can't set {key}", file.display()));
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(file, out).map_err(|e| format!("{}: {e}", file.display()))
}

fn with_value(text: &str, table: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    // The table's lines: from after its header to the next header.
    let header = |l: &String| l.trim_start().starts_with('[');
    let start = if table.is_empty() {
        0
    } else {
        let name = |l: &String| l.split('#').next().unwrap_or("").trim().trim_matches(['[', ']']).trim() == table;
        match lines.iter().position(|l| header(l) && name(l)) {
            Some(i) => i + 1,
            None => {
                if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                    lines.push(String::new());
                }
                lines.push(format!("[{table}]"));
                lines.len()
            }
        }
    };
    let end = lines[start..].iter().position(header).map_or(lines.len(), |n| start + n);
    let is_key = |l: &String| l.split_once('=').is_some_and(|(k, _)| k.trim() == key);
    match (start..end).find(|&i| is_key(&lines[i])) {
        Some(i) => {
            // Keep a comment that follows the old value.
            let old = lines[i].split_once('=').map_or("", |(_, v)| v.trim_start());
            let after = old.strip_prefix('"').and_then(|s| s.split_once('"')).map_or(old, |(_, rest)| rest);
            let comment = after.find('#').map_or(String::new(), |at| format!("  {}", &after[at..]));
            lines[i] = format!("{key} = {value}{comment}");
        }
        None => {
            // Under the header; at the top level, right above the first table.
            let at = if table.is_empty() { end } else { start };
            lines.insert(at, format!("{key} = {value}"));
        }
    }
    lines.join("\n") + "\n"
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
text_model = "sonnet"  # model for actions on selected text ("" = model above)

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

[clipboard]
enabled = true         # searchable history of what you copy ("clip" in the panel)
hotkey = "ctrl+cmd+v"  # opens the history directly; "" for none
max_items = 500
keep_days = 30         # pinned entries are kept forever
# ignore_apps = ["com.1password.1password"]   # never record copies from these

# What you asked Claude and searched the web for, to use again: ↑ or ⌃R in
# the panel. Stays on this Mac. "day", "week", "month", "year", "forever", a
# number of days, or "off".
[history]
keep = "day"

# Vim keys. The panel opens in Insert mode (just type); esc → Normal mode:
# j/k gg/G ⌃d/⌃u to move, l/o open, O new instance, - reveal, yy yank,
# dd delete, m mark, h back, / search, : commands, ? help; esc again closes.
[vim]
enabled = true

# The Mac's dictionaries, offline: "define liquidity" (or def, dict, 사전)
# shows every dictionary enabled in Dictionary.app (thesaurus, 영한, …).
[dictionary]
inline = true          # also offer a definition when you type a single word

# Search shortcuts: "gs asset pricing" searches Google Scholar. Built in:
# g (Google), ga (Google AI), gs (Scholar), gh (GitHub), yt, w (Wikipedia), ddg, gm (Maps), tr (Translate).
[shortcuts]
# ssrn = { name = "SSRN", url = "https://papers.ssrn.com/sol3/results.cfm?txtKey_Words={query}" }
# g = "https://kagi.com/search?q={query}"    # override a built-in; "" removes one

# Favorite sites: type the name, ↩ opens it in your browser. Your browser's own
# favorites are found too (see [web] below); names given here come first.
[sites]
# bfss = "https://example.edu/bfss"
# canvas = { name = "School Canvas", url = "https://canvas.example.edu" }   # found by either name

# Web searches offered under whatever you type, by shortcut keyword; ⌘G, ⇧⌘G
# and ⌘Y run the first three right away. [] turns them off.
[web]
fallback = ["ga", "g", "yt"]
bookmarks = "default"  # your default browser's favorites; or "safari", "chrome", "brave", "edge", "vivaldi", "" for none

# Claude actions on selected text (select text anywhere, open Glint, pick one).
# Built in: fix grammar, improve writing, more professional/friendlier,
# shorter/longer, translate to English, summarize, explain.
# [[text_actions]]
# title = "Translate to Korean"
# instruction = "Translate the text into natural Korean."
# keywords = "korean 한국어"
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::Keep;

    #[test]
    fn an_unreadable_config_is_not_replaced() {
        let file = std::env::temp_dir().join(format!("glint-config-bad-{}.toml", std::process::id()));
        let text = b"hotkey = \"cmd+space\"\n# caf\xe9\n";
        std::fs::write(&file, text).unwrap();
        let set = set_value(&file, "", "hotkey", "\"alt+space\"");
        let error = Config::load_from(&file).1;
        let after = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(set.is_err() && error.is_some());
        assert_eq!(after, text);
        assert!(Config::load_from(&file).1.is_none(), "a missing one is written");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), DEFAULT_CONFIG);
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn default_file_parses() {
        let cfg: Config = toml::from_str(DEFAULT_CONFIG).unwrap();
        assert_eq!(cfg.hotkey, "alt+space");
        assert!(!cfg.files.exclude.is_empty(), "missing keys fall back to defaults");
        crate::hotkey::parse(&cfg.hotkey).unwrap();
        assert_eq!(cfg.history.keep, Keep::DAY);
    }

    #[test]
    fn history_keep() {
        let keep = |line: &str| toml::from_str::<Config>(&format!("[history]\n{line}")).map(|c| c.history.keep).map_err(|e| e.to_string());
        assert_eq!(keep(""), Ok(Keep::DAY));
        assert_eq!(keep("keep = \"Month\""), Ok(Keep(30)));
        assert_eq!(keep("keep = 14"), Ok(Keep(14)));
        assert_eq!(keep("keep = \"off\""), Ok(Keep::OFF));
        for wrong in ["keep = \"fortnight\"", "keep = -1", "keep = true"] {
            assert!(keep(wrong).unwrap_err().contains("\"month\""), "says what it can be: {wrong}");
        }
    }

    #[test]
    fn sets_one_value_and_keeps_the_rest() {
        let set = |text: &str| with_value(text, "history", "keep", "\"week\"");
        // Not there yet (a config from before this setting).
        assert_eq!(set("hotkey = \"a\"\n[files]\nkeep = 1"), "hotkey = \"a\"\n[files]\nkeep = 1\n\n[history]\nkeep = \"week\"\n");
        assert_eq!(set("[history] # mine\n\n[files]"), "[history] # mine\nkeep = \"week\"\n\n[files]\n");
        assert_eq!(set("[history]\n# keep = 3\nkeep = \"day\" # or \"off\"\nx = 1\n"), "[history]\n# keep = 3\nkeep = \"week\"  # or \"off\"\nx = 1\n");
        assert_eq!(set("[history]\nkeep = 14\n"), "[history]\nkeep = \"week\"\n");
        let all = set(DEFAULT_CONFIG);
        assert_eq!(all, DEFAULT_CONFIG.replace("keep = \"day\"", "keep = \"week\""));

        // On disk: a broken file, or one written another way, is not touched.
        let file = std::env::temp_dir().join(format!("glint-config-{}.toml", std::process::id()));
        for text in ["[history\nkeep = 1\n", "history = { keep = 1 }\n"] {
            std::fs::write(&file, text).unwrap();
            assert!(set_value(&file, "history", "keep", "\"week\"").is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
        std::fs::write(&file, "").unwrap();
        set_value(&file, "history", "keep", "14").unwrap();
        let cfg: Config = toml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(cfg.history.keep, Keep(14));
        std::fs::remove_file(file).unwrap();
    }
}
