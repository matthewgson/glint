# Architecture

```
crates/
  glint-core/   UI-agnostic engine (pure Rust, unit-tested)
    search.rs     query pipeline → ranked sections
    files.rs      parallel walker (ignore) → byte arena → rayon scan + nucleo-matcher scoring
    watch.rs      FSEvents (raw CoreServices FFI): live file and app-folder updates
    apps.rs       .app discovery
    frecency.rs   zoxide-compatible ranking + import
    calc.rs       recursive-descent calculator
    claude.rs     `claude -p --output-format stream-json` bridge
    theme.rs      Ghostty config/theme parser
    commands.rs   built-in commands, System Settings panes
    config.rs     ~/.config/glint/config.toml
  glint-app/    macOS front end (objc2 + AppKit)
    controller.rs panel state machine: search mode / Claude mode, keys, layout
    views.rs      GlintPanel (non-activating NSPanel), custom-drawn ResultsView
    style.rs      terminal vs glass look; fonts, colors, metrics
    hotkey.rs     Carbon RegisterEventHotKey (no Accessibility permission)
    actions.rs    open / new instance / reveal / terminals / system commands
    delegate.rs   the single Objective-C delegate object
    markdown.rs   minimal Markdown → styled spans for answers
```

## Why it's fast

- **Always resident.** The panel is created once and ordered in/out; showing it
  is a window-server operation, not an app launch.
- **No per-keystroke I/O.** Apps, commands, frecent folders and the file index
  all live in memory. File paths are stored once, relative to their root, back
  to back in one byte arena (~100k paths ≈ 10 MB).
- **Never score what can't win.** A fuzzy match whose letters are scattered
  across folders (`c…a…r…g…o` over five directory names) is noise the ranker
  throws away. A byte-level prefilter applies that rule *before* scoring: the
  letters must fit in a window of `max(3n, n+6)` bytes, or sit inside the file
  name (acronyms like `qrep` → *Q*uarterly *Rep*ort). Only survivors get the
  fzf-quality Smith-Waterman score from `nucleo-matcher`. Matching root-relative
  paths matters too: a root like `/Volumes/…/Dropbox/Name` contains enough
  letters to fuzzy-match most queries.
- **All cores.** The arena is scanned in 2k-path chunks with rayon, each keeping
  its own top 200; ~100k paths take 1–4 ms, so search is simply synchronous.
- **Cheap ranking.** Only the top 200 raw file matches are re-ranked
  (compactness, file-name vs. folder match, exact-name bonus, depth, frecency).
- **Live, not rescanned.** FSEvents appends created/renamed paths to the arena
  within ~15 ms; deleted paths are skipped (one `lstat`) when shown. App folders
  are watched too, so a new install appears without a reload.
- **Hand-drawn list.** One `drawRect:` for the visible rows — no table view,
  no per-row views or layout passes.
- **Idle means idle.** No timers or polling: Carbon hotkey + dispatch wakeups only.

## Roadmap

- Compact the arena after many deletions (today they're filtered lazily).
- Persisted index for instant warm start on huge trees; compact
  parent-pointer path arena (~20 B/file).
- Content search via the Spotlight index (`MDQuery`) as an extra section.
- Actions menu (⌘K): open with…, copy, move to trash, quick look.
- Clipboard history, snippets, window management.
- Plugin API (scripts in any language, Raycast-style).
- Launch at login via `SMAppService`; signed & notarized releases; Homebrew cask.

## Benchmarks and demo

- `bench/run.sh [folder]` measures Glint against the Spotlight index (queried
  in-process via `MDQuery`, `bench/spotlight.swift`), `fzf`, `fd | fzf`, and the
  memory/CPU/disk footprint of Glint, Raycast and Spotlight; it writes
  `bench/RESULTS.md`. The Glint side is `crates/glint-core/examples/compare.rs`.
- `scripts/demo/record.sh` plays `scripts/demo/storyboard.txt` through
  `GLINT_DEMO` against a sandboxed `GLINT_HOME`, captures the panel window with
  `screencapture -l`, and `assemble.py` composites captions into `docs/demo.gif`.
