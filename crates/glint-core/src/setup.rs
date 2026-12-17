//! Make Glint the ⌘Space launcher: `glint setup` and the first-run prompt.
//!
//! Three changes, all reversible with [`Setup::undo`]:
//! 1. Spotlight's ⌘Space shortcut is turned off (symbolic hotkey 64 in
//!    `com.apple.symbolichotkeys`, the same switch as System Settings ›
//!    Keyboard Shortcuts › Spotlight) and applied at once, without logging out.
//! 2. Glint's hotkey becomes `cmd+space` in its config, comments kept.
//! 3. A LaunchAgent starts Glint at login.
//!
//! What was there before is saved to `setup.json`, so undo restores it
//! exactly. Every location is a field, so tests run on scratch files.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::paths;

/// Symbolic hotkey 64: "Show Spotlight search", ⌘Space by default.
const SPOTLIGHT_HOTKEY: &str = "64";
/// keyCode 49 (space), ASCII 32, Command modifier.
const SPOTLIGHT_VALUE: &str = "<key>value</key><dict><key>parameters</key><array><integer>32</integer><integer>49</integer><integer>1048576</integer></array><key>type</key><string>standard</string></dict>";
pub const AGENT_LABEL: &str = "app.glint.Glint";
pub const HOTKEY: &str = "cmd+space";

