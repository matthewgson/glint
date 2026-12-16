//! Learned choices: which item you picked for which query.
//!
//! Type `t`, pick Terminal, and next time Terminal is the top hit for `t`
//! (and for `te`, `ter`, …, which are on the way to a query you used). Each
//! (query, item) pair is scored like zoxide scores directories: a rank that
//! grows by one per pick, multiplied by how recent the last pick was, and
//! aged so old habits fade.
//!
//! Stored as TSV (`rank \t last_used \t query \t key`) next to the frecency
//! database. Keys come from [`crate::Item::key`].

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;

use crate::frecency::{now, recency_factor};

const MAX_TOTAL_RANK: f64 = 5_000.0;
/// The strongest boost a learned choice can add to an item's score; enough
/// to beat any unlearned match.
pub const MAX_BOOST: u32 = 300;

#[derive(Clone, Debug)]
struct Choice {
    query: String,
    key: String,
    rank: f64,
    last: u64,
}

#[derive(Default)]
pub struct Learned {
    choices: Vec<Choice>,
    file: Option<PathBuf>,
}

/// Lower-case, trimmed, single-spaced.
pub fn normalize(q: &str) -> String {
    q.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

impl Learned {
    pub fn load(file: PathBuf) -> Self {
        let mut choices = Vec::new();
        if let Ok(text) = std::fs::read_to_string(&file) {
            for line in text.lines() {
                let mut p = line.splitn(4, '\t');
                let (Some(rank), Some(last), Some(query), Some(key)) = (p.next(), p.next(), p.next(), p.next()) else {
                    continue;
                };
                let (Ok(rank), Ok(last)) = (rank.parse(), last.parse()) else { continue };
                choices.push(Choice { query: query.into(), key: key.into(), rank, last });
            }
        }
        Self { choices, file: Some(file) }
    }

    /// Remember that `key` was chosen after typing `query`.
    pub fn record(&mut self, query: &str, key: &str) {
        self.record_at(query, key, now());
    }

    /// [`record`](Self::record) with an explicit time (ranking tests).
    pub fn record_at(&mut self, query: &str, key: &str, ts: u64) {
        let query = normalize(query);
        if query.is_empty() || key.is_empty() {
            return;
        }
        match self.choices.iter_mut().find(|c| c.query == query && c.key == key) {
            Some(c) => {
                c.rank += 1.0;
                c.last = c.last.max(ts);
            }
            None => self.choices.push(Choice { query, key: key.into(), rank: 1.0, last: ts }),
        }
        self.age();
    }

    /// How much each learned key should be boosted for `query`.
    ///
    /// A choice made for the same query counts fully; one made for a longer
    /// query you are typing towards (`te` → `term`) counts in proportion to
    /// how much of it you have typed; one made for a shorter query you have
    /// extended (`term` → `termi`) still counts most of the way.
    pub fn boosts(&self, query: &str) -> HashMap<String, u32> {
        let q = normalize(query);
        let mut weight: HashMap<&str, f64> = HashMap::new();
        if q.is_empty() {
            return HashMap::new();
        }
        let ts = now();
        for c in &self.choices {
            let w = if c.query == q {
                1.0
            } else if c.query.starts_with(&q) {
                0.35 + 0.5 * q.len() as f64 / c.query.len() as f64
            } else if q.starts_with(&c.query) {
                0.7
            } else {
                continue;
            };
            *weight.entry(c.key.as_str()).or_default() += w * c.rank * recency_factor(ts.saturating_sub(c.last));
        }
        weight
            .into_iter()
            .map(|(k, s)| (k.to_string(), ((1.0 + s).ln() * 90.0).min(MAX_BOOST as f64) as u32))
            .collect()
    }

    /// zoxide-style aging: once ranks add up past the cap, scale everything
    /// down and forget what falls below one pick.
    fn age(&mut self) {
        let total: f64 = self.choices.iter().map(|c| c.rank).sum();
        if total > MAX_TOTAL_RANK {
            let k = 0.9 * MAX_TOTAL_RANK / total;
            self.choices.retain_mut(|c| {
                c.rank *= k;
                c.rank >= 1.0
            });
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let tmp = file.with_extension("tmp");
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        for c in &self.choices {
            // Tabs and newlines can't appear in a normalized query; keys are paths or ids.
            if !c.key.contains(['\t', '\n']) {
                writeln!(out, "{:.3}\t{}\t{}\t{}", c.rank, c.last, c.query, c.key)?;
            }
        }
        out.flush()?;
        drop(out);
        std::fs::rename(tmp, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_and_generalises_to_prefixes() {
        let mut l = Learned::default();
        l.record("Term", "/System/Applications/Utilities/Terminal.app");
        let b = l.boosts("term");
        let full = b["/System/Applications/Utilities/Terminal.app"];
        assert!(full > 100, "a fresh pick is a strong signal: {full}");
        let partial = l.boosts("t")["/System/Applications/Utilities/Terminal.app"];
        assert!(partial > 0 && partial < full, "typing towards it counts, less: {partial}");
        assert!(l.boosts("termi").contains_key("/System/Applications/Utilities/Terminal.app"));
        assert!(l.boosts("x").is_empty());

        l.record("term", "/System/Applications/Utilities/Terminal.app");
        assert!(l.boosts("term")["/System/Applications/Utilities/Terminal.app"] > full, "repeat picks add up");
    }

    #[test]
    fn persists() {
        let file = std::env::temp_dir().join(format!("glint-learn-{}.tsv", std::process::id()));
        let mut l = Learned::load(file.clone());
        l.record("saf", "/Applications/Safari.app");
        l.save().unwrap();
        let l2 = Learned::load(file.clone());
        assert!(l2.boosts("saf").contains_key("/Applications/Safari.app"));
        std::fs::remove_file(file).unwrap();
    }
}
