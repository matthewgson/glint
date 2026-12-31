//! The query pipeline: one keystroke in, ranked sections out.
//!
//! Everything is synchronous: apps, commands and frecent folders take
//! microseconds, and the file index scans ~100k paths in about a
//! millisecond across all cores. While the index is still being built (or
//! FSEvents adds paths), the `notify` callback fires and
//! [`Engine::refresh_files`] re-runs the file part.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatchConfig, Matcher, Utf32Str};

use crate::address::{self, Address};
use crate::apps::{self, App};
use crate::bookmarks::{self, Bookmark};
use crate::calc;
use crate::commands::{COMMANDS, CommandId, SETTINGS};
use crate::config::Config;
use crate::files::FileIndex;
use crate::frecency::Frecency;
use crate::item::{Action, Item, Kind};
use crate::learn::Learned;
use crate::paths;
use crate::shortcuts::{self, Shortcut, Site};
use crate::watch::Watcher;

const MAX_APPS: usize = 6;
const MAX_COMMANDS: usize = 4;
const MAX_FOLDERS: usize = 4;
const MAX_FILES: usize = 8;
const MAX_SITES: usize = 4;
/// How many raw file matches to re-rank (basename + frecency bonuses).
const FILE_RERANK_POOL: usize = 200;

#[derive(Clone, Debug)]
pub struct Section {
    pub title: &'static str,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default)]
pub struct Results {
    pub query: String,
    pub sections: Vec<Section>,
}

impl Results {
    pub fn is_empty(&self) -> bool {
        self.sections.iter().all(|s| s.items.is_empty())
    }
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.sections.iter().flat_map(|s| s.items.iter())
    }
}

pub struct Engine {
    pub config: Config,
    /// Search shortcuts and Claude text actions (built-ins + config).
    pub shortcuts: Vec<Shortcut>,
    pub text_actions: Vec<crate::textactions::TextAction>,
    sites: Vec<Site>,
    /// Web searches offered under every query, and by `WEB_KEYS`.
    fallbacks: Vec<Shortcut>,
    /// Your browser's favorites, re-read in the background when they change.
    bookmarks: Vec<Bookmark>,
    bookmark_files: Vec<PathBuf>,
    bookmark_stamp: Vec<Option<std::time::SystemTime>>,
    pending_bookmarks: Option<Receiver<(Vec<Option<std::time::SystemTime>>, bookmarks::Loaded)>>,
    bookmarks_denied: bool,
    apps: Vec<App>,
    frecency: Frecency,
    files: FileIndex,
    name_matcher: Matcher,
    path_matcher: Matcher,
    buf: Vec<char>,
    indices: Vec<u32>,
    pending_zoxide: Option<Receiver<String>>,
    zoxide_imported: Option<std::time::Instant>,
    /// What you picked for which query, and the boosts for the current one.
    learned: Learned,
    boosts: std::collections::HashMap<String, u32>,
    /// The query ended in `/`: show folders only (like `fd -t d`).
    folders_only: bool,
    /// macOS's own app usage (use count, last used), loaded in the background.
    app_usage: std::collections::HashMap<PathBuf, (u32, u64)>,
    pending_usage: Option<Receiver<std::collections::HashMap<PathBuf, (u32, u64)>>>,
    /// Non-file sections of the current query, kept so async file updates
    /// only recompute the file section.
    query: String,
    sync_sections: Vec<Section>,
    /// The query, if it is an address (`yahoo.com`).
    address: Option<Address>,
    /// Set by the FSEvents stream on the application folders.
    apps_dirty: Arc<AtomicBool>,
    _apps_watcher: Option<Watcher>,
}

impl Engine {
    /// `notify` fires (from any thread) when new indexed paths have
    /// arrived; the owner should then call [`Engine::refresh_files`].
    pub fn new(config: Config, notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        let shortcuts = shortcuts::resolve(&config.shortcuts);
        let mut engine = Self {
            sites: shortcuts::resolve_sites(&config.sites),
            fallbacks: shortcuts::pick(&config.web.fallback, &shortcuts),
            shortcuts,
            bookmarks: Vec::new(),
            bookmark_files: Vec::new(),
            bookmark_stamp: Vec::new(),
            pending_bookmarks: None,
            bookmarks_denied: false,
            text_actions: crate::textactions::resolve(&config.text_actions),
            apps: Vec::new(),
            frecency: Frecency::load(paths::data_dir().join("frecency.tsv")),
            files: FileIndex::new(notify),
            name_matcher: Matcher::new(MatchConfig::DEFAULT),
            path_matcher: Matcher::new(MatchConfig::DEFAULT.match_paths()),
            buf: Vec::new(),
            indices: Vec::new(),
            pending_zoxide: None,
            zoxide_imported: None,
            learned: Learned::load(paths::data_dir().join("learned.tsv")),
            boosts: Default::default(),
            folders_only: false,
            app_usage: Default::default(),
            pending_usage: None,
            query: String::new(),
            sync_sections: Vec::new(),
            address: None,
            apps_dirty: Arc::new(AtomicBool::new(false)),
            _apps_watcher: None,
            config,
        };
        engine.reload();
        engine
    }

    /// Rescan applications and files; re-import zoxide.
    pub fn reload(&mut self) {
        self.apps = apps::scan();
        if self._apps_watcher.is_none() && self.config.files.watch {
            let dirty = self.apps_dirty.clone();
            let dirs = apps::search_dirs().into_iter().map(|(d, _)| d).collect();
            self._apps_watcher = Watcher::new(dirs, vec![], false, 0.5, move |_| dirty.store(true, Ordering::Relaxed));
        }
        self.files.rebuild(&self.config.files, self.config.file_roots());
        self.load_app_usage();
        if self.config.files.import_zoxide {
            self.import_zoxide();
        }
    }

    fn load_app_usage(&mut self) {
        let (tx, rx) = channel();
        let paths: Vec<PathBuf> = self.apps.iter().map(|a| a.path.clone()).collect();
        std::thread::spawn(move || {
            let _ = tx.send(apps::usage(&paths));
        });
        self.pending_usage = Some(rx);
    }

