"""Where a rendered film hangs: uv run --with numpy --python 3.11 hangs.py FILM.mp4 [THRESHOLD] [SHOT=FROM ...]
Mean absolute difference between consecutive frames (320x180 grey, 0-255). Lists every run longer
than 0.5 s in which that difference stays under THRESHOLD (default 0.25: slower than a slow drift),
with its timecode and, given shot starts as NAME=FRAME, its shot."""
import subprocess, sys
import numpy as np
path = sys.argv[1]
thr = float(sys.argv[2]) if len(sys.argv) > 2 and "=" not in sys.argv[2] else 0.25
shots = sorted(((int(a.split("=")[1]), a.split("=")[0]) for a in sys.argv[2:] if "=" in a))
W, H, FPS = 320, 180, 30
raw = subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-vf", f"scale={W}:{H},format=gray", "-f", "rawvideo", "-"], capture_output=True, check=True).stdout
f = np.frombuffer(raw, dtype=np.uint8).reshape(-1, H, W).astype(np.float32)
d = np.abs(np.diff(f, axis=0)).mean(axis=(1, 2))
shot = lambda n: next((name for at, name in reversed(shots) if n >= at), "")
runs, start = [], None
for i, v in enumerate(list(d) + [9.0]):
    if v < thr and start is None: start = i
    if v >= thr and start is not None:
        if i - start > 15: runs.append((start, i))
        start = None
print(f"{path.split('/')[-1]}: {len(f)} frames, {len(f) / FPS:.1f} s; frame-to-frame difference median {np.median(d):.2f}, threshold {thr}")
total = 0
for a, b in runs:
    total += b - a
    print(f"  {a / FPS:6.2f}-{b / FPS:6.2f} s  {(b - a) / FPS:4.1f} s  frames {a}-{b}  mean {d[a:b].mean():.3f}  {shot(a)}")
print(f"  {len(runs)} runs over 0.5 s, {total / FPS:.1f} s in all; longest {max((b - a for a, b in runs), default=0) / FPS:.1f} s")
