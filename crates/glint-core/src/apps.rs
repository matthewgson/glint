//! Application discovery. Scanning the standard folders takes a few
//! milliseconds, so it simply runs again whenever FSEvents reports a change
//! in one of them (an install, update or removal).
//!
//! [`usage`] reads how often and how recently each app was used from the
//! metadata macOS keeps for Spotlight (`kMDItemUseCount`,
//! `kMDItemLastUsedDate`), so ranking reflects your habits from day one.

use std::collections::HashMap;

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
            out.push(App { name: crate::paths::composed(stem).into_owned(), path });
        } else if depth > 0 && entry.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink()) {
            scan_dir(&path, depth - 1, out);
        }
    }
}

/// `(use count, last used as Unix seconds)` per app, from Spotlight
/// metadata. One `mdls` call for all apps (~0.1 s): run it off the main thread.
pub fn usage(apps: &[PathBuf]) -> HashMap<PathBuf, (u32, u64)> {
    let mut out = HashMap::new();
    let Ok(o) = std::process::Command::new("/usr/bin/mdls")
        .args(["-raw", "-name", "kMDItemLastUsedDate", "-name", "kMDItemUseCount"])
        .args(apps)
        .output()
    else {
        return out;
    };
    // `-raw` prints NUL-separated values, attributes in name order, per file.
    let text = String::from_utf8_lossy(&o.stdout);
    let values: Vec<&str> = text.split('\0').collect();
    for (app, pair) in apps.iter().zip(values.chunks(2)) {
        let [date, count] = pair else { break };
        let uses = count.trim().parse().unwrap_or(0);
        let last = parse_date(date.trim()).unwrap_or(0);
        if uses > 0 || last > 0 {
            out.insert(app.clone(), (uses, last));
        }
    }
    out
}

/// `2026-12-09 20:56:26 +0000` → Unix seconds.
fn parse_date(s: &str) -> Option<u64> {
    let (date, rest) = s.split_once(' ')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut t = rest.split([':', ' ']).map(|x| x.parse::<i64>());
    let (hh, mm, ss) = (t.next()?.ok()?, t.next()?.ok()?, t.next()?.ok()?);
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_mdls_dates() {
        assert_eq!(super::parse_date("1970-01-02 00:00:01 +0000"), Some(86_401));
        assert_eq!(super::parse_date("2026-12-09 20:56:26 +0000"), Some(1_796_849_786));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn finds_system_apps() {
        let apps = super::scan();
        assert!(apps.iter().any(|a| a.name == "Finder"));
        assert!(apps.iter().any(|a| a.name == "System Settings" || a.name == "Calculator"));
    }
}
