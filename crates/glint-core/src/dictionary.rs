//! The Mac's own dictionaries, offline: definitions, the thesaurus and any
//! bilingual dictionaries enabled in Dictionary.app (English–Korean, …).
//!
//! `define liquidity` (also `def`, `dict`, `사전`) shows every active
//! dictionary's entry, formatted; a plain one-word query offers the word's
//! first sense inline. Lookups go through Dictionary Services: the public
//! `DCSCopyTextDefinition` plus the long-stable `DCSCopyRecordsForSearchString`
//! family (looked up at run time, so a missing symbol only turns the
//! per-dictionary view into the single-dictionary one).

use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::OnceLock;

/// One dictionary's entry for a word.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub dictionary: String,
    pub headword: String,
    /// Plain text, as Dictionary Services renders it.
    pub text: String,
}

impl Entry {
    pub fn is_thesaurus(&self) -> bool {
        self.dictionary.contains("Thesaurus")
    }
}

/// `define liquidity` → `liquidity`.
pub fn parse_query(q: &str) -> Option<&str> {
    let q = q.trim_start();
    let (kw, rest) = q.split_once(' ')?;
    let rest = rest.trim();
    (!rest.is_empty() && matches!(kw.to_lowercase().as_str(), "define" | "def" | "dict" | "dic" | "dictionary" | "사전")).then_some(rest)
}

/// A query that may be a word worth offering a definition for.
pub fn looks_like_word(q: &str) -> bool {
    let q = q.trim();
    let n = q.chars().count();
    let hangul = q.chars().all(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c));
    (hangul && n >= 2 || n >= 3) && n <= 40 && q.chars().all(|c| c.is_alphabetic() || c == '-' || c == '\'')
}

// ---------------------------------------------------------------------------
// Dictionary Services
// ---------------------------------------------------------------------------

type CFTypeRef = *const c_void;
type CFIndex = isize;
#[repr(C)]
struct CFRange {
    location: CFIndex,
    length: CFIndex,
}
const UTF8: u32 = 0x0800_0100;
const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn DCSCopyTextDefinition(dictionary: CFTypeRef, text: CFTypeRef, range: CFRange) -> CFTypeRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFStringCreateWithBytes(alloc: CFTypeRef, bytes: *const u8, len: CFIndex, encoding: u32, external: bool) -> CFTypeRef;
    fn CFStringGetLength(s: CFTypeRef) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(len: CFIndex, encoding: u32) -> CFIndex;
    fn CFStringGetCString(s: CFTypeRef, buf: *mut c_char, size: CFIndex, encoding: u32) -> bool;
    fn CFArrayGetCount(a: CFTypeRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(a: CFTypeRef, i: CFIndex) -> CFTypeRef;
}

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

struct Private {
    active: unsafe extern "C" fn() -> CFTypeRef,
    name: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef,
    records: unsafe extern "C" fn(CFTypeRef, CFTypeRef, CFIndex, CFIndex) -> CFTypeRef,
    data: unsafe extern "C" fn(CFTypeRef, CFIndex) -> CFTypeRef,
    headword: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef,
}

// SAFETY: plain function pointers.
unsafe impl Send for Private {}
unsafe impl Sync for Private {}

fn private() -> Option<&'static Private> {
    static P: OnceLock<Option<Private>> = OnceLock::new();
    P.get_or_init(|| unsafe {
        let f = |n: &str| {
            let c = CString::new(n).unwrap();
            let p = dlsym(RTLD_DEFAULT, c.as_ptr());
            (!p.is_null()).then_some(p)
        };
        type Get = unsafe extern "C" fn() -> CFTypeRef;
        type Get1 = unsafe extern "C" fn(CFTypeRef) -> CFTypeRef;
        type Records = unsafe extern "C" fn(CFTypeRef, CFTypeRef, CFIndex, CFIndex) -> CFTypeRef;
        type Data = unsafe extern "C" fn(CFTypeRef, CFIndex) -> CFTypeRef;
        Some(Private {
            active: std::mem::transmute::<*mut c_void, Get>(f("DCSGetActiveDictionaries")?),
            name: std::mem::transmute::<*mut c_void, Get1>(f("DCSDictionaryGetName")?),
            records: std::mem::transmute::<*mut c_void, Records>(f("DCSCopyRecordsForSearchString")?),
            data: std::mem::transmute::<*mut c_void, Data>(f("DCSRecordCopyData")?),
            headword: std::mem::transmute::<*mut c_void, Get1>(f("DCSRecordGetHeadword")?),
        })
    })
    .as_ref()
}

