#!/usr/bin/env bash
# Record docs/demo.gif: plays storyboard.txt in a sandboxed home folder (so
# no personal files appear), captures the panel window frame by frame, and
# assembles a GIF with captions.
#
#   scripts/demo/record.sh [out.gif]
#
# Needs: ffmpeg, ImageMagick (`magick`), Screen Recording permission for
# your terminal. The panel never takes keyboard focus while recording.
set -euo pipefail
cd "$(dirname "$0")/../.."
ROOT=$PWD
OUT=${1:-$ROOT/docs/demo.gif}
WORK=${GLINT_DEMO_WORK:-$(mktemp -d -t glint-demo)}
H=$WORK/home
FRAMES=$WORK/frames
rm -rf "$H" "$FRAMES"; mkdir -p "$H" "$FRAMES"

# --- a believable home folder -------------------------------------------
mk() { mkdir -p "$(dirname "$H/$1")"; : > "$H/$1"; }
for f in \
  "Documents/Quarterly Report Q3.pdf" "Documents/Quarterly Review Notes.md" "Documents/Budget 2026.xlsx" \
  "Documents/Resume.pdf" "Documents/Meeting Notes/2026-12-01 standup.md" "Documents/Meeting Notes/2026-12-08 planning.md" \
  "Documents/Taxes/2025 Return.pdf" "Documents/Lease Agreement.pdf" \
  "Projects/thesis/ch1-introduction.tex" "Projects/thesis/ch2-related-work.tex" "Projects/thesis/ch3-method.tex" \
  "Projects/thesis/ch4-results.tex" "Projects/thesis/references.bib" "Projects/thesis/figures/ch2-overview.pdf" \
  "Projects/thesis/figures/ch4-ablation.png" "Projects/thesis/main.tex" \
  "Projects/webapp/README.md" "Projects/webapp/package.json" "Projects/webapp/src/App.tsx" "Projects/webapp/src/routes.ts" \
  "Projects/cli-tool/Cargo.toml" "Projects/cli-tool/src/main.rs" "Projects/cli-tool/README.md" \
  "Downloads/quarterly-report-draft.docx" "Downloads/IMG_2041.HEIC" "Downloads/ghostty-1.2.dmg" "Downloads/dataset.csv" \
  "Desktop/Screenshot 2026-12-15 at 09.41.12.png" "Desktop/todo.txt" \
  "Pictures/Trips/Kyoto/IMG_0042.jpg" "Music/Playlists/focus.m3u" ; do mk "$f"; done
for i in $(seq 1 400); do mk "Archive/$((i % 20))/notes-$i.md"; done
G() { git -C "$H/Projects/cli-tool" -c user.name=demo -c user.email=demo@example.com "$@"; }
G init -q && G add -A && G commit -qm "Initial skeleton"
for msg in "Parse config flags" "Add --json output" "Fix off-by-one in pager"; do
  echo "// $msg" >> "$H/Projects/cli-tool/src/main.rs"; G commit -qam "$msg"
done

mkdir -p "$H/.config/glint" "$H/.config/ghostty"
# Keep the user's terminal look (colors + font), nothing else.
grep -E '^\s*(theme|font-family|font-size)\s*=' "$HOME/.config/ghostty/config" > "$H/.config/ghostty/config" 2>/dev/null || true
CLAUDE_BIN=$(command -v claude || true)
cat > "$H/.config/glint/config.toml" <<CFG
[files]
roots = ["~"]
import_zoxide = false
include_dropbox = false
[claude]
binary = "$CLAUDE_BIN"
model = "${GLINT_DEMO_MODEL:-sonnet}"
cwd = "~/Projects/cli-tool"
append_system_prompt = "Answer directly from knowledge without using tools, in at most 6 short lines, with commands in a code block."
[appearance]
opacity = 1.0
CFG

# --- build helpers ---------------------------------------------------------
cargo build --release -q -p glint-app
mkdir -p target/demo
swiftc -O scripts/demo/winid.swift -o target/demo/winid 2>/dev/null

# --- play + capture --------------------------------------------------------
# GLINT_HOME sandboxes Glint only; `claude` still runs with your real login.
GLINT_HOME=$H GLINT_DEMO="$ROOT/scripts/demo/storyboard.txt" \
  "$ROOT/target/release/glint" 2> "$WORK/glint.log" &
PID=$!
WID=""
for _ in $(seq 1 100); do WID=$(target/demo/winid glint || true); [ -n "$WID" ] && break; sleep 0.05; done
[ -n "$WID" ] || { echo "panel window not found"; kill $PID; exit 1; }
n=0
: > "$FRAMES/times.txt"
while kill -0 $PID 2>/dev/null; do
  f=$(printf "%s/f%05d.png" "$FRAMES" $n)
  t=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')   # when the capture starts
  if screencapture -x -o -l"$WID" "$f" 2>/dev/null; then
    echo "$f $t" >> "$FRAMES/times.txt"; n=$((n + 1))
  fi
done
echo "captured $n frames"
python3 "$ROOT/scripts/demo/assemble.py" "$WORK" "$OUT"
echo "wrote $OUT"
