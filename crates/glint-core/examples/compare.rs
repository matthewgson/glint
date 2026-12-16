//! Glint's side of `bench/run.sh`. Prints one JSON object per line.
//!
//!     compare index <root>                 time to index <root>
//!     compare query <root> <q>...          paste + per-keystroke latency per query
//!     compare apps <q>...                  app search latency (no file index)
//!     compare fresh <dir>                  ms until a newly created file is searchable
//!
//! Every timing waits for *complete* results (`Engine::finish`), not the
//! first partial batch the UI would already draw.

use std::sync::Arc;
use std::time::{Duration, Instant};

use glint_core::{Config, Engine};

const RUNS: usize = 7;

fn engine(root: &str) -> Engine {
    let mut config = Config::default();
    config.files.roots = vec![root.to_string()];
    config.files.include_dropbox = false;
    config.files.import_zoxide = false;
    let e = Engine::new(config, Arc::new(|| {}));
    while e.is_indexing() {
        std::thread::sleep(Duration::from_millis(2));
    }
    e
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("index") => {
            let mut runs = Vec::new();
            let mut paths = 0;
            for _ in 0..3 {
                let t = Instant::now();
                let e = engine(&args[1]);
                runs.push(ms(t.elapsed()));
                paths = e.indexed_files();
            }
            println!(r#"{{"tool":"glint","test":"index","paths":{paths},"ms":{:.1}}}"#, median(runs));
        }
        Some(test @ ("query" | "apps")) => {
            let (root, queries) = if test == "apps" {
                let empty = std::env::temp_dir().join("glint-bench-empty");
                std::fs::create_dir_all(&empty).unwrap();
                (empty.to_string_lossy().into_owned(), &args[1..])
            } else {
                (args[1].clone(), &args[2..])
            };
            let mut e = engine(&root);
            for q in queries {
                // Warm-up, then measure.
                e.search(q);
                e.finish();
                let mut paste = Vec::new();
                let mut keys = Vec::new();
                let mut hits = 0;
                for _ in 0..RUNS {
                    e.search("");
                    let t = Instant::now();
                    e.search(q);
                    let r = e.finish();
                    paste.push(ms(t.elapsed()));
                    hits = r.items().filter(|i| i.path().is_some()).count();

                    e.search("");
                    let mut worst: f64 = 0.0;
                    for end in q.char_indices().map(|(i, c)| i + c.len_utf8()) {
                        let t = Instant::now();
                        e.search(&q[..end]);
                        e.finish();
                        worst = worst.max(ms(t.elapsed()));
                    }
                    keys.push(worst);
                }
                println!(
                    r#"{{"tool":"glint","test":"{test}","q":{q:?},"shown":{hits},"ms":{:.3},"worst_key_ms":{:.3}}}"#,
                    median(paste),
                    median(keys)
                );
            }
        }
        Some("fresh") => {
            let dir = std::path::PathBuf::from(&args[1]);
            let mut e = engine(&args[1]);
            let mut runs = Vec::new();
            for i in 0..5 {
                std::thread::sleep(Duration::from_millis(300));
                let name = format!("glintfresh{}x{i}.txt", std::process::id());
                let t = Instant::now();
                std::fs::write(dir.join(&name), "x").unwrap();
                loop {
                    e.search(&name);
                    let r = e.finish();
                    if r.items().any(|it| it.title == name) {
                        runs.push(ms(t.elapsed()));
                        break;
                    }
                    if t.elapsed() > Duration::from_secs(30) {
                        runs.push(f64::INFINITY);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            println!(r#"{{"tool":"glint","test":"fresh","ms":{:.1}}}"#, median(runs));
        }
        _ => eprintln!("usage: compare index|query|fresh ..."),
    }
}