    /// (Re-)import zoxide's database in the background; it is merged on the
    /// next search. Re-run every few minutes so `cd`s in your shell count.
    fn import_zoxide(&mut self) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let out = std::process::Command::new("zoxide")
                .args(["query", "--list", "--score"])
                .env("PATH", crate::claude::login_path())
                .output();
            if let Ok(out) = out {
                let _ = tx.send(String::from_utf8_lossy(&out.stdout).into_owned());
            }
        });
        self.pending_zoxide = Some(rx);
        self.zoxide_imported = Some(std::time::Instant::now());
    }

    /// Start finding a browser's favorites: the one named in `[web]
    /// bookmarks`, or `default_browser` (a bundle id).
    pub fn sync_bookmarks(&mut self, default_browser: Option<&str>) {
        let browser = match self.config.web.bookmarks.trim() {
            "default" => default_browser.unwrap_or(""),
            name => name,
        };
        self.bookmark_files = bookmarks::files(browser);
        self.bookmark_stamp.clear();
        self.refresh_bookmarks();
    }

    /// Re-read the favorites if the browser changed them. Call when the panel
    /// opens: it returns at once, and they are there before you have typed.
    pub fn refresh_bookmarks(&mut self) {
        self.poll_bookmarks();
        if self.bookmark_files.is_empty() || self.pending_bookmarks.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let (files, old) = (self.bookmark_files.clone(), self.bookmark_stamp.clone());
        std::thread::spawn(move || {
            let stamp = bookmarks::stamp(&files);
            if stamp != old {
                let _ = tx.send((stamp, bookmarks::load(&files)));
            }
        });
        self.pending_bookmarks = Some(rx);
    }

    fn poll_bookmarks(&mut self) {
        let Some(rx) = &self.pending_bookmarks else { return };
        match rx.try_recv() {
            Ok((stamp, loaded)) => {
                self.bookmarks_denied = loaded.denied;
                // Refused: look again next time, permission may come.
                self.bookmark_stamp = if loaded.denied { Vec::new() } else { stamp };
                self.set_bookmarks(loaded.bookmarks);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {} // unchanged
        }
        self.pending_bookmarks = None;
    }

    /// Those already in `[sites]` are left out: you named them yourself.
    pub fn set_bookmarks(&mut self, mut list: Vec<Bookmark>) {
        let bare = |u: &str| u.trim_end_matches('/').to_string();
        let named: Vec<String> = self.sites.iter().map(|s| bare(&s.url)).collect();
        list.retain(|b| !named.contains(&bare(&b.url)));
        self.bookmarks = list;
    }

    /// How many favorites are known, or `None` if macOS won't let Glint read them.
    pub fn bookmark_count(&self) -> Option<usize> {
        (!self.bookmarks_denied).then_some(self.bookmarks.len())
    }

    pub fn indexed_files(&self) -> u64 {
        self.files.len()
    }

    pub fn is_indexing(&self) -> bool {
        self.files.is_indexing()
    }

    pub fn last_index_ms(&self) -> u64 {
        self.files.last_index_ms.load(Ordering::Relaxed)
    }

    pub fn app_count(&self) -> usize {
        self.apps.len()
    }

    /// Remember that the user opened `item`, to rank it higher next time.
    ///
    /// Three signals, all zoxide-style (frequency × recency, aged): the
    /// query → item choice, the path's frecency, and, for folders, zoxide's
    /// own database (`zoxide add`), so `z` in your shell learns from Glint too.
    pub fn record_open(&mut self, item: &Item) {
        if let Some(key) = item.key() {
            self.learned.record(&self.query, &key);
            let _ = self.learned.save();
        }
        if let Action::Open(p) = &item.action {
            let is_dir = item.kind == Kind::Folder;
            self.frecency.bump(p, is_dir);
            let _ = self.frecency.save();
            if is_dir && self.config.files.import_zoxide {
                let (p, path) = (p.clone(), crate::claude::login_path());
                std::thread::spawn(move || {
                    let _ = std::process::Command::new("zoxide").arg("add").arg(p).env("PATH", path).output();
                });
            }
        }
    }

    // ---- Tooling hooks (ranking tests, `examples/rankcheck.rs`) ----

    /// Replace the application list and its usage data with a fixed set.
    pub fn set_apps(&mut self, apps: Vec<App>, usage: std::collections::HashMap<PathBuf, (u32, u64)>) {
        self.apps = apps;
        self.app_usage = usage;
        self.pending_usage = None;
    }

    /// Keep learned picks and frecency in memory only: nothing is read from
    /// or written to disk from now on.
    pub fn ephemeral_history(&mut self) {
        self.learned = Learned::default();
        self.frecency = Frecency::default();
    }

    /// Record that `item` was picked for `query`, `times` times, the last
    /// time `age_secs` ago.
    pub fn learn_pick(&mut self, query: &str, item: &Item, times: u32, age_secs: u64) {
        if let Some(key) = item.key() {
            let ts = crate::frecency::now().saturating_sub(age_secs);
            for _ in 0..times {
                self.learned.record_at(query, &key, ts);
            }
        }
    }

    /// As if `path` had been opened `times` times (Glint's own frecency).
    pub fn visit(&mut self, path: &Path, is_dir: bool, times: u32) {
        for _ in 0..times {
            self.frecency.bump(path, is_dir);
        }
    }

    pub fn save(&mut self) {
        let _ = self.frecency.save();
        let _ = self.learned.save();
    }

    fn poll_zoxide(&mut self) {
        if let Some(rx) = &self.pending_usage {
            if let Ok(usage) = rx.try_recv() {
                self.app_usage = usage;
                self.pending_usage = None;
            }
        }
        if self.config.files.import_zoxide
            && self.pending_zoxide.is_none()
            && self.zoxide_imported.is_some_and(|t| t.elapsed().as_secs() > 600)
        {
            self.import_zoxide();
        }
        if let Some(rx) = &self.pending_zoxide {
            if let Ok(listing) = rx.try_recv() {
                self.frecency.import_zoxide(&listing);
                self.pending_zoxide = None;
            }
        }
    }

    pub fn search(&mut self, query: &str) -> Results {
        self.poll_zoxide();
        self.poll_bookmarks();
        if self.apps_dirty.swap(false, Ordering::Relaxed) {
            self.apps = apps::scan();
            self.load_app_usage();
        }
        let q = &*paths::composed(query.trim());
        self.address = address::parse(q);
        self.folders_only = q.len() > 1 && q.ends_with('/');
        let q = if self.folders_only { q.trim_end_matches('/') } else { q };
        self.query = q.to_string();
        self.sync_sections.clear();
        if q.is_empty() {
            self.files.set_query("");
            return Results::default();
        }

        let pattern = Pattern::parse(q, CaseMatching::Ignore, Normalization::Smart);
        let q_lower = q.to_lowercase();
        self.boosts = self.learned.boosts(q);

        if let Some(v) = calc::evaluate(q) {
            self.sync_sections.push(Section {
                title: Kind::Calculator.section_title(),
                items: vec![Item {
                    kind: Kind::Calculator,
                    title: calc::format(v),
                    subtitle: format!("{q} — press ↩ to copy"),
                    action: Action::Copy(calc::format_plain(v)),
                    icon_path: None,
                    symbol: Some("equal.circle.fill"),
                    score: u32::MAX,
                    highlights: Vec::new(),
                }],
            });
        }

        // `gs asset pricing`: a web search, first (the query is clearly not a name).
        if let Some((s, rest)) = shortcuts::parse(q, &self.shortcuts) {
            let items = vec![web_item(s, rest, u32::MAX - 1)];
            self.sync_sections.insert(0, Section { title: Kind::Web.section_title(), items });
            self.files.set_query("");
            return self.assemble();
        }

        let (apps, commands) = if self.folders_only {
            (Vec::new(), Vec::new())
        } else {
            (self.match_apps(&pattern, &q_lower), self.match_commands(&pattern, &q_lower))
        };
        let folders = self.match_folders(&pattern);
        let (sites, web, text) = if self.folders_only {
            (Vec::new(), Vec::new(), Vec::new())
        } else {
            (
                self.match_sites(&pattern, &q_lower),
                self.match_shortcuts(&pattern, &q_lower),
                self.match_text_actions(&pattern, &q_lower, None),
            )
        };
        for (title, items) in [
            (Kind::Site.section_title(), sites),
            (Kind::Web.section_title(), web),
            (Kind::TextAction.section_title(), text),
            (Kind::Application.section_title(), apps),
            (Kind::Command.section_title(), commands),
            (Kind::Folder.section_title(), folders),
        ] {
            if !items.is_empty() {
                self.sync_sections.push(Section { title, items });
            }
        }

        self.files.set_query(q);
        self.assemble()
    }

    /// Block until file matching for the current query is complete and
    /// return the final results (benchmarks and tests).
    pub fn finish(&mut self) -> Results {
        self.files.finish();
        self.assemble()
    }

    /// Call after the `notify` callback fired. Returns new results if the
    /// file section changed.
    pub fn refresh_files(&mut self) -> Option<Results> {
        if self.query.is_empty() || !self.files.refresh() {
            return None;
        }
        Some(self.assemble())
    }

    fn assemble(&mut self) -> Results {
        let mut sections = self.sync_sections.clone();
        let files = self.match_files();
        if !files.is_empty() {
            sections.push(Section { title: Kind::File.section_title(), items: files });
        }
        // An address goes first, unless it's the name of a file: `main.rs`.
        if let Some(a) = &self.address {
            let is_file = a.file_type.as_ref().is_some_and(|t| {
                let of_type = |i: &Item| i.path().and_then(|p| p.extension()).is_some_and(|e| e.eq_ignore_ascii_case(t.as_str()));
                sections.iter().flat_map(|s| &s.items).any(of_type)
            });
            let items = vec![address_item(&a.url, if is_file { 0 } else { u32::MAX - 1 })];
            sections.push(Section { title: Kind::Address.section_title(), items });
        }
        // Calculator pinned first; the rest ordered by their best hit.
        let calc_first = sections.first().is_some_and(|s| s.title == Kind::Calculator.section_title()) as usize;
        sections[calc_first..].sort_by_key(|s| std::cmp::Reverse(s.items.first().map_or(0, |i| i.score)));
        // fzf-style highlights for what's on screen (cheap: a few dozen titles).
        let pattern = Pattern::parse(&self.query, CaseMatching::Ignore, Normalization::Smart);
        for item in sections.iter_mut().flat_map(|s| s.items.iter_mut()) {
            if item.kind == Kind::Calculator {
                continue;
            }
            let hay = Utf32Str::new(&item.title, &mut self.buf);
            for atom in pattern.atoms.iter().filter(|a| !a.negative) {
                let _ = atom.indices(hay, &mut self.name_matcher, &mut item.highlights);
            }
            item.highlights.sort_unstable();
            item.highlights.dedup();
        }
        sections.push(Section {
            title: Kind::Claude.section_title(),
            items: vec![Item {
                kind: Kind::Claude,
                title: format!("Ask Claude: {}", self.query),
                subtitle: "Claude Code — press ⇥ from anywhere".into(),
                action: Action::AskClaude(self.query.clone()),
                icon_path: None,
                symbol: Some("sparkles"),
                score: 0,
                highlights: Vec::new(),
            }],
        });
        // Then the web, unless the query already is a web search (`gs …`).
        if !self.folders_only && !self.fallbacks.is_empty() && shortcuts::parse(&self.query, &self.shortcuts).is_none() {
            let mut items: Vec<Item> = self.fallbacks.iter().map(|s| web_item(s, &self.query, 0)).collect();
            for ((item, s), key) in items.iter_mut().zip(&self.fallbacks).zip(shortcuts::WEB_KEYS) {
                item.subtitle = format!("{} — press {key} from anywhere", s.keyword);
            }
            sections.push(Section { title: "Search the Web", items });
        }
        Results { query: self.query.clone(), sections }
    }

    /// The `n`th `[web] fallback` search, for any text (`WEB_KEYS[n]`).
    pub fn web_search(&self, n: usize, query: &str) -> Option<Item> {
        let q = query.trim();
        self.fallbacks.get(n).filter(|_| !q.is_empty()).map(|s| web_item(s, q, 0))
    }

    /// ⌘L: `text` as if typed in a browser's address bar. A site of yours by
    /// its name, else an address (`yahoo` → yahoo.com); several words are a
    /// Google search.
    pub fn go_to(&self, text: &str) -> Option<Item> {
        let text = text.trim();
        if let Some(site) = self.sites.iter().find(|s| s.names.iter().any(|n| n.eq_ignore_ascii_case(text))) {
            return Some(address_item(&site.url, 0));
        }
        if let Some(url) = address::force(text) {
            return Some(address_item(&url, 0));
        }
        let google = self.shortcuts.iter().find(|s| s.keyword == "g").or(self.fallbacks.first());
        google.filter(|_| !text.is_empty()).map(|s| web_item(s, text, 0))
    }

    /// The keys that search the web, and where.
    pub fn web_keys(&self) -> impl Iterator<Item = (&'static str, &str)> {
        shortcuts::WEB_KEYS.into_iter().zip(self.fallbacks.iter().map(|s| s.name.as_str()))
    }

    fn match_apps(&mut self, pattern: &Pattern, q_lower: &str) -> Vec<Item> {
        let mut hits: Vec<(u32, &App)> = Vec::new();
        for app in &self.apps {
            let Some(s) = pattern.score(Utf32Str::new(&app.name, &mut self.buf), &mut self.name_matcher) else {
                continue;
            };
            let frec = self.frecency.score(&app.path);
            // An app whose name (or a word of it) starts with the query is
            // almost always what a launcher user wants: it outranks files
            // like `term.rs` for "term".
            let bonus = name_bonus(&app.name, q_lower);
            let launcher_bonus = if bonus > 0 { 120 } else { 0 };
            // Usage ranks among apps that really match ("c" → Chrome over
            // Calendar), but must not lift a scattered match ("lo" is not
            // Google Chrome, however much you use it).
            let usage = self.app_usage.get(&app.path).map_or(0, |&(n, last)| usage_bonus(n, last));
            let usage = if bonus > 0 { usage } else { usage / 6 };
            let learned = self.boosts.get(app.path.to_string_lossy().as_ref()).copied().unwrap_or(0);
            let score = s + bonus + launcher_bonus + 30 + frecency_bonus(frec) + usage + learned;
            hits.push((score.saturating_sub(extra_len(&app.name, q_lower)), app));
        }
        // Nothing matched: maybe a typo ("termnial", "calender").
        if hits.is_empty()
            && let Some(words) = crate::typo::query_words(q_lower)
        {
            for app in &self.apps {
                if let Some(s) = crate::typo::score(&words, &app.name) {
                    let usage = self.app_usage.get(&app.path).map_or(0, |&(n, last)| usage_bonus(n, last));
                    let learned = self.boosts.get(app.path.to_string_lossy().as_ref()).copied().unwrap_or(0);
                    hits.push((s + 120 + usage + learned, app));
                }
            }
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.len().cmp(&b.1.name.len())));
        hits.into_iter()
            .take(MAX_APPS)
            .map(|(score, app)| Item {
                kind: Kind::Application,
                title: app.name.clone(),
                subtitle: paths::abbreviate(app.path.parent().unwrap_or(Path::new("/"))),
                action: Action::Open(app.path.clone()),
                icon_path: Some(app.path.clone()),
                symbol: None,
                score,
                highlights: Vec::new(),
            })
            .collect()
    }

    /// Favorite sites, ranked like apps. You chose the name, so typing all
    /// of it means the site, however much you use an app that starts like it.
    fn match_sites(&mut self, pattern: &Pattern, q_lower: &str) -> Vec<Item> {
        let mut hits = Vec::new();
        for site in &self.sites {
            let mut best = None;
            for name in &site.names {
                let Some(s) = pattern.score(Utf32Str::new(name, &mut self.buf), &mut self.name_matcher) else { continue };
                let bonus = name_bonus(name, q_lower);
                if bonus == 0 && q_lower.chars().count() < 3 {
                    continue; // a stray letter or two
                }
                let exact = if name.to_lowercase() == q_lower { 200 } else { 0 };
                let launcher_bonus = if bonus > 0 { 120 } else { 0 };
                best = best.max(Some((s + bonus + launcher_bonus + 30 + exact).saturating_sub(extra_len(name, q_lower))));
            }
            if let Some(score) = best {
                let mut item = Item {
                    kind: Kind::Site,
                    title: site.title().to_string(),
                    subtitle: site.short_url().to_string(),
                    action: Action::OpenUrl(site.url.clone()),
                    icon_path: None,
                    symbol: Some("star.fill"),
                    score,
                    highlights: Vec::new(),
                };
                item.score += item.key().and_then(|k| self.boosts.get(&k).copied()).unwrap_or(0);
                hits.push(item);
            }
        }
        self.match_bookmarks(pattern, q_lower, &mut hits);
        hits.sort_by_key(|i| std::cmp::Reverse(i.score));
        hits.truncate(MAX_SITES);
        hits
    }

    /// Browser favorites have whatever title the page had, often a long one:
    /// every word you type must be in it (or in the address) as typed. Only
    /// the whole title or address ranks like an app; part of it comes after
    /// your own files of that name.
    fn match_bookmarks(&mut self, pattern: &Pattern, q_lower: &str, hits: &mut Vec<Item>) {
        let chars = q_lower.chars().count() as u32;
        if chars < 2 {
            return;
        }
        // Score them all, then build only the rows that can be shown.
        let mut best: Vec<(u32, &Bookmark)> = Vec::new();
        for b in &self.bookmarks {
            if !q_lower.split_whitespace().all(|w| b.hay.contains(w)) {
                continue;
            }
            let (mut score, mut bonus) = (16 * chars, 0);
            for name in [&b.title, &b.host] {
                if let Some(s) = pattern.score(Utf32Str::new(name, &mut self.buf), &mut self.name_matcher) {
                    score = score.max(s);
                }
                bonus = bonus.max(name_bonus(name, q_lower));
            }
            if bonus == 0 && chars < 3 {
                continue;
            }
            let launcher_bonus = match bonus {
                0 => 0,
                1..40 => 30, // a later word
                40..110 => 60,
                _ => 120, // all of it
            };
            let learned = if self.boosts.is_empty() { 0 } else { self.boosts.get(&format!("url:{}", b.url)).copied().unwrap_or(0) };
            best.push(((score + bonus + launcher_bonus).saturating_sub(extra_len(&b.title, q_lower)) + learned, b));
        }
        best.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        hits.extend(best.into_iter().take(MAX_SITES).map(|(score, b)| Item {
            kind: Kind::Site,
            title: b.title.clone(),
            subtitle: shortcuts::short_url(&b.url).to_string(),
            action: Action::OpenUrl(b.url.clone()),
            icon_path: None,
            symbol: Some("bookmark.fill"),
            score,
            highlights: Vec::new(),
        }));
    }

    /// Typing a shortcut's keyword (`gs`) or name (`scholar`) offers it: ↩
    /// fills in `gs ` to type the query after.
    fn match_shortcuts(&mut self, pattern: &Pattern, q_lower: &str) -> Vec<Item> {
        let mut hits = Vec::new();
        for s in &self.shortcuts {
            let title = format!("Search {}", s.name);
            let score = if s.keyword == q_lower {
                Some(140)
            } else {
                pattern.score(Utf32Str::new(&title, &mut self.buf), &mut self.name_matcher).filter(|_| q_lower.len() >= 3)
            };
            if let Some(score) = score {
                hits.push(Item {
                    kind: Kind::Web,
                    title,
                    subtitle: format!("type “{} ” then your search", s.keyword),
                    action: Action::Fill(format!("{} ", s.keyword)),
                    icon_path: None,
                    symbol: Some("globe"),
                    score: score + self.boosts.get(&format!("fill:{} ", s.keyword)).copied().unwrap_or(0),
                    highlights: Vec::new(),
                });
            }
        }
        hits.sort_by_key(|i| std::cmp::Reverse(i.score));
        hits.truncate(3);
        hits
    }

    /// Claude actions on selected text matching the query; with `selection`
    /// (and an empty query) all of them, for the text you just selected.
    pub fn match_text_actions(&mut self, pattern: &Pattern, q_lower: &str, selection: Option<&str>) -> Vec<Item> {
        let mut hits = Vec::new();
        let subtitle = match selection {
            Some(t) => {
                let one: String = t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
                format!("Claude · “{one}{}”", if t.chars().count() > 60 { "…" } else { "" })
            }
            None => "Claude · on the selected text".into(),
        };
        for a in &self.text_actions {
            let score = if q_lower.is_empty() {
                Some(1)
            } else {
                let t = pattern.score(Utf32Str::new(&a.title, &mut self.buf), &mut self.name_matcher).map(|s| {
                    let nb = name_bonus(&a.title, q_lower);
                    (s + nb).saturating_sub(extra_len(&a.title, q_lower))
                });
                let k = a.keywords.split(' ').any(|w| w.starts_with(q_lower) && q_lower.len() >= 3).then_some(16 * q_lower.len() as u32 + 60);
                t.max(k)
            };
            if let Some(score) = score {
                let key = format!("text:{}", a.title);
                hits.push(Item {
                    kind: Kind::TextAction,
                    title: a.title.clone(),
                    subtitle: subtitle.clone(),
                    action: Action::TextAction(a.title.clone()),
                    icon_path: None,
                    symbol: Some(if a.replaces { "wand.and.stars" } else { "text.magnifyingglass" }),
                    score: score + self.boosts.get(&key).copied().unwrap_or(0),
                    highlights: Vec::new(),
                });
            }
        }
        if !q_lower.is_empty() {
            hits.sort_by_key(|i| std::cmp::Reverse(i.score));
            hits.truncate(4);
        }
        hits
    }

    /// What to list when Glint opens with text selected in the app you came
    /// from: the Claude actions for it.
    pub fn selection_results(&mut self, selection: &str) -> Results {
        let pattern = Pattern::parse("", CaseMatching::Ignore, Normalization::Smart);
        let mut items = self.match_text_actions(&pattern, "", Some(selection));
        // Only the first row repeats the text.
        for item in items.iter_mut().skip(1) {
            item.subtitle = "Claude".into();
        }
        let mut sections = vec![Section { title: Kind::TextAction.section_title(), items }];
        // One word selected: its definition first (local and instant).
        let word = selection.trim();
        if crate::dictionary::looks_like_word(word)
            && let Some(item) = crate::dictionary::summary_item(word, &crate::dictionary::lookup(word, 1))
        {
            sections.insert(0, Section { title: Kind::Dictionary.section_title(), items: vec![item] });
        }
        Results { query: String::new(), sections }
    }

    fn match_commands(&mut self, pattern: &Pattern, q_lower: &str) -> Vec<Item> {
        let mut hits: Vec<Item> = Vec::new();
        let score_of = |title: &str, keywords: &str, buf: &mut Vec<char>, m: &mut Matcher| -> Option<u32> {
            // Like apps: a command or pane whose name starts with the query
            // ("lo" → Lock Screen) outranks files.
            let t = pattern.score(Utf32Str::new(title, buf), m).map(|s| {
                let nb = name_bonus(title, q_lower);
                (s + nb + if nb > 0 { 120 } else { 0 }).saturating_sub(extra_len(title, q_lower))
            });
            // Keywords only count as whole-word prefixes, to avoid fuzzy noise.
            let k = keywords
                .split(' ')
                .any(|w| w.starts_with(q_lower) && q_lower.len() >= 2)
                .then_some(16 * q_lower.len() as u32 + 120); // curated synonyms count as names
            t.max(k)
        };
        for c in COMMANDS {
            if c.id == CommandId::AllowBookmarks && !self.bookmarks_denied {
                continue;
            }
            if let Some(s) = score_of(c.title, c.keywords, &mut self.buf, &mut self.name_matcher) {
                // `lo` + ↩ must not log you out: destructive commands need
                // most of their name (or a keyword like `reboot`) typed.
                let s = if c.id.is_destructive() && q_lower.chars().count() < 4 { s.saturating_sub(150) } else { s };
                hits.push(Item {
                    kind: Kind::Command,
                    title: c.title.into(),
                    subtitle: c.subtitle.into(),
                    action: Action::Command(c.id),
                    icon_path: None,
                    symbol: Some(c.symbol),
                    score: s,
                    highlights: Vec::new(),
                });
            }
        }
        for p in SETTINGS {
            if let Some(s) = score_of(p.title, p.keywords, &mut self.buf, &mut self.name_matcher) {
                hits.push(Item {
                    kind: Kind::Setting,
                    title: p.title.into(),
                    subtitle: "System Settings".into(),
                    action: Action::OpenUrl(p.url()),
                    icon_path: None,
                    symbol: Some(p.symbol),
                    score: s,
                    highlights: Vec::new(),
                });
            }
        }
        if hits.is_empty()
            && let Some(words) = crate::typo::query_words(q_lower)
        {
            for c in COMMANDS.iter().filter(|c| c.id != CommandId::AllowBookmarks) {
                if let Some(s) = crate::typo::score(&words, c.title) {
                    hits.push(Item {
                        kind: Kind::Command,
                        title: c.title.into(),
                        subtitle: c.subtitle.into(),
                        action: Action::Command(c.id),
                        icon_path: None,
                        symbol: Some(c.symbol),
                        score: s + 120,
                        highlights: Vec::new(),
                    });
                }
            }
            for p in SETTINGS {
                if let Some(s) = crate::typo::score(&words, p.title) {
                    hits.push(Item {
                        kind: Kind::Setting,
                        title: p.title.into(),
                        subtitle: "System Settings".into(),
                        action: Action::OpenUrl(p.url()),
                        icon_path: None,
                        symbol: Some(p.symbol),
                        score: s + 120,
                        highlights: Vec::new(),
                    });
                }
            }
        }
        for h in &mut hits {
            h.score += h.key().and_then(|k| self.boosts.get(&k).copied()).unwrap_or(0);
        }
        hits.sort_by(|a, b| b.score.cmp(&a.score));
        hits.truncate(MAX_COMMANDS);
        hits
    }

    fn match_folders(&mut self, pattern: &Pattern) -> Vec<Item> {
        let mut hits: Vec<(u32, PathBuf)> = Vec::new();
        for (path, frec) in self.frecency.dirs() {
            let display = paths::tilde(path);
            let Some(s) = path_score(pattern, &display, &mut self.path_matcher, &mut self.buf, &mut self.indices) else {
                continue;
            };
            let learned = self.boosts.get(path.to_string_lossy().as_ref()).copied().unwrap_or(0);
            hits.push((s + frecency_bonus(frec) + 10 + learned, path.to_path_buf()));
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0));
        hits.into_iter().take(MAX_FOLDERS).map(|(score, p)| folder_item(p, score)).collect()
    }

    fn match_files(&mut self) -> Vec<Item> {
        let pattern = Pattern::parse(&self.query, CaseMatching::Smart, Normalization::Smart);
        let shown: Vec<PathBuf> = self
            .sync_sections
            .iter()
            .flat_map(|s| s.items.iter().filter_map(|i| i.path().cloned()))
            .collect();
        let mut hits: Vec<(u32, PathBuf, bool)> = Vec::new();
        for hit in self.files.top(FILE_RERANK_POOL) {
            let Some(s) = path_score(&pattern, &hit.rel, &mut self.path_matcher, &mut self.buf, &mut self.indices) else {
                continue;
            };
            let path = hit.path.clone();
            if shown.contains(&path) {
                continue;
            }
            // Shallower paths are usually what people mean.
            let depth_penalty = (hit.rel.matches('/').count() as u32).min(12);
            let learned = self.boosts.get(path.to_string_lossy().as_ref()).copied().unwrap_or(0);
            let score = (s + frecency_bonus(self.frecency.score(&path)) + learned).saturating_sub(depth_penalty);
            hits.push((score, path, hit.is_dir));
        }
        // Nothing matched: maybe a typo ("itinerery"). Scans file names only,
        // all of them, so not for what is plainly an address.
        if hits.is_empty()
            && self.address.as_ref().is_none_or(|a| a.file_type.is_some())
            && let Some(words) = crate::typo::query_words(&self.query)
        {
            for hit in self.files.typo_search(&words, FILE_RERANK_POOL) {
                if !shown.contains(&hit.path) {
                    let bonus = frecency_bonus(self.frecency.score(&hit.path));
                    hits.push((hit.score + bonus, hit.path, hit.is_dir));
                }
            }
        }
        // Something you picked for this query before should show up even if
        // it didn't make the raw candidate pool (e.g. a weak fuzzy match).
        for (key, &learned) in &self.boosts {
            let path = PathBuf::from(key);
            if !key.starts_with('/')
                || path.extension().is_some_and(|e| e == "app")
                || shown.contains(&path)
                || hits.iter().any(|h| h.1 == path)
            {
                continue;
            }
            let Ok(meta) = path.metadata() else { continue };
            let display = paths::tilde(&path);
            let s = path_score(&pattern, &display, &mut self.path_matcher, &mut self.buf, &mut self.indices).unwrap_or(0);
            hits.push((s + learned + frecency_bonus(self.frecency.score(&path)), path, meta.is_dir()));
        }
        if self.folders_only {
            hits.retain(|h| h.2);
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0));
        hits.into_iter()
            // Deleted since indexing (the watcher only ever adds); lazy, so
            // only what's shown is stat'ed.
            .filter(|(_, path, _)| path.symlink_metadata().is_ok())
            .take(MAX_FILES)
            .map(|(score, path, is_dir)| {
                if is_dir {
                    folder_item(path, score)
                } else {
                    Item {
                        kind: Kind::File,
                        title: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                        subtitle: paths::abbreviate(path.parent().unwrap_or(Path::new("/"))),
                        icon_path: Some(path.clone()),
                        action: Action::Open(path),
                        symbol: None,
                        score,
                        highlights: Vec::new(),
                    }
                }
            })
            .collect()
    }
}

