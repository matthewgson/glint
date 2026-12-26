//! Your browser's favorites, found by name like `[sites]`.
//!
//! Read straight from the browser's own file, so adding a favorite there is
//! all it takes. Loading happens on a background thread when the panel opens,
//! and only if the file changed; nothing is written or sent anywhere.
//!
//! Safari's file is protected by macOS: Glint needs Full Disk Access for it.
//! Chrome and its relatives keep plain JSON anyone can read.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use serde_json::{Map, Value};

use crate::paths;

#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
    /// The host without `www.` and `.com`: `canvas.school`, `github`.
    pub host: String,
    /// Lower-case title and host, to look words up in.
    pub hay: String,
}

impl Bookmark {
    /// `None` for anything but a web page (bookmarklets, `file:`, …).
    pub fn new(title: &str, url: &str) -> Option<Self> {
        let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
        let host = host_name(rest.split(['/', '?', '#', ':']).next()?);
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let title = if title.is_empty() { host.clone() } else { title };
        let hay = format!("{title} {host}").to_lowercase();
        Some(Self { title, url: url.to_string(), host, hay })
    }
}

/// `www.canvas.school.edu` → `canvas.school`, `news.bbc.co.uk` → `news.bbc`: what
/// is left names the site, so "com" or "edu" doesn't find everything.
fn host_name(host: &str) -> String {
    let mut labels: Vec<&str> = host.trim_start_matches("www.").split('.').collect();
    if labels.len() > 1 {
        labels.pop();
    }
    if labels.len() > 1 && ["co", "com", "ac", "org", "net", "gov", "edu", "or", "go"].contains(labels.last().unwrap()) {
        labels.pop();
    }
    labels.join(".").to_lowercase()
}

/// The bookmark files of a browser, by bundle id or everyday name. Empty for
/// browsers Glint can't read (Firefox, Arc).
pub fn files(browser: &str) -> Vec<PathBuf> {
    let library = paths::home().join("Library");
    let profiles = match browser.to_lowercase().as_str() {
        "safari" | "com.apple.safari" => return vec![library.join("Safari/Bookmarks.plist")],
        "chrome" | "com.google.chrome" => "Google/Chrome",
        "brave" | "com.brave.browser" => "BraveSoftware/Brave-Browser",
        "edge" | "com.microsoft.edgemac" => "Microsoft Edge",
        "vivaldi" | "com.vivaldi.vivaldi" => "Vivaldi",
        "chromium" | "org.chromium.chromium" => "Chromium",
        _ => return Vec::new(),
    };
    let Ok(dirs) = std::fs::read_dir(library.join("Application Support").join(profiles)) else { return Vec::new() };
    let mut files: Vec<PathBuf> = dirs.flatten().map(|d| d.path().join("Bookmarks")).filter(|f| f.is_file()).collect();
    files.sort();
    files
}

#[derive(Debug, Default)]
pub struct Loaded {
    pub bookmarks: Vec<Bookmark>,
    /// macOS refused: Glint has no Full Disk Access.
    pub denied: bool,
}

/// When the files last changed; compare to skip an unnecessary [`load`].
pub fn stamp(files: &[PathBuf]) -> Vec<Option<SystemTime>> {
    files.iter().map(|f| f.metadata().and_then(|m| m.modified()).ok()).collect()
}

pub fn load(files: &[PathBuf]) -> Loaded {
    let mut out = Loaded::default();
    for f in files {
        match read(f) {
            Ok(list) => {
                for b in list {
                    if !out.bookmarks.iter().any(|o| o.url == b.url) {
                        out.bookmarks.push(b);
                    }
                }
            }
            Err(e) => out.denied |= e.kind() == std::io::ErrorKind::PermissionDenied,
        }
    }
    out
}

fn read(file: &Path) -> std::io::Result<Vec<Bookmark>> {
    let mut out = Vec::new();
    if file.extension().is_some_and(|e| e == "plist") {
        std::fs::File::open(file)?; // tells "not allowed" from "not there"
        let xml = Command::new("/usr/bin/plutil").args(["-convert", "xml1", "-o", "-", "--"]).arg(file).output()?;
        safari(&plist(&String::from_utf8_lossy(&xml.stdout)), &mut out);
    } else {
        let json: Value = serde_json::from_slice(&std::fs::read(file)?)?;
        for root in json["roots"].as_object().into_iter().flat_map(|r| r.values()) {
            chromium(root, &mut out);
        }
    }
    Ok(out)
}

fn chromium(node: &Value, out: &mut Vec<Bookmark>) {
    if let (Some(name), Some(url)) = (node["name"].as_str(), node["url"].as_str()) {
        out.extend(Bookmark::new(name, url));
    }
    for c in node["children"].as_array().into_iter().flatten() {
        chromium(c, out);
    }
}

fn safari(node: &Value, out: &mut Vec<Bookmark>) {
    // The Reading List is articles to read once, not places you go back to.
    if node["Title"] == "com.apple.ReadingList" {
        return;
    }
    if let Some(url) = node["URLString"].as_str() {
        out.extend(Bookmark::new(node["URIDictionary"]["title"].as_str().unwrap_or(""), url));
    }
    for c in node["Children"].as_array().into_iter().flatten() {
        safari(c, out);
    }
}

