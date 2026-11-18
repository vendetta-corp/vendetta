"""Measures a render's sound against its picture: uv run --with librosa --with scipy --python 3.11 sync.py RENDER.mp4 PUBLIC_DIR PLAN.json OUT.json

PLAN.json (written by `bun promo/render.ts --plan`) lists the designed cuts, the beat grid, and where
each sound was placed. Reports the sound track's offset from the bed and from sharp effects (normalised
cross-correlation), the beat grid refitted on the render's own audio, and each cut's distance from the
nearest measured beat, in frames.
"""
import json, subprocess, sys
import numpy as np, librosa
from scipy.signal import butter, sosfilt, correlate

render, public, plan_path, out = sys.argv[1:5]
plan = json.load(open(plan_path))
FPS, SR = plan["fps"], 48000

def load(path):
    raw = subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-vn", "-ac", "1", "-ar", str(SR), "-f", "f32le", "-"], capture_output=True, check=True).stdout
    return np.frombuffer(raw, dtype=np.float32)

y = load(render)

def offset(ref, around, span):
    """Seconds by which `ref` (expected to start at `around`) sits later in the render."""
    a = max(0, int((around - span) * SR)); b = min(len(y), int((around + span) * SR) + len(ref))
    seg = y[a:b]
    c = correlate(seg, ref, mode="valid")
    k = int(np.argmax(np.abs(c)))
    norm = np.sqrt((ref ** 2).sum() * (seg[k:k + len(ref)] ** 2).sum()) + 1e-12
    return (a + k) / SR - around, float(abs(c[k]) / norm)

import datetime
res = {"render": render.split("/")[-1], "measured_on": datetime.date.today().isoformat(), "pipeline": plan.get("pipeline"), "fps": FPS, "probes": []}
if plan.get("bed"):
    bed = load(f"{public}/{plan['bed']}")
    start = plan.get("bed_start", 30.0)  # a stretch of full mix
    off, score = offset(bed[int(start * SR):int((start + 6) * SR)], start, 0.25)
    res["bed"] = {"offset_ms": off * 1000, "offset_frames": off * FPS, "score": score}
for p in plan["probes"]:
    ref = load(f"{public}/{p['file']}")
    off, score = offset(ref, p["from_frame"] / FPS, 0.2)
    res["probes"].append({"what": p["what"], "file": p["file"], "offset_ms": off * 1000, "offset_frames": off * FPS, "score": score})

# The beat grid, refitted on the render's own audio (kick band), and each cut against it.
sos = butter(4, [40, 160], btype="band", fs=SR, output="sos")
env = librosa.onset.onset_strength(y=sosfilt(sos, y), sr=SR, hop_length=128)
times = librosa.times_like(env, sr=SR, hop_length=128)
idx = librosa.onset.onset_detect(onset_envelope=env, sr=SR, hop_length=128, backtrack=False, delta=0.12)
kicks = times[idx][env[idx] > 0.25 * env.max()]
T = plan["beat"]
n = np.round((kicks - plan["beat0"]) / T)
r = kicks - (plan["beat0"] + n * T)
ok = np.abs(r) < 0.05
(T2, t02), *_ = np.linalg.lstsq(np.vstack([n[ok], np.ones(ok.sum())]).T, kicks[ok], rcond=None)
res["grid"] = {"designed": {"T": T, "beat0": plan["beat0"]}, "measured": {"T": float(T2), "beat0": float(t02), "bpm": 60 / float(T2), "kicks_used": int(ok.sum()), "mean_residual_ms": float(np.abs(kicks[ok] - (t02 + n[ok] * T2)).mean() * 1000)}}
cuts = []
for c in plan["cuts"]:
    t = c["frame"] / FPS
    beat = round((t - t02) / T2)
    measured = t02 + beat * T2
    cuts.append({"what": c["what"], "frame": c["frame"], "beat": c["beat"], "error_frames_vs_grid": (t - measured) * FPS})
res["cuts"] = cuts
errs = np.array([abs(c["error_frames_vs_grid"]) for c in cuts])
res["summary"] = {"max_abs_cut_error_frames": float(errs.max()), "mean_abs_cut_error_frames": float(errs.mean())}
stereo = np.frombuffer(subprocess.run(["ffmpeg", "-v", "error", "-i", render, "-vn", "-ac", "2", "-ar", str(SR), "-f", "f32le", "-"], capture_output=True, check=True).stdout, dtype=np.float32)
peak = float(np.abs(stereo).max())
res["level"] = {"sample_peak_dbfs_per_channel": 20 * np.log10(peak + 1e-12), "mono_sum_peak_dbfs": float(20 * np.log10(np.abs(y).max() + 1e-12)), "rms_dbfs": float(20 * np.log10(np.sqrt((y ** 2).mean()) + 1e-12))}
json.dump(res, open(out, "w"), indent=1)
print(json.dumps({k: res[k] for k in ("bed", "grid", "summary", "level") if k in res}, indent=1))
for p in res["probes"]:
    print(f"  {p['what'][:44]:44s} {p['offset_frames']:+.2f} f  score {p['score']:.2f}")
for c in cuts:
    print(f"  cut {c['what']:22s} f{c['frame']:5d} beat {c['beat']:6.1f}  {c['error_frames_vs_grid']:+.2f} f")
