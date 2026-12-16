# Benchmarks

Measured with `bench/run.sh` on Apple M2 Max (12 cores, 96 GB), macOS 26.6.2. Corpus: a real Dropbox folder (98,835 paths after exclusions). Medians of repeated runs; lower is better.

## Building the index

| | paths | time |
|---|---:|---:|
| Glint (parallel walk into memory, at launch) | 98,835 | 82 ms |
| `fd` (same walk, printing paths) | — | 76 ms |
| Spotlight | — | continuous background indexing by `mds` |

## File search: time to complete results

| query | Glint | Spotlight index | `fzf` on a path list | `fd \| fzf` (no index) | Glint vs Spotlight |
|---|---:|---:|---:|---:|---:|
| `readme` | **2.2 ms** | 77 ms | 34 ms | 106 ms | 35× faster |
| `invoice` | **1.6 ms** | 73 ms | 17 ms | 84 ms | 45× faster |
| `paper` | **1.9 ms** | 80 ms | 65 ms | 132 ms | 42× faster |
| `draft` | **2.1 ms** | 75 ms | 34 ms | 102 ms | 36× faster |
| `rdme` | **2.2 ms** | 75 ms | 60 ms | 127 ms | 35× faster |
| `cargo toml` | **2.2 ms** | 80 ms | 28 ms | 95 ms | 37× faster |
| `config` | **2.2 ms** | 78 ms | 20 ms | 86 ms | 36× faster |
| `notes` | **2.3 ms** | 78 ms | 85 ms | 156 ms | 34× faster |

While typing, every keystroke is a new query. Slowest keystroke while typing each query, median over queries:

| | Glint | Spotlight index |
|---|---:|---:|
| slowest keystroke | **3.5 ms** | 211 ms |

Glint is **36× faster** than querying Spotlight's index (median over queries). Spotlight matches substrings; Glint matches fuzzily (`rdme` finds `README.md`) and still ranks the results.

## Application search

| query | Glint | Spotlight index | Glint vs Spotlight |
|---|---:|---:|---:|
| `saf` | **68 µs** | 247 ms | 3,634× faster |
| `term` | **70 µs** | 241 ms | 3,450× faster |
| `calc` | **43 µs** | 255 ms | 5,920× faster |
| `xcode` | **40 µs** | 220 ms | 5,509× faster |
| `sys` | **54 µs** | 257 ms | 4,764× faster |

## Freshness: a new file becomes searchable after

| Glint (FSEvents) | Spotlight |
|---:|---:|
| **13 ms** | 1.7 s |

## Footprint while idle

| | processes | memory | idle CPU | on disk |
|---|---:|---:|---:|---:|
| **Glint** | 1 | 36 MB | 0.0% | 2 MB |
| Raycast | 4 | 218 MB | 0.6% | 281 MB |
| Spotlight (UI process) | 1 | 84 MB | 0.1% | 5 MB |

Memory is `phys_footprint` (what Activity Monitor shows). Glint's includes its whole file index. Spotlight's UI process is only the tip: the system indexer (`mds`, `mds_stores`, `mdworker`) runs regardless.

## Caveats

- The Spotlight column times the Spotlight index queried in-process with `MDQuery`: the backend of the Spotlight panel and `mdfind` (and, per Raycast's manual, of Raycast's *Search Files*; a newer Raycast engine may differ). It is a lower bound for those UIs, which also rank, fetch icons and draw. The Spotlight panel caches some results (apps, recents), so the app-search gap you *feel* in its UI is smaller than this table shows.
- Raycast exposes no API to time its search, so it appears only in the footprint table.
- `fzf`/`fd` numbers include process start-up; they show what a shell pipeline costs, not the matcher alone.
- Spotlight searches file contents too; Glint (like Raycast's root search) matches names and paths only.
