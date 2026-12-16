//! Check ranking scenarios on this Mac: your apps, your app usage, your
//! files (the roots in your Glint config). Same format as the test suite
//! (`tests/ranking/README.md`); fixture lines (`+file`, `+app`) are ignored.
//!
//!     cargo run --release -p glint-core --example rankcheck -- [--with-history] FILE.rank...
//!
//! By default it starts from a blank history, so results show what Glint
//! does before learning anything; `--with-history` also uses what Glint has
//! learned from you. Either way nothing is written: `@pick`/`@visit` stay in
//! memory. Exit status is 1 if any scenario fails.

use std::sync::Arc;
use std::time::{Duration, Instant};

use glint_core::{Config, Engine, rankspec};

fn main() {
    let mut with_history = false;
    let mut files = Vec::new();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--with-history" => with_history = true,
            "-h" | "--help" => {
                eprintln!("usage: rankcheck [--with-history] FILE.rank...");
                return;
            }
            _ => files.push(a),
        }
    }
    if files.is_empty() {
        files.push(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/ranking/mac/everyday.rank").into());
    }

    let t = Instant::now();
    let (config, _) = Config::load();
    let mut engine = Engine::new(config, Arc::new(|| {}));
    while engine.is_indexing() {
        std::thread::sleep(Duration::from_millis(10));
    }
    // App usage and zoxide load in the background.
    std::thread::sleep(Duration::from_millis(600));
    engine.search("warm-up");
    println!("{} apps, {} paths indexed in {:?}\n", engine.app_count(), engine.indexed_files(), t.elapsed());
    let home = glint_core::paths::home().to_path_buf();

    let mut failed = 0;
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{file}: {e}"));
        let spec = rankspec::parse(&text).unwrap_or_else(|e| panic!("{file}: {e}"));
        if !with_history {
            engine.ephemeral_history();
        }
        match rankspec::run(&mut engine, &spec.steps, &home) {
            Ok(outcomes) => {
                let (report, f) = rankspec::report(&outcomes);
                println!("== {file}\n{report}");
                failed += f;
            }
            Err(e) => {
                println!("== {file}\nerror: {e}\n");
                failed += 1;
            }
        }
    }
    std::process::exit(i32::from(failed > 0));
}
