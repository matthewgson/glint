//! Ranking scenarios in a small text format, shared by the ranking test
//! (`cargo test`, on a synthetic home folder) and `examples/rankcheck.rs`
//! (on your own Mac). See `tests/ranking/README.md` for the format.

use std::path::{Path, PathBuf};

use crate::item::{Item, Kind};
use crate::search::Engine;

/// One acceptable result: `kind:Title`, optionally `@substring` of its path.
#[derive(Clone, Debug)]
pub struct Target {
    kind: Kind,
    title: Option<String>, // lower-case; None = any title
    path_has: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Expect {
    /// One of these is the first result.
    First(Vec<Target>),
    /// One of these is within the first `n` results.
    Top(usize, Vec<Target>),
    /// The first listed is shown above the second (or the second is absent).
    Before(Vec<Target>, Vec<Target>),
    /// Nothing of this kind is shown.
    NoneOf(Kind),
    /// None of these is the first result.
    NotFirst(Vec<Target>),
    /// One of these is the first result of its kind (results are grouped
    /// by kind, so this is "first in its section").
    Best(Vec<Target>),
}

#[derive(Clone, Debug)]
pub enum Step {
    Case { line: usize, raw: String, query: String, expect: Expect, xfail: bool },
    Pick { line: usize, query: String, target: Vec<Target>, times: u32, age_days: u64 },
    Visit { line: usize, path: String, times: u32 },
    Forget,
}

#[derive(Clone, Debug, Default)]
pub struct Fixture {
    pub files: Vec<String>,
    pub dirs: Vec<String>,
    /// (name, use count, days since last use)
    pub apps: Vec<(String, u32, u64)>,
    /// (name, URL)
    pub sites: Vec<(String, String)>,
    pub bookmarks: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default)]
pub struct Spec {
    pub fixture: Fixture,
    pub steps: Vec<Step>,
}

fn kind(s: &str) -> Result<Kind, String> {
    Ok(match s {
        "app" => Kind::Application,
        "file" => Kind::File,
        "folder" => Kind::Folder,
        "cmd" => Kind::Command,
        "setting" => Kind::Setting,
        "calc" => Kind::Calculator,
        "claude" => Kind::Claude,
        "web" => Kind::Web,
        "site" => Kind::Site,
        "address" => Kind::Address,
        "text" => Kind::TextAction,
        "dict" => Kind::Dictionary,
        _ => return Err(format!("unknown kind {s:?} (app, file, folder, cmd, setting, calc, claude, web, site, address, text)")),
    })
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Application => "app",
        Kind::File => "file",
        Kind::Folder => "folder",
        Kind::Command => "cmd",
        Kind::Setting => "setting",
        Kind::Calculator => "calc",
        Kind::Claude => "claude",
        Kind::Web => "web",
        Kind::Site => "site",
        Kind::Address => "address",
        Kind::TextAction => "text",
        Kind::Clip => "clip",
        Kind::Past => "past",
        Kind::Dictionary => "dict",
    }
}

fn targets(s: &str) -> Result<Vec<Target>, String> {
    s.split(" | ")
        .map(|t| {
            let t = t.trim();
            let (k, rest) = t.split_once(':').ok_or_else(|| format!("target {t:?} needs kind:Title"))?;
            let (title, path_has) = match rest.split_once('@') {
                Some((a, b)) => (a, Some(b.to_lowercase())),
                None => (rest, None),
            };
            let title = (title != "*").then(|| title.to_lowercase());
            Ok(Target { kind: kind(k)?, title, path_has })
        })
        .collect()
}

/// `x3` and `ago 30d` modifiers at the end of a directive.
fn modifiers(s: &str) -> (String, u32, u64) {
    let mut words: Vec<&str> = s.split_whitespace().collect();
    let (mut times, mut age) = (1, 0);
    loop {
        match words.as_slice() {
            [.., "ago", d] if d.ends_with('d') && d[..d.len() - 1].parse::<u64>().is_ok() => {
                age = d[..d.len() - 1].parse().unwrap();
                words.truncate(words.len() - 2);
            }
            [.., x] if x.starts_with('x') && x[1..].parse::<u32>().is_ok() => {
                times = x[1..].parse().unwrap();
                words.pop();
            }
            _ => break,
        }
    }
    (words.join(" "), times, age)
}

