"""Accepts a beat grid against every detected drum transient: python3 accept.py DIR T T0 FIRST_BEAT LAST_BEAT
Writes the result into DIR/grid_drift.json under "acceptance"."""
import json, sys
import numpy as np
d, T, t0, a, b = sys.argv[1], float(sys.argv[2]), float(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5])
hits = np.array([h["t"] for h in json.load(open(f"{d}/beat_data.json"))["hits"]])
grid = t0 + np.arange(a, b) * T
err = np.array([hits[np.argmin(np.abs(hits - g))] - g for g in grid])
ok = np.abs(err) < 0.025
res = {"T": T, "t0": t0, "bpm": 60 / T, "beats": [a, b], "match": float(ok.mean()), "mean_abs_ms": float(np.abs(err[ok]).mean() * 1000), "mean_signed_ms": float(err[ok].mean() * 1000), "drift_ms_over_span": float(np.polyfit(grid[ok], err[ok], 1)[0] * (grid[-1] - grid[0]) * 1000), "missed_beats": [int(a + i) for i in np.where(~ok)[0]]}
g = json.load(open(f"{d}/grid_drift.json")); g["acceptance"] = res
json.dump(g, open(f"{d}/grid_drift.json", "w"), indent=1)
print(res)