fn cf_string(s: &str) -> CFTypeRef {
    unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as CFIndex, UTF8, false) }
}

/// Copy a CFString into Rust (doesn't release it).
fn rust_string(s: CFTypeRef) -> String {
    if s.is_null() {
        return String::new();
    }
    unsafe {
        let size = CFStringGetMaximumSizeForEncoding(CFStringGetLength(s), UTF8) + 1;
        let mut buf = vec![0 as c_char; size as usize];
        if !CFStringGetCString(s, buf.as_mut_ptr(), size, UTF8) {
            return String::new();
        }
        CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
    }
}

/// Every active dictionary's entries for `word` (Dictionary.app's order),
/// at most `per_dictionary` from each.
pub fn lookup(word: &str, per_dictionary: usize) -> Vec<Entry> {
    let word = word.trim();
    if word.is_empty() {
        return Vec::new();
    }
    let Some(p) = private() else {
        return public_lookup(word).into_iter().collect();
    };
    let mut out = Vec::new();
    unsafe {
        let dicts = (p.active)();
        if dicts.is_null() {
            return public_lookup(word).into_iter().collect();
        }
        let term = cf_string(word);
        for i in 0..CFArrayGetCount(dicts) {
            let d = CFArrayGetValueAtIndex(dicts, i);
            let records = (p.records)(d, term, 0, 0);
            if records.is_null() {
                continue;
            }
            let name = rust_string((p.name)(d));
            for j in 0..CFArrayGetCount(records).min(per_dictionary as CFIndex) {
                let r = CFArrayGetValueAtIndex(records, j);
                let text_ref = (p.data)(r, 3); // 3: plain text
                let text = rust_string(text_ref);
                if !text_ref.is_null() {
                    CFRelease(text_ref);
                }
                if !text.trim().is_empty() {
                    out.push(Entry { dictionary: name.clone(), headword: rust_string((p.headword)(r)), text: text.trim().to_string() });
                }
            }
            CFRelease(records);
        }
        CFRelease(term);
    }
    out
}

/// Whether any active dictionary knows `word` (cheap: no text is fetched).
pub fn knows(word: &str) -> bool {
    let Some(p) = private() else { return public_lookup(word).is_some() };
    unsafe {
        let dicts = (p.active)();
        if dicts.is_null() {
            return false;
        }
        let term = cf_string(word);
        let mut found = false;
        for i in 0..CFArrayGetCount(dicts) {
            let records = (p.records)(CFArrayGetValueAtIndex(dicts, i), term, 0, 0);
            if !records.is_null() {
                found = CFArrayGetCount(records) > 0;
                CFRelease(records);
                if found {
                    break;
                }
            }
        }
        CFRelease(term);
        found
    }
}

fn public_lookup(word: &str) -> Option<Entry> {
    unsafe {
        let term = cf_string(word);
        let len = CFStringGetLength(term);
        let def = DCSCopyTextDefinition(std::ptr::null(), term, CFRange { location: 0, length: len });
        CFRelease(term);
        if def.is_null() {
            return None;
        }
        let text = rust_string(def);
        CFRelease(def);
        Some(Entry { dictionary: "Dictionary".into(), headword: word.into(), text })
    }
}

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sty {
    Headword,
    Pronunciation,
    PartOfSpeech,
    SenseNumber,
    Body,
    /// Example sentences and usage.
    Example,
    /// ORIGIN, DERIVATIVES, 파생어, …
    Section,
    /// [mass noun], (informal), 〔경제〕 …
    Label,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// 0: top level, 1: sense, 2: sub-sense / example.
    pub indent: u8,
    pub spans: Vec<(String, Sty)>,
}

