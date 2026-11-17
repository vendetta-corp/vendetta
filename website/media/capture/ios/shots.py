#!/usr/bin/env python3
"""Shoots the iPhone stills. Each shot launches the app on a demo world and plays a simulator script.

  shots.py NAME [NAME...] [--theme dark|light|both]     shots.py --list     shots.py --all

Captures land in $S/shots/<slug>-<theme>.png; publish.py copies the approved ones into the site.
In a script, `shot SLUG` saves a capture, `{id N MIN}` is the ID of a world message (as worlds.py
numbers them), and other lines are the simulator's own commands (wait, tap, tapid, holdid, drag, type)."""
import os, re, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
S = os.environ.get("S", os.path.expanduser("~/.cache/vendetta-site-ios"))
ASSETS = os.path.join(HERE, "worlds", "assets")
MEDIA = {"MUX_MEDIA": "file://" + ASSETS}
SHARING = {"MUX_SHARING": "1"}

SHOTS = {}


def shot(name, world, script, env=None, themes=("dark", "light")):
    SHOTS[name] = {"world": world, "script": script.strip().splitlines(), "env": env or {}, "themes": themes}


def expand(lines, theme, base):
    out = []
    for line in lines:
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        line = re.sub(r"\{id (\d+) (-?[\d.]+)\}", lambda m: str(int(base + float(m.group(2)) * 60_000) * 1000 + int(m.group(1))), line)
        if line.startswith("shot "):
            line = f"shot {S}/shots/{line.split()[1]}-{theme}.png"
        out.append(line)
    return "\n".join(out + ["quit"])


def run(name, theme):
    spec = SHOTS[name]
    base = int(time.time() * 1000) - 600_000
    env = dict(os.environ, MUX_BASE=str(base), **spec["env"])
    if spec["world"]:
        env["WORLD"] = spec["world"]
    args = [os.path.join(HERE, "run.sh"), expand(spec["script"], theme, base)] + (["--dark"] if theme == "dark" else [])
    result = subprocess.run(args, env=env, capture_output=True, text=True)
    saved = re.findall(r"screenshot (\S+) \((\d+x\d+) px\)", result.stdout + result.stderr)
    bad = [l for l in (result.stdout + result.stderr).splitlines() if "bad script" in l or "FATAL" in l or "MOCK world" in l]
    print(f"{name} {theme}: " + (", ".join(os.path.basename(p) for p, _ in saved) or "nothing saved"), *bad, sep="\n  " if bad else "", flush=True)


# --- The lists ---------------------------------------------------------------------
shot("screen-iphone", "dev", """
wait 4
shot screen-iphone
""")
