//! Typo tolerance, used only as a fallback when ordinary (fuzzy) matching
//! finds nothing: `termnial` → Terminal, `itinerery` → Itinerary.docx.
//!
//! A query word of five or more letters matches a word of the name if they
//! are within one edit (two from eight letters), counting a swap of
//! neighbouring letters as one edit; a word still being typed matches the
//! start of a longer one the same way. Shorter query words must appear
//! as-is, so `kyoto itinerery` still needs `kyoto`.

/// Edits allowed for a query word of `n` letters.
fn allowed(n: usize) -> usize {
    match n {
        0..=4 => 0,
        5..=7 => 1,
        _ => 2,
    }
}

/// Optimal-string-alignment distance, giving up once it must exceed `max`.
fn distance(a: &[u8], b: &[u8], max: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > max {
        return None;
    }
    let (n, m) = (a.len(), b.len());
    let mut prev2 = vec![0usize; m + 1];
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut cur = vec![0usize; m + 1];
    for i in 1..=n {
        cur[0] = i;
        let mut row_min = cur[0];
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(prev2[j - 2] + 1);
            }
            cur[j] = v;
            row_min = row_min.min(v);
        }
        if row_min > max {
            return None;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    (prev[m] <= max).then_some(prev[m])
}

/// Lower-case ASCII words of a query, or `None` if typo matching doesn't
/// apply (non-ASCII, or no word long enough to tolerate a typo).
pub fn query_words(q: &str) -> Option<Vec<Vec<u8>>> {
    if !q.is_ascii() {
        return None;
    }
    let words: Vec<Vec<u8>> = q
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_lowercase().into_bytes())
        .collect();
    words.iter().any(|w| allowed(w.len()) > 0).then_some(words)
}

/// Score of `name` for typo-tolerant `words` (higher is better), or `None`.
pub fn score(words: &[Vec<u8>], name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let name_words: Vec<&[u8]> =
        lower.as_bytes().split(|b| !b.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let mut total = 0u32;
    for q in words {
        let max = allowed(q.len());
        let mut best: Option<usize> = None;
        for w in &name_words {
            let d = if w.starts_with(q) {
                Some(0)
            } else if max == 0 {
                None
            } else {
                // The whole word, or its start if the query is still being typed.
                let whole = distance(q, w, max);
                let start = (w.len() > q.len()).then(|| distance(q, &w[..q.len()], max)).flatten();
                match (whole, start) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                }
            };
            if let Some(d) = d {
                best = Some(best.map_or(d, |b| b.min(d)));
            }
        }
        let d = best?;
        total += 10 * q.len() as u32 - 8 * d as u32;
    }
    // Prefer names that are mostly the query.
    Some(total.saturating_sub((lower.len() as u32).min(40) / 4))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(q: &str, name: &str) -> bool {
        score(&query_words(q).unwrap(), name).is_some()
    }

    #[test]
    fn tolerates_common_typos() {
        assert!(m("termnial", "Terminal")); // swapped letters
        assert!(m("itinerery", "Kyoto Trip Itinerary 2026.docx")); // wrong letter
        assert!(m("calender", "Calendar"));
        assert!(m("photshop", "Adobe Photoshop")); // missing letter
        assert!(m("spotifyy", "Spotify")); // extra letter
        assert!(m("kyoto itinerery", "Kyoto Trip Itinerary 2026.docx"));
        assert!(m("termn", "Terminal")); // still typing
        assert!(!m("termnial", "Thermal Report.pdf"));
        assert!(!m("kyoto itinerery", "Itinerary Lisbon.docx")); // short words must be exact
        assert!(query_words("term").is_none(), "four letters: no typo budget, fuzzy matching handles it");
    }
}
