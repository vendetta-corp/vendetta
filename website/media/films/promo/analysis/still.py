"""Stretches of a rendered film where nothing moves: uv run --with numpy --python 3.11 still.py FILM.mp4 [THRESHOLD]
Compares frames 15 apart (mean absolute difference of a small grey copy, 0-255) and lists every
stretch of 1.5 s or more where the difference stays under THRESHOLD (default 0.6)."""
import subprocess, sys
import numpy as np
path = sys.argv[1]; thr = float(sys.argv[2]) if len(sys.argv) > 2 else 0.6
W, H = 192, 192
raw = subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-vf", f"scale={W}:{H},format=gray", "-f", "rawvideo", "-"], capture_output=True, check=True).stdout
f = np.frombuffer(raw, dtype=np.uint8).reshape(-1, H, W).astype(np.float32)
d = np.abs(f[15:] - f[:-15]).mean(axis=(1, 2))
runs, start = [], None
for i, v in enumerate(d):
    if v < thr and start is None: start = i
    if v >= thr and start is not None:
        if i - start + 15 >= 45: runs.append((start, i + 15))
        start = None
if start is not None and len(d) - start + 15 >= 45: runs.append((start, len(f) - 1))
print(f"{len(f)} frames; difference 15 frames apart: min {d.min():.2f}, median {np.median(d):.2f}")
print("lowest second by second:", " ".join(f"{d[i:i + 30].min():.1f}" for i in range(0, len(d), 30)))
print("still for 1.5 s or more:", [f"{a / 30:.1f}-{b / 30:.1f} s" for a, b in runs] or "none")