/// An XML property list as JSON: dictionaries, arrays and strings; numbers,
/// dates and data become null. Always `plutil`'s output, so no more XML than
/// that is understood.
fn plist(xml: &str) -> Value {
    let start = xml.find("<plist").and_then(|i| Some(i + xml[i..].find('>')? + 1)).unwrap_or(xml.len());
    plist_value(&mut &xml[start..]).unwrap_or(Value::Null)
}

/// The next value; `None` at a closing tag (which is consumed) or the end.
fn plist_value(s: &mut &str) -> Option<Value> {
    let (tag, text) = plist_tag(s)?;
    Some(match tag {
        "dict" => {
            let mut map = Map::new();
            while let Some(Value::String(key)) = plist_value(s) {
                map.insert(key, plist_value(s)?);
            }
            Value::Object(map)
        }
        "array" => Value::Array(std::iter::from_fn(|| plist_value(s)).collect()),
        "dict/" => Value::Object(Map::new()),
        "array/" => Value::Array(Vec::new()),
        "key" | "string" => Value::String(text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")),
        "string/" => Value::String(String::new()),
        t if t.starts_with('/') => return None,
        _ => Value::Null,
    })
}

/// The next tag and, for a leaf (`<string>…</string>`), the text up to its
/// closing tag, which is skipped.
fn plist_tag<'a>(s: &mut &'a str) -> Option<(&'a str, &'a str)> {
    let rest = &s[s.find('<')? + 1..];
    let (tag, rest) = rest.split_once('>')?;
    if tag.starts_with('/') || tag.ends_with('/') || tag == "dict" || tag == "array" {
        *s = rest;
        return Some((tag, ""));
    }
    let (text, rest) = rest.split_once("</")?;
    *s = &rest[rest.find('>')? + 1..];
    Some((tag, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(b: &[Bookmark]) -> Vec<(&str, &str, &str)> {
        b.iter().map(|b| (b.title.as_str(), b.url.as_str(), b.host.as_str())).collect()
    }

    #[test]
    fn hosts() {
        for (host, name) in [
            ("www.bfss.org", "bfss"),
            ("canvas.school.edu", "canvas.school"),
            ("news.bbc.co.uk", "news.bbc"),
            ("github.com", "github"),
            ("localhost", "localhost"),
        ] {
            assert_eq!(host_name(host), name);
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn reads_safari_and_chromium() {
        let dir = std::env::temp_dir().join(format!("glint-bookmarks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (safari, chrome) = (dir.join("Bookmarks.plist"), dir.join("Bookmarks"));
        std::fs::write(
            &safari,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>Children</key><array>
<dict><key>Title</key><string>History</string><key>WebBookmarkType</key><string>WebBookmarkTypeProxy</string></dict>
<dict><key>Title</key><string>BookmarksBar</string><key>Sync</key><dict><key>Data</key><data>AAAA</data></dict><key>Children</key><array>
  <dict><key>URIDictionary</key><dict><key>title</key><string>BFSS &amp; Friends</string></dict><key>added</key><date>2026-01-01T00:00:00Z</date><key>URLString</key><string>https://www.bfss.org/?a=1&amp;b=2</string></dict>
  <dict><key>Title</key><string>Empty</string><key>Children</key><array/></dict>
  <dict><key>Title</key><string>Work</string><key>Children</key><array>
    <dict><key>URIDictionary</key><dict><key>title</key><string></string></dict><key>URLString</key><string>http://canvas.school.edu/</string></dict>
    <dict><key>URIDictionary</key><dict><key>title</key><string>Bookmarklet</string></dict><key>URLString</key><string>javascript:alert(1)</string></dict>
  </array></dict>
</array></dict>
<dict><key>Title</key><string>com.apple.ReadingList</string><key>Children</key><array>
  <dict><key>URIDictionary</key><dict><key>title</key><string>An Article</string></dict><key>URLString</key><string>https://news.example.com/a</string></dict>
</array></dict>
</array></dict></plist>"#,
        )
        .unwrap();
        // Safari writes the binary format.
        assert!(Command::new("/usr/bin/plutil").args(["-convert", "binary1"]).arg(&safari).status().unwrap().success());
        std::fs::write(
            &chrome,
            r#"{"roots": {"bookmark_bar": {"type": "folder", "name": "Bar", "children": [
                {"type": "url", "name": "GitHub", "url": "https://github.com/"},
                {"type": "folder", "name": "More", "children": [{"type": "url", "name": "Same", "url": "http://canvas.school.edu/"}]}
            ]}, "other": {"type": "folder", "name": "Other", "children": []}}, "version": 1}"#,
        )
        .unwrap();

        let got = load(&[safari, chrome, dir.join("missing")]);
        assert!(!got.denied, "a missing file is not a refused one");
        assert_eq!(
            seen(&got.bookmarks),
            [
                ("BFSS & Friends", "https://www.bfss.org/?a=1&b=2", "bfss"),
                ("canvas.school", "http://canvas.school.edu/", "canvas.school"),
                ("GitHub", "https://github.com/", "github"),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
