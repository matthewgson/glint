#!/usr/bin/env python3
"""Summarise bench/ui/run.sh output (no OCR text is published, only ranks)."""
import json
import statistics as st
import sys

rows = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
trials = [r for r in rows if "launcher" in r and not r.get("open_failed")]
failed = [r for r in rows if r.get("open_failed")]
foot = next((r["footprint_after"] for r in rows if "footprint_after" in r), None)


def med(v):
    return st.median(v) if v else None


def p90(v):
    return sorted(v)[int(0.9 * (len(v) - 1))] if v else None


def f(v):
    return "—" if v is None else f"{v:.0f} ms"


def group(launcher, mode_kind):
    return [t for t in trials if t["launcher"] == launcher and
            ((mode_kind == "apps" and t["q"] in APPS) or (mode_kind == "files" and t["q"] not in APPS))]


APPS = {"saf", "term", "calc", "sys set", "ghost"}
out = ["# Glint vs Raycast, end to end\n",
       "Measured with `bench/ui/run.sh`: real key events, screen recorded with ScreenCaptureKit at the "
       "display's refresh rate (120 Hz built-in display, so ±8 ms), timed from posting the event to the "
       "display timestamp of the frame that changed. A blinking caret is ignored. Keystrokes are spaced "
       "400 ms apart so each one's effect can be seen on its own. Medians over every keystroke of every "
       "run; lower is better.\n"]
for kind, title, rmode in [("apps", "Applications (both apps' main search)", "root search"),
                           ("files", "Files (Glint's main search vs Raycast's *Search Files*)", "Search Files")]:
    out.append(f"## {title}\n")
    out.append("| | hotkey → panel drawn | keystroke → text drawn | keystroke → results settled | after last key: final results | target found | target is first |")
    out.append("|---|---:|---:|---:|---:|---:|---:|")
    for launcher in ["glint", "raycast"]:
        g = group(launcher, kind)
        if not g:
            continue
        opens = [t["open_first_ms"] for t in g if "open_first_ms" in t]
        echo = [k["echo_ms"] for t in g for k in t["keys"] if k["echo_ms"] >= 0]
        settle = [k["settle_ms"] for t in g for k in t["keys"][:-1] if k["settle_ms"] >= 0]
        final = [t["keys"][-1]["settle_ms"] for t in g if t["keys"] and t["keys"][-1]["settle_ms"] >= 0]
        ranked = [t for t in g if "target_line" in t]
        found = sum(t["target_line"] > 0 for t in ranked)
        first = sum(t["target_line"] == 1 for t in ranked)
        name = "**Glint**" if launcher == "glint" else ("Raycast" if kind == "apps" else "Raycast (Search Files)")
        open_cell = f(med(opens)) if not (launcher == "raycast" and kind == "files") else "n/a (deeplink)"
        out.append(f"| {name} | {open_cell} | {f(med(echo))} | {f(med(settle))} | {f(med(final))} | "
                   f"{found}/{len(ranked)} | {first}/{len(ranked)} |")
    out.append("")
    qs = sorted({t["q"] for t in trials if (t["q"] in APPS) == (kind == "apps")}, key=lambda q: q)
    out.append("Per query (final results after the last keystroke, median; ① = target listed first, ✓ = listed, ✗ = not on screen):\n")
    out.append("| query | Glint | Raycast |\n|---|---:|---:|")
    for q in qs:
        cells = []
        for launcher in ["glint", "raycast"]:
            g = [t for t in trials if t["launcher"] == launcher and t["q"] == q]
            if not g:
                cells.append("—"); continue
            last = [t["keys"][-1]["settle_ms"] for t in g if t["keys"] and t["keys"][-1]["settle_ms"] >= 0]
            lines = [t.get("target_line", -1) for t in g]
            mark = "①" if lines and st.mode(lines) == 1 else ("✓" if lines and st.mode(lines) > 0 else "✗")
            cells.append(f"{f(med(last))} {mark}")
        out.append(f"| `{q}` | {cells[0]} | {cells[1]} |")
    out.append("")
if foot:
    out.append("## Memory after the session\n")
    out.append(f"| Glint | Raycast |\n|---:|---:|\n| **{foot['glint']:.0f} MB** | {foot['raycast']:.0f} MB |\n")
out.append("## Notes\n")
out.append("- \"Text drawn\" is the first changed frame after a keystroke (the typed letter). \"Results settled\" is "
           "the last frame that changed within 400 ms of it, so it includes any animation an app plays. After the "
           "last keystroke the window is 1.5 s, so results that arrive late still count.")
out.append("- \"Hotkey → panel drawn\" is the first frame showing the panel. Glint's search field then shows macOS's "
           "input-source bubble ~0.6 s later, which is not counted as drawing.")
if failed:
    out.append(f"- {len(failed)} trial(s) where the panel did not open were skipped.")
out.append("- Raycast lists files only inside its *Search Files* command (opened by typing its name in Raycast, as a user would), while "
           "Glint mixes files into its main search; each is timed where a user would search.")
out.append("- Target detection uses on-device OCR of the final frame; ranks count result rows, skipping section headers.")
out.append("- Sample files are created in `~/GlintBench` for the run and deleted afterwards.")
print("\n".join(out))
