# Architecture

```
crates/
  glint-core/   UI-agnostic engine (pure Rust, unit-tested)
    search.rs     query pipeline → ranked sections
    files.rs      parallel walker (ignore) → nucleo matcher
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
  all live in memory. File paths are stored once (as `~/…`) inside nucleo's
  matcher column — no duplicate copies.
- **Parallel, incremental matching.** nucleo matches across all cores and
  reuses previous results when the query grows (`append` reparse). `search()`
  blocks for at most 3 ms; late file results arrive via a coalesced
  main-queue callback.
- **Cheap ranking.** Only the top 200 raw file matches are re-ranked
  (compactness, file-name vs. folder match, exact-name bonus, depth, frecency).
- **Hand-drawn list.** One `drawRect:` for the visible rows — no table view,
  no per-row views or layout passes.
- **Idle means idle.** No timers or polling: Carbon hotkey + dispatch wakeups only.

## Roadmap

- FSEvents watcher for live index updates (today: rescan on "Reload Glint Index").
- Persisted index for instant warm start on huge trees; compact
  parent-pointer path arena (~20 B/file).
- Content search via the Spotlight index (`MDQuery`) as an extra section.
- Actions menu (⌘K): open with…, copy, move to trash, quick look.
- Clipboard history, snippets, window management.
- Plugin API (scripts in any language, Raycast-style).
- Launch at login via `SMAppService`; signed & notarized releases; Homebrew cask.
