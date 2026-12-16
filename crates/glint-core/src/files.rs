//! In-memory file index with fzf-quality fuzzy matching.
//!
//! * Indexing: `ignore`'s parallel walker (the engine behind `fd`/`rg`)
//!   appends paths in batches to one contiguous byte arena, so search works
//!   while the walk is still running.
//! * Matching: a parallel scan (rayon) over the arena. A cheap byte-level
//!   prefilter discards paths where the query letters exist only spread far
//!   apart (`c…a…r…g…o` across five folders), which the ranker would reject
//!   anyway; only plausible candidates are scored by `nucleo-matcher`, the
//!   fzf-compatible scorer from the Helix editor. On ~100k paths a full
//!   query takes about a millisecond, so it simply runs synchronously.
//! * Freshness: an FSEvents stream appends created and renamed paths as they
//!   appear; deleted paths are filtered when shown.
//!
//! Paths are stored relative to their root. Matching never sees the root
//! prefix: a root like `/Volumes/…/Dropbox/Me` contains enough letters to
//! fuzzy-match most queries.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use ignore::{WalkBuilder, WalkState};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatchConfig, Matcher, Utf32Str};
use rayon::prelude::*;

use crate::config::FilesConfig;
use crate::watch::{self, Watcher};

/// macOS "packages": directories the Finder presents as files. Indexed as
/// one entry, never descended into.
const PACKAGE_EXTS: &[&str] = &[
    "app", "bundle", "framework", "plugin", "kext", "appex", "photoslibrary", "musiclibrary",
    "tvlibrary", "imovielibrary", "fcpbundle", "logicx", "band", "xcodeproj", "xcworkspace",
    "xcarchive", "playground", "pkg", "rtfd", "key", "pages", "numbers", "sparsebundle",
    "photosLibrary", "lproj", "nib", "storyboardc", "mdimporter", "qlgenerator", "saver", "prefPane",
];

/// How many raw matches are handed to the caller for re-ranking.
const POOL: usize = 200;
/// Paths per parallel work unit.
const CHUNK: usize = 2048;
/// Walker threads flush to the arena in batches of this many paths.
const BATCH: usize = 512;
/// While indexing, wake the UI at most this often (ms).
const NOTIFY_EVERY_MS: u64 = 30;

/// A typo-tolerant match ([`FileIndex::typo_search`]).
pub struct TypoHit {
    pub score: u32,
    pub path: PathBuf,
    pub is_dir: bool,
}

/// One matched path from the index.
#[derive(Clone, Debug)]
pub struct FileHit {
    /// Relative to its root: what was matched.
    pub rel: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

#[derive(Clone, Copy)]
struct Meta {
    off: u32,
    len: u32,
    root: u16,
    is_dir: bool,
    ascii: bool,
}

/// Every indexed path, back to back.
#[derive(Default)]
struct Store {
    bytes: Vec<u8>,
    items: Vec<Meta>,
}

impl Store {
    fn push(&mut self, root: u16, is_dir: bool, rel: &str) {
        let off = self.bytes.len() as u32;
        self.bytes.extend_from_slice(rel.as_bytes());
        self.items.push(Meta { off, len: rel.len() as u32, root, is_dir, ascii: rel.is_ascii() });
    }

    fn text(&self, m: &Meta) -> &str {
        // SAFETY: only whole `&str`s are ever appended.
        unsafe { std::str::from_utf8_unchecked(&self.bytes[m.off as usize..(m.off + m.len) as usize]) }
    }
}

/// Shared between the index, its walker threads and its watcher.
struct Shared {
    store: RwLock<Store>,
    /// Bumped on every append, so a stale result set can be detected.
    version: AtomicU64,
    notify: Arc<dyn Fn() + Send + Sync>,
    epoch: Instant,
    last_notify_ms: AtomicU64,
}

impl Shared {
    fn append(&self, batch: &mut Vec<(u16, bool, String)>) {
        if batch.is_empty() {
            return;
        }
        {
            let mut store = self.store.write().unwrap();
            for (root, is_dir, rel) in batch.drain(..) {
                store.push(root, is_dir, &rel);
            }
        }
        self.version.fetch_add(1, Ordering::Release);
        let now = self.epoch.elapsed().as_millis() as u64;
        let last = self.last_notify_ms.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= NOTIFY_EVERY_MS
            && self.last_notify_ms.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_ok()
        {
            (self.notify)();
        }
    }