pub struct Setup {
    /// `defaults` domain (or plist path) holding the system shortcuts.
    pub hotkeys_domain: String,
    pub config: PathBuf,
    pub agent: PathBuf,
    pub state: PathBuf,
    /// Re-read the shortcuts so a change applies now (`activateSettings -u`).
    pub apply_now: bool,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
struct Saved {
    spotlight_was_enabled: bool,
    previous_hotkey: Option<String>,
}

/// What `setup` found and did, for the CLI and the dialog to report.
#[derive(Debug, Default)]
pub struct Report {
    pub lines: Vec<String>,
    pub warnings: Vec<String>,
}

impl Setup {
    /// Sandboxed with `GLINT_HOME` (demos, tests): the system shortcuts are a
    /// file in that home and nothing is started.
    pub fn sandboxed() -> bool {
        std::env::var_os("GLINT_HOME").is_some()
    }
}

impl Default for Setup {
    fn default() -> Self {
        let sandbox = Self::sandboxed();
        Self {
            hotkeys_domain: if sandbox {
                paths::home().join("symbolichotkeys").to_string_lossy().into_owned()
            } else {
                "com.apple.symbolichotkeys".into()
            },
            config: crate::Config::path(),
            agent: paths::home().join("Library/LaunchAgents").join(format!("{AGENT_LABEL}.plist")),
            state: paths::data_dir().join("setup.json"),
            apply_now: !sandbox,
        }
    }
}

impl Setup {
    /// Is Spotlight's ⌘Space shortcut on? (Absent means the macOS default: on.)
    pub fn spotlight_enabled(&self) -> bool {
        let Ok(out) = Command::new("/usr/bin/defaults").args(["export", &self.hotkeys_domain, "-"]).output() else {
            return true;
        };
        let Ok(mut child) = Command::new("/usr/bin/plutil")
            .args(["-extract", &format!("AppleSymbolicHotKeys.{SPOTLIGHT_HOTKEY}.enabled"), "raw", "-o", "-", "-"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            return true;
        };
        use std::io::Write;
        let _ = child.stdin.take().unwrap().write_all(&out.stdout);
        let Ok(r) = child.wait_with_output() else { return true };
        let v = String::from_utf8_lossy(&r.stdout);
        !(r.status.success() && matches!(v.trim(), "false" | "0"))
    }

    pub fn set_spotlight(&self, enabled: bool) -> Result<(), String> {
        let entry = format!(
            "<dict><key>enabled</key><{}/>{SPOTLIGHT_VALUE}</dict>",
            if enabled { "true" } else { "false" }
        );
        let st = Command::new("/usr/bin/defaults")
            .args(["write", &self.hotkeys_domain, "AppleSymbolicHotKeys", "-dict-add", SPOTLIGHT_HOTKEY, &entry])
            .status()
            .map_err(|e| e.to_string())?;
        if !st.success() {
            return Err("could not change the Spotlight shortcut".into());
        }
        if self.apply_now {
            // Makes the hotkey server re-read the shortcuts (no logout needed).
            let _ = Command::new("/System/Library/PrivateFrameworks/SystemAdministration.framework/Resources/activateSettings")
                .arg("-u")
                .status();
        }
        Ok(())
    }

    /// The `hotkey = …` currently in the config file, if any.
    pub fn config_hotkey(&self) -> Option<String> {
        let text = std::fs::read_to_string(&self.config).ok()?;
        top_level_lines(&text).find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "hotkey").then(|| v.trim().trim_matches('"').to_string())
        })
    }

    /// Set `hotkey` in the config, keeping everything else (comments too).
    pub fn set_config_hotkey(&self, hotkey: &str) -> std::io::Result<()> {
        let text = std::fs::read_to_string(&self.config).unwrap_or_else(|_| crate::config::DEFAULT_CONFIG.to_string());
        let line = format!("hotkey = \"{hotkey}\"");
        let mut out = Vec::new();
        let mut done = false;
        let mut in_table = false;
        for l in text.lines() {
            let t = l.trim_start();
            if t.starts_with('[') {
                // No top-level hotkey line: add one before the first table.
                if !done {
                    out.push(line.clone());
                    done = true;
                }
                in_table = true;
            }
            let is_hotkey = !in_table && !t.starts_with('#') && t.split_once('=').is_some_and(|(k, _)| k.trim() == "hotkey");
            if is_hotkey {
                if !done {
                    out.push(line.clone());
                    done = true;
                }
                continue;
            }
            out.push(l.to_string());
        }
        if !done {
            out.push(line);
        }
        if let Some(dir) = self.config.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.config, out.join("\n") + "\n")
    }

    /// Write the LaunchAgent that starts `exe --background` at login.
    pub fn install_agent(&self, exe: &Path) -> std::io::Result<()> {
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{AGENT_LABEL}</string>
  <key>ProgramArguments</key>
  <array><string>{}</string><string>--background</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Interactive</string>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
</dict>
</plist>
"#,
            xml_escape(&exe.to_string_lossy())
        );
        if let Some(dir) = self.agent.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.agent, plist)
    }

    /// Turn off Spotlight's shortcut, give ⌘Space to Glint and start Glint
    /// at login. `exe` is what the LaunchAgent runs ([`stable_exe`]).
    pub fn apply(&self, exe: &Path) -> Result<Report, String> {
        let mut r = Report::default();
        // Remember the state before the first setup only, so running it
        // twice doesn't make "undo" restore the setup itself.
        if !self.state.exists() {
            let saved = Saved { spotlight_was_enabled: self.spotlight_enabled(), previous_hotkey: self.config_hotkey() };
            let json = serde_json::to_string_pretty(&saved).unwrap();
            std::fs::write(&self.state, json).map_err(|e| e.to_string())?;
        }
        if self.spotlight_enabled() {
            self.set_spotlight(false)?;
            r.lines.push("Spotlight's ⌘Space shortcut is off (Spotlight itself still works).".into());
        } else {
            r.lines.push("Spotlight's ⌘Space shortcut was already off.".into());
        }
        self.set_config_hotkey(HOTKEY).map_err(|e| e.to_string())?;
        r.lines.push(format!("Glint's hotkey is ⌘Space ({}).", paths::tilde(&self.config)));
        self.install_agent(exe).map_err(|e| e.to_string())?;
        r.lines.push("Glint starts at login.".into());
        if let Some(w) = raycast_conflict() {
            r.warnings.push(w);
        }
        Ok(r)
    }

    /// Put back what [`apply`](Self::apply) changed.
    pub fn undo(&self) -> Result<Report, String> {
        let mut r = Report::default();
        let saved: Saved = std::fs::read_to_string(&self.state)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Saved { spotlight_was_enabled: true, previous_hotkey: None });
        if saved.spotlight_was_enabled && !self.spotlight_enabled() {
            self.set_spotlight(true)?;
            r.lines.push("Spotlight has ⌘Space again.".into());
        }
        let previous = saved.previous_hotkey.unwrap_or_else(|| "alt+space".into());
        if self.config.exists() {
            self.set_config_hotkey(&previous).map_err(|e| e.to_string())?;
            r.lines.push(format!("Glint's hotkey is {previous} again."));
        }
        if self.agent.exists() {
            std::fs::remove_file(&self.agent).map_err(|e| e.to_string())?;
            r.lines.push("Glint no longer starts at login.".into());
        }
        let _ = std::fs::remove_file(&self.state);
        Ok(r)
    }
}

