#!/usr/bin/env python3
"""Turn captured panel frames into a captioned GIF (called by record.sh).

    assemble.py <work dir> <out.gif>

Uses only the standard library plus ImageMagick (`magick`) and ffmpeg.
"""
import hashlib
import os
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

work, out = sys.argv[1], sys.argv[2]
frames_dir = os.path.join(work, "frames")
WIDTH = int(os.environ.get("GLINT_DEMO_WIDTH", "960"))  # final GIF width
# Menlo has the ⌘ ⌥ ↩ ⇥ glyphs (SF Mono and JetBrains Mono lack some).
FONTS = ["/System/Library/Fonts/Menlo.ttc", "/System/Library/Fonts/SFNSMono.ttf"]
FONT = next(f for f in FONTS if os.path.exists(f))

frames = []
for line in open(os.path.join(frames_dir, "times.txt")):
    path, t = line.rsplit(" ", 1)
    frames.append([path, float(t)])

marks, end = [], None
for line in open(os.path.join(work, "glint.log"), errors="replace"):
    if line.startswith("DEMO "):
        _, t, text = line.rstrip("\n").split(" ", 2)
        if text == "END":
            end = float(t)
        else:
            marks.append((float(t), text))

# Drop frames before the first caption (launch) and after the end.
start = marks[0][0] - 0.3 if marks else frames[0][1]
frames = [f for f in frames if f[1] >= start and (end is None or f[1] <= end + 0.05)]


def caption(t):
    text = ""
    for mt, m in marks:
        if mt <= t:
            text = m
    return text


def digest(path):
    with open(path, "rb") as fh:
        return hashlib.sha1(fh.read()).hexdigest()


# Merge runs of identical frames (same pixels, same caption).
merged = []
for i, (path, t) in enumerate(frames):
    nxt = frames[i + 1][1] if i + 1 < len(frames) else t + 2.0
    key = (digest(path), caption(t))
    if merged and merged[-1]["key"] == key:
        merged[-1]["dur"] += nxt - t
    else:
        merged.append({"path": path, "t": t, "dur": nxt - t, "key": key})
merged[-1]["dur"] = max(merged[-1]["dur"], 2.0)

sizes = subprocess.run(
    ["magick", "identify", "-format", "%w %h\n"] + [m["path"] for m in merged],
    capture_output=True, text=True, check=True,
).stdout.split("\n")
dims = [tuple(map(int, s.split())) for s in sizes if s.strip()]
W = max(w for w, _ in dims)
H = max(h for _, h in dims)
MARGIN, TOP, BOTTOM = 110, 80, 190
CW, CH = W + 2 * MARGIN, H + TOP + BOTTOM
POINT = max(24, W // 34)

bg = os.path.join(work, "bg.png")
subprocess.run(
    ["magick", "-size", f"{CW}x{CH}", "-define", "gradient:direction=SouthEast",
     "gradient:#2a2740-#0f0f17", bg],
    check=True,
)

out_dir = os.path.join(work, "out")
shutil.rmtree(out_dir, ignore_errors=True)
os.makedirs(out_dir)


def render(i_m):
    i, m = i_m
    dst = os.path.join(out_dir, f"o{i:05d}.png")
    subprocess.run(
        ["magick", bg,
         "(", m["path"], "(", "+clone", "-background", "black", "-shadow", "55x28+0+18", ")",
         "+swap", "-background", "none", "-layers", "merge", "+repage", ")",
         "-gravity", "north", "-geometry", f"+0+{TOP - 28}", "-composite",
         "-gravity", "south", "-font", FONT, "-pointsize", str(POINT), "-fill", "#cdd6f4",
         "-annotate", f"+0+{BOTTOM // 2 - POINT // 2}", m["key"][1],
         "-resize", f"{WIDTH}x", dst],
        check=True,
    )
    return dst


with ThreadPoolExecutor(max_workers=os.cpu_count()) as pool:
    outs = list(pool.map(render, enumerate(merged)))

concat = os.path.join(work, "concat.txt")
with open(concat, "w") as fh:
    for path, m in zip(outs, merged):
        fh.write(f"file '{path}'\nduration {max(m['dur'], 0.02):.3f}\n")
    fh.write(f"file '{outs[-1]}'\n")  # concat demuxer quirk: repeat the last frame

subprocess.run(
    ["ffmpeg", "-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i", concat,
     "-vf", "split[a][b];[a]palettegen=stats_mode=full:max_colors=256[p];"
            "[b][p]paletteuse=dither=sierra2_4a",
     "-fps_mode", "vfr", "-loop", "0", out],
    check=True,
)
print(f"{len(frames)} captures → {len(merged)} frames, {os.path.getsize(out) / 1e6:.1f} MB")
