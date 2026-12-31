#!/usr/bin/env bash
# Glint vs Spotlight vs Raycast vs fd+fzf, on this Mac. Writes
# bench/RESULTS.md (and target/bench/results.jsonl).
#
#   bench/run.sh [root to search]        default: your home folder
#   BENCH_LABEL="Dropbox folder" bench/run.sh /path   label used in the report
#
# What is measured, and how:
# * Search latency: Glint's engine (in-process) vs the Spotlight index
#   queried in-process via MDQuery (what Spotlight, `mdfind` and Raycast's
#   file search sit on), vs `fd | fzf --filter` (no index). Every number
#   waits for complete results and includes fetching the top paths.
# * Freshness: create a file, time until each can find it.
# * Footprint: memory (phys_footprint, what Activity Monitor shows) and idle
#   CPU of the running apps; disk size of each app bundle.
# Raycast has no API to drive its search, so it appears in the footprint
# section only.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT_DIR=${1:-$HOME}
OUT=target/bench
mkdir -p "$OUT"
J=$OUT/results.jsonl
: > "$J"
QUERIES=(readme invoice paper draft rdme "cargo toml" config notes)
APP_QUERIES=(saf term calc xcode sys)

echo "• building"
cargo build --release -q -p glint-core --example compare
scripts/bundle.sh >/dev/null
swiftc -O bench/spotlight.swift -o "$OUT/spotlight" 2>/dev/null
CMP=target/release/examples/compare

echo "• machine"
python3 - "$J" "${BENCH_LABEL:-}" <<'PY'
import json, subprocess, sys
sh = lambda c: subprocess.run(c, shell=True, capture_output=True, text=True).stdout.strip()
print(json.dumps({"test": "machine", "cpu": sh("sysctl -n machdep.cpu.brand_string"),
  "cores": sh("sysctl -n hw.ncpu"), "mem_gb": int(sh("sysctl -n hw.memsize")) // 2**30,
  "macos": sh("sw_vers -productVersion"), "root": sys.argv[2] or "home folder"}), file=open(sys.argv[1], "a"))
PY

echo "• indexing / walking $ROOT_DIR"
$CMP index "$ROOT_DIR" >> "$J"
EX=(-E Library -E node_modules -E target -E .git -E build -E dist -E .cache -E DerivedData -E __pycache__ -E .venv -E venv)
hyperfine -N -w 1 -r 5 --export-json "$OUT/fd.json" "fd . '$ROOT_DIR' ${EX[*]}" >/dev/null 2>&1 \
  && python3 bench/hyperfine_row.py "$OUT/fd.json" fd index >> "$J"

echo "• file search"
$CMP query "$ROOT_DIR" "${QUERIES[@]}" >> "$J"
"$OUT/spotlight" query "$ROOT_DIR" "${QUERIES[@]}" >> "$J"
fd . "$ROOT_DIR" "${EX[@]}" > "$OUT/list.txt"
for q in "${QUERIES[@]}"; do
  hyperfine -N -w 1 -r 5 --export-json "$OUT/h.json" "sh -c \"fd . '$ROOT_DIR' ${EX[*]} | fzf --filter '$q' >/dev/null\"" >/dev/null 2>&1
  python3 bench/hyperfine_row.py "$OUT/h.json" fd+fzf query "$q" >> "$J"
  hyperfine -N -w 1 -r 10 --export-json "$OUT/h.json" "fzf --filter '$q' --input-file '$OUT/list.txt'" >/dev/null 2>&1 \
    || hyperfine -N -w 1 -r 10 --export-json "$OUT/h.json" "sh -c \"fzf --filter '$q' < '$OUT/list.txt' >/dev/null\"" >/dev/null 2>&1
  python3 bench/hyperfine_row.py "$OUT/h.json" fzf query "$q" >> "$J"
done

echo "• app search"
$CMP apps "${APP_QUERIES[@]}" >> "$J"
"$OUT/spotlight" apps "${APP_QUERIES[@]}" >> "$J"

echo "• freshness (temporary folder ~/GlintBenchFresh, removed afterwards)"
FRESH="$HOME/GlintBenchFresh"
mkdir -p "$FRESH"; trap 'rm -rf "$FRESH"' EXIT
sleep 2
$CMP fresh "$FRESH" >> "$J"
"$OUT/spotlight" fresh "$FRESH" >> "$J"

echo "• footprint (launching Glint in the background for 20 s, no hotkey)"
GLINT_NO_HOTKEY=1 target/release/glint --background 2>/dev/null &
GPID=$!
sleep 12
kill -0 "$GPID" 2>/dev/null || { echo "Glint is already running: quit it first (or its footprint would be 0 MB)"; exit 1; }
python3 - "$J" "$GPID" <<'PY'
import json, re, subprocess, sys, time
J, gpid = sys.argv[1], sys.argv[2]
def procs():
    out = subprocess.run(["ps", "-axo", "pid=,comm="], capture_output=True, text=True).stdout
    for line in out.splitlines():
        pid, comm = line.strip().split(" ", 1)
        yield pid, comm
def groups():
    g = {"Glint": [gpid], "Raycast": [], "Spotlight (UI process)": []}
    for pid, comm in procs():
        if "Raycast" in comm: g["Raycast"].append(pid)
        if comm.endswith("/Spotlight.app/Contents/MacOS/Spotlight"): g["Spotlight (UI process)"].append(pid)
    return g
def footprint(pid):
    out = subprocess.run(["footprint", "-p", pid], capture_output=True, text=True).stdout
    m = re.search(r"Footprint: ([\d.]+) (KB|MB|GB)", out)
    if not m: return 0.0
    return float(m.group(1)) * {"KB": 1 / 1024, "MB": 1, "GB": 1024}[m.group(2)]
def cpu_seconds(pid):
    t = subprocess.run(["ps", "-o", "cputime=", "-p", pid], capture_output=True, text=True).stdout.strip()
    if not t: return 0.0
    parts = [float(x) for x in t.replace("-", ":").split(":")]
    s = 0.0
    for p in parts: s = s * 60 + p
    return s
g = groups()
c0 = {k: sum(cpu_seconds(p) for p in v) for k, v in g.items()}
time.sleep(8)
c1 = {k: sum(cpu_seconds(p) for p in v) for k, v in g.items()}
bundles = {"Glint": "target/Glint.app", "Raycast": "/Applications/Raycast.app",
           "Spotlight (UI process)": "/System/Library/CoreServices/Spotlight.app"}
for name, pids in g.items():
    if not pids: continue
    size = subprocess.run(["du", "-sk", bundles[name]], capture_output=True, text=True).stdout.split()
    print(json.dumps({"tool": name, "test": "footprint", "processes": len(pids),
        "mem_mb": round(sum(footprint(p) for p in pids), 1),
        "idle_cpu_pct": round((c1[name] - c0[name]) / 8 * 100, 2),
        "disk_mb": round(int(size[0]) / 1024, 1) if size else None}), file=open(J, "a"))
PY
kill $GPID 2>/dev/null || true

python3 bench/report.py "$J" > bench/RESULTS.md
echo "wrote bench/RESULTS.md"