const POS: &[&str] = &[
    "noun", "plural noun", "verb", "adjective", "adverb", "pronoun", "preposition", "conjunction", "exclamation",
    "determiner", "abbreviation", "prefix", "suffix", "symbol", "predeterminer", "contraction", "명사", "동사",
    "형용사", "부사", "대명사", "감탄사", "관형사", "조사", "의존명사", "접두사", "접미사", "수사",
];
/// Sections that belong to the sense before them (shown on its next line).
const INLINE_SECTIONS: &[&str] = &["ANTONYMS", "SYNONYMS"];
const SECTIONS: &[&str] = &[
    "ORIGIN", "PHRASES", "PHRASAL VERBS", "DERIVATIVES", "USAGE", "ANTONYMS", "SYNONYMS", "CHOOSE THE RIGHT WORD",
    "WORD LINKS", "WORD TOOLBOX", "NOTE", "파생어", "속담", "관용구", "참고",
];

#[derive(Clone, Copy, PartialEq)]
enum Mark {
    Sense(u32),
    Bullet,
    Example,
    Section(usize),
    Pos(usize),
}

/// Turn an entry's plain text into styled lines: headword and
/// pronunciation, then parts of speech, numbered senses, sub-senses,
/// examples and sections (ORIGIN …), each on its own line.
pub fn format(entry: &Entry) -> Vec<Line> {
    let text = entry.text.trim();
    let mut lines = Vec::new();
    let (head, pron, rest) = split_header(text, &entry.headword);
    let mut first = Line { indent: 0, spans: vec![(head, Sty::Headword)] };
    if let Some(p) = pron {
        first.spans.push((format!("  {p}"), Sty::Pronunciation));
    }
    lines.push(first);

    let marks = find_marks(rest);
    let mut cur = Line { indent: 1, spans: Vec::new() };
    let mut pos = 0;
    let push_text = |line: &mut Line, s: &str, thesaurus: bool| {
        let s = s.trim();
        if s.is_empty() {
            return;
        }
        add_body(line, s, thesaurus);
    };
    for (at, len, mark) in marks {
        push_text(&mut cur, &rest[pos..at], entry.is_thesaurus());
        if !cur.spans.is_empty() {
            lines.push(std::mem::take(&mut cur));
        }
        cur = match mark {
            Mark::Sense(n) => Line { indent: 1, spans: vec![(format!("{n} "), Sty::SenseNumber)] },
            Mark::Bullet => Line { indent: 2, spans: vec![("• ".into(), Sty::SenseNumber)] },
            Mark::Example => Line { indent: 2, spans: vec![("▸ ".into(), Sty::Example)] },
            Mark::Section(i) if INLINE_SECTIONS.contains(&SECTIONS[i]) => {
                Line { indent: 2, spans: vec![(format!("{} ", SECTIONS[i].to_lowercase()), Sty::Label)] }
            }
            Mark::Section(i) => {
                lines.push(Line { indent: 0, spans: vec![(SECTIONS[i].into(), Sty::Section)] });
                Line { indent: 1, spans: Vec::new() }
            }
            Mark::Pos(i) => {
                lines.push(Line { indent: 0, spans: vec![(POS[i].into(), Sty::PartOfSpeech)] });
                Line { indent: 1, spans: Vec::new() }
            }
        };
        pos = at + len;
    }
    push_text(&mut cur, &rest[pos..], entry.is_thesaurus());
    if !cur.spans.is_empty() {
        lines.push(cur);
    }
    // A number line with nothing after it (the text followed a section) reads oddly: drop.
    lines.retain(|l| !(l.spans.len() == 1 && l.spans[0].1 == Sty::SenseNumber));
    lines
}

/// A one-line result for `word` (`query` as typed): the first sense from
/// the first monolingual dictionary, plus a bilingual dictionary's gloss.
pub fn summary_item(query: &str, entries: &[Entry]) -> Option<crate::Item> {
    let main = entries.iter().find(|e| !e.is_thesaurus() && !is_bilingual(e))?;
    let lower = query.trim().to_lowercase();
    // "runs" finds "run"; "doc" must not find "Doc Holliday".
    let head = main.headword.to_lowercase();
    if head != lower && !(lower.starts_with(&head) && lower.len() <= head.len() + 3) {
        return None;
    }
    let first = gist(main);
    let gloss = entries.iter().filter(|e| is_bilingual(e)).map(gist).find(|g| !g.is_empty()).map(|g| {
        let g = g.split_once(" · ").map_or(g.as_str(), |(_, d)| d).to_string();
        g.chars().take(40).collect::<String>()
    });
    // "serendipity  뜻밖의 발견" over "noun · the occurrence and development of …".
    let title = match gloss {
        Some(g) => format!("{}  {g}", main.headword),
        None => main.headword.clone(),
    };
    Some(crate::Item {
        kind: crate::Kind::Dictionary,
        title,
        subtitle: first,
        action: crate::Action::Fill(format!("define {}", main.headword)),
        icon_path: None,
        symbol: Some("character.book.closed"),
        score: 0,
        highlights: Vec::new(),
    })
}

