# Glint

**A blazing-fast, terminal-flavoured, vim-native launcher for macOS, written in Rust.**
Find apps, files, folders, settings and commands as you type — and ask
**Claude Code** a question without leaving the panel. **Vim keybindings** come
built in and on by default: <kbd>esc</kbd>, then `j`/`k`, `gg`/`G`, `yy`, `:q`
([Vim mode →](#vim-mode)).

![Glint demo: apps, files, calculator, commands, and Claude Code answering in the panel](docs/demo.gif)

- **Fast.** Fuzzy file search over 100k paths in ~2 ms (**~36× faster than
  querying Spotlight's index**), new files searchable in ~13 ms via FSEvents
  (Spotlight: ~1.7 s), 2 MB app, 36 MB memory with the whole index loaded
  (Raycast: 218 MB), 0% CPU idle. [Benchmarks →](bench/RESULTS.md)
- **Native.** Pure Rust on AppKit (via `objc2`). No Electron, no web view.
- **Vim keybindings, everywhere.** Type to search, <kbd>esc</kbd> for Normal mode:
  `j`/`k`, `gg`/`G`, `5j`, `⌃d`/`⌃u` through results, Claude answers and
  definitions; `l` open, `O` new instance, `-` reveal, `yy` yank, `dd` /
  `m` in clipboard history, `h` back, `/` search, `:q` `:restart` `:define`
  commands, `?` for the cheat sheet. The prompt turns `❮` in Normal mode, like
  your shell's vi-mode. On by default; `:set novim` or `[vim] enabled = false`.
- **Looks like your terminal.** Reads your Ghostty theme, palette and font
  automatically; fzf-style pointer and match highlighting. Or switch to native
  Liquid Glass.
- **Claude Code built in.** Press <kbd>⇥</kbd> to ask; answers stream into
  the panel; follow-ups continue the same session; <kbd>⌘↩</kbd> continues it
  in your terminal.
- **Learns what you pick.** Choose Terminal after typing `t` once and it's
  the top hit for `t` from then on — zoxide-style frecency for every app,
  file, folder, command and setting, seeded from macOS's own app usage and
  your zoxide database.
- **New instance of any app.** <kbd>⌘↩</kbd> launches a fresh instance even if
  the app is already running (Spotlight can't; Raycast needs an extension).
- **Claude on selected text.** Select text in any app and open Glint: fix
  grammar, improve, rephrase, shorten, translate, summarize, explain; ↩
  pastes the result over the selection. Add your own actions in the config.
- **A real dictionary, offline.** `define liquidity` shows every dictionary
  you've enabled in Dictionary.app — the Oxford dictionary and thesaurus,
  bilingual ones such as English–Korean — formatted; typing a single word
  offers its meaning inline.
- **Clipboard history.** <kbd>⌃⌘V</kbd> (or "clip"): everything you copied —
  text, files, images — searchable, pinnable; ↩ pastes. Password-manager
  copies are never recorded.
- **The web, one key away.** Whatever you typed, <kbd>⌘G</kbd> asks Google's
  AI Mode, <kbd>⇧⌘G</kbd> searches Google and <kbd>⌘Y</kbd> YouTube, in your
  browser; all three are also listed under every query. `gs asset pricing` searches Google Scholar; `ga` (Google AI),
  `g`, `gh`, `yt`, `w`, `gm`, `tr` and your own in the config.
- **History, to ask again elsewhere.** <kbd>↑</kbd> (or <kbd>⌃R</kbd>) lists
  what you asked Claude and searched the web for: <kbd>↩</kbd> puts it back in
  the search field, <kbd>⌘G</kbd> sends it to Google AI, <kbd>⇥</kbd> to Claude.
  In a chat, <kbd>⌘G</kbd> sends your last question. Kept for a day on this Mac
  only; the last row makes it a week, a month, a year or forever.
- **An address bar.** Type `yahoo.com` (or paste a link) and <kbd>↩</kbd> opens
  it in your browser. <kbd>⌘L</kbd> goes there whatever the list shows, and
  `yahoo` is enough; several words search Google.
- **Favorite sites.** Your browser's favorites (Safari, Chrome, Brave, Edge,
  Vivaldi), by title or address: type `canvas`, <kbd>↩</kbd> opens it. Kept in
  sync as you add them; give the ones you use most a short name in the config.

## Benchmarks

Real Dropbox folder, ~99k paths, Apple M2 Max — full tables and method in
[bench/RESULTS.md](bench/RESULTS.md); reproduce with `bench/run.sh [folder]`.

| | Glint | Spotlight index | Raycast |
|---|---:|---:|---:|
| File search, complete results | **~2 ms** | ~77 ms | *Search Files* uses Spotlight's index (per its manual) |
| Slowest keystroke while typing | **3.5 ms** | 211 ms | no API to time it |
| App search | **~60 µs** | ~245 ms | — |
| New file becomes searchable | **13 ms** | 1.7 s | — |
| Memory (idle) | **36 MB** | 84 MB (UI only) | 218 MB (4 processes) |
| On disk | **2 MB** | — | 281 MB |

## What it searches

| Source | Notes |
|---|---|
| Applications | `/Applications`, `/System/Applications`, `~/Applications`, Finder |
| Files & folders | Your home folder and Dropbox (auto-detected), honouring `.gitignore`, kept live with FSEvents; fzf syntax (`'exact`, `^prefix`, `suffix$`, `!not`) |
| Frecent folders | zoxide-style ranking; imports your existing **zoxide** database |
| Calculator | `2^16+1`, `sqrt(2)*pi`, `0xff`, `12!`, `1,000 × 3` — ↩ copies |
| System Settings | Wi-Fi, Bluetooth, Displays, Privacy & Security, … |
| Commands | Lock Screen, Sleep, Empty Trash, Toggle Dark Mode, Restart, … |
| Favorite sites | `[sites]` in the config, and your default browser's favorites, re-read when they change. Safari's need Full Disk Access: type `favorites` in Glint |
| Claude Code | Any query → "Ask Claude" |
| The web | Any query → Google AI, Google, YouTube (nothing is sent until you pick one) |

## How ranking learns

Three signals, all scored the way zoxide scores directories (frequency ×
recency, aged so old habits fade):

1. **Your picks, per query.** Every time you open something, Glint remembers
   which query led there. The same item then wins for that query and for its
   prefixes (`t`, `te`, `ter` → Terminal) — whether it's an app, file, folder,
   command or settings pane.
2. **How much you use each app**, from the metadata macOS keeps for Spotlight
   (`kMDItemUseCount`, `kMDItemLastUsedDate`), so `s` means Safari and `g`
   means Ghostty on day one — but usage never promotes a poor match.
3. **zoxide, both ways.** Folders you `cd` into rank higher (Glint re-reads
   zoxide's database every 10 minutes), and folders you open from Glint are
   added to zoxide, so `z` in your shell learns too.

On top of that, names beat paths: an app, command or pane whose name (or
each of whose words: `sys set`, `act mon`) starts with the query outranks
files, intact matches beat letters gathered across words, and fzf-style
acronyms work (`qrep` → *Q*uarterly *Rep*ort.pdf). When nothing matches,
Glint tolerates a typo (`termnial` → Terminal, `calender` → Calendar). A
trailing `/` shows folders only (`downloads/`), and destructive commands
(Log Out, Restart, Shut Down, Empty Trash) never come first on a short
prefix, so `lo` ↩ locks the screen rather than logging you out.

Over 200 ranking scenarios for everyday use are checked on every
`cargo test`; you can write your own and check them against your real Mac
(see [`crates/glint-core/tests/ranking`](crates/glint-core/tests/ranking/README.md)).
What it learned lives in `~/Library/Application Support/Glint/` (`learned.tsv`,
`frecency.tsv`); delete them to start fresh.

## Keys

| Key | Search mode | Claude mode |
|---|---|---|
| <kbd>↩</kbd> | Open | Send / follow up |
| <kbd>⌘↩</kbd> | **New instance** (apps, documents) · terminal here (folders) | Continue in terminal (`claude --resume`) |
| <kbd>⌥↩</kbd> | Reveal in Finder | |
| <kbd>⇥</kbd> | Ask Claude (with a folder selected: ask *in that folder*) | |
| <kbd>⌘G</kbd> · <kbd>⇧⌘G</kbd> · <kbd>⌘Y</kbd> | Search Google AI · Google · YouTube in the browser | The same, with your last question (or what you typed) |
| <kbd>↑</kbd> first thing · <kbd>⌃R</kbd> | History | History (<kbd>↑</kbd> when nothing is typed) |
| <kbd>⌘L</kbd> | Open as an address: `yahoo.com`, `yahoo`, or a favorite site's name | |
| <kbd>↑↓</kbd> <kbd>⌃N/⌃P</kbd> <kbd>⌃J/⌃K</kbd> | Move | |
| <kbd>⌘1…9</kbd> | Open the nth result | |
| <kbd>⇧⌘C</kbd> | Copy path | |
| <kbd>⌘N</kbd> | | New chat |
| <kbd>⌘.</kbd> | | Stop |
| <kbd>esc</kbd> | Clear, then hide | Back to search |
| <kbd>⌘,</kbd> | Open config | Open config |
| <kbd>⌘R</kbd> | Restart Glint (also in the menu bar, or `glint restart`) | Restart Glint |

### Vim mode

On by default (`[vim] enabled = false` turns it off). The panel opens in
Insert mode, so you just type; <kbd>esc</kbd> switches to Normal mode (the
prompt becomes a green `❮` and the status line says `NORMAL`), <kbd>esc</kbd>
again closes. Every view follows the same keys:

| Normal mode | |
|---|---|
| `j` `k` · `5j` · `gg` `G` `5G` · `⌃d` `⌃u` `⌃f` `⌃b` | move through results — or scroll Claude's answer, a definition, the help |
| `l` `o` ↩ · `O` · `-` | open · new instance (folder: terminal there) · reveal in Finder |
| `yy` `Y` · `p` | yank the path / result / answer / definition · put the clipboard in the query |
| `dd` `x` · `m` · `p` | clipboard history: delete · mark (pin) · paste; history: `dd` forgets |
| `⌃r` | history |
| `i` `a` `I` `A` · `cc` `S` `/` | Insert mode · clear and type a new query |
| `h` · `q` `ZZ` · ⇥ | back to search · close · ask Claude |
| `:` | `:q` `:qa` `:restart` `:e` (config) `:clip` `:his` `:define word` `:update` `:reload` `:42` `:set novim` `:h` |
| `?` | the cheat sheet |

In Insert mode <kbd>⌃w</kbd> deletes a word, <kbd>⌃u</kbd> to the start, and
<kbd>⌃j</kbd>/<kbd>⌃k</kbd> (or <kbd>⌃n</kbd>/<kbd>⌃p</kbd>) move the selection.

**Clipboard history** (<kbd>⌃⌘V</kbd>): <kbd>↩</kbd> paste · <kbd>⌘C</kbd> copy
only · <kbd>⌘P</kbd> pin · <kbd>⌘⌫</kbd> delete. **History** (<kbd>↑</kbd>):
<kbd>↩</kbd> reuse · <kbd>⇥</kbd> ask Claude · <kbd>⌘G</kbd> <kbd>⇧⌘G</kbd>
<kbd>⌘Y</kbd> search the web · <kbd>⌘C</kbd> copy · <kbd>⌘⌫</kbd> forget. It holds
questions and web searches, not what you type to find apps and files, the
addresses you open or the text you select. **Text actions**: when Claude
is done, <kbd>↩</kbd> on an empty field replaces your selection with the
result, <kbd>⌘C</kbd> copies it, typing refines it. **Dictionary**
(`define …`): <kbd>↩</kbd> open in Dictionary.app · <kbd>⌘C</kbd> copy ·
<kbd>↑↓</kbd> scroll · <kbd>⇥</kbd> ask Claude about the word.

Pasting into other apps and reading their selection need the Accessibility
permission (System Settings › Privacy & Security › Accessibility; on macOS 27
the page is called System & App Protection Override); Glint asks the first time. Without it, Glint copies and you press <kbd>⌘V</kbd>.

## Install

```sh
brew tap matthewgson/tap
brew trust matthewgson/tap   # if your Homebrew has this command
brew install matthewgson/tap/glint
glint setup          # put it in Applications and make it your ⌘Space launcher
```

Homebrew builds Glint from source (about a minute; needs macOS 13+, and
Liquid Glass needs macOS 26), so there's no unsigned download for Gatekeeper
to block. Upgrade with `brew upgrade glint`.

### Updating

Glint updates itself. Twice a day it asks GitHub for the latest release (one
anonymous request); a Homebrew install then runs `brew upgrade` for Glint
alone and restarts into the new version the next time the panel closes. Run
**Check for Glint Updates** from the panel or `glint update` to do it now, and
set `[update] auto = false` in the config to turn it off. Builds from source
are told when a new version is out.

### Replacing Spotlight on ⌘Space

`glint setup` does it in one step, and the first time you open Glint it offers
the same thing in a dialog:

- puts Glint in `/Applications`, like any other app: a link to the one Homebrew
  keeps, so there is a single copy and `brew upgrade` updates it,
- turns off Spotlight's ⌘Space shortcut (applied at once, no logout;
  Spotlight still works from the menu bar),
- sets Glint's hotkey to ⌘Space,
- starts Glint now and at every login.

`glint setup --undo` restores everything (run it before `brew uninstall glint`).
If Raycast is also on ⌘Space, setup tells you: change Raycast's hotkey in
Raycast › Settings › General, or quit it.

### From source

Requires Rust 1.89+.

```sh
scripts/bundle.sh --install     # builds Glint.app and puts it in /Applications
/Applications/Glint.app/Contents/MacOS/glint setup
```

Run `target/release/glint` from a terminal to show Glint immediately; launched
from Finder or at login it stays hidden until the hotkey.

## Configuration

`~/.config/glint/config.toml` is created on first run with every option
commented. Highlights:

```toml
hotkey = "alt+space"

[files]
roots = ["~"]            # Dropbox is added automatically (include_dropbox = true)

[sites]                  # type the name, ↩ opens it
bfss = "https://example.edu/bfss"
canvas = { name = "School Canvas", url = "https://canvas.example.edu" }

[web]
fallback = ["ga", "g", "yt"]   # listed under every query; ⌘G, ⇧⌘G, ⌘Y run them
bookmarks = "default"          # your browser's favorites; "safari", "chrome", …, or "" for none

[history]
keep = "week"            # "day" (default), "month", "year", "forever", a number of days, or "off"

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
it in your terminal with `claude --resume <id>` to keep going interactively,
along with anything you had typed; an answer in progress goes on there. With
Ghostty 1.3+ that is a new window in the Ghostty you have open (macOS asks once
whether Glint may control it). Chats that ran in your home folder continue in
`~/Library/Application Support/Glint/chats`: Claude Code asks once whether you
trust it, where it would ask about the home folder every time.

Tools that need approval are denied in the panel (there's no one to ask);
allow the ones you want with `[claude] allowed_tools` or `permission_mode`.

## Development

```sh
cargo test --workspace                              # engine tests
cargo run --release -p glint-core --example bench   # indexing + per-keystroke latency
cargo run -p glint-app                              # run the app (shows immediately)
bench/run.sh [folder]                               # Glint vs Spotlight vs fzf vs Raycast → bench/RESULTS.md
scripts/demo/record.sh                              # re-record docs/demo.gif (sandboxed, no personal files)
```

Debug environment variables:

- `GLINT_DEBUG=1` — log lifecycle and per-search timings to stderr.
- `GLINT_DEBUG_PIN=1` — show the panel *without* keyboard focus or hotkey and never auto-hide (safe for screenshots while you keep working).
- `GLINT_DEBUG_QUERY="saf"` — type a query after launch; `"?question"` asks Claude.
- `GLINT_HOME=/some/dir` — use another folder as "home" for Glint only (config, state, what's indexed); `claude` keeps your real login.
- `GLINT_DEMO=script.txt` — play a scripted demo against the unfocused panel (see `scripts/demo/storyboard.txt`).
- `GLINT_NO_HOTKEY=1` — run without claiming the global shortcut.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how it fits together.

## License

MIT
