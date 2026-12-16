//! In-memory file index with fzf-quality fuzzy matching.
//!
//! * Indexing: `ignore`'s parallel walker (the engine behind `fd`/`rg`)
//!   streams paths straight into nucleo's lock-free injector, so search works
//!   while the walk is still running.
//! * Matching: `nucleo` (from the Helix editor) matches across all cores
//!   and never blocks the caller for longer than the tick timeout.
//!
//! Paths are stored once, as `~/…` where possible, inside the matcher column.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use ignore::{WalkBuilder, WalkState};
use nucleo::pattern::{CaseMatching, Normalization};
use nucleo::{Config as MatchConfig, Nucleo};

use crate::config::FilesConfig;
use crate::paths;

/// macOS "packages": directories the Finder presents as files. Indexed as
/// one entry, never descended into.
const PACKAGE_EXTS: &[&str] = &[
    "app", "bundle", "framework", "plugin", "kext", "appex", "photoslibrary", "musiclibrary",
    "tvlibrary", "imovielibrary", "fcpbundle", "logicx", "band", "xcodeproj", "xcworkspace",
    "xcarchive", "playground", "pkg", "rtfd", "key", "pages", "numbers", "sparsebundle",
    "photosLibrary", "lproj", "nib", "storyboardc", "mdimporter", "qlgenerator", "saver", "prefPane",
];

/// One matched path from the index.
pub struct FileHit {
    /// `~/…` or absolute.
    pub display: String,
    pub is_dir: bool,
}

pub struct FileIndex {
    nucleo: Nucleo<bool>,
    generation: Arc<AtomicU64>,
    indexing: Arc<AtomicBool>,
    last_query: String,
    pub last_index_ms: Arc<AtomicU64>,
    /// Paths pushed by the current walk (the nucleo snapshot lags until the next tick).
    indexed: Arc<AtomicU64>,
}

impl FileIndex {
    /// `notify` is called from a worker thread whenever new match results are
    /// ready; the UI should then call [`FileIndex::tick`] on its own thread.
    pub fn new(notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            nucleo: Nucleo::new(MatchConfig::DEFAULT.match_paths(), notify, None, 1),
            generation: Arc::new(AtomicU64::new(0)),
            indexing: Arc::new(AtomicBool::new(false)),
            last_query: String::new(),
            last_index_ms: Arc::new(AtomicU64::new(0)),
            indexed: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn is_indexing(&self) -> bool {
        self.indexing.load(Ordering::Relaxed)
    }

    pub fn len(&self) -> u64 {
        self.indexed.load(Ordering::Relaxed)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Throw away the index and walk the roots again in the background.
    pub fn rebuild(&mut self, cfg: &FilesConfig, roots: Vec<std::path::PathBuf>) {
        self.nucleo.restart(true);
        let injector = self.nucleo.injector();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let current = self.generation.clone();
        let indexing = self.indexing.clone();
        let elapsed_ms = self.last_index_ms.clone();
        let indexed = self.indexed.clone();
        indexed.store(0, Ordering::SeqCst);
        let exclude: Arc<Vec<String>> = Arc::new(cfg.exclude.clone());
        let (hidden, gitignore) = (cfg.hidden, cfg.respect_gitignore);
        indexing.store(true, Ordering::SeqCst);

        std::thread::Builder::new()
            .name("glint-indexer".into())
            .spawn(move || {
                let start = Instant::now();
                for root in roots.iter().filter(|r| r.exists()) {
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
                        let injector = injector.clone();
                        let current = current.clone();
                        let indexed = indexed.clone();
                        Box::new(move |entry| {
                            if current.load(Ordering::Relaxed) != generation {
                                return WalkState::Quit; // a newer rebuild superseded us
                            }
                            let Ok(entry) = entry else { return WalkState::Continue };
                            if entry.depth() == 0 {
                                return WalkState::Continue;
                            }
                            let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
                            let is_package = is_dir
                                && entry
                                    .path()
                                    .extension()
                                    .and_then(|e| e.to_str())
                                    .is_some_and(|e| PACKAGE_EXTS.iter().any(|p| p.eq_ignore_ascii_case(e)));
                            let display = paths::tilde(entry.path());
                            injector.push(is_dir && !is_package, |_, cols| cols[0] = display.as_str().into());
                            indexed.fetch_add(1, Ordering::Relaxed);
                            if is_package { WalkState::Skip } else { WalkState::Continue }
                        })
                    });
                }
                if current.load(Ordering::SeqCst) == generation {
                    elapsed_ms.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
                    indexing.store(false, Ordering::SeqCst);
                }
            })
            .expect("spawn indexer thread");
    }

    pub fn set_query(&mut self, query: &str) {
        let append = !self.last_query.is_empty() && query.starts_with(self.last_query.as_str());
        self.nucleo.pattern.reparse(0, query, CaseMatching::Smart, Normalization::Smart, append);
        self.last_query.clear();
        self.last_query.push_str(query);
    }

    /// Advance matching for up to `timeout_ms`. Returns `true` if the visible
    /// results changed.
    pub fn tick(&mut self, timeout_ms: u64) -> bool {
        self.nucleo.tick(timeout_ms).changed
    }

    /// Whether matching is still in progress (call [`tick`](Self::tick) again on notify).
    pub fn top(&self, n: u32) -> Vec<FileHit> {
        let snap = self.nucleo.snapshot();
        let n = n.min(snap.matched_item_count());
        snap.matched_items(..n)
            .map(|item| FileHit { display: item.matcher_columns[0].to_string(), is_dir: *item.data })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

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
        while idx.is_indexing() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        idx.set_query("qrtrep");
        while idx.nucleo.tick(50).running {}
        let hits = idx.top(10);
        assert_eq!(hits.len(), 1, "node_modules excluded, report found");
        assert!(hits[0].display.ends_with("quarterly_report.pdf"));

        idx.set_query("Info.plist");
        while idx.nucleo.tick(50).running {}
        assert!(idx.top(10).is_empty(), "package contents are not indexed");
        idx.set_query("Thing.app");
        while idx.nucleo.tick(50).running {}
        assert_eq!(idx.top(10).len(), 1, "the package itself is");
        std::fs::remove_dir_all(root).unwrap();
    }
}
