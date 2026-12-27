//! What you asked and searched for, to use again: a question you put to
//! Claude, sent to Google AI with one key.
//!
//! Only text you sent somewhere is kept: questions to Claude and web
//! searches. Not what you type on the way to an app or a file, nor the
//! addresses you open, nor text actions (they hold what you had selected).
//! It stays on this Mac, in `history.jsonl`, for as long as `[history] keep`
//! says: a day, unless you choose otherwise.

use std::io::Write;
use std::path::PathBuf;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatchConfig, Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

use crate::clipboard::ago;
use crate::frecency::now;

const DAY: u64 = 86_400;
/// However long they are kept, no more than this many.
const MAX_ENTRIES: usize = 5_000;
/// Longer text (bytes) is a pasted document, not a question to ask again.
const MAX_TEXT: usize = 8_000;

/// How long the history is kept, in days.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keep(pub u64);

/// (name in the config, days, in a sentence)
const PRESETS: [(&str, u64, &str); 6] = [
    ("off", 0, "off"),
    ("day", 1, "a day"),
    ("week", 7, "a week"),
    ("month", 30, "a month"),
    ("year", 365, "a year"),
    ("forever", u64::MAX, "forever"),
];

impl Keep {
    pub const OFF: Self = Self(0);
    pub const DAY: Self = Self(1);
    pub const FOREVER: Self = Self(u64::MAX);

    pub fn parse(name: &str) -> Option<Self> {
        PRESETS.iter().find(|p| p.0.eq_ignore_ascii_case(name.trim())).map(|p| Self(p.1))
    }

    /// As written in the config: `"week"`, or `14` for a number of days.
    pub fn value(self) -> String {
        PRESETS.iter().find(|p| p.1 == self.0).map_or_else(|| self.0.to_string(), |p| format!("\"{}\"", p.0))
    }

    /// "Keep for a day", "Keep forever", "History is off".
    pub fn title(self) -> String {
        match self {
            Self::OFF => "History is off".into(),
            Self::FOREVER => "Keep forever".into(),
            Self(n) => match PRESETS.iter().find(|p| p.1 == n) {
                Some(p) => format!("Keep for {}", p.2),
                None => format!("Keep for {n} days"),
            },
        }
    }

    /// The next longer choice; after "forever", a day again. Never "off":
    /// that is for the config, not a key pressed once too often.
    pub fn next(self) -> Self {
        PRESETS.iter().map(|p| Self(p.1)).find(|k| k.0 > self.0).unwrap_or(Self::DAY)
    }

    /// The oldest time that is still kept.
    fn cutoff(self, now: u64) -> u64 {
        if self == Self::OFF { u64::MAX } else { now.saturating_sub(self.0.saturating_mul(DAY)) }
    }
}

impl Default for Keep {
    fn default() -> Self {
        Self::DAY
    }
}

impl<'de> Deserialize<'de> for Keep {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Days(u64),
            Name(String),
        }
        let help = "use \"day\", \"week\", \"month\", \"year\", \"forever\", \"off\" or a number of days";
        match Raw::deserialize(d) {
            Ok(Raw::Days(n)) => Ok(Self(n)),
            Ok(Raw::Name(s)) => Self::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("keep = {s:?}: {help}"))),
            Err(_) => Err(serde::de::Error::custom(format!("keep: {help}"))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub text: String,
    /// Where it went, oldest first: "Claude", "Google AI".
    #[serde(default)]
    pub places: Vec<String>,
    pub last: u64,
}

impl Entry {
    /// "Claude, Google AI · 5 min ago"
    pub fn subtitle(&self, now: u64) -> String {
        format!("{} · {}", self.places.join(", "), ago(now.saturating_sub(self.last)))
    }
}

#[derive(Default)]
pub struct History {
    entries: Vec<Entry>, // newest first
    file: Option<PathBuf>,
    pub keep: Keep,
}

impl History {
    pub fn load(file: PathBuf, keep: Keep) -> Self {
        let mut entries: Vec<Entry> =
            std::fs::read_to_string(&file).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        entries.sort_by_key(|e| std::cmp::Reverse(e.last));
        let mut h = Self { entries, file: Some(file), keep };
        let _ = h.prune();
        h
    }

    /// Remember that `text` was sent to `place`. The same text again moves to
    /// the top, with the new place added.
    pub fn add(&mut self, text: &str, place: &str) -> std::io::Result<()> {
        if self.add_at(text, place, now()) { self.save() } else { Ok(()) }
    }

    /// Whether there was anything to remember.
    fn add_at(&mut self, text: &str, place: &str, ts: u64) -> bool {
        let text = text.trim();
        if self.keep == Keep::OFF || text.is_empty() || text.len() > MAX_TEXT {
            return false;
        }
        let mut places = match self.entries.iter().position(|e| e.text == text) {
            Some(i) => self.entries.remove(i).places,
            None => Vec::new(),
        };
        places.retain(|p| p != place);
        places.push(place.to_string());
        self.entries.insert(0, Entry { text: text.to_string(), places, last: ts });
        self.drop_old(ts);
        true
    }

    pub fn remove(&mut self, text: &str) -> std::io::Result<()> {
        self.entries.retain(|e| e.text != text);
        self.save()
    }

    /// Delete what is older than `keep`, on disk too. Costs nothing when
    /// there is nothing to delete.
    pub fn prune(&mut self) -> std::io::Result<()> {
        if self.drop_old(now()) { self.save() } else { Ok(()) }
    }

    fn drop_old(&mut self, now: u64) -> bool {
        let (before, cutoff) = (self.entries.len(), self.keep.cutoff(now));
        self.entries.truncate(MAX_ENTRIES);
        while self.entries.last().is_some_and(|e| e.last < cutoff) {
            self.entries.pop();
        }
        self.entries.len() != before
    }