/// English–Korean and the like (their senses are translations).
pub fn is_bilingual(e: &Entry) -> bool {
    e.dictionary.contains('/') || e.dictionary.contains("영한") || e.dictionary.contains("English–") || e.dictionary.contains("Bilingual")
}

/// The first sense in a few words, for a one-line result.
pub fn gist(entry: &Entry) -> String {
    let lines = format(entry);
    let pos = lines.iter().find_map(|l| l.spans.iter().find(|s| s.1 == Sty::PartOfSpeech).map(|s| s.0.clone()));
    let def = lines.iter().skip(1).find_map(|l| {
        let body: String = l.spans.iter().filter(|s| s.1 == Sty::Body).map(|s| s.0.as_str()).collect();
        let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
        // The first sentence is enough.
        let body = match body.find(". ") {
            Some(i) if i > 10 => body[..i].to_string(),
            _ => body,
        };
        let body = body.trim_end_matches([':', ';', '.', ',']).trim().to_string();
        (body.chars().count() > 1).then_some(body)
    });
    match (pos, def) {
        (Some(p), Some(d)) => format!("{p} · {d}"),
        (None, Some(d)) => d,
        (Some(p), None) => p,
        (None, None) => String::new(),
    }
}

/// `liquidity liq·uid·i·ty | liˈkwidədē | noun …` → ("liq·uid·i·ty", "liˈkwidədē", "noun …").
fn split_header<'a>(text: &'a str, headword: &str) -> (String, Option<String>, &'a str) {
    if let Some(a) = text.find(" | ")
        && text[..a].chars().count() <= 48
        && let Some(b) = text[a + 3..].find(" |")
    {
        let head = text[..a].trim();
        // "liquidity liq·uid·i·ty": show the syllables. "Strong, William
        // Strong, William": once.
        let half = head.len() / 2;
        let doubled = head.len() % 2 == 1 && head.is_char_boundary(half) && head.is_char_boundary(half + 1) && head[..half] == head[half + 1..];
        let head = if doubled {
            &head[..half]
        } else {
            head.split(' ').find(|w| w.contains('·')).unwrap_or(head)
        };
        let pron = text[a + 3..a + 3 + b].trim();
        if pron.chars().count() <= 60 {
            let rest = &text[a + 3 + b + 2..];
            return (head.to_string(), Some(pron.to_string()), rest.trim_start());
        }
    }
    let head = if headword.is_empty() { text.split(' ').next().unwrap_or("") } else { headword };
    let rest = text.strip_prefix(head).unwrap_or(text);
    (head.to_string(), None, rest.trim_start())
}

