# Architecture

```
crates/
  glint-core/   UI-agnostic engine (pure Rust, unit-tested)
    search.rs     query pipeline → ranked sections
    files.rs      parallel walker (ignore) → byte arena → rayon scan + nucleo-matcher scoring
    watch.rs      FSEvents (raw CoreServices FFI): live file and app-folder updates
    apps.rs       .app discovery
    frecency.rs   zoxide-compatible path frecency + import
    learn.rs      query → picked item, zoxide-style scores (learned.tsv)
    calc.rs       recursive-descent calculator
    claude.rs     `claude -p --output-format stream-json` bridge
    theme.rs      Ghostty config/theme parser
    commands.rs   built-in commands, System Settings panes
    bookmarks.rs  the browser's favorites (Safari plist, Chromium JSON)
    history.rs    what you asked and searched for, kept for `[history] keep`
    address.rs    `yahoo.com`: what counts as an address, and ⌘L
    shortcuts.rs  web searches (`gs …`), favorite sites, searches under every query
    config.rs     ~/.config/glint/config.toml
  glint-app/    macOS front end (objc2 + AppKit)
    controller.rs panel state machine: search, Claude, clipboard, history; keys, layout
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
- **History stays out of the way.** `history.jsonl` is written when you ask or
  search, never while you type, and only its own view searches it.
- **Favorites load off the main thread.** Opening the panel checks the
  browser's bookmark file in the background and re-reads it only if it changed.
- **Cheap ranking.** Only the top 200 raw file matches are re-ranked
  (compactness, intact vs. pieced-together match, file-name vs. folder match,
  exact-name bonus, depth, frecency, learned picks).

## Ranking signals

| signal | source | weight |
|---|---|---|
| fuzzy score | nucleo-matcher (fzf's algorithm) | base |
| name starts with the query (also punctuation-blind: `wifi` → Wi-Fi) | apps, commands, panes, sites | +120 + 25…80 |
| whole name of a favorite site | `[sites]` in the config | +200 |
| the query is an address (`yahoo.com`) | `address.rs`, from the text alone | first; for endings that are also file types (`.md`, `.rs`), last if such a file matches |
| browser favorite: whole title or address / starts with the query / a later word | the browser's bookmark file | +120 / +60 / +30 |
| learned pick for this query or one you're typing towards | `learned.tsv` | up to +300 |
| app usage (`kMDItemUseCount`, faded by last use) | Spotlight metadata via `mdls` | up to +90, ÷6 for weak matches |
| path frecency | Glint opens + zoxide import | up to +120 |
| intact match / extra runs | matched positions | +60 / −14 per run |
| depth, name length beyond the query | path | small penalties |
| destructive command on a < 4-letter query | Log Out, Restart, Shut Down, Empty Trash, Quit Glint | −150 |
| typo fallback (only if nothing matched) | `typo.rs`: one edit (two from 8 letters), swaps count as one | replaces fuzzy |

Ranking is pinned by scenario files (`crates/glint-core/tests/ranking/`): a
synthetic home folder checked on every `cargo test`, plus `examples/rankcheck.rs`
to run the same format against the real machine.

- **Live, not rescanned.** FSEvents appends created/renamed paths to the arena
  within ~15 ms; deleted paths are skipped (one `lstat`) when shown. App folders
  are watched too, so a new install appears without a reload.
- **Hand-drawn list.** One `drawRect:` for the visible rows — no table view,
  no per-row views or layout passes.
- **Idle means idle.** Carbon hotkey + dispatch wakeups only. The one timer compares the
  pasteboard's change count, 2.5 times a second (macOS has no notification for copies;
  `[clipboard] enabled = false` stops it).

## Roadmap

- Compact the arena after many deletions (today they're filtered lazily).
- Persisted index for instant warm start on huge trees; compact
  parent-pointer path arena (~20 B/file).
- Content search via the Spotlight index (`MDQuery`) as an extra section.
- Actions menu (⌘K): open with…, copy, move to trash, quick look.
- Snippets, window management.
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