    fn len(&self) -> u64 {
        self.store.read().unwrap().items.len() as u64
    }
}

/// A walker thread's pending paths; flushed when full and when the thread
/// finishes (drop).
struct Batch {
    shared: Arc<Shared>,
    paths: Vec<(u16, bool, String)>,
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.shared.append(&mut self.paths);
    }
}

pub struct FileIndex {
    shared: Arc<Shared>,
    roots: Vec<PathBuf>,
    generation: Arc<AtomicU64>,
    indexing: Arc<AtomicBool>,
    pub last_index_ms: Arc<AtomicU64>,
    watcher: Option<Watcher>,
    query: String,
    /// Store version the current hits were computed from.
    hits_version: u64,
    hits: Vec<FileHit>,
}

impl FileIndex {
    /// `notify` is called from a background thread when new paths arrived
    /// (throttled); the UI should then call [`FileIndex::refresh`].
    pub fn new(notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            shared: Self::new_shared(notify),
            roots: Vec::new(),
            generation: Arc::new(AtomicU64::new(0)),
            indexing: Arc::new(AtomicBool::new(false)),
            last_index_ms: Arc::new(AtomicU64::new(0)),
            watcher: None,
            query: String::new(),
            hits_version: 0,
            hits: Vec::new(),
        }
    }

    fn new_shared(notify: Arc<dyn Fn() + Send + Sync>) -> Arc<Shared> {
        Arc::new(Shared {
            store: RwLock::new(Store::default()),
            version: AtomicU64::new(0),
            notify,
            epoch: Instant::now(),
            last_notify_ms: AtomicU64::new(0),
        })
    }

    pub fn is_indexing(&self) -> bool {
        self.indexing.load(Ordering::Relaxed)
    }

    pub fn len(&self) -> u64 {
        self.shared.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Throw away the index and walk the roots again in the background.
    pub fn rebuild(&mut self, cfg: &FilesConfig, roots: Vec<PathBuf>) {
        let roots: Vec<PathBuf> = roots.into_iter().filter(|r| r.exists()).take(u16::MAX as usize).collect();
        self.roots = roots.clone();
        // A fresh arena; a superseded walk keeps writing into the old one.
        self.shared = Self::new_shared(self.shared.notify.clone());
        self.hits.clear();
        self.hits_version = u64::MAX;
        let shared = self.shared.clone();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let current = self.generation.clone();
        let indexing = self.indexing.clone();
        let elapsed_ms = self.last_index_ms.clone();
        let exclude: Arc<Vec<String>> = Arc::new(cfg.exclude.clone());
        let (hidden, gitignore) = (cfg.hidden, cfg.respect_gitignore);
        indexing.store(true, Ordering::SeqCst);

        self.watcher = None;
        if cfg.watch {
            self.watcher = watch_roots(&roots, &exclude, hidden, shared.clone());
        }

        std::thread::Builder::new()
            .name("glint-indexer".into())
            .spawn(move || {
                let start = Instant::now();
                for (root_ix, root) in roots.iter().enumerate() {
                    let root_ix = root_ix as u16;
                    let exclude = exclude.clone();
                    let walker = WalkBuilder::new(root)
                        .hidden(!hidden)
                        .git_ignore(gitignore)
                        .git_global(gitignore)
                        .git_exclude(gitignore)
                        .ignore(gitignore)
                        .parents(false)
                        .follow_links(false)
                        .filter_entry(move |e| {
                            e.depth() == 0 || !exclude.iter().any(|x| e.file_name() == x.as_str())
                        })
                        .build_parallel();
                    walker.run(|| {
                        let mut batch = Batch { shared: shared.clone(), paths: Vec::with_capacity(BATCH) };
                        let current = current.clone();
                        Box::new(move |entry| {
                            if current.load(Ordering::Relaxed) != generation {
                                batch.paths.clear();
                                return WalkState::Quit; // a newer rebuild superseded us
                            }
                            let Ok(entry) = entry else { return WalkState::Continue };
                            if entry.depth() == 0 {
                                return WalkState::Continue;
                            }
                            let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
                            let is_package = is_dir && is_package(entry.path());
                            let Ok(rel) = entry.path().strip_prefix(root) else { return WalkState::Continue };
                            batch.paths.push((root_ix, is_dir && !is_package, rel.to_string_lossy().into_owned()));
                            if batch.paths.len() >= BATCH {
                                batch.shared.append(&mut batch.paths);
                            }
                            if is_package { WalkState::Skip } else { WalkState::Continue }
                        })
                    });
                }
                if current.load(Ordering::SeqCst) == generation {
                    elapsed_ms.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
                    indexing.store(false, Ordering::SeqCst);
                    (shared.notify)();
                }
            })
            .expect("spawn indexer thread");
    }

    /// Match `query` against every path; results via [`FileIndex::top`].
    pub fn set_query(&mut self, query: &str) {
        if query == self.query && self.hits_version == self.shared.version.load(Ordering::Acquire) {
            return;
        }
        self.query.clear();
        self.query.push_str(query);
        self.run();
    }

    /// Re-run the current query if paths arrived since it last ran.
    /// Returns `true` if the hits may have changed.
    pub fn refresh(&mut self) -> bool {
        if self.query.is_empty() || self.hits_version == self.shared.version.load(Ordering::Acquire) {
            return false;
        }
        self.run();
        true
    }

    fn run(&mut self) {
        self.hits.clear();
        self.hits_version = self.shared.version.load(Ordering::Acquire);
        if self.query.trim().is_empty() {
            return;
        }
        let pattern = Pattern::parse(&self.query, CaseMatching::Smart, Normalization::Smart);
        let filters: Vec<Prefilter> = pattern.atoms.iter().filter_map(Prefilter::new).collect();
        let store = self.shared.store.read().unwrap();
        let store = &*store;

        let mut best: Vec<(u32, u32)> = store
            .items
            .par_chunks(CHUNK)
            .enumerate()
            .map_init(
                || (Matcher::new(MatchConfig::DEFAULT.match_paths()), Vec::new()),
                |(matcher, buf), (chunk_ix, chunk)| {
                    let mut local: Vec<(u32, u32)> = Vec::new();
                    for (i, meta) in chunk.iter().enumerate() {
                        let text = store.text(meta);
                        if meta.ascii && !filters.iter().all(|f| f.passes(text.as_bytes())) {
                            continue;
                        }
                        let hay = if meta.ascii { Utf32Str::Ascii(text.as_bytes()) } else { Utf32Str::new(text, buf) };
                        if let Some(score) = pattern.score(hay, matcher) {
                            local.push((score, (chunk_ix * CHUNK + i) as u32));
                        }
                    }
                    keep_best(&mut local, store);
                    local
                },
            )
            .reduce(Vec::new, |mut a, mut b| {
                a.append(&mut b);
                keep_best(&mut a, store);
                a
            });
        best.sort_unstable_by(|a, b| order(a, b, store));

        let mut seen = HashSet::with_capacity(best.len());
        self.hits.extend(best.into_iter().filter_map(|(_, ix)| {
            let meta = store.items[ix as usize];
            let rel = store.text(&meta).to_string();
            let path = self.roots.get(meta.root as usize)?.join(&rel);
            // The walk and the watcher can both report a path created while
            // indexing ran.
            seen.insert(path.clone()).then_some(FileHit { rel, path, is_dir: meta.is_dir })
        }));
    }

    /// Typo-tolerant match on file names (see [`crate::typo`]); a fallback
    /// for when [`set_query`](Self::set_query) finds nothing. Best first.
    pub fn typo_search(&self, words: &[Vec<u8>], n: usize) -> Vec<TypoHit> {
        let store = self.shared.store.read().unwrap();
        let store = &*store;
        let mut best: Vec<(u32, u32)> = store
            .items
            .par_chunks(CHUNK)
            .enumerate()
            .map(|(chunk_ix, chunk)| {
                let mut local = Vec::new();
                for (i, meta) in chunk.iter().enumerate() {
                    let text = store.text(meta);
                    let name = text.rsplit('/').next().unwrap_or(text);
                    if let Some(s) = crate::typo::score(words, name) {
                        local.push((s, (chunk_ix * CHUNK + i) as u32));
                    }
                }
                local
            })
            .reduce(Vec::new, |mut a, mut b| {
                a.append(&mut b);
                a
            });
        best.sort_unstable_by(|a, b| order(a, b, store));
        best.truncate(n);
        best.into_iter()
            .filter_map(|(score, ix)| {
                let meta = store.items[ix as usize];
                let path = self.roots.get(meta.root as usize)?.join(store.text(&meta));
                Some(TypoHit { score, path, is_dir: meta.is_dir })
            })
            .collect()
    }

    /// Compatibility shim: matching is synchronous, so there is never
    /// outstanding work to wait for.
    pub fn finish(&mut self) {}

    /// The best raw matches (up to 200), best first.
    pub fn top(&self, n: usize) -> &[FileHit] {
        &self.hits[..n.min(self.hits.len())]
    }
}

