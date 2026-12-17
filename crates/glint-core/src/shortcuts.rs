//! Search shortcuts: `gs asset pricing` searches Google Scholar.
//!
//! A keyword, a space, then the query. Built-ins below; `[shortcuts]` in the
//! config adds more or overrides them (an empty URL turns one off):
//!
//! ```toml
//! [shortcuts]
//! ssrn = { name = "SSRN", url = "https://papers.ssrn.com/sol3/results.cfm?txtKey_Words={query}" }
//! mdn = "https://developer.mozilla.org/search?q={query}"
//! ```

use std::collections::BTreeMap;

use serde::Deserialize;

#[derive(Clone, Debug, PartialEq)]
pub struct Shortcut {
    pub keyword: String,
    pub name: String,
    /// `{query}` is replaced by the percent-encoded query.
    pub url: String,
}

/// A `[shortcuts]` entry: just a URL, or a name and a URL.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum ShortcutConfig {
    Url(String),
    Full { name: String, url: String },
}

const BUILT_IN: &[(&str, &str, &str)] = &[
    ("g", "Google", "https://www.google.com/search?q={query}"),
    ("gs", "Google Scholar", "https://scholar.google.com/scholar?q={query}"),
    ("gh", "GitHub", "https://github.com/search?q={query}&type=repositories"),
    ("yt", "YouTube", "https://www.youtube.com/results?search_query={query}"),
    ("w", "Wikipedia", "https://en.wikipedia.org/w/index.php?search={query}"),
    ("ddg", "DuckDuckGo", "https://duckduckgo.com/?q={query}"),
    ("gm", "Google Maps", "https://www.google.com/maps/search/{query}"),
    ("tr", "Google Translate", "https://translate.google.com/?sl=auto&op=translate&text={query}"),
];

/// Built-ins merged with the config, sorted by keyword.
pub fn resolve(config: &BTreeMap<String, ShortcutConfig>) -> Vec<Shortcut> {
    let mut all: BTreeMap<String, Shortcut> = BUILT_IN
        .iter()
        .map(|&(k, n, u)| (k.to_string(), Shortcut { keyword: k.into(), name: n.into(), url: u.into() }))
        .collect();
    for (k, c) in config {
        let k = k.to_lowercase();
        let (name, url) = match c {
            ShortcutConfig::Url(u) => (all.get(&k).map_or_else(|| host(u).unwrap_or(&k).to_string(), |s| s.name.clone()), u.clone()),
            ShortcutConfig::Full { name, url } => (name.clone(), url.clone()),
        };
        if url.trim().is_empty() {
            all.remove(&k);
        } else {
            all.insert(k.clone(), Shortcut { keyword: k, name, url });
        }
    }
    all.into_values().collect()
}

/// `gs asset pricing` → (Google Scholar, "asset pricing"). The query must be
/// non-empty: a bare keyword (`gh`) is an ordinary search (Ghostty).
pub fn parse<'a>(query: &'a str, shortcuts: &'a [Shortcut]) -> Option<(&'a Shortcut, &'a str)> {
    let (kw, rest) = query.trim_start().split_once(' ')?;
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    let kw = kw.to_lowercase();
    shortcuts.iter().find(|s| s.keyword == kw).map(|s| (s, rest))
}

impl Shortcut {
    pub fn url_for(&self, query: &str) -> String {
        self.url.replace("{query}", &encode(query))
    }
}

/// Percent-encode everything but RFC 3986 unreserved characters.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn host(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    Some(rest.split(['/', '?']).next()?.trim_start_matches("www."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_encodes() {
        let all = resolve(&BTreeMap::new());
        let (s, q) = parse("gs asset pricing", &all).unwrap();
        assert_eq!(s.name, "Google Scholar");
        assert_eq!(s.url_for(q), "https://scholar.google.com/scholar?q=asset%20pricing");
        assert_eq!(parse("GS  x&y=ü", &all).unwrap().0.url_for("x&y=ü"), "https://scholar.google.com/scholar?q=x%26y%3D%C3%BC");
        assert!(parse("gh", &all).is_none(), "a bare keyword is a normal search");
        assert!(parse("gh ", &all).is_none());
        assert!(parse("ghostty rocks", &all).is_none());
    }

    #[test]
    fn config_adds_overrides_and_removes() {
        let cfg: BTreeMap<String, ShortcutConfig> = toml::from_str(
            r#"
            ssrn = { name = "SSRN", url = "https://papers.ssrn.com/sol3/results.cfm?txtKey_Words={query}" }
            mdn = "https://developer.mozilla.org/search?q={query}"
            g = "https://kagi.com/search?q={query}"
            yt = ""
            "#,
        )
        .unwrap();
        let all = resolve(&cfg);
        assert_eq!(parse("ssrn liquidity", &all).unwrap().0.name, "SSRN");
        assert_eq!(parse("mdn flexbox", &all).unwrap().0.name, "developer.mozilla.org");
        let g = parse("g rust", &all).unwrap().0;
        assert_eq!((g.name.as_str(), g.url_for("rust").as_str()), ("Google", "https://kagi.com/search?q=rust"));
        assert!(parse("yt lofi", &all).is_none());
    }
}