fn find_marks(s: &str) -> Vec<(usize, usize, Mark)> {
    let mut out = Vec::new();
    let mut next_sense = 1;
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let prev_char = |i: usize| if i == 0 { None } else { Some(chars[i - 1].1) };
    let mut i = 0;
    while i < chars.len() {
        let (at, c) = chars[i];
        let prev = prev_char(i);
        // (Hangul counts as a boundary: "명사1.용어" numbers its first sense.)
        let boundary = prev.is_none_or(|p| !p.is_ascii_alphanumeric());
        // • sub-sense, ▸ example
        if c == '•' {
            out.push((at, c.len_utf8(), Mark::Bullet));
        } else if c == '▸' {
            out.push((at, c.len_utf8(), Mark::Example));
        } else if ('①'..='⑳').contains(&c) {
            let n = c as u32 - '①' as u32 + 1;
            out.push((at, c.len_utf8(), Mark::Sense(n)));
            next_sense = n + 1;
        } else if c.is_ascii_digit() && boundary {
            // 1–2 digits, then a space (English) or a period (Korean), and
            // the next expected number (or 1 again, for a new part of speech).
            let mut j = i;
            while j < chars.len() && chars[j].1.is_ascii_digit() {
                j += 1;
            }
            let digits: String = chars[i..j].iter().map(|x| x.1).collect();
            let n: u32 = digits.parse().unwrap_or(0);
            let after = chars.get(j).map(|x| x.1);
            let after2 = chars.get(j + 1).map(|x| x.1);
            // (Dictionaries skip numbers now and then: allow a gap of two.)
            let fits = digits.len() <= 2 && ((next_sense..next_sense + 3).contains(&n) || (n == 1 && next_sense > 1));
            let shape = match after {
                Some(' ') => after2.is_some_and(|c| !c.is_ascii_digit()),
                Some('.') => after2.is_some_and(|c| !c.is_ascii_digit()),
                _ => false,
            };
            if fits && shape {
                let len = chars.get(j + 1).map_or(s.len(), |x| x.0) - at;
                out.push((at, len, Mark::Sense(n)));
                next_sense = n + 1;
                i = j + 1;
                continue;
            }
            i = j;
            continue;
        } else if boundary {
            let tail = &s[at..];
            let after_ok = |w: &str| tail[w.len()..].chars().next().is_none_or(|c| c == ' ' || c == ':');
            let sentence_start = s[..at].trim_end().ends_with(['.', ')', '〕', ']']) || at == 0;
            if let Some(k) = SECTIONS.iter().position(|w| tail.starts_with(w) && after_ok(w))
                && (SECTIONS[k].chars().next().unwrap().is_ascii() || sentence_start)
            {
                out.push((at, SECTIONS[k].len(), Mark::Section(k)));
                if !INLINE_SECTIONS.contains(&SECTIONS[k]) {
                    next_sense = 1;
                }
                i += SECTIONS[k].chars().count();
                continue;
            }
            // A part of speech opens the entry or follows a full stop.
            if sentence_start
                && let Some(k) = POS.iter().position(|w| {
                    tail.starts_with(w)
                        && (tail[w.len()..].chars().next().is_none_or(|c| !c.is_alphabetic())
                            // Korean dictionaries glue it on: "명사집의 안채와…"
                            || (at == 0 && !w.is_ascii()))
                })
            {
                out.push((at, POS[k].len(), Mark::Pos(k)));
                next_sense = 1;
                i += POS[k].chars().count();
                continue;
            }
        }
        i += 1;
    }
    out
}

/// A definition with its example (`…: she was a strong swimmer`) and
/// labels (`[mass noun]`, `〔경제〕`) told apart. In the thesaurus the example
/// comes first, then the synonyms.
fn add_body(line: &mut Line, s: &str, thesaurus: bool) {
    if thesaurus {
        if let Some(dot) = s.find(". ")
            && line.spans.first().is_some_and(|f| f.1 == Sty::SenseNumber)
        {
            line.spans.push((s[..=dot].to_string() + " ", Sty::Example));
            add_labels(line, s[dot + 2..].trim());
            return;
        }
        add_labels(line, s);
        return;
    }
    match s.find(": ") {
        Some(c) => {
            add_labels(line, &s[..=c]);
            line.spans.push((format!(" {}", s[c + 2..].trim()), Sty::Example));
        }
        // Korean: "…마음의 상태. 애정. 첫∼ | 짝∼ | ∼이 싹트다": usage after the last
        // full stop before the first " | ".
        None => match s.find(" | ").and_then(|bar| s[..bar].rfind(". ").map(|dot| (dot, bar))) {
            Some((dot, _)) => {
                add_labels(line, &s[..=dot]);
                line.spans.push((format!(" {}", s[dot + 2..].trim()), Sty::Example));
            }
            None => add_labels(line, s),
        },
    }
}