/// Higher score first; ties go to the shorter path.
fn order(a: &(u32, u32), b: &(u32, u32), store: &Store) -> std::cmp::Ordering {
    b.0.cmp(&a.0).then_with(|| store.items[a.1 as usize].len.cmp(&store.items[b.1 as usize].len))
}

fn keep_best(v: &mut Vec<(u32, u32)>, store: &Store) {
    if v.len() > POOL {
        v.select_nth_unstable_by(POOL, |a, b| order(a, b, store));
        v.truncate(POOL);
    }
}

/// A necessary condition for a fuzzy atom to survive ranking: its letters
/// occur, in order, within a window of `limit` bytes or within the file name
/// (case-insensitive). Mirrors the rule in `search::path_score`.
struct Prefilter {
    needle: Vec<u8>,
    limit: usize,
}

impl Prefilter {
    fn new(atom: &nucleo_matcher::pattern::Atom) -> Option<Prefilter> {
        if atom.negative || atom.kind != AtomKind::Fuzzy {
            return None;
        }
        let needle: String = atom.needle_text().chars().collect();
        if needle.is_empty() || !needle.is_ascii() {
            return None;
        }
        let needle = needle.to_ascii_lowercase().into_bytes();
        let limit = max_span(needle.len());
        Some(Prefilter { needle, limit })
    }