/// The lock a running Glint holds; it contains its process id.
pub fn lock_path() -> PathBuf {
    paths::data_dir().join("glint.lock")
}

/// Process id of the Glint that is running, if one is.
pub fn running_glint() -> Option<i32> {
    let f = std::fs::File::open(lock_path()).ok()?;
    if f.try_lock().is_ok() {
        return None; // nobody holds it
    }
    std::fs::read_to_string(lock_path()).ok()?.trim().parse().ok()
}

/// Lines of a TOML file before its first `[table]`.
fn top_level_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().take_while(|l| !l.trim_start().starts_with('[')).filter(|l| !l.trim_start().starts_with('#'))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Raycast also on ⌘Space? Then it would keep the shortcut.
pub fn raycast_conflict() -> Option<String> {
    let out = Command::new("/usr/bin/defaults").args(["read", "com.raycast.macos", "raycastGlobalHotkey"]).output().ok()?;
    (String::from_utf8_lossy(&out.stdout).trim() == "Command-49").then(|| {
        "Raycast is also set to ⌘Space and will keep it. Change it in Raycast › Settings › General › Raycast Hotkey \
         (or quit Raycast), then restart Glint."
            .to_string()
    })
}

/// The path a LaunchAgent should run: inside Homebrew, the version-free
/// `opt/glint` link, so it survives `brew upgrade`.
pub fn stable_exe(exe: &Path) -> PathBuf {
    let exe = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let s = exe.to_string_lossy();
    if let Some(i) = s.find("/Cellar/glint/") {
        let rest = &s[i + "/Cellar/glint/".len()..];
        if let Some((_version, inner)) = rest.split_once('/') {
            return PathBuf::from(format!("{}/opt/glint/{inner}", &s[..i]));
        }
    }
    exe
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> (PathBuf, Setup) {
        let dir = std::env::temp_dir().join(format!("glint-setup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = Setup {
            hotkeys_domain: dir.join("symbolichotkeys").to_string_lossy().into_owned(),
            config: dir.join("config.toml"),
            agent: dir.join("agent.plist"),
            state: dir.join("setup.json"),
            apply_now: false,
        };
        (dir, s)
    }

    #[test]
    fn config_hotkey_is_replaced_in_place() {
        let (dir, s) = scratch("config");
        std::fs::write(&s.config, "# top\nhotkey = \"alt+space\"\nwidth = 3\n\n[files]\nhotkey = \"not this one\"\n").unwrap();
        s.set_config_hotkey("cmd+space").unwrap();
        let text = std::fs::read_to_string(&s.config).unwrap();
        assert_eq!(text, "# top\nhotkey = \"cmd+space\"\nwidth = 3\n\n[files]\nhotkey = \"not this one\"\n");
        assert_eq!(s.config_hotkey().as_deref(), Some("cmd+space"));
        // No config yet: the default one, with the new hotkey.
        std::fs::remove_file(&s.config).unwrap();
        s.set_config_hotkey("cmd+space").unwrap();
        let cfg: crate::Config = toml::from_str(&std::fs::read_to_string(&s.config).unwrap()).unwrap();
        assert_eq!(cfg.hotkey, "cmd+space");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn apply_and_undo_round_trip() {
        let (dir, s) = scratch("roundtrip");
        std::fs::write(&s.config, crate::config::DEFAULT_CONFIG).unwrap();
        assert!(s.spotlight_enabled(), "no entry means the macOS default: on");

        let r = s.apply(Path::new("/opt/homebrew/opt/glint/Glint.app/Contents/MacOS/glint")).unwrap();
        assert!(!s.spotlight_enabled());
        assert_eq!(s.config_hotkey().as_deref(), Some("cmd+space"));
        assert!(std::fs::read_to_string(&s.agent).unwrap().contains("opt/glint/Glint.app"));
        assert!(r.lines.iter().any(|l| l.contains("Spotlight")));
        s.apply(Path::new("/x/glint")).unwrap(); // again: harmless

        s.undo().unwrap();
        assert!(s.spotlight_enabled());
        assert_eq!(s.config_hotkey().as_deref(), Some("alt+space"));
        assert!(!s.agent.exists() && !s.state.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn homebrew_paths_survive_upgrades() {
        assert_eq!(
            stable_exe(Path::new("/opt/homebrew/Cellar/glint/0.1.0/Glint.app/Contents/MacOS/glint")),
            PathBuf::from("/opt/homebrew/opt/glint/Glint.app/Contents/MacOS/glint")
        );
    }
}
