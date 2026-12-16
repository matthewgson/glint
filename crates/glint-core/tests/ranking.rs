//! Ranking regression suite: every `tests/ranking/*.rank` file is played
//! against a synthetic home folder and app list it describes.
//!
//!     cargo test -p glint-core --test ranking -- --nocapture   # full report

use glint_core::rankspec;

#[test]
fn ranking_scenarios() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ranking");
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
    files.retain(|p| p.extension().is_some_and(|e| e == "rank"));
    files.sort();
    assert!(!files.is_empty(), "no scenario files in {}", dir.display());

    let mut failures = 0;
    for file in files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let spec = rankspec::parse(&std::fs::read_to_string(&file).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let home = std::env::temp_dir().join(format!("glint-rank-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let mut engine = rankspec::fixture_engine(&spec.fixture, &home).unwrap();
        let outcomes = rankspec::run(&mut engine, &spec.steps, &home).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (report, failed) = rankspec::report(&outcomes);
        println!("== {name}\n{report}");
        failures += failed;
        drop(engine);
        let _ = std::fs::remove_dir_all(&home);
    }
    assert_eq!(failures, 0, "ranking scenarios failed (run with --nocapture for the report)");
}
