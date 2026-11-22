"""Beat grid of a music track: uv run --with librosa --with scipy --python 3.11 beats.py TRACK.mp3 OUT_DIR [START_SECONDS]

Fits an even grid to the detected beats, scores the 0.5x/1x/2x candidates against the
kick transients, classifies kick/snare/hihat hits, and writes beat_data.json and
grid_drift.json (times in float seconds).
"""
import json, sys
import numpy as np, librosa
from scipy.signal import butter, sosfilt

path, out = sys.argv[1], sys.argv[2]
y, sr = librosa.load(path, sr=None, mono=True)
dur = len(y) / sr
_, perc = librosa.effects.hpss(y)
tempo, beats = librosa.beat.beat_track(y=perc, sr=sr, tightness=400, units="time")
i = np.arange(len(beats))
(T, t0), *_ = np.linalg.lstsq(np.vstack([i, np.ones_like(i)]).T, beats, rcond=None)

def band_env(lo, hi):
    sos = butter(4, [lo, hi], btype="band", fs=sr, output="sos")
    env = librosa.onset.onset_strength(y=sosfilt(sos, perc), sr=sr, hop_length=256)
    return env, librosa.times_like(env, sr=sr, hop_length=256)

def onsets(lo, hi):
    env, times = band_env(lo, hi)
    idx = librosa.onset.onset_detect(onset_envelope=env, sr=sr, hop_length=256, backtrack=False, delta=0.12)
    return times[idx], env[idx] / (env.max() or 1)

kick_t, kick_s = onsets(40, 160)
snare_t, snare_s = onsets(1000, 3000)
hat_t, hat_s = onsets(6000, 14000)
strong_kicks = kick_t[kick_s > 0.25]

def score(period, phase):
    n = np.arange(int((dur - phase) / period))
    grid = phase + n * period
    d = np.array([strong_kicks[np.argmin(np.abs(strong_kicks - g))] - g for g in grid])
    hit = np.abs(d) < 0.035
    slope = np.polyfit(grid[hit], d[hit], 1)[0] if hit.sum() > 4 else 0.0
    return {"period": period, "bpm": 60 / period, "phase": phase, "match": float(hit.mean()), "mean_abs_ms": float(np.abs(d[hit]).mean() * 1000) if hit.any() else None, "drift_ms_total": float(slope * dur * 1000)}

# refine the phase against the kicks themselves (median residual), then score candidates
def refine(period, phase):
    n = np.round((strong_kicks - phase) / period)
    r = strong_kicks - (phase + n * period)
    r = r[np.abs(r) < 0.05]
    return phase + (float(np.median(r)) if len(r) else 0.0)

cands = {}
for name, mul in (("0.5x", 2.0), ("1x", 1.0), ("2x", 0.5)):
    p = T * mul
    ph = refine(p, t0 % p)
    cands[name] = score(p, ph)
# a refit of the 1x period on kicks only, to remove drift
n = np.round((strong_kicks - cands["1x"]["phase"]) / T)
ok = np.abs(strong_kicks - (cands["1x"]["phase"] + n * T)) < 0.04
(T2, t02), *_ = np.linalg.lstsq(np.vstack([n[ok], np.ones(ok.sum())]).T, strong_kicks[ok], rcond=None)
cands["1x-kickfit"] = score(float(T2), float(t02) % float(T2))
win = max(cands, key=lambda k: (round(cands[k]["match"], 2), -abs(cands[k]["drift_ms_total"])))
W = cands[win]
rms = librosa.feature.rms(y=y, frame_length=4096, hop_length=2048)[0]
rms_t = librosa.times_like(rms, sr=sr, hop_length=2048)
grid = W["phase"] + np.arange(int((dur - W["phase"]) / W["period"])) * W["period"]
kenv, ktimes = band_env(40, 160)
beat_kick = [float(kenv[max(0, np.argmin(np.abs(ktimes - g)) - 3): np.argmin(np.abs(ktimes - g)) + 4].max()) for g in grid]
bar_rms = [float(rms[(rms_t >= g) & (rms_t < g + 4 * W["period"])].mean()) for g in grid[::4] if g + 4 * W["period"] < dur]
hits = [{"t": float(t), "s": float(s), "k": k} for k, (ts, ss) in {"kick": (kick_t, kick_s), "snare": (snare_t, snare_s), "hihat": (hat_t, hat_s)}.items() for t, s in zip(ts, ss) if s > 0.2]
json.dump({"track": path.split("/")[-1], "duration": dur, "bpm": W["bpm"], "t0": W["phase"], "T": W["period"], "beats": [float(g) for g in grid], "beat_kick": beat_kick, "bar_rms": bar_rms, "hits": sorted(hits, key=lambda h: h["t"]), "rms": [float(v) for v in rms[::4]], "librosa_tempo": float(np.atleast_1d(tempo)[0]), "librosa_fit": {"T": float(T), "t0": float(t0), "max_residual_ms": float(np.abs(beats - (t0 + i * T)).max() * 1000)}}, open(f"{out}/beat_data.json", "w"))
json.dump({"candidates": cands, "winner": win, "why": "highest share of grid beats within 35 ms of a strong kick, then least drift"}, open(f"{out}/grid_drift.json", "w"), indent=1)
print(path.split("/")[-1], f"dur={dur:.1f}", "win", win, {k: (round(v, 4) if isinstance(v, float) else v) for k, v in W.items()})
m = max(bar_rms)
print("bar energy:", "".join("▁▂▃▄▅▆▇█"[min(7, int(8 * b / m))] for b in bar_rms))
km = max(beat_kick)
print("kick/beat :", "".join("#" if k > 0.5 * km else ("+" if k > 0.2 * km else ".") for k in beat_kick))