    fn passes(&self, hay: &[u8]) -> bool {
        self.compact(hay) || self.in_file_name(hay)
    }

    fn in_file_name(&self, hay: &[u8]) -> bool {
        let name = hay.rsplit(|&b| b == b'/').next().unwrap_or(hay);
        let mut want = self.needle.iter().peekable();
        for b in name {
            if want.peek() == Some(&&b.to_ascii_lowercase()) {
                want.next();
            }
        }
        want.peek().is_none()
    }

    fn compact(&self, hay: &[u8]) -> bool {
        let (first, rest) = (self.needle[0], &self.needle[1..]);
        let mut from = 0;
        while let Some(p) = hay[from..].iter().position(|b| b.to_ascii_lowercase() == first) {
            let start = from + p;
            // Greedy forward match from `start` gives the tightest end for it.
            let mut at = start + 1;
            let mut ok = true;
            for &c in rest {
                match hay[at..].iter().position(|b| b.to_ascii_lowercase() == c) {
                    Some(q) => at += q + 1,
                    None => return false, // no later start can succeed either
                }
                if at - start > self.limit {
                    ok = false;
                    break;
                }
            }
            if ok {
                return true;
            }
            from = start + 1;
        }
        false
    }
}

/// Widest match (in characters) a fuzzy atom of `n` characters may span and
/// still count as a match. Shared with the ranker.
pub fn max_span(n: usize) -> usize {
    (n * 3).max(n + 6)
}

fn is_package(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| PACKAGE_EXTS.iter().any(|p| p.eq_ignore_ascii_case(e)))
}

