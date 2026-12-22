#!/usr/bin/env python3
"""Makes a short clip by stepped capture: the app is driven through an interaction with its
animations off, one screenshot is taken at each state, and the states are joined at 30 fps, each held
for the time the script gives it, with a 150 ms cross-fade between them. The simulator saves about 13
pictures a second at 3x, so a clip shows true states, not the app's own motion.

  clip.py NAME [NAME...]        clip.py --all        clip.py --list        clip.py --join NAME   (join frames already taken)

In a script, `state SECONDS` takes a frame and holds it that long; `mark NAME [+S]` names the time reached
so far (plus S), for the manifest; `{id N MIN}` is a world message's ID; other lines are play.py's commands.
Output: $S/clips/<slug>.mp4, <slug>.jpg (the poster) and <slug>.json (length and marks)."""
import glob, json, os, re, shutil, subprocess, sys, time

from play import morning, perform

HERE = os.path.dirname(os.path.abspath(__file__))
S = os.environ.get("S", os.path.expanduser("~/.cache/vendetta-site-ios"))
ASSETS = os.path.join(HERE, "worlds", "assets")
MEDIA = {"MUX_MEDIA": "file://" + ASSETS}
DRAFT = os.environ.get("DRAFT")
OUT = DRAFT or os.path.join(S, "clips")
FADE = 0.15
CLIPS = {}


def clip(name, world, script, env=None, dark=True, poster=0):
    CLIPS[name] = {"world": world, "script": script.strip().splitlines(), "env": env or {}, "dark": dark, "poster": poster}


def plan(name):
    """The simulator script, each state's hold, and the marks, from a clip's script."""
    spec, frames = CLIPS[name], os.path.join(S, "frames", name)
    base = int(time.time() * 1000) - 600_000
    lines, holds, marks = [], [], {}
    for line in spec["script"]:
        line = line.strip()
        line = re.sub(r"\{id (\d+) (-?[\d.]+)\}", lambda m: str(int(base + float(m.group(2)) * 60_000) * 1000 + int(m.group(1))), line)
        if line.startswith("state "):
            holds.append(float(line.split()[1]))
            lines.append(f"shot {frames}/s{len(holds):02d}.png")
        elif line.startswith("mark "):
            parts = line.split()
            marks[parts[1]] = round(sum(holds) + (float(parts[2]) if len(parts) > 2 else 0), 2)
        elif line and not line.startswith("#"):
            lines.append(line)
    return base, lines, holds, marks


def record(name):
    spec, frames = CLIPS[name], os.path.join(S, "frames", name)
    os.makedirs(frames, exist_ok=True)
    for old in glob.glob(os.path.join(frames, "*.png")):
        os.remove(old)
    base, script, holds, marks = plan(name)
    env = dict(os.environ, TZ=morning(), MUX_BASE=str(base), WORLD=spec["world"], ISIM_SHOT_SCALE="1" if DRAFT else "3", **spec["env"])
    out, bad = perform(script, env, "dark" if spec["dark"] else "light")
    missing = sorted(set(re.findall(r"SF Symbol '([^']+)' has no substitute", out)))
    with open(os.path.join(S, "placeholders.log"), "a") as f:
        f.write(f"clip {name}: {' '.join(missing)}\n")
    if bad:
        print(f"FAILED {name}:", *bad, sep="\n  ", flush=True)
        return
    if shutil.which("ffmpeg") and shutil.which("magick"):
        join(name)
    else:
        print(f"{name}: {len(holds)} states in {frames}; join them where ffmpeg and magick are", flush=True)


def join(name):
    spec, frames = CLIPS[name], os.path.join(S, "frames", name)
    _, _, holds, marks = plan(name)
    shots = sorted(glob.glob(os.path.join(frames, "s*.png")))
    if len(shots) != len(holds):
        raise SystemExit(f"{name}: {len(shots)} of {len(holds)} states saved")
    args, chain, last = [], [], "0:v"
    for index, (path, hold) in enumerate(zip(shots, holds)):
        args += ["-loop", "1", "-t", f"{hold + (FADE if index + 1 < len(shots) else 0):.3f}", "-r", "30", "-i", path]
    for index in range(1, len(shots)):
        chain.append(f"[{last}][{index}:v]xfade=transition=fade:duration={FADE}:offset={sum(holds[:index]):.3f}[v{index}]")
        last = f"v{index}"
    chain.append(f"[{last}]format=yuv420p[out]")
    out = OUT
    os.makedirs(out, exist_ok=True)
    video = os.path.join(out, name + ".mp4")
    subprocess.run(["nice", "-n", "15", "ffmpeg", "-loglevel", "error", "-y", *args, "-filter_complex", ";".join(chain), "-map", "[out]",
                    "-r", "30", "-c:v", "libx264", "-crf", "20", "-preset", "medium", "-movflags", "+faststart", "-an", video], check=True)
    subprocess.run(["magick", shots[spec["poster"]], "-quality", "88", os.path.join(out, name + ".jpg")], check=True)
    if DRAFT:
        subprocess.run(["magick", "montage", *shots, "-tile", "6x", "-geometry", "402x+8+8", os.path.join(out, f"clip-{name}.png")], check=True)
    seconds = round(sum(holds), 2)
    with open(os.path.join(out, name + ".json"), "w") as f:
        json.dump({"seconds": seconds, "marks": marks, "states": len(shots)}, f)
    print(f"{name}: {len(shots)} states, {seconds} s" + (f", marks {marks}" if marks else ""), flush=True)


if __name__ == "__main__":
    exec(open(os.path.join(HERE, "clips.py")).read())
    if "--list" in sys.argv:
        print("\n".join(CLIPS))
    elif "--join" in sys.argv:
        for name in sys.argv[2:]:
            join(name)
    else:
        for name in CLIPS if "--all" in sys.argv else sys.argv[1:]:
            record(name)