fn add_labels(line: &mut Line, s: &str) {
    let mut rest = s;
    // [mass noun], 〔경제〕, 《드물게》, and inflections "(stronger | ˈstrôNGɡər |)".
    while let Some(open) = rest.find(['[', '〔', '《', '(']) {
        let close = match &rest[open..open + rest[open..].chars().next().unwrap().len_utf8()] {
            "[" => ']',
            "〔" => '〕',
            "(" => ')',
            _ => '》',
        };
        let Some(end) = rest[open..].find(close) else { break };
        let end = open + end + close.len_utf8();
        if close == ')' && !rest[open..end].contains(" |") {
            // An ordinary parenthesis: part of the text.
            line.spans.push((rest[..end].to_string(), Sty::Body));
            rest = &rest[end..];
            continue;
        }
        if open > 0 {
            line.spans.push((rest[..open].to_string(), Sty::Body));
        }
        line.spans.push((rest[open..end].to_string(), Sty::Label));
        rest = &rest[end..];
    }
    if !rest.is_empty() {
        line.spans.push((rest.to_string(), Sty::Body));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| format!("{}{}", "  ".repeat(l.indent as usize), l.spans.iter().map(|s| s.0.as_str()).collect::<String>()))
            .collect()
    }

    #[test]
    fn queries() {
        assert_eq!(parse_query("define liquidity"), Some("liquidity"));
        assert_eq!(parse_query("DEF  asset pricing "), Some("asset pricing"));
        assert_eq!(parse_query("사전 사랑"), Some("사랑"));
        assert_eq!(parse_query("define"), None);
        assert_eq!(parse_query("definitely"), None);
        assert!(looks_like_word("liquidity") && looks_like_word("사랑") && looks_like_word("well-being"));
        assert!(!looks_like_word("gs") && !looks_like_word("w-2") && !looks_like_word("two words"));
    }

    #[test]
    fn oxford_entry() {
        let e = Entry {
            dictionary: "New Oxford American Dictionary".into(),
            headword: "liquidity".into(),
            text: "liquidity liq·uid·i·ty | liˈkwidədē | noun Finance the availability of liquid assets to a market or company: [as modifier] : the banks closed, causing serious liquidity problems for smaller companies. • liquid assets; cash: a firm may be unable to pay unless it has spare liquidity. • a high volume of activity in a market. ORIGIN early 17th century: from French liquidité or medieval Latin liquiditas, from Latin liquidus (see liquid).".into(),
        };
        let lines = format(&e);
        let p = plain(&lines);
        assert_eq!(p[0], "liq·uid·i·ty  liˈkwidədē");
        assert_eq!(p[1], "noun");
        assert!(p[2].starts_with("  Finance the availability"), "{p:#?}");
        assert!(p[3].starts_with("    • liquid assets; cash:"), "{p:#?}");
        assert_eq!(p[5], "ORIGIN");
        assert!(p[6].contains("early 17th century"), "{p:#?}");
        assert_eq!(gist(&e), "noun · Finance the availability of liquid assets to a market or company");
        assert!(lines[3].spans.iter().any(|s| s.1 == Sty::Example && s.0.contains("spare liquidity")));
    }

    #[test]
    fn numbered_senses_and_years() {
        let e = Entry {
            dictionary: "New Oxford American Dictionary".into(),
            headword: "strong".into(),
            text: "strong | strôNG | adjective (stronger | ˈstrôNGɡər |) 1 having the power to move heavy weights: she cut through the water with her strong arms. • able to perform well: he was not a strong swimmer. 2 able to withstand great force: walls 2 feet thick. 3 secure, established in 1862 or so. noun 1 a thing.".into(),
        };
        let p = plain(&format(&e));
        assert!(p.iter().any(|l| l.starts_with("  1 having the power")), "{p:#?}");
        assert!(p.iter().any(|l| l.starts_with("  2 able to withstand")), "{p:#?}");
        assert!(p.iter().any(|l| l.contains("walls 2 feet thick")), "an out-of-order number stays text: {p:#?}");
        assert!(p.iter().any(|l| l.starts_with("  3 secure, established in 1862")), "{p:#?}");
        assert!(p.contains(&"noun".to_string()) && p.iter().any(|l| l == "  1 a thing."), "{p:#?}");
    }

    #[test]
    fn thesaurus_and_korean() {
        let t = Entry {
            dictionary: "Oxford American Writer’s Thesaurus".into(),
            headword: "run".into(),
            text: "run verb 1 she jumped out of her car and ran across the road. sprint, race, dart, rush; informal tear, pelt. ANTONYMS walk. 2 the trains run every half hour. go, travel.".into(),
        };
        let p = plain(&format(&t));
        assert_eq!(p[0], "run");
        assert_eq!(p[1], "verb");
        assert!(p[2].starts_with("  1 she jumped") && p[2].contains("sprint, race"), "{p:#?}");
        assert_eq!(p[3], "    antonyms walk.");
        assert!(p[4].starts_with("  2 the trains run every half hour."), "{p:#?}");

        let k = Entry {
            dictionary: "뉴에이스 영한사전 / 뉴에이스 한영사전".into(),
            headword: "liquidity".into(),
            text: "li·quid·i·ty | likwídəti | 명사[불]1.《드물게》 〔경제〕 유동성 [상태]. 2.〔상업〕 환금성, 현금 ▸ excess[surplus] liquidity과잉 유동성.".into(),
        };
        let lines = format(&k);
        let p = plain(&lines);
        assert_eq!(p[0], "li·quid·i·ty  likwídəti");
        assert!(p[1].starts_with("명사"), "{p:#?}");
        assert!(p.iter().any(|l| l.starts_with("  1 《드물게》 〔경제〕 유동성")), "{p:#?}");
        assert!(p.iter().any(|l| l.starts_with("    ▸ excess")), "{p:#?}");
        assert!(lines.iter().flat_map(|l| &l.spans).any(|s| s.1 == Sty::Label && s.0 == "〔경제〕"));

        let ko = Entry {
            dictionary: "뉴에이스 국어사전".into(),
            headword: "사랑".into(),
            text: "사랑 명사〔랑[思,愛]〕 ① 좋아하는 마음의 상태. 첫∼ | 짝∼ ② 아끼는 마음. 파생어 사랑-하다 동사".into(),
        };
        let p = plain(&format(&ko));
        assert_eq!(p[0], "사랑");
        assert!(p.iter().any(|l| l.starts_with("  1 좋아하는")), "{p:#?}");
        assert!(p.iter().any(|l| l.starts_with("  2 아끼는")), "{p:#?}");
        assert!(p.contains(&"파생어".to_string()), "{p:#?}");
        let glued_number = Entry { dictionary: "뉴에이스 영한사전 / 뉴에이스 한영사전".into(), headword: "term".into(), text: "term | təːrm | 명사1.용어, 학술 용어 2.기간".into() };
        assert_eq!(gist(&glued_number), "명사 · 용어, 학술 용어");
        let first = format(&ko).into_iter().find(|l| l.spans.first().is_some_and(|s| s.0 == "1 ")).unwrap();
        assert!(first.spans.iter().any(|s| s.1 == Sty::Example && s.0.contains("첫∼ | 짝∼")), "{first:#?}");
        assert_eq!(gist(&ko), "명사 · 좋아하는 마음의 상태");

        let glued = Entry { dictionary: "뉴에이스 국어사전".into(), headword: "사랑 (舍廊)".into(), text: "사랑 (舍廊) 명사집의 안채와 떨어져 있는 곳. 객당.".into() };
        assert_eq!(gist(&glued), "명사 · 집의 안채와 떨어져 있는 곳");
        let dup = Entry { dictionary: "x".into(), headword: "Strong, William".into(), text: "Strong, William Strong, William | strôNG | (1808–95), US justice.".into() };
        assert_eq!(plain(&format(&dup))[0], "Strong, William  strôNG");
        let syl = Entry { dictionary: "x".into(), headword: "serendipity".into(), text: "serendipity ser·en·dip·i·ty | ˌserənˈdipədē | noun the occurrence of events by chance.".into() };
        assert_eq!(plain(&format(&syl))[0], "ser·en·dip·i·ty  ˌserənˈdipədē");
    }

    #[test]
    fn looks_up_the_system_dictionary() {
        // Every Mac has at least one English dictionary.
        let e = lookup("water", 1);
        if e.is_empty() {
            eprintln!("no dictionaries installed; skipping");
            return;
        }
        assert!(knows("water"));
        assert!(!knows("xqzvwk"));
        assert!(!gist(&e[0]).is_empty());
    }
}
