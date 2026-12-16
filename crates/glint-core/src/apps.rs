//! Application discovery. Scanning the standard folders takes a few
//! milliseconds, so it simply runs again whenever FSEvents reports a change
//! in one of them (an install, update or removal).

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct App {
    pub name: String,
    pub path: PathBuf,
}

/// Folders scanned for `.app` bundles, with how deep to descend into plain
/// subfolders (e.g. `/Applications/Adobe Photoshop 2026/Photoshop.app`).
pub fn search_dirs() -> Vec<(PathBuf, u8)> {
    let home = crate::paths::home();
    vec![
        (PathBuf::from("/Applications"), 2),
        (PathBuf::from("/System/Applications"), 1),
        (PathBuf::from("/System/Library/CoreServices/Applications"), 0),
        (PathBuf::from("/System/Volumes/Preboot/Cryptexes/App/System/Applications"), 0),
        (home.join("Applications"), 2),
    ]
}

pub fn scan() -> Vec<App> {
    let mut apps = Vec::with_capacity(256);
    for (dir, depth) in search_dirs() {
        scan_dir(&dir, depth, &mut apps);
    }
    // Finder lives outside the usual folders.
    let finder = PathBuf::from("/System/Library/CoreServices/Finder.app");
    if finder.exists() {
        apps.push(App { name: "Finder".into(), path: finder });
    }
    // The same app can appear twice (e.g. Safari via the cryptex path and a
    // firmlink). Keep the first, which comes from the most canonical folder.
    let mut seen = std::collections::HashSet::new();
    apps.retain(|a| seen.insert(a.name.to_lowercase()));
    apps.sort_by(|a, b| a.name.cmp(&b.name));
    apps
}

fn scan_dir(dir: &Path, depth: u8, out: &mut Vec<App>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if name.starts_with('.') {
            continue;
        }
        if let Some(stem) = name.strip_suffix(".app") {
            out.push(App { name: stem.to_string(), path });
        } else if depth > 0 && entry.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink()) {
            scan_dir(&path, depth - 1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(target_os = "macos")]
    fn finds_system_apps() {
        let apps = super::scan();
        assert!(apps.iter().any(|a| a.name == "Finder"));
        assert!(apps.iter().any(|a| a.name == "System Settings" || a.name == "Calculator"));
    }
}
