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
    script = expand(spec["script"], theme, base)
    if sys.platform == "darwin":
        # The Mac's Simulator (mac/mac.py); the app gets the shot's own settings and its world.
        sys.path.insert(0, os.path.join(HERE, "mac"))
        import mac
        app_env = {k: v for k, v in env.items() if k.startswith(("MUX_", "CAPTURE_"))}
        if spec["world"]:
            app_env["MUX_WORLD"] = os.path.join(HERE, "worlds", spec["world"] + ".json")
        out = mac.run(script, theme, app_env)
        result = subprocess.CompletedProcess([], 0, out, "")
    else:
        args = [os.path.join(HERE, "run.sh"), script] + (["--dark"] if theme == "dark" else [])
        result = subprocess.run(args, env=env, capture_output=True, text=True)
    saved = re.findall(r"screenshot (\S+) \((\d+x\d+) px\)", result.stdout + result.stderr)
    bad = [l for l in (result.stdout + result.stderr).splitlines() if "bad script" in l or "FATAL" in l or "MOCK world" in l]
    missing = sorted(set(re.findall(r"SF Symbol '([^']+)' has no substitute", result.stdout + result.stderr)))
    with open(os.path.join(S, "placeholders.log"), "a") as f:
        f.write(f"{name} {theme}: {' '.join(missing)}\n")
    print(f"{name} {theme}: " + (", ".join(os.path.basename(p) for p, _ in saved) or "nothing saved"), *bad, sep="\n  " if bad else "", flush=True)


# --- The lists ---------------------------------------------------------------------
shot("screen-iphone", "dev", """
wait 4
shot screen-iphone
""")

# --- Developer world ---------------------------------------------------------------
shot("dev-chats", "dev", """
wait 4
openurl vendetta://topic/t-running
wait 4
shot working-line
tapid working-bar
wait 2
shot still-ios-chat
openurl vendetta://topic/t-question
wait 10
shot question-buttons
openurl vendetta://topic/t-approval
wait 4
shot approval
openurl vendetta://topic/t-checkout
wait 4
shot voice-note
""")
shot("voice-mode", "dev", """
wait 4
tapid voice-master
wait 2
tapid alert-Allow
wait 4
shot voice-mode
""")
shot("listen", "dev", """
wait 4
openurl vendetta://topic/t-review
wait 6
holdid message-{id 9 2.5} 1
wait 3
shot listen-menu
tapbutton Listen
wait 6
shot listen
""", env={"MUX_NARRATION": os.path.join(ASSETS, "listen.mp3")})
shot("simple-advanced", "dev", """
wait 4
shot simple-mode
""", env={"MUX_SIMPLE": "1"})
shot("advanced-mode", "dev", """
wait 4
shot advanced-mode
""")
shot("dashboard", "dev", """
wait 4
openurl vendetta://page/dashboard/overview
wait 5
shot dashboard
""")

# --- Family world ------------------------------------------------------------------
shot("family", "family", """
wait 4
shot family-list
openurl vendetta://topic/t-grocery
wait 5
shot family-chat
tapid pinned-pages
wait 5
shot page-pinned
""", env=SHARING)

# --- Company world -----------------------------------------------------------------
shot("company", "company", """
wait 4
shot company-list
openurl vendetta://topic/t-chief
wait 4
shot company-report
openurl vendetta://topic/t-growth
wait 5
shot company-page
""")

# --- Friends world -----------------------------------------------------------------
shot("friends", "friends", """
wait 4
shot friends-list
openurl vendetta://topic/t-routes
wait 5
shot friends-chat
openurl vendetta://people
wait 4
shot people
""", env=SHARING)

# --- Video world -------------------------------------------------------------------
# --- The lock screen gallery -------------------------------------------------------
shot("live-activity", None, """
wait 4
shot live-activity
""", env={"MUX_LIVE_GALLERY": "demo"}, themes=("dark",))

# The viewer on Lena's first cut. Taps on the filmstrip seek; the drag draws the box.
shot("marks-video", "video-review", """
wait 4
openurl vendetta://topic/t-media
wait 5
tapid video-expand
wait 4
tapid viewer-mark
wait 5
shot cue-sheet
tapid marks-cues-toggle
wait 3
tap 319 600
wait 4
drag 150 280 352 322 1
wait 3
tap 170 600
wait 3
tapid marks-in
wait 2
tap 271 600
wait 3
tapid marks-out
wait 3
tapid mark-row-2
wait 4
shot marks-video
""", env=dict(MEDIA, CAPTURE_NOTES="Wrong logo here|Cut this in half"), themes=("dark",))

# --- Starting agents ---------------------------------------------------------------
shot("new-agent", "dev", """
wait 4
tapid menu
wait 2
tapid new-agent
wait 4
shot new-agent
""", env={"CAPTURE_NO_KEYBOARD": "1"})
shot("new-manager", "dev", """
wait 4
tapid menu
wait 2
tapid new-agent
wait 4
tapid new-chat-kind
wait 2
tapbutton Manager
wait 3
shot new-manager
""", env={"CAPTURE_NO_KEYBOARD": "1"})

# --- People and sharing ------------------------------------------------------------
shot("add-person", "family-new", """
wait 4
openurl vendetta://people
wait 4
tapid people-add
wait 2
type Ani
wait 1
shot add-person
""", env=SHARING)
shot("share-project", "friends-share", """
wait 4
openurl vendetta://project/trail-maps/sharing
wait 4
tapid project-share-with
wait 3
shot share-project
""", env=SHARING)

shot("alert-timer", "dev", """
wait 4
openurl vendetta://topic/t-postgres
wait 5
shot alert-timer
""")
shot("marks-photo", "friends", """
wait 4
openurl vendetta://topic/t-routes
wait 5
tapid photo-b-sign
wait 4
tapid viewer-mark
wait 4
shot marks-photo-editor
drag 105 328 396 388 1
wait 3
shot marks-photo-ios
""", env=dict(SHARING, CAPTURE_NOTES="Is this the fork before the hut?"), themes=("dark",))
shot("end-share", "friends", """
wait 4
openurl vendetta://project/trail-maps/sharing
wait 5
shot end-share
""", env=SHARING)


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    if "--list" in sys.argv:
        print("\n".join(SHOTS))
        sys.exit(0)
    theme = sys.argv[sys.argv.index("--theme") + 1] if "--theme" in sys.argv else "both"
    args = [a for a in args if a not in ("dark", "light", "both")]
    os.makedirs(os.path.join(S, "shots"), exist_ok=True)
    for name in (SHOTS if "--all" in sys.argv else args):
        for each in SHOTS[name]["themes"]:
            if theme in ("both", each):
                run(name, each)
