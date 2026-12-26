//! Self-update.
//!
//! About once a day Glint asks GitHub for the latest release tag (one small
//! anonymous request; turn it off with `[update] auto = false`). If it is
//! newer and Glint was installed with Homebrew, it refreshes only Glint's tap
//! and runs `brew upgrade matthewgson/tap/glint` in the background; the app
//! then restarts into the new version the next time its panel is hidden.
//! /Applications/Glint.app is a link to Homebrew's, so it needs no update; a
//! copy built from source gives way to a newer release (`setup::refresh_app`).
//! Installs built from source are told that an update exists.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const REPO: &str = "matthewgson/glint";
pub const FORMULA: &str = "matthewgson/tap/glint";
/// Seconds between automatic checks.
pub const CHECK_EVERY: u64 = 12 * 3600;

/// The running version (`GLINT_FAKE_VERSION` overrides it, for testing the
/// update path without an old build).
pub fn current_version() -> String {
    std::env::var("GLINT_FAKE_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string())
}

/// `v1.2.3` / `1.2.3` → (1, 2, 3); anything unparsable is (0, 0, 0).
pub fn parse_version(v: &str) -> (u32, u32, u32) {
    let mut it = v.trim().trim_start_matches('v').split(['.', '-', '+']).map(|p| p.parse().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    parse_version(candidate) > parse_version(current)
}

/// Latest release version on GitHub (without the `v`), or an error message.
pub fn latest_release() -> Result<String, String> {
    let out = Command::new("/usr/bin/curl")
        .args(["-fsSL", "--max-time", "15", "-A", "glint-updater", "-H", "Accept: application/vnd.github+json"])
        .arg(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("GitHub: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let tag = v["tag_name"].as_str().ok_or("GitHub: no tag_name")?;
    Ok(tag.trim_start_matches('v').to_string())
}

/// How this copy of Glint was installed.
#[derive(Debug, Clone, PartialEq)]
pub enum Install {
    /// Homebrew, with its prefix (e.g. `/opt/homebrew`).
    Homebrew(PathBuf),
    /// Anything else (built from source).
    Other,
}

pub fn install_kind(exe: &Path) -> Install {
    let exe = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let s = exe.to_string_lossy();
    for marker in ["/Cellar/glint/", "/opt/glint/"] {
        if let Some(i) = s.find(marker) {
            let prefix = PathBuf::from(&s[..i]);
            if prefix.join("bin/brew").exists() {
                return Install::Homebrew(prefix);
            }
        }
    }
    // A copy built from source, in Applications: Homebrew's takes over when newer.
    if app_bundle(&exe).is_some_and(|a| crate::setup::app_places().contains(&a))
        && let Some(prefix) = crate::setup::homebrew_app().as_deref().and_then(|a| a.ancestors().nth(3))
    {
        return Install::Homebrew(prefix.to_path_buf());
    }
    Install::Other
}

/// Version Homebrew has installed (the `opt/glint` link's target).
pub fn brew_installed_version(prefix: &Path) -> Option<String> {
    let target = std::fs::read_link(prefix.join("opt/glint")).ok()?;
    Some(target.file_name()?.to_string_lossy().into_owned())
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    UpToDate(String),
    /// Newer version installed; restart to use it.
    Installed(String),
    /// Newer version exists but this copy can't update itself.
    Available(String),
}

/// Check, and with Homebrew install, the latest version. Blocking (seconds
/// to a minute): call off the main thread. Output of brew goes to `log`.
pub fn check_and_install(exe: &Path, install: bool, log: &Path) -> Result<Outcome, String> {
    let current = current_version();
    let latest = latest_release()?;
    if !is_newer(&latest, &current) {
        return Ok(Outcome::UpToDate(current));
    }
    let Install::Homebrew(prefix) = install_kind(exe) else {
        return Ok(Outcome::Available(latest));
    };
    if !install {
        return Ok(Outcome::Available(latest));
    }
    // Already upgraded by an earlier run (this process is just old)?
    if brew_installed_version(&prefix).is_some_and(|v| !is_newer(&latest, &v)) {
        crate::setup::refresh_app()?;
        return Ok(Outcome::Installed(latest));
    }
    let brew = prefix.join("bin/brew");
    let logf = std::fs::OpenOptions::new().create(true).append(true).open(log).map_err(|e| e.to_string())?;
    // Refresh just Glint's tap, not all of Homebrew.
    let tap = Command::new(&brew).args(["--repository", "matthewgson/tap"]).output().map_err(|e| e.to_string())?;
    let tap = PathBuf::from(String::from_utf8_lossy(&tap.stdout).trim());
    if tap.join(".git").exists() {
        let _ = Command::new("/usr/bin/git")
            .arg("-C")
            .arg(&tap)
            .args(["pull", "--ff-only", "-q"])
            .stdout(logf.try_clone().map_err(|e| e.to_string())?)
            .stderr(logf.try_clone().map_err(|e| e.to_string())?)
            .status();
    }
    let st = Command::new(&brew)
        .args(["upgrade", FORMULA])
        .env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .env("HOMEBREW_NO_ENV_HINTS", "1")
        .stdout(logf.try_clone().map_err(|e| e.to_string())?)
        .stderr(logf)
        .status()
        .map_err(|e| e.to_string())?;
    match brew_installed_version(&prefix) {
        Some(v) if !is_newer(&latest, &v) => {
            crate::setup::refresh_app()?;
            Ok(Outcome::Installed(v))
        }
        // The tap may lag the release by a few minutes: try again later.
        _ if st.success() => Ok(Outcome::Available(latest)),
        _ => Err(format!("brew upgrade failed (see {})", log.display())),
    }
}

/// Start Glint again (the new version). Under launchd the agent is
/// restarted, which also stops this process; otherwise a fresh copy starts
/// once this one has released its lock. Returns whether the caller must
/// exit by itself.
pub fn relaunch(exe: &Path) -> bool {
    let _ = crate::setup::refresh_app(); // after a `brew upgrade` by hand
    let label = crate::setup::AGENT_LABEL;
    if std::env::var("XPC_SERVICE_NAME").is_ok_and(|s| s == label) {
        let uid = unsafe { getuid() };
        let _ = Command::new("/bin/launchctl").args(["kickstart", "-k", &format!("gui/{uid}/{label}")]).spawn();
        return false;
    }
    start_after_exit(&crate::setup::stable_exe(exe), std::process::id());
    true
}

/// Once process `pid` has exited (it holds the lock), start Glint from
/// `exe`: through `open` when it lives in an app bundle, so macOS credits
/// permissions (Accessibility) to Glint.app; otherwise the binary itself.
pub fn start_after_exit(exe: &Path, pid: u32) {
    let wait = "while kill -0 \"$1\" 2>/dev/null; do sleep 0.05; done; ";
    let (script, target) = match app_bundle(exe) {
        Some(app) => (format!("{wait}exec /usr/bin/open \"$0\" --args --background"), app),
        None => (format!("{wait}exec \"$0\" --background"), exe.to_path_buf()),
    };
    let _ = Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg(target)
        .arg(pid.to_string())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// `/…/Glint.app/Contents/MacOS/glint` → `/…/Glint.app`.
pub fn app_bundle(exe: &Path) -> Option<std::path::PathBuf> {
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

unsafe extern "C" {
    fn getuid() -> u32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_app_bundle() {
        assert_eq!(app_bundle(Path::new("/opt/homebrew/opt/glint/Glint.app/Contents/MacOS/glint")), Some("/opt/homebrew/opt/glint/Glint.app".into()));
        assert_eq!(app_bundle(Path::new("/usr/local/bin/glint")), None);
    }

    #[test]
    fn versions_compare() {
        assert!(is_newer("0.1.1", "0.1.0"));
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.1.1"));
        assert_eq!(parse_version("v1.2.3-beta"), (1, 2, 3));
    }

    #[test]
    fn recognises_homebrew_installs() {
        // Only counts as Homebrew when that prefix really has brew.
        assert_eq!(install_kind(Path::new("/nonexistent/Cellar/glint/0.1.0/bin/glint")), Install::Other);
        assert_eq!(install_kind(Path::new("/Users/x/glint/target/release/glint")), Install::Other);
    }
}
