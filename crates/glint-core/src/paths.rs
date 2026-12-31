//! Small path helpers shared by the engine and the UI.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The home folder. `GLINT_HOME` overrides it for Glint alone (config,
/// state, what gets indexed) while child processes such as `claude` keep the
/// real one; `scripts/demo/record.sh` uses this to record in a sandbox.
pub fn home() -> &'static Path {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        std::env::var_os("GLINT_HOME")
            .map(PathBuf::from)
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"))
    })
}

/// `~/foo` → `/Users/me/foo`. Anything else is returned unchanged.
pub fn expand(p: &str) -> PathBuf {
    if p == "~" {
        home().to_path_buf()
    } else if let Some(rest) = p.strip_prefix("~/") {
        home().join(rest)
    } else {
        PathBuf::from(p)
    }
}

static ALIASES: OnceLock<Vec<(PathBuf, String)>> = OnceLock::new();

/// Register display aliases, e.g. a Dropbox root on another volume shown as
/// `Dropbox`. Call once at startup; later calls are ignored.
pub fn set_aliases(aliases: Vec<(PathBuf, String)>) {
    let _ = ALIASES.set(aliases);
}

/// `/Users/me/foo` → `~/foo`, for compact display. Registered aliases win.
/// This is display-only: [`expand`] does not reverse aliases, so never use
/// the output of `abbreviate` as a path unless no alias applies.
pub fn abbreviate(p: &Path) -> String {
    if let Some(aliases) = ALIASES.get() {
        for (root, name) in aliases {
            if let Ok(rest) = p.strip_prefix(root) {
                return if rest.as_os_str().is_empty() { name.clone() } else { format!("{name}/{}", rest.display()) };
            }
        }
    }
    tilde(p)
}

/// Like [`abbreviate`] but reversible with [`expand`] (only `~` substitution).
pub fn tilde(p: &Path) -> String {
    match p.strip_prefix(home()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

/// One of Glint's data files ("" if there is none). A damaged byte costs its
/// own line, not the whole file, which the next save would then replace.
pub fn read_data(file: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(file).unwrap_or_default()).into_owned()
}

/// Where Glint keeps its state (frecency database, lock file).
pub fn data_dir() -> PathBuf {
    let dir = home().join("Library/Application Support/Glint");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// `~/.config/glint`: the conventional spot CLI-minded users look first.
pub fn config_dir() -> PathBuf {
    home().join(".config/glint")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let p = expand("~/Documents/x.txt");
        assert!(p.is_absolute());
        assert_eq!(abbreviate(&p), "~/Documents/x.txt");
        assert_eq!(abbreviate(home()), "~");
        assert_eq!(expand("/tmp"), PathBuf::from("/tmp"));
    }
}