pub fn parse(text: &str) -> Result<Spec, String> {
    let mut spec = Spec::default();
    for (i, raw) in text.lines().enumerate() {
        let line = i + 1;
        let l = raw.trim();
        let err = |e: String| format!("line {line}: {e}");
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some(p) = l.strip_prefix("+file ") {
            spec.fixture.files.push(p.trim().into());
        } else if let Some(p) = l.strip_prefix("+dir ") {
            spec.fixture.dirs.push(p.trim().into());
        } else if let Some(rest) = l.strip_prefix("+site ") {
            let (name, url) = rest.trim().rsplit_once(' ').ok_or_else(|| err("+site needs a name and a URL".into()))?;
            spec.fixture.sites.push((name.trim().into(), url.into()));
        } else if let Some(rest) = l.strip_prefix("+bookmark ") {
            let (name, url) = rest.trim().rsplit_once(' ').ok_or_else(|| err("+bookmark needs a title and a URL".into()))?;
            spec.fixture.bookmarks.push((name.trim().into(), url.into()));
        } else if let Some(rest) = l.strip_prefix("+app ") {
            let mut name = Vec::new();
            let (mut uses, mut days) = (0, 365);
            for w in rest.split_whitespace() {
                if let Some(v) = w.strip_prefix("uses=") {
                    uses = v.parse().map_err(|_| err(format!("bad uses {v:?}")))?;
                } else if let Some(v) = w.strip_prefix("days=") {
                    days = v.parse().map_err(|_| err(format!("bad days {v:?}")))?;
                } else {
                    name.push(w);
                }
            }
            spec.fixture.apps.push((name.join(" "), uses, days));
        } else if l == "@forget" {
            spec.steps.push(Step::Forget);
        } else if let Some(rest) = l.strip_prefix("@visit ") {
            let (path, times, _) = modifiers(rest);
            spec.steps.push(Step::Visit { line, path, times });
        } else if let Some(rest) = l.strip_prefix("@pick ") {
            let (q, t) = rest.split_once(" => ").ok_or_else(|| err("@pick needs `query => target`".into()))?;
            let (t, times, age_days) = modifiers(t);
            spec.steps.push(Step::Pick { line, query: q.trim().into(), target: targets(&t).map_err(err)?, times, age_days });
        } else {
            let (xfail, l) = match l.strip_prefix("~ ") {
                Some(r) => (true, r.trim_start()),
                None => (false, l),
            };
            let (q, e) = l.split_once(" => ").ok_or_else(|| err("expected `query => expectation`".into()))?;
            let e = e.split(" #").next().unwrap().trim();
            let expect = if let Some(t) = e.strip_prefix("best ") {
                Expect::Best(targets(t).map_err(err)?)
            } else if let Some(t) = e.strip_prefix("not ") {
                Expect::NotFirst(targets(t).map_err(err)?)
            } else if let Some(k) = e.strip_prefix("no ") {
                Expect::NoneOf(kind(k.trim()).map_err(err)?)
            } else if let Some((a, b)) = e.split_once(" before ") {
                Expect::Before(targets(a).map_err(err)?, targets(b).map_err(err)?)
            } else if let Some(rest) = e.strip_prefix("top") {
                let (n, t) = rest.split_once(' ').ok_or_else(|| err("topN needs targets".into()))?;
                Expect::Top(n.parse().map_err(|_| err(format!("bad topN {n:?}")))?, targets(t).map_err(err)?)
            } else {
                Expect::First(targets(e).map_err(err)?)
            };
            spec.steps.push(Step::Case { line, raw: raw.trim().into(), query: q.trim().into(), expect, xfail });
        }
    }
    Ok(spec)
}

fn hit(t: &Target, item: &Item) -> bool {
    item.kind == t.kind
        && t.title.as_ref().is_none_or(|title| item.title.to_lowercase() == *title)
        && t.path_has.as_ref().is_none_or(|sub| {
            item.path().is_some_and(|p| p.to_string_lossy().to_lowercase().contains(sub.as_str()))
        })
}

fn position(ts: &[Target], items: &[Item]) -> Option<usize> {
    items.iter().position(|i| ts.iter().any(|t| hit(t, i)))
}

pub fn describe(item: &Item) -> String {
    match item.kind {
        Kind::File | Kind::Folder => format!(
            "{}:{} ({})",
            kind_name(item.kind),
            item.title,
            crate::paths::abbreviate(item.path().and_then(|p| p.parent()).unwrap_or(Path::new("")))
        ),
        k => format!("{}:{}", kind_name(k), item.title),
    }
}

#[derive(Debug)]
pub struct Outcome {
    pub line: usize,
    pub raw: String,
    pub passed: bool,
    pub xfail: bool,
    /// The first results, as shown.
    pub got: Vec<String>,
}