fn web_item(s: &Shortcut, query: &str, score: u32) -> Item {
    let url = s.url_for(query);
    Item {
        kind: Kind::Web,
        title: format!("Search {} for “{query}”", s.name),
        subtitle: format!("{} {}", s.keyword, url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("")),
        action: Action::Search { place: s.name.clone(), query: query.to_string(), url },
        icon_path: None,
        symbol: Some(if s.keyword == "ga" { "sparkle.magnifyingglass" } else { "globe" }),
        score,
        highlights: Vec::new(),
    }
}

fn address_item(url: &str, score: u32) -> Item {
    let shown = url.split_once("://").map_or(url, |(_, rest)| rest).trim_end_matches('/');
    Item {
        kind: Kind::Address,
        title: format!("Open {shown}"),
        subtitle: if score == 0 { "in your browser — press ⌘L from anywhere".into() } else { "in your browser".into() },
        action: Action::OpenUrl(url.to_string()),
        icon_path: None,
        symbol: Some("safari"),
        score,
        highlights: Vec::new(),
    }
}

fn folder_item(path: PathBuf, score: u32) -> Item {
    Item {
        kind: Kind::Folder,
        title: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| paths::abbreviate(&path)),
        subtitle: paths::abbreviate(path.parent().unwrap_or(Path::new("/"))),
        icon_path: Some(path.clone()),
        action: Action::Open(path),
        symbol: None,
        score,
        highlights: Vec::new(),
    }
}

