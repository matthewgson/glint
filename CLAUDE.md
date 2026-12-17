# Glint — notes for Claude

Rust workspace: `crates/glint-core` (engine, testable) + `crates/glint-app` (AppKit via objc2 0.6 / objc2-app-kit 0.3). See docs/ARCHITECTURE.md.

- Test: `cargo test --workspace`. Benchmark: `cargo run --release -p glint-core --example bench -- [root] [queries…]`.
- Ranking changes: add the query that exposed the bug to `crates/glint-core/tests/ranking/general.rank` (format in that folder's README) before fixing it; check on the real machine with `cargo run --release -p glint-core --example rankcheck`. Never commit `*.local.rank` (personal file names).
- Head-to-head benchmark: `bench/run.sh [folder]` → `bench/RESULTS.md`. It times the Spotlight index, fzf, and Raycast's footprint. Don't edit the numbers in README.md by hand; re-run the benchmark.
- Demo GIF: `scripts/demo/record.sh` (sandboxed via `GLINT_HOME`, scripted via `GLINT_DEMO`; the panel never takes focus). Never record against the real home folder: the GIF is public.
- Bundle: `scripts/bundle.sh [--install]`.
- `target/` lives in Dropbox and is marked `com.dropbox.ignored`; if it is ever deleted, re-run `xattr -w com.dropbox.ignored 1 target` after recreating it.

## Testing the UI without disturbing the user

The panel is a non-activating key panel: when shown normally it **takes the user's keystrokes** from whatever app they're in. Never launch it normally for automated checks while the user is working. Use passive mode:

```sh
GLINT_DEBUG=1 GLINT_DEBUG_PIN=1 GLINT_DEBUG_QUERY="saf" target/debug/glint
```

`GLINT_DEBUG_PIN` shows the panel without focus or hotkey and never auto-hides. Capture just its window with `screencapture -x -o -l<windowid>` (window id via `CGWindowListCopyWindowInfo`, owner "glint"). Stop only the instance you started.

## objc2 gotchas seen here

- `define_class!` uses `#[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]`; init via `msg_send![super(Self::alloc(mtm).set_ivars(..)), initWith…]`.
- Views don't clip to bounds by default since macOS 14: call `setClipsToBounds(true)`.
- objc2 checks message encodings in debug builds; avoid passing raw `CGColorRef` via `msg_send!` (use `NSBox` custom fill/border instead of layer colors).

## Releasing (Homebrew)

The formula lives in github.com/matthewgson/homebrew-tap (`Formula/glint.rb`); it
builds with `scripts/bundle.sh`. For a new version:

1. Bump `version` in `Cargo.toml`, commit, tag `vX.Y.Z`, push the tag, `gh release create vX.Y.Z`.
2. In the tap: set `url` to the new tag tarball and `sha256` to
   `curl -sL <url> | shasum -a 256`; remove the old `bottle do` block.
3. Bottle (Apple silicon): `brew install --build-bottle matthewgson/tap/glint`,
   `brew bottle --json --root-url=https://github.com/matthewgson/homebrew-tap/releases/download/glint-X.Y.Z matthewgson/tap/glint`,
   upload the bottle renamed to the JSON's `filename` with
   `gh release create glint-X.Y.Z -R matthewgson/homebrew-tap`, then
   `brew bottle --merge --write --no-commit <json>` in the tap, commit, push.
4. Check as a user would: `brew uninstall glint; brew untap matthewgson/tap; brew install matthewgson/tap/glint`
   (pours in seconds, no `rust` installed). Run brew from `~`: untapping deletes the tap folder.

Test `glint setup` only under `GLINT_HOME=<scratch>`: it then uses a scratch
shortcuts file and doesn't touch launchd. Without it, it changes the real
Spotlight shortcut and login items.

