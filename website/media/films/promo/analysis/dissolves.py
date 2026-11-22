"""Where a capture changes: uv run --with numpy --python 3.11 dissolves.py CLIP.mp4 [THRESHOLD]
Prints runs of frames that differ from the frame before. A native iPhone capture is a sequence of
still states joined by short cross-fades: each run [a, b] goes into the capture's `dissolves`
(kit/captures.ts) so no frame of a film shows two states at once. For web and terminal clips
the runs show when something happens (seconds = frame / 30)."""
import subprocess, sys
import numpy as np
path = sys.argv[1]; thr = float(sys.argv[2]) if len(sys.argv) > 2 else 0.25
W, H = 160, 240
raw = subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-vf", f"scale={W}:{H},format=gray", "-f", "rawvideo", "-"], capture_output=True, check=True).stdout
f = np.frombuffer(raw, dtype=np.uint8).reshape(-1, H, W).astype(np.float32)
d = np.abs(f[1:] - f[:-1]).mean(axis=(1, 2))
runs, start = [], None
for i, v in enumerate(d, start=1):  # d[i-1] is the change arriving at frame i
    if v > thr and start is None: start = i - 1
    if v <= thr and start is not None: runs.append([start, i - 1]); start = None
if start is not None: runs.append([start, len(f) - 1])
print(len(f), "frames")
print("dissolves:", runs)
print("seconds:", [[round(a / 30, 2), round(b / 30, 2)] for a, b in runs])
