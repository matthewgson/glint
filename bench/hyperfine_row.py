#!/usr/bin/env python3
"""hyperfine_row.py <export.json> <tool> <test> [query]: one JSON result line
with the median wall time in ms (handles hyperfine 1.x and 2.x exports)."""
import json
import sys

r = json.load(open(sys.argv[1]))["results"][0]
if "median" in r:
    med = r["median"]
else:
    med = r["summary"]["time_wall_clock"]["median"]
row = {"tool": sys.argv[2], "test": sys.argv[3], "ms": med * 1e3}
if len(sys.argv) > 4:
    row["q"] = sys.argv[4]
print(json.dumps(row))