/// Play the steps against `engine`. `home` resolves relative `@visit` paths.
pub fn run(engine: &mut Engine, steps: &[Step], home: &Path) -> Result<Vec<Outcome>, String> {
    let mut out = Vec::new();
    for step in steps {
        match step {
            Step::Forget => engine.ephemeral_history(),
            Step::Visit { line, path, times } => {
                let p = if path.starts_with('/') { PathBuf::from(path) } else { home.join(path.trim_start_matches("~/")) };
                if !p.exists() {
                    return Err(format!("line {line}: @visit {path}: no such path"));
                }
                engine.visit(&p, p.is_dir(), *times);
            }
            Step::Pick { line, query, target, times, age_days } => {
                let results = engine.search(query);
                let items: Vec<Item> = results.items().cloned().collect();
                let Some(i) = position(target, &items) else {
                    // You can only pick what is shown: report it like a failed case.
                    out.push(Outcome {
                        line: *line,
                        raw: format!("@pick {query} => … (target not shown, can't be picked)"),
                        passed: false,
                        xfail: false,
                        got: items.iter().filter(|i| i.kind != Kind::Claude).take(4).map(describe).collect(),
                    });
                    continue;
                };
                engine.learn_pick(query, &items[i], *times, age_days * 86_400);
            }
            Step::Case { line, raw, query, expect, xfail } => {
                let results = engine.search(query);
                let items: Vec<Item> = results.items().cloned().collect();
                let passed = match expect {
                    Expect::First(ts) => position(ts, &items) == Some(0),
                    Expect::Top(n, ts) => position(ts, &items).is_some_and(|p| p < *n),
                    Expect::Before(a, b) => match (position(a, &items), position(b, &items)) {
                        (Some(x), Some(y)) => x < y,
                        (Some(_), None) => true,
                        _ => false,
                    },
                    Expect::NoneOf(k) => !items.iter().any(|i| i.kind == *k),
                    Expect::NotFirst(ts) => position(ts, &items) != Some(0),
                    Expect::Best(ts) => ts.iter().any(|t| {
                        let same_kind: Vec<Item> = items.iter().filter(|i| i.kind == t.kind).cloned().collect();
                        position(std::slice::from_ref(t), &same_kind) == Some(0)
                    }),
                };
                let got = items.iter().filter(|i| i.kind != Kind::Claude).take(4).map(describe).collect();
                out.push(Outcome { line: *line, raw: raw.clone(), passed, xfail: *xfail, got });
            }
        }
    }
    Ok(out)
}

/// A readable report; returns (report, number of unexpected failures).
pub fn report(outcomes: &[Outcome]) -> (String, usize) {
    let mut s = String::new();
    let (mut pass, mut fail, mut known, mut fixed) = (0, 0, 0, 0);
    for o in outcomes {
        let mark = match (o.passed, o.xfail) {
            (true, false) => {
                pass += 1;
                "ok  "
            }
            (false, false) => {
                fail += 1;
                "FAIL"
            }
            (false, true) => {
                known += 1;
                "~   "
            }
            (true, true) => {
                fixed += 1;
                "NOW OK (drop the ~)"
            }
        };
        s.push_str(&format!("{mark} {:>4}  {}\n", o.line, o.raw));
        if !o.passed || o.xfail {
            s.push_str(&format!("            got: {}\n", o.got.join("  ·  ")));
        }
    }
    s.push_str(&format!(
        "\n{pass} passed, {fail} failed, {known} known limitations{}\n",
        if fixed > 0 { format!(", {fixed} known limitations now pass") } else { String::new() }
    ));
    (s, fail)
}

/// Create the fixture's files under `home` and an engine that sees only
/// them and the fixture's apps, with in-memory history. Deterministic: no
/// real apps, usage data, zoxide or history files are consulted.
pub fn fixture_engine(fixture: &Fixture, home: &Path) -> std::io::Result<Engine> {
    for d in &fixture.dirs {
        std::fs::create_dir_all(home.join(d))?;
    }
    for f in &fixture.files {
        let p = home.join(f);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, b"")?;
    }
    let mut config = crate::Config::default();
    config.files.roots = vec![home.to_string_lossy().into_owned()];
    config.files.include_dropbox = false;
    config.files.import_zoxide = false;
    config.files.watch = false;
    config.sites = fixture.sites.iter().map(|(n, u)| (n.clone(), crate::shortcuts::ShortcutConfig::Url(u.clone()))).collect();
    let mut engine = Engine::new(config, std::sync::Arc::new(|| {}));
    let now = crate::frecency::now();
    let mut apps = Vec::new();
    let mut usage = std::collections::HashMap::new();
    for (name, uses, days) in &fixture.apps {
        let path = PathBuf::from(format!("/Applications/{name}.app"));
        if *uses > 0 {
            usage.insert(path.clone(), (*uses, now.saturating_sub(days * 86_400)));
        }
        apps.push(crate::apps::App { name: name.clone(), path });
    }
    engine.set_apps(apps, usage);
    engine.set_bookmarks(fixture.bookmarks.iter().filter_map(|(t, u)| crate::bookmarks::Bookmark::new(t, u)).collect());
    engine.ephemeral_history();
    while engine.is_indexing() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(engine)
}
