#!/usr/bin/env python3
"""Records a short clip: plays a simulator script that saves a screenshot every few frames, then joins
the screenshots at the times they were really taken into an H.264 MP4 with a poster.

  clip.py NAME [NAME...]        clip.py --list

In a script, `frames N` saves N screenshots as fast as the simulator takes them (about a tenth of a
second apart); other lines are simulator commands. Output: $S/clips/<slug>.mp4 and <slug>.jpg."""
import glob, os, re, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
S = os.environ.get("S", os.path.expanduser("~/.cache/vendetta-site-ios"))
ASSETS = os.path.join(HERE, "worlds", "assets")
CLIPS = {}


def clip(name, world, script, env=None, dark=True, poster=0.5, gap=0.07):
    CLIPS[name] = {"world": world, "script": script.strip().splitlines(), "env": env or {}, "dark": dark, "poster": poster, "gap": gap}


def record(name):
    spec = CLIPS[name]
    frames = os.path.join(S, "frames", name)
    os.makedirs(frames, exist_ok=True)
    for old in glob.glob(os.path.join(frames, "*.png")):
        os.remove(old)
    base = int(time.time() * 1000) - 600_000
    lines, count = [], 0
    for line in spec["script"]:
        line = line.strip()
        line = re.sub(r"\{id (\d+) (-?[\d.]+)\}", lambda m: str(int(base + float(m.group(2)) * 60_000) * 1000 + int(m.group(1))), line)
        if line.startswith("frames "):
            for _ in range(int(line.split()[1])):
                count += 1
                lines += [f"shot {frames}/f{count:04d}.png", f"wait {spec['gap']}"]
        elif line:
            lines.append(line)
    env = dict(os.environ, MUX_BASE=str(base), ISIM_ANIMATIONS="1", ISIM_TIMEOUT="200", **spec["env"])
    if spec["world"]:
        env["WORLD"] = spec["world"]
    args = [os.path.join(HERE, "run.sh"), "\n".join(lines + ["quit"])] + (["--dark"] if spec["dark"] else [])
    subprocess.run(args, env=env, capture_output=True, text=True)
    shots = sorted(glob.glob(os.path.join(frames, "*.png")))
    if len(shots) < 2:
        raise SystemExit(f"{name}: {len(shots)} frames saved")
    times = [os.stat(p).st_mtime for p in shots]
    seconds = times[-1] - times[0]
    listing = os.path.join(frames, "frames.txt")
    with open(listing, "w") as f:
        for index, path in enumerate(shots):
            length = times[index + 1] - times[index] if index + 1 < len(shots) else 0.5
            f.write(f"file '{path}'\nduration {length:.4f}\n")
        f.write(f"file '{shots[-1]}'\n")
    out = os.path.join(S, "clips")
    os.makedirs(out, exist_ok=True)
    video = os.path.join(out, name + ".mp4")
    subprocess.run(["nice", "-n", "15", "ffmpeg", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-i", listing,
                    "-vf", "fps=30,format=yuv420p", "-c:v", "libx264", "-crf", "20", "-preset", "slow", "-movflags", "+faststart", "-an", video],
                   check=True)
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-ss", f"{seconds * spec['poster']:.2f}", "-i", video, "-frames:v", "1", "-q:v", "3",
                    os.path.join(out, name + ".jpg")], check=True)
    print(f"{name}: {len(shots)} frames over {seconds:.1f} s ({len(shots) / seconds:.1f} a second) -> {video}", flush=True)


# A quick measure of how fast the simulator takes screenshots.
clip("rate-test", "dev", """
wait 4
openurl vendetta://topic/t-question
frames 40
""")

clip("question-buttons", "dev", """
wait 4
openurl vendetta://topic/t-question
wait 3
frames 22
tapid option-1
frames 75
""", poster=0.15)
clip("approval", "dev", """
wait 4
openurl vendetta://topic/t-approval
wait 3
frames 25
tapid approval-Allow once
frames 60
""", poster=0.15)
clip("working-line", "dev", """
wait 4
openurl vendetta://topic/t-running
wait 3
frames 22
tapid working-bar
frames 35
tapid working-bar
frames 35
""", poster=0.5)
clip("marks-video", "video-review", """
wait 4
openurl vendetta://topic/t-media
wait 5
tapid video-expand
wait 4
tapid viewer-mark
wait 5
tapid marks-cues-toggle
wait 3
frames 10
tap 319 600
frames 18
drag 150 280 352 322 1
frames 18
tap 170 600
frames 12
tapid marks-in
frames 10
tap 271 600
frames 12
tapid marks-out
frames 25
""", env={"MUX_MEDIA": "file://" + ASSETS}, poster=0.95)

if __name__ == "__main__":
    if "--list" in sys.argv:
        print("\n".join(CLIPS))
        sys.exit(0)
    for name in sys.argv[1:]:
        record(name)
