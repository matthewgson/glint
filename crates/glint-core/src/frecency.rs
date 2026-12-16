//! Frecency (frequency + recency), using zoxide's aging model so imported
//! zoxide scores and Glint's own history live on the same scale.
//!
//! Stored as a tiny TSV (`rank \t last_access \t path`) because it loads in
//! microseconds and stays human-readable.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_TOTAL_RANK: f64 = 10_000.0;

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub rank: f64,
    pub last_access: u64,
    pub is_dir: bool,
}

#[derive(Default)]
pub struct Frecency {
    entries: HashMap<PathBuf, Entry>,
    file: Option<PathBuf>,
    dirty: bool,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// zoxide's recency multiplier.
pub fn recency_factor(age_secs: u64) -> f64 {
    const HOUR: u64 = 3600;
    const DAY: u64 = 24 * HOUR;
    const WEEK: u64 = 7 * DAY;
    match age_secs {
        a if a < HOUR => 4.0,
        a if a < DAY => 2.0,
        a if a < WEEK => 0.5,
        _ => 0.25,
    }
}

impl Frecency {
    pub fn load(file: PathBuf) -> Self {
        let mut entries = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(&file) {
            for line in text.lines() {
                let mut parts = line.splitn(4, '\t');
                let (Some(rank), Some(last), Some(kind), Some(path)) =
                    (parts.next(), parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                let (Ok(rank), Ok(last_access)) = (rank.parse(), last.parse()) else { continue };
                entries.insert(PathBuf::from(path), Entry { rank, last_access, is_dir: kind == "d" });
            }
        }
        Self { entries, file: Some(file), dirty: false }
    }

    pub fn score(&self, path: &Path) -> f64 {
        self.entries.get(path).map_or(0.0, |e| e.rank * recency_factor(now().saturating_sub(e.last_access)))
    }

    /// Record that `path` was opened.
    pub fn bump(&mut self, path: &Path, is_dir: bool) {
        let e = self.entries.entry(path.to_path_buf()).or_insert(Entry { rank: 0.0, last_access: 0, is_dir });
        e.rank += 1.0;
        e.last_access = now();
        e.is_dir = is_dir;
        self.dirty = true;
        self.age();
    }

    /// Merge zoxide's directory database (`zoxide query --list --score`).
    /// Existing entries keep the higher rank.
    pub fn import_zoxide(&mut self, listing: &str) {
        let ts = now();
        for line in listing.lines() {
            let line = line.trim_start();
            let Some((score, path)) = line.split_once(' ') else { continue };
            let Ok(score) = score.parse::<f64>() else { continue };
            let path = PathBuf::from(path.trim());
            // zoxide prints score = rank * recency; store it as a rank that was
            // just accessed would overstate it, so normalise by the "this week" factor.
            let rank = score / 2.0;
            let e = self.entries.entry(path).or_insert(Entry { rank: 0.0, last_access: ts - 86_400, is_dir: true });
            if rank > e.rank {
                e.rank = rank;
            }
        }
        self.dirty = true;
    }

    /// Directories by frecency, best first.
    pub fn dirs(&self) -> impl Iterator<Item = (&Path, f64)> {
        let ts = now();
        self.entries
            .iter()
            .filter(|(_, e)| e.is_dir)
            .map(move |(p, e)| (p.as_path(), e.rank * recency_factor(ts.saturating_sub(e.last_access))))
    }

    fn age(&mut self) {
        let total: f64 = self.entries.values().map(|e| e.rank).sum();
        if total > MAX_TOTAL_RANK {
            let k = 0.9 * MAX_TOTAL_RANK / total;
            self.entries.retain(|_, e| {
                e.rank *= k;
                e.rank >= 1.0
            });
        }
    }

    /// Drop entries whose path no longer exists.
    pub fn prune_missing(&mut self) {
        let before = self.entries.len();
        self.entries.retain(|p, _| p.exists());
        self.dirty |= self.entries.len() != before;
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let Some(file) = &self.file else { return Ok(()) };
        let tmp = file.with_extension("tmp");
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        for (path, e) in &self.entries {
            if let Some(p) = path.to_str() {
                writeln!(out, "{:.3}\t{}\t{}\t{}", e.rank, e.last_access, if e.is_dir { "d" } else { "f" }, p)?;
            }
        }
        out.flush()?;
        drop(out);
        std::fs::rename(tmp, file)?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bump_and_persist() {
        let dir = std::env::temp_dir().join(format!("glint-frecency-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("f.tsv");
        let mut f = Frecency::load(file.clone());
        f.bump(Path::new("/a"), true);
        f.bump(Path::new("/a"), true);
        f.bump(Path::new("/b.txt"), false);
        assert!(f.score(Path::new("/a")) > f.score(Path::new("/b.txt")));
        f.save().unwrap();

        let g = Frecency::load(file);
        assert_eq!(g.score(Path::new("/a")), 8.0); // rank 2 × "within the hour" 4
        assert_eq!(g.dirs().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn zoxide_import() {
        let mut f = Frecency::default();
        f.import_zoxide("  40.0 /Users/x/proj\n   2.5 /tmp\nbogus\n");
        assert_eq!(f.dirs().count(), 2);
        assert!(f.score(Path::new("/Users/x/proj")) > f.score(Path::new("/tmp")));
    }
}