/// Score a path the way people expect a launcher to, not like `grep`:
///
/// * each fuzzy term must match *compactly*: `qrtrep` → `quarterly_report` is
///   fine, but `readme` scattered across a 90-character PDF title is not;
/// * matches that land entirely in the file name beat matches in parent
///   folders, and a file name that starts with the query wins outright.
fn path_score(pattern: &Pattern, display: &str, matcher: &mut Matcher, buf: &mut Vec<char>, indices: &mut Vec<u32>) -> Option<u32> {
    // Counted like the matches: an emoji of several characters is one.
    let base_start = display.rfind('/').map_or(0, |i| Utf32Str::new(&display[..=i], buf).len() as u32);
    let hay = Utf32Str::new(display, buf);
    let mut total = 0u32;
    let mut all_in_base = true;
    let mut base_prefix = false;
    let mut shape = 0i32;
    for atom in &pattern.atoms {
        if atom.negative {
            atom.score(hay, matcher)?;
            continue;
        }
        indices.clear();
        total += atom.indices(hay, matcher, indices)? as u32;
        let (Some(&first), Some(&last)) = (indices.iter().min(), indices.iter().max()) else { continue };
        let len = atom.needle_text().len() as u32;
        // Scattered letters are noise (`c…a…r…g…o` across five folders, or
        // `itinerery` strewn through a long file name). A match is kept if
        // it is compact, or if it is an acronym-like match inside the file
        // name: at most three runs, each starting a word ("qrep" →
        // Quarterly REPort.pdf).
        if atom.kind == AtomKind::Fuzzy
            && last - first + 1 > crate::files::max_span(len as usize) as u32
            && (first < base_start || !acronym_like(display, indices))
        {
            return None;
        }
        // Reaching into folder names, a match may come in at most three
        // pieces ("srcmain" → src/main.rs is two); `itinerery` assembled
        // from classIficaTIoN_datasEts/nuRsERY is seven.
        if atom.kind == AtomKind::Fuzzy && first < base_start {
            indices.sort_unstable();
            if 1 + indices.windows(2).filter(|w| w[1] != w[0] + 1).count() > 3 {
                return None;
            }
        }
        all_in_base &= first >= base_start;
        base_prefix |= first == base_start;
        // Intact beats pieced together: "Thesis-Template" over "The Times
        // of Israel" for `thesis`. Each extra run of matched letters costs.
        if atom.kind == AtomKind::Fuzzy && len > 1 {
            indices.sort_unstable();
            let runs = 1 + indices.windows(2).filter(|w| w[1] != w[0] + 1).count() as i32;
            shape += if runs == 1 { 60 } else { -14 * (runs - 1).min(5) };
        }
    }
    // The shorter the file name beyond the query, the better ("Research" beats
    // "Research Square.js"); an exact name match gets a clear win.
    let base: String = display[display.rfind('/').map_or(0, |i| i + 1)..].to_lowercase();
    let needle: String = pattern.atoms.iter().filter(|a| !a.negative).map(|a| a.needle_text().to_string()).collect::<Vec<_>>().join(" ").to_lowercase();
    let stem = base.rsplit_once('.').map_or(base.as_str(), |(s, _)| s);
    let exact = if base == needle || stem == needle { 50 } else { 0 };
    let extra_len = (base.chars().count() as u32).saturating_sub(needle.chars().count() as u32).min(30) / 2;
    let score = total as i32 + if all_in_base { 40 } else { 0 } + if base_prefix { 25 } else { 0 } + exact + shape;
    Some((score.max(0) as u32).saturating_sub(extra_len))
}

