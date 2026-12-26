# Ranking scenarios

Plain-text checks of what Glint puts first, one per line. Two ways to run them:

| | what it searches | command |
|---|---|---|
| **Suite** (`*.rank` here) | a synthetic home folder and app list the file describes; deterministic, runs in CI | `cargo test -p glint-core --test ranking -- --nocapture` |
| **On your Mac** (`mac/*.rank`, your `*.local.rank`) | your apps, app usage and indexed folders | `cargo run --release -p glint-core --example rankcheck -- [--with-history] [FILE.rank...]` |

`rankcheck` starts from a blank history (what a new user sees) unless you
pass `--with-history`, and never writes anything. Files named `*.local.rank`
are git-ignored: keep queries about your own files there.

When you fix a ranking bug, add the query that exposed it here first.

## Format

```text
# comment
query => expectation        # trailing comment
~ query => expectation      # known limitation: reported, doesn't fail
```

The query is trimmed. Expectations:

| expectation | passes when |
|---|---|
| `app:Safari` | the first result is the app Safari |
| `app:Safari \| app:Slack` | the first result is either |
| `top3 file:notes.md` | it is within the first 3 results |
| `best file:notes.md` | it is the first *file* (results are grouped by kind) |
| `app:Terminal before file:term.rs` | Terminal is shown above `term.rs` (or `term.rs` not at all) |
| `not cmd:Log Out` | Log Out is not the first result |
| `no calc` | nothing of that kind is shown |

A target is `kind:Title`, where the kind is one of `app`, `file`, `folder`,
`cmd`, `setting`, `calc`, `web`, `site` or `claude`. Titles are case-insensitive. `*` matches
any title, and `@text` also requires the path to contain `text`
(`file:README.md@webapp`).

Steps that change state, in order:

| step | effect |
|---|---|
| `@pick t => app:Terminal` | search `t` and pick Terminal, as if you pressed ↩ on it; fails if it isn't shown |
| `@pick t => app:Terminal x3 ago 30d` | three times, the last one 30 days ago |
| `@visit Projects/research x10` | open a path (relative to home) 10 times (frecency) |
| `@forget` | clear learned picks and frecency |

Fixture lines (suite only, ignored by `rankcheck`):

| line | creates |
|---|---|
| `+file Documents/Budget 2026.xlsx` | an empty file, and its folders |
| `+dir Documents/Empty` | a folder |
| `+app Safari uses=2000 days=0` | an app, used 2000 times, last today (macOS's `kMDItemUseCount` / `kMDItemLastUsedDate`); no `uses` means never used |
| `+site bfss https://example.edu/bfss` | a favorite site (`[sites]` in the config) |
| `+bookmark Canvas https://canvas.example.edu` | a favorite in your browser |