    /// Entries matching `query` (fuzzy, like the main search), best first,
    /// with the matched characters; an empty query lists them newest first.
    pub fn search(&self, query: &str, limit: usize) -> Vec<(&Entry, Vec<u32>)> {
        // Shortening `keep` hides entries at once; `prune` deletes them.
        let cutoff = self.keep.cutoff(now());
        let kept = self.entries.iter().take_while(|e| e.last >= cutoff);
        let q = query.trim();
        if q.is_empty() {
            return kept.take(limit).map(|e| (e, Vec::new())).collect();
        }
        let pattern = Pattern::parse(q, CaseMatching::Smart, Normalization::Smart);
        let mut m = Matcher::new(MatchConfig::DEFAULT);
        let mut buf = Vec::new();
        let mut hits: Vec<(u32, &Entry)> =
            kept.filter_map(|e| Some((pattern.score(Utf32Str::new(&e.text, &mut buf), &mut m)?, e))).collect();
        // Stable: the newest first among equals.
        hits.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        hits.truncate(limit);
        hits.into_iter()
            .map(|(_, e)| {
                let mut at = Vec::new();
                pattern.indices(Utf32Str::new(&e.text, &mut buf), &mut m, &mut at);
                at.sort_unstable();
                at.dedup();
                (e, at)
            })
            .collect()
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let tmp = file.with_extension("tmp");
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        for e in &self.entries {
            serde_json::to_writer(&mut out, e)?;
            out.write_all(b"\n")?;
        }
        out.flush()?;
        drop(out);
        std::fs::rename(tmp, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(h: &History, q: &str) -> Vec<String> {
        h.search(q, 100).into_iter().map(|(e, _)| e.text.clone()).collect()
    }

    #[test]
    fn remembers_where_a_question_went() {
        let mut h = History::default();
        let t = now();
        h.add_at("why do firms pay dividends?", "Claude", t - 300);
        h.add_at("lofi beats", "YouTube", t - 200);
        h.add_at("  why do firms pay dividends? ", "Google AI", t - 60);
        h.add_at("why do firms pay dividends?", "Claude", t - 60);
        h.add_at("  ", "Claude", t);
        h.add_at(&"x".repeat(MAX_TEXT + 1), "Claude", t);
        assert_eq!(texts(&h, ""), ["why do firms pay dividends?", "lofi beats"], "once each, newest first");
        assert_eq!(h.search("", 1)[0].0.subtitle(t), "Google AI, Claude · 1 min ago");
        let hits = h.search("divid", 10);
        assert_eq!((hits.len(), hits[0].1.as_slice()), (1, &[17, 18, 19, 20, 21][..]), "fuzzy, with what matched");
        h.remove("lofi beats").unwrap();
        assert_eq!(texts(&h, ""), ["why do firms pay dividends?"]);
    }

    #[test]
    fn keeps_a_day_or_as_long_as_you_say() {
        let t = now();
        let filled = |keep| {
            let mut h = History { keep: Keep::FOREVER, ..Default::default() };
            for (text, days) in [("400 days", 400), ("20 days", 20), ("3 days", 3), ("now", 0)] {
                h.add_at(text, "Claude", t - days * DAY);
            }
            h.keep = keep;
            h
        };
        let left = |keep| texts(&filled(keep), "").len();
        assert_eq!(Keep::default(), Keep::DAY);
        assert_eq!([Keep::DAY, Keep(7), Keep(30), Keep(365), Keep::FOREVER, Keep(19), Keep::OFF].map(left), [1, 2, 3, 3, 4, 2, 0]);

        // A shorter time hides at once, but deletes only on `prune`: going
        // through the choices to a longer one loses nothing.
        let mut h = filled(Keep::DAY);
        h.keep = Keep(7);
        assert_eq!(texts(&h, ""), ["now", "3 days"]);
        h.keep = Keep::DAY;
        h.prune().unwrap();
        h.keep = Keep::FOREVER;
        assert_eq!(texts(&h, ""), ["now"]);

        h.keep = Keep::OFF;
        assert!(!h.add_at("not this", "Claude", t));
        h.keep = Keep::DAY;
        assert_eq!(texts(&h, ""), ["now"], "off records nothing");
    }

    #[test]
    fn keep_choices() {
        let mut k = Keep::OFF;
        let seen: Vec<String> = (0..6)
            .map(|_| {
                k = k.next();
                k.value()
            })
            .collect();
        assert_eq!(seen, ["\"day\"", "\"week\"", "\"month\"", "\"year\"", "\"forever\"", "\"day\""]);
        assert_eq!((Keep(14).value(), Keep(14).title(), Keep(14).next()), ("14".into(), "Keep for 14 days".into(), Keep(30)));
        assert_eq!([Keep(7), Keep::FOREVER, Keep::OFF].map(Keep::title), ["Keep for a week", "Keep forever", "History is off"]);
    }

    #[test]
    fn saved_and_pruned_on_disk() {
        let file = std::env::temp_dir().join(format!("glint-history-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut h = History::load(file.clone(), Keep(7));
        h.add_at("three days ago", "Claude", now() - 3 * DAY);
        h.add("한국어 질문", "Google AI").unwrap();
        assert_eq!(texts(&History::load(file.clone(), Keep(7)), ""), ["한국어 질문", "three days ago"]);
        History::load(file.clone(), Keep::DAY);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("한국어") && !text.contains("three days"), "gone from the file too");
        std::fs::remove_file(file).unwrap();
    }
}