/// Prefix and word-start bonuses, so "saf" prefers Safari over "Sound Affects".
/// Matched positions form at most three runs, each beginning a word.
fn acronym_like(text: &str, indices: &mut [u32]) -> bool {
    indices.sort_unstable();
    let chars: Vec<char> = text.chars().collect();
    let word_start = |i: usize| {
        i == 0 || {
            let (p, c) = (chars[i - 1], chars[i]);
            !p.is_alphanumeric() || (p.is_lowercase() && c.is_uppercase()) || (p.is_alphabetic() != c.is_alphabetic())
        }
    };
    let mut runs = 0;
    for (k, &i) in indices.iter().enumerate() {
        if k == 0 || indices[k - 1] + 1 != i {
            runs += 1;
            if runs > 3 || !word_start(i as usize) {
                return false;
            }
        }
    }
    true
}

fn name_bonus(name: &str, q_lower: &str) -> u32 {
    let n = name.to_lowercase();
    if n == q_lower {
        return 110;
    }
    // Punctuation-blind too: "wifi" is "Wi-Fi", "imovie" is "iMovie".
    let squash = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let (ns, qs) = (squash(&n), squash(q_lower));
    if !qs.is_empty() && ns == qs {
        110
    } else if n.starts_with(q_lower) || (!qs.is_empty() && ns.starts_with(&qs)) {
        50
    } else if n.split([' ', '-', '_', '.']).any(|w| w.starts_with(q_lower)) {
        25
    } else if words_start_words(&n, q_lower) {
        // "sys set" → System Settings, "act mon" → Activity Monitor.
        40
    } else {
        0
    }
}

