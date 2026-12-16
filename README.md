# Glint

**A blazing-fast, terminal-flavoured launcher for macOS, written in Rust.**
Find apps, files, folders, settings and commands as you type — and ask
**Claude Code** a question without leaving the panel.

- **Fast.** ~1M paths/s indexing, every keystroke answered in single-digit
  milliseconds, 1.8 MB binary, ~70 MB memory with 100k files indexed, 0% CPU idle.
- **Native.** Pure Rust on AppKit (via `objc2`). No Electron, no web view.
- **Looks like your terminal.** Reads your Ghostty theme, palette and font
  automatically; fzf-style pointer and match highlighting. Or switch to native
  Liquid Glass.
- **Claude Code built in.** Press <kbd>⇥</kbd> to ask; answers stream into
  the panel; follow-ups continue the same session; <kbd>⌘↩</kbd> continues it
  in your terminal.
- **New instance of any app.** <kbd>⌥↩</kbd> launches a fresh instance even if
  the app is already running (Spotlight can't; Raycast needs an extension).

## What it searches

| Source | Notes |
|---|---|
| Applications | `/Applications`, `/System/Applications`, `~/Applications`, Finder |
| Files & folders | Your home folder and Dropbox (auto-detected), honouring `.gitignore`; fzf syntax (`'exact`, `^prefix`, `suffix$`, `!not`) |
| Frecent folders | zoxide-style ranking; imports your existing **zoxide** database |
| Calculator | `2^16+1`, `sqrt(2)*pi`, `0xff`, `12!`, `1,000 × 3` — ↩ copies |
| System Settings | Wi-Fi, Bluetooth, Displays, Privacy & Security, … |
| Commands | Lock Screen, Sleep, Empty Trash, Toggle Dark Mode, Restart, … |
| Claude Code | Any query → "Ask Claude" |

## Keys

| Key | Search mode | Claude mode |
|---|---|---|
| <kbd>↩</kbd> | Open | Send / follow up |
| <kbd>⌥↩</kbd> | **New instance** (apps, documents) · terminal here (folders) | |
| <kbd>⌘↩</kbd> | Reveal in Finder | Continue in terminal (`claude --resume`) |
| <kbd>⇥</kbd> | Ask Claude (with a folder selected: ask *in that folder*) | |
| <kbd>↑↓</kbd> <kbd>⌃N/⌃P</kbd> <kbd>⌃J/⌃K</kbd> | Move | |
| <kbd>⌘1…9</kbd> | Open the nth result | |
| <kbd>⇧⌘C</kbd> | Copy path | |
| <kbd>⌘N</kbd> | | New chat |
| <kbd>⌘.</kbd> | | Stop |
| <kbd>esc</kbd> | Clear, then hide | Back to search |
| <kbd>⌘,</kbd> | Open config | Open config |

## Install (from source)

Requires Rust 1.89+ and macOS 13+ (Liquid Glass needs macOS 26).

```sh
scripts/bundle.sh --install     # builds target/Glint.app and copies it to ~/Applications
open ~/Applications/Glint.app   # then press ⌥Space
```

Add Glint to **System Settings › General › Login Items** to start it at login.
Launched from Finder or at login it stays hidden until the hotkey; run
`target/release/glint` from a terminal to show it immediately.

### Replacing Spotlight on ⌘Space

1. System Settings › Keyboard › Keyboard Shortcuts › Spotlight → untick *Show Spotlight search*.
2. In `~/.config/glint/config.toml` set `hotkey = "cmd+space"` and restart Glint.

(Raycast users: free ⌥Space in Raycast's settings, or pick another hotkey.)

## Configuration

`~/.config/glint/config.toml` is created on first run with every option
commented. Highlights:

```toml
hotkey = "alt+space"

[files]
roots = ["~"]            # Dropbox is added automatically (include_dropbox = true)

[claude]
model = "haiku"          # snappy, cheap answers for quick questions
allowed_tools = ["Read", "Grep", "Glob", "WebSearch"]
terminal = "auto"        # Ghostty › iTerm › WezTerm › kitty › Alacritty › Terminal

[appearance]
style = "terminal"       # or "glass"
theme = "ghostty"        # or any Ghostty theme name: "Nord", "Gruvbox Dark", …
```

## Claude Code integration

Glint runs the real `claude` CLI headlessly
(`claude -p … --output-format stream-json`), so everything you've configured
for Claude Code — `CLAUDE.md`, MCP servers, permissions, hooks, model — applies.
Each panel conversation is a genuine Claude Code session: <kbd>⌘↩</kbd> opens
it in your terminal with `claude --resume <id>` to keep going interactively.

Tools that need approval are denied in the panel (there's no one to ask);
allow the ones you want with `[claude] allowed_tools` or `permission_mode`.

## Development

```sh
cargo test --workspace                              # engine tests
cargo run --release -p glint-core --example bench   # indexing + per-keystroke latency
cargo run -p glint-app                              # run the app (shows immediately)
```

Debug environment variables:

- `GLINT_DEBUG=1` — log lifecycle and per-search timings to stderr.
- `GLINT_DEBUG_PIN=1` — show the panel *without* keyboard focus or hotkey and never auto-hide (safe for screenshots while you keep working).
- `GLINT_DEBUG_QUERY="saf"` — type a query after launch; `"?question"` asks Claude.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how it fits together.

## License

MIT
