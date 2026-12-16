//! Measure indexing throughput and per-keystroke latency on this machine.
//!
//!     cargo run --release -p glint-core --example bench -- [root] [query...]

use std::sync::Arc;
use std::time::{Duration, Instant};

use glint_core::{Config, Engine};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut config = Config::default();
    if let Some(root) = args.next() {
        config.files.roots = vec![root];
    }
    let queries: Vec<String> = {
        let rest: Vec<String> = args.collect();
        if rest.is_empty() { ["s", "sa", "saf", "safari", "readme", "cargo toml", "2^16+1", "dl"].map(String::from).to_vec() } else { rest }
    };

    let t = Instant::now();
    let mut engine = Engine::new(config, Arc::new(|| {}));
    println!("engine ready (apps: {}) in {:?}", engine.app_count(), t.elapsed());
    while engine.is_indexing() {
        std::thread::sleep(Duration::from_millis(10));
    }
    // Let background loads (macOS app usage, zoxide) land before timing.
    std::thread::sleep(Duration::from_millis(400));
    engine.search("warm-up");
    let files = engine.indexed_files();
    let ms = engine.last_index_ms().max(1);
    println!("indexed {files} paths in {ms} ms ({:.0} paths/s)", files as f64 * 1000.0 / ms as f64);

    for q in &queries {
        // Simulate typing: every prefix of the query, like real keystrokes.
        let mut worst = Duration::ZERO;
        let t_all = Instant::now();
        let mut results = Default::default();
        for end in q.char_indices().map(|(i, c)| i + c.len_utf8()) {
            let t = Instant::now();
            results = engine.search(&q[..end]);
            // Drain async file matching so the timing includes complete results.
            while let Some(r) = engine.refresh_files() { results = r; }
            worst = worst.max(t.elapsed());
        }
        let r: &glint_core::Results = &results;
        let top: Vec<String> = r.items().take(3).map(|i| i.title.clone()).collect();
        println!("{q:>12}: worst keystroke {:>7.2?}, all {:>7.2?}  top: {top:?}", worst, t_all.elapsed());
    }
}