/// Every word of a multi-word query starts a different word of `name`, in
/// order ("vs code" → Visual Studio Code). Both lower-case.
fn words_start_words(name: &str, q: &str) -> bool {
    let q: Vec<&str> = q.split_whitespace().collect();
    if q.len() < 2 {
        return false;
    }
    let mut words = name.split([' ', '-', '_', '.']).filter(|w| !w.is_empty());
    q.iter().all(|qw| words.any(|w| w.starts_with(qw)))
}

/// Of two equally good matches, the name with less beyond the query wins
/// ("Bluetooth" over "Bluetooth File Exchange").
fn extra_len(name: &str, q_lower: &str) -> u32 {
    (name.chars().count().saturating_sub(q_lower.chars().count()) as u32).min(30) / 3
}

/// zoxide-style frecency (Glint's own opens plus your zoxide database) as a
/// score bonus: a folder you `cd` into daily clearly outranks a one-off.
fn frecency_bonus(frec: f64) -> u32 {
    if frec <= 0.0 { 0 } else { ((1.0 + frec).ln() * 22.0).min(120.0) as u32 }
}

/// macOS's record of how much you use an app (`kMDItemUseCount`), faded by
/// how long ago you last opened it.
fn usage_bonus(uses: u32, last_used: u64) -> u32 {
    if uses == 0 {
        return 0;
    }
    let age_days = crate::frecency::now().saturating_sub(last_used) / 86_400;
    let fade = match age_days {
        0 => 1.0,
        1..=6 => 0.8,
        7..=30 => 0.6,
        _ => 0.35,
    };
    ((1.0 + uses as f64).ln() * 10.0 * fade).min(90.0) as u32
}

