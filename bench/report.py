#!/usr/bin/env python3
"""Render bench/run.sh's JSON lines as Markdown (bench/RESULTS.md)."""
import json
import statistics
import sys

rows = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]


def pick(tool, test, q=None):
    for r in rows:
        if r.get("tool") == tool and r.get("test") == test and (q is None or r.get("q") == q):
            return r
    return None


def ms(v):
    if v is None:
        return "—"
    if v == float("inf"):
        return "never"
    if v >= 1000:
        return f"{v / 1000:.1f} s"
    if v >= 10:
        return f"{v:.0f} ms"
    if v < 1:
        return f"{v * 1000:.0f} µs"
    return f"{v:.1f} ms"


def x(a, b):
    if not (a and b) or b == float("inf"):
        return "—"
    r = b / a
    return f"{r:,.0f}×"


m = next((r for r in rows if r.get("test") == "machine"), {})
idx = pick("glint", "index")
paths_note = f" ({idx['paths']:,} paths after exclusions)" if idx else ""
out = []
p = out.append
p("# Benchmarks\n")
p(f"Measured with `bench/run.sh` on {m.get('cpu', '?')} ({m.get('cores', '?')} cores, "
  f"{m.get('mem_gb', '?')} GB), macOS {m.get('macos', '?')}. Corpus: a real {m.get('root', '?')}{paths_note}. "
  "Medians of repeated runs; lower is better.\n")

fdw = pick("fd", "index")
if idx:
    p("## Building the index\n")
    p("| | paths | time |\n|---|---:|---:|")
    p(f"| Glint (parallel walk into memory, at launch) | {idx['paths']:,} | {ms(idx['ms'])} |")
    if fdw:
        p(f"| `fd` (same walk, printing paths) | — | {ms(fdw['ms'])} |")
    p("| Spotlight | — | continuous background indexing by `mds` |\n")

queries = [r["q"] for r in rows if r.get("tool") == "glint" and r.get("test") == "query"]
if queries:
    p("## File search: time to complete results\n")
    p("| query | Glint | Spotlight index | `fzf` on a path list | `fd \\| fzf` (no index) | Glint vs Spotlight |")
    p("|---|---:|---:|---:|---:|---:|")
    speedups, keys_g, keys_s = [], [], []
    for q in queries:
        g, s = pick("glint", "query", q), pick("spotlight", "query", q)
        f, ff = pick("fzf", "query", q), pick("fd+fzf", "query", q)
        if s:
            speedups.append(s["ms"] / g["ms"])
            keys_s.append(s["worst_key_ms"])
        keys_g.append(g["worst_key_ms"])
        p(f"| `{q}` | **{ms(g['ms'])}** | {ms(s and s['ms'])} | {ms(f and f['ms'])} | "
          f"{ms(ff and ff['ms'])} | {x(g['ms'], s and s['ms'])} faster |")
    p("")
    p("While typing, every keystroke is a new query. Slowest keystroke while typing each query, median over queries:\n")
    p("| | Glint | Spotlight index |\n|---|---:|---:|")
    p(f"| slowest keystroke | **{ms(statistics.median(keys_g))}** | "
      f"{ms(statistics.median(keys_s) if keys_s else None)} |\n")
    if speedups:
        p(f"Glint is **{statistics.median(speedups):.0f}× faster** than querying Spotlight's index (median over queries). "
          "Spotlight matches substrings; Glint matches fuzzily (`rdme` finds `README.md`) and still ranks the results.\n")

apps = [r["q"] for r in rows if r.get("tool") == "glint" and r.get("test") == "apps"]
if apps:
    p("## Application search\n")
    p("| query | Glint | Spotlight index | Glint vs Spotlight |\n|---|---:|---:|---:|")
    for q in apps:
        g, s = pick("glint", "apps", q), pick("spotlight", "apps", q)
        p(f"| `{q}` | **{ms(g['ms'])}** | {ms(s and s['ms'])} | {x(g['ms'], s and s['ms'])} faster |")
    p("")

fg, fs = pick("glint", "fresh"), pick("spotlight", "fresh")
if fg or fs:
    p("## Freshness: a new file becomes searchable after\n")
    p("| Glint (FSEvents) | Spotlight |\n|---:|---:|")
    p(f"| **{ms(fg and fg['ms'])}** | {ms(fs and fs['ms'])} |\n")

fp = [r for r in rows if r.get("test") == "footprint"]
if fp:
    p("## Footprint while idle\n")
    p("| | processes | memory | idle CPU | on disk |\n|---|---:|---:|---:|---:|")
    for r in fp:
        name = f"**{r['tool']}**" if r["tool"] == "Glint" else r["tool"]
        disk = f"{r['disk_mb']:.0f} MB" if r.get("disk_mb") is not None else "—"
        p(f"| {name} | {r['processes']} | {r['mem_mb']:.0f} MB | {r['idle_cpu_pct']:.1f}% | {disk} |")
    p("\nMemory is `phys_footprint` (what Activity Monitor shows). Glint's includes its whole file index. "
      "Spotlight's UI process is only the tip: the system indexer (`mds`, `mds_stores`, `mdworker`) runs regardless.\n")

p("## Caveats\n")
p("- The Spotlight column times the Spotlight index queried in-process with `MDQuery`: the "
  "backend of the Spotlight panel and `mdfind` (and, per Raycast's manual, of Raycast's *Search Files*; "
  "a newer Raycast engine may differ). It is a lower bound for those UIs, which also rank, fetch icons "
  "and draw. The Spotlight panel caches some results (apps, recents), so the app-search gap you "
  "*feel* in its UI is smaller than this table shows.")
p("- Raycast exposes no API to time its search, so it appears only in the footprint table.")
p("- `fzf`/`fd` numbers include process start-up; they show what a shell pipeline costs, not the matcher alone.")
p("- Spotlight searches file contents too; Glint (like Raycast's root search) matches names and paths only.")
print("\n".join(out))
