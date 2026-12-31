#!/usr/bin/env bash
# Glint vs Raycast, end to end: hotkey-to-panel and keystroke-to-results
# latency measured from the screen, plus result quality via OCR.
#
#   bench/ui/run.sh            writes bench/UI-RESULTS.md
#
# THIS TYPES INTO YOUR MAC for ~7 minutes. Start it, then don't touch the
# keyboard or mouse; moving the mouse stops it. Needs Accessibility and
# Screen Recording permission for your terminal, Raycast on ⌘Space and
# Glint free to take ⌥Space.
set -euo pipefail
cd "$(dirname "$0")/../.."
OUT=target/bench/ui.jsonl
REPS=${REPS:-3}
APPS="saf,term,calc,sys set,ghost"
APP_TARGETS="Safari,Terminal,Calculator,System Settings,Ghostty"
# Sample files with known names: each query should find its target.
FILES="itinerary,itinerery,hpsweep,sweep results,acme invoice,qrep"
FILE_TARGETS="Itinerary,Itinerary,Hyperparameter,Hyperparameter,ACME,Quarterly Report"
SAMPLE="$HOME/GlintBench"

swiftc -O bench/ui/uibench.swift -o target/bench/uibench 2>/dev/null
cargo build --release -q -p glint-app

mkdir -p "$SAMPLE"
for f in "Kyoto Trip Itinerary 2026.docx" "Hyperparameter Sweep Results.csv" "Invoice ACME 0423.pdf" \
         "Quarterly Report Q3 2026.pdf"; do : > "$SAMPLE/$f"; done
cleanup() { rm -rf "$SAMPLE"; [ -n "${GPID:-}" ] && kill "$GPID" 2>/dev/null || true; }
trap cleanup EXIT
echo "waiting for Spotlight to index the sample files…"
for _ in $(seq 1 60); do [ "$(mdfind -onlyin "$SAMPLE" 'kMDItemFSName == "*ACME*"' 2>/dev/null | wc -l)" -ge 1 ] && break; sleep 1; done

target/release/glint --background 2> target/bench/glint-ui.log &
GPID=$!
sleep 3
kill -0 "$GPID" 2>/dev/null || { echo "Glint is already running: quit it first, this measures the one built here"; exit 1; }

osascript -e 'display notification "Glint vs Raycast benchmark is typing for ~7 minutes. Move the mouse to stop it." with title "Glint benchmark"' || true
echo "starting in 10 s — hands off the keyboard and mouse (moving the mouse stops the run)"
sleep 10

: > "$OUT"
B=target/bench/uibench
$B glint   root  "$APPS"  "$REPS" "$OUT" "$APP_TARGETS"
$B raycast root  "$APPS"  "$REPS" "$OUT" "$APP_TARGETS"
$B glint   root  "$FILES" "$REPS" "$OUT" "$FILE_TARGETS"
$B raycast files "$FILES" "$REPS" "$OUT" "$FILE_TARGETS"

python3 - "$GPID" >> "$OUT" <<'PY'
import json, re, subprocess, sys
def fp(pid):
    out = subprocess.run(["footprint", "-p", pid], capture_output=True, text=True).stdout
    m = re.search(r"Footprint: ([\d.]+) (KB|MB|GB)", out)
    return float(m.group(1)) * {"KB": 1/1024, "MB": 1, "GB": 1024}[m.group(2)] if m else 0
ps = subprocess.run(["ps", "-axo", "pid=,comm="], capture_output=True, text=True).stdout.splitlines()
ray = [l.split(None, 1)[0] for l in ps if "Raycast" in l]
print(json.dumps({"footprint_after": {"glint": round(fp(sys.argv[1]), 1), "raycast": round(sum(fp(p) for p in ray), 1)}}))
PY
python3 bench/ui/report.py "$OUT" > bench/UI-RESULTS.md
echo "wrote bench/UI-RESULTS.md"