/// Convenience used by the UI for the empty-query state.
pub fn command_title(id: CommandId) -> &'static str {
    COMMANDS.iter().find(|c| c.id == id).map_or("", |c| c.title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(q: &str, path: &str) -> Option<u32> {
        let pattern = Pattern::parse(q, CaseMatching::Smart, Normalization::Smart);
        let mut m = Matcher::new(MatchConfig::DEFAULT.match_paths());
        path_score(&pattern, path, &mut m, &mut Vec::new(), &mut Vec::new())
    }

    #[test]
    fn emoji_folders_rank_like_others() {
        assert_eq!(score("notes", "🏷\u{fe0f}❤\u{fe0f}/notes.md"), score("notes", "ab/notes.md"));
    }

    #[test]
    fn web_search_right_away() {
        let home = std::env::temp_dir().join(format!("glint-web-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let engine = crate::rankspec::fixture_engine(&Default::default(), &home).unwrap();
        let item = engine.web_search(0, " share buybacks ").unwrap();
        let search = |place: &str, query: &str, url: &str| Action::Search { place: place.into(), query: query.into(), url: url.into() };
        assert_eq!(item.action, search("Google AI", "share buybacks", "https://www.google.com/search?udm=50&q=share%20buybacks"));
        assert_eq!(item.key(), None, "nothing to learn for the ranking");
        assert!(engine.web_search(0, "  ").is_none());
        assert_eq!(engine.web_search(2, "lofi").unwrap().action, search("YouTube", "lofi", "https://www.youtube.com/results?search_query=lofi"));
        assert!(engine.web_search(3, "lofi").is_none());
        assert_eq!(engine.web_keys().collect::<Vec<_>>(), [("⌘G", "Google AI"), ("⇧⌘G", "Google"), ("⌘Y", "YouTube")]);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn goes_to_addresses() {
        let home = std::env::temp_dir().join(format!("glint-go-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let fixture = crate::rankspec::Fixture { sites: vec![("bfss".into(), "https://www.example.edu/bfss".into())], ..Default::default() };
        let engine = crate::rankspec::fixture_engine(&fixture, &home).unwrap();
        let url = |t: &str| engine.go_to(t).map(|i| match i.action {
            Action::OpenUrl(url) | Action::Search { url, .. } => url,
            _ => String::new(),
        });
        assert_eq!(url("yahoo.com").as_deref(), Some("https://yahoo.com"));
        assert_eq!(url(" yahoo ").as_deref(), Some("https://yahoo.com"));
        assert_eq!(url("BFSS").as_deref(), Some("https://www.example.edu/bfss"), "your own site, not bfss.com");
        assert_eq!(url("share buybacks").as_deref(), Some("https://www.google.com/search?q=share%20buybacks"));
        assert_eq!(url("  "), None);
        assert_eq!(engine.go_to("yahoo").unwrap().key(), None, "where you go is never written down");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn acronyms_yes_scatter_no() {
        assert!(score("qrep", "Documents/Quarterly Report Q3 2026.pdf").is_some());
        assert!(score("hpsweep", "GlintBench/Hyperparameter Sweep Results.csv").is_some());
        assert!(score("itinerery", "x/initial_conditions_and_moment_restrictions_in_dynamic_panel_data_models.json").is_none());
        assert!(score("cargo", "code/amber/rust/git/notes/old.txt").is_none());
        assert!(score("readme", "proj/README.md").is_some());
        assert!(score("itinerery", "Lecture 3/classification_datasets/nursery.csv").is_none());
        assert!(score("srcmain", "glint/src/main.rs").is_some());
        assert!(
            score("thesis", "Docs/Dissertation-and-Thesis-Template.zip") > score("thesis", "News/The Times of Israel.js"),
            "an intact match beats letters gathered across words"
        );
    }
}
