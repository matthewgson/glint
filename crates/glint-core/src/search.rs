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

use crate::apps::{self, App};
use crate::calc;
use crate::commands::{COMMANDS, CommandId, SETTINGS};
use crate::config::Config;
use crate::files::FileIndex;
use crate::frecency::Frecency;
use crate::item::{Action, Item, Kind};
use crate::paths;
use crate::watch::Watcher;

const MAX_APPS: usize = 6;
const MAX_COMMANDS: usize = 4;
const MAX_FOLDERS: usize = 4;
const MAX_FILES: usize = 8;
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
    apps: Vec<App>,
    frecency: Frecency,
    files: FileIndex,
    name_matcher: Matcher,
    path_matcher: Matcher,
    buf: Vec<char>,
    indices: Vec<u32>,
    pending_zoxide: Option<Receiver<String>>,
    /// Non-file sections of the current query, kept so async file updates
    /// only recompute the file section.
    query: String,
    sync_sections: Vec<Section>,
    /// Set by the FSEvents stream on the application folders.
    apps_dirty: Arc<AtomicBool>,
    _apps_watcher: Option<Watcher>,
}

impl Engine {
    /// `notify` fires (from any thread) when new indexed paths have
    /// arrived; the owner should then call [`Engine::refresh_files`].
    pub fn new(config: Config, notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        let mut engine = Self {
            apps: Vec::new(),
            frecency: Frecency::load(paths::data_dir().join("frecency.tsv")),
            files: FileIndex::new(notify),
            name_matcher: Matcher::new(MatchConfig::DEFAULT),
            path_matcher: Matcher::new(MatchConfig::DEFAULT.match_paths()),
            buf: Vec::new(),
            indices: Vec::new(),
            pending_zoxide: None,
            query: String::new(),
            sync_sections: Vec::new(),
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
        if self.config.files.import_zoxide {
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
        }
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
    pub fn record_open(&mut self, item: &Item) {
        if let Action::Open(p) = &item.action {
            self.frecency.bump(p, item.kind == Kind::Folder);
            let _ = self.frecency.save();
        }
    }

    pub fn save(&mut self) {
        let _ = self.frecency.save();
    }

    fn poll_zoxide(&mut self) {
        if let Some(rx) = &self.pending_zoxide {
            if let Ok(listing) = rx.try_recv() {
                self.frecency.import_zoxide(&listing);
                self.pending_zoxide = None;
            }
        }
    }

    pub fn search(&mut self, query: &str) -> Results {
        self.poll_zoxide();
        if self.apps_dirty.swap(false, Ordering::Relaxed) {
            self.apps = apps::scan();
        }
        let q = query.trim();
        self.query = q.to_string();
        self.sync_sections.clear();
        if q.is_empty() {
            self.files.set_query("");
            return Results::default();
        }

        let pattern = Pattern::parse(q, CaseMatching::Ignore, Normalization::Smart);
        let q_lower = q.to_lowercase();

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

        let apps = self.match_apps(&pattern, &q_lower);
        let commands = self.match_commands(&pattern, &q_lower);
        let folders = self.match_folders(&pattern);
        for (title, items) in [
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
        Results { query: self.query.clone(), sections }
    }

    fn match_apps(&mut self, pattern: &Pattern, q_lower: &str) -> Vec<Item> {
        let mut hits: Vec<(u32, &App)> = Vec::new();
        for app in &self.apps {
            let Some(s) = pattern.score(Utf32Str::new(&app.name, &mut self.buf), &mut self.name_matcher) else {
                continue;
            };
            let frec = self.frecency.score(&app.path);
            hits.push((s + name_bonus(&app.name, q_lower) + 30 + frecency_bonus(frec), app));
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

    fn match_commands(&mut self, pattern: &Pattern, q_lower: &str) -> Vec<Item> {
        let mut hits: Vec<Item> = Vec::new();
        let score_of = |title: &str, keywords: &str, buf: &mut Vec<char>, m: &mut Matcher| -> Option<u32> {
            let t = pattern.score(Utf32Str::new(title, buf), m).map(|s| s + name_bonus(title, q_lower));
            // Keywords only count as whole-word prefixes, to avoid fuzzy noise.
            let k = keywords
                .split(' ')
                .any(|w| w.starts_with(q_lower) && q_lower.len() >= 2)
                .then_some(16 * q_lower.len() as u32);
            t.max(k)
        };
        for c in COMMANDS {
            if let Some(s) = score_of(c.title, c.keywords, &mut self.buf, &mut self.name_matcher) {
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
            hits.push((s + frecency_bonus(frec) + 10, path.to_path_buf()));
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
            let score = (s + frecency_bonus(self.frecency.score(&path))).saturating_sub(depth_penalty);
            hits.push((score, path, hit.is_dir));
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
    let hay = Utf32Str::new(display, buf);
    let base_start = display.rfind('/').map_or(0, |i| display[..=i].chars().count() as u32);
    let mut total = 0u32;
    let mut all_in_base = true;
    let mut base_prefix = false;
    for atom in &pattern.atoms {
        if atom.negative {
            atom.score(hay, matcher)?;
            continue;
        }
        indices.clear();
        total += atom.indices(hay, matcher, indices)? as u32;
        let (Some(&first), Some(&last)) = (indices.iter().min(), indices.iter().max()) else { continue };
        let len = atom.needle_text().len() as u32;
        // Letters scattered across folders (`c…a…r…g…o` in five directory
        // names) are noise. A match is kept if it is compact, or if it lies
        // within the file name (acronyms: "qrep" → Quarterly REPort.pdf).
        if atom.kind == AtomKind::Fuzzy
            && last - first + 1 > crate::files::max_span(len as usize) as u32
            && first < base_start
        {
            return None;
        }
        all_in_base &= first >= base_start;
        base_prefix |= first == base_start;
    }
    // The shorter the file name beyond the query, the better ("Research" beats
    // "Research Square.js"); an exact name match gets a clear win.
    let base: String = display[display.rfind('/').map_or(0, |i| i + 1)..].to_lowercase();
    let needle: String = pattern.atoms.iter().filter(|a| !a.negative).map(|a| a.needle_text().to_string()).collect::<Vec<_>>().join(" ").to_lowercase();
    let stem = base.rsplit_once('.').map_or(base.as_str(), |(s, _)| s);
    let exact = if base == needle || stem == needle { 50 } else { 0 };
    let extra_len = (base.chars().count() as u32).saturating_sub(needle.chars().count() as u32).min(30) / 2;
    Some((total + if all_in_base { 40 } else { 0 } + if base_prefix { 25 } else { 0 } + exact).saturating_sub(extra_len))
}

/// Prefix and word-start bonuses, so "saf" prefers Safari over "Sound Affects".
fn name_bonus(name: &str, q_lower: &str) -> u32 {
    let n = name.to_lowercase();
    if n == q_lower {
        80
    } else if n.starts_with(q_lower) {
        50
    } else if n.split([' ', '-', '_', '.']).any(|w| w.starts_with(q_lower)) {
        25
    } else {
        0
    }
}

fn frecency_bonus(frec: f64) -> u32 {
    if frec <= 0.0 { 0 } else { ((1.0 + frec).ln() * 14.0).min(70.0) as u32 }
}

/// Convenience used by the UI for the empty-query state.
pub fn command_title(id: CommandId) -> &'static str {
    COMMANDS.iter().find(|c| c.id == id).map_or("", |c| c.title)
}