/// Start an FSEvents stream over `roots` that appends new paths (subject to
/// the same exclusions as the walk) to the index.
fn watch_roots(roots: &[PathBuf], exclude: &Arc<Vec<String>>, hidden: bool, shared: Arc<Shared>) -> Option<Watcher> {
    // FSEvents reports resolved paths; remember how each root was spelled.
    let (spelled, roots_ix): (Vec<(PathBuf, PathBuf)>, Vec<u16>) = roots
        .iter()
        .enumerate()
        .filter_map(|(i, r)| Some(((r.canonicalize().ok()?, r.clone()), i as u16)))
        .unzip();
    let real: Vec<PathBuf> = spelled.iter().map(|(r, _)| r.clone()).collect();
    // Skip the noisiest excluded trees at the source (FSEvents allows 8).
    let skip: Vec<PathBuf> = real
        .iter()
        .flat_map(|r| exclude.iter().map(move |x| r.join(x)))
        .filter(|p| p.is_dir())
        .take(8)
        .collect();
    let exclude = exclude.clone();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut batch = Vec::new();
    Watcher::new(real, skip, true, 0.05, move |events| {
        for ev in events {
            if ev.flags & (watch::flags::ITEM_CREATED | watch::flags::ITEM_RENAMED) == 0 {
                continue;
            }
            let Some(path) = watch::respell(&ev.path, &spelled) else { continue };
            let Some(root_ix) = spelled.iter().position(|(_, s)| path.starts_with(s)) else { continue };
            let root = spelled[root_ix].1.as_path();
            let Ok(rel) = path.strip_prefix(root) else { continue };
            // Same rules as the walk: excluded names, dot-files, package contents.
            let mut target = root.to_path_buf();
            let mut package = false;
            let mut skip = false;
            for c in rel.components() {
                let name = c.as_os_str().to_string_lossy();
                if exclude.iter().any(|x| *x == name) || (!hidden && name.starts_with('.')) {
                    skip = true;
                    break;
                }
                target.push(c);
                if is_package(&target) {
                    package = true;
                    break;
                }
            }
            if skip || target.symlink_metadata().is_err() || !seen.insert(target.clone()) {
                continue;
            }
            let is_dir = !package && target.is_dir();
            if let Ok(rel) = target.strip_prefix(root) {
                batch.push((roots_ix[root_ix], is_dir, rel.to_string_lossy().into_owned()));
            }
        }
        if !batch.is_empty() {
            shared.append(&mut batch);
            (shared.notify)();
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn wait(idx: &FileIndex) {
        while idx.is_indexing() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn prefilter_is_compact() {
        let p = Prefilter { needle: b"cargo".to_vec(), limit: max_span(5) };
        assert!(p.passes(b"src/Cargo.toml"));
        assert!(p.passes(b"c_a_r_g_o"));
        assert!(!p.passes(b"code/amber/rust/git/notes/old"));
        // Spread out, but inside one file name: an acronym.
        let q = Prefilter { needle: b"qrep".to_vec(), limit: max_span(4) };
        assert!(q.passes(b"Documents/Quarterly Business Review and Report.pdf"));
        assert!(!q.passes(b"q/x/rrrrrrrrrrrrrrrrrrrrr/e/p"));
        assert!(!q.passes(b"Quarterly Business Review and Report/x.pdf"));
        assert!(!p.passes(b"cargx"));
        // A later, tighter start must still be found.
        assert!(p.passes(b"c/x/x/x/x/x/x/x/x/x/x/x/x/x/cargo"));
    }

    #[test]
    fn indexes_and_matches() {
        let root = std::env::temp_dir().join(format!("glint-files-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join("Thing.app/Contents")).unwrap();
        std::fs::write(root.join("src/deep/quarterly_report.pdf"), "").unwrap();
        std::fs::write(root.join("node_modules/pkg/quarterly_report.js"), "").unwrap();
        std::fs::write(root.join("Thing.app/Contents/Info.plist"), "").unwrap();

        let notified = Arc::new(AtomicUsize::new(0));
        let n2 = notified.clone();
        let mut idx = FileIndex::new(Arc::new(move || {
            n2.fetch_add(1, Ordering::Relaxed);
        }));
        idx.rebuild(&FilesConfig::default(), vec![root.clone()]);
        wait(&idx);
        assert!(notified.load(Ordering::Relaxed) > 0);
        idx.set_query("qrtrep");
        let hits = idx.top(10);
        assert_eq!(hits.len(), 1, "node_modules excluded, report found");
        assert!(hits[0].path.ends_with("src/deep/quarterly_report.pdf"));
        assert_eq!(hits[0].rel, "src/deep/quarterly_report.pdf");

        idx.set_query("Info.plist");
        assert!(idx.top(10).is_empty(), "package contents are not indexed");
        idx.set_query("Thing.app");
        assert_eq!(idx.top(10).len(), 1, "the package itself is");

        // Live updates: a file created after indexing becomes searchable.
        std::thread::sleep(std::time::Duration::from_millis(100));
        std::fs::write(root.join("src/fresh_minutes.md"), "").unwrap();
        idx.set_query("freshmin");
        let start = Instant::now();
        while idx.top(10).is_empty() && start.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            idx.refresh();
        }
        assert_eq!(idx.top(10).len(), 1, "watcher picked up the new file");
        std::fs::remove_dir_all(root).unwrap();
    }
}
