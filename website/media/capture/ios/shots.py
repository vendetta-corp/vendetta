#!/usr/bin/env python3
"""Shoots the iPhone stills. Each shot launches the app on a demo world and plays a simulator script.

  shots.py NAME [NAME...] [--theme dark|light|both]     shots.py --list     shots.py --all

Captures land in $S/shots/<slug>-<theme>.png; publish.py copies the approved ones into the site.
In a script, `shot SLUG` saves a capture, `{id N MIN}` is the ID of a world message (as worlds.py
numbers them), and other lines are play.py's commands. DRAFT=DIR saves 1x pictures there instead."""
import os, re, subprocess, sys, time

from play import morning, perform

HERE = os.path.dirname(os.path.abspath(__file__))
S = os.environ.get("S", os.path.expanduser("~/.cache/vendetta-site-ios"))
ASSETS = os.path.join(HERE, "worlds", "assets")
MEDIA = {"MUX_MEDIA": "file://" + ASSETS}
DRAFT = os.environ.get("DRAFT")
OUT = DRAFT or os.path.join(S, "shots")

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
            line = f"shot {OUT}/{line.split()[1]}-{theme}.png"
        out.append(line)
    return out


def run(name, theme):
    spec = SHOTS[name]
    base = int(time.time() * 1000) - 600_000
    env = dict(os.environ, TZ=morning(), MUX_BASE=str(base), WORLD=spec["world"], ISIM_SHOT_SCALE="1" if DRAFT else "3", **spec["env"])
    script = expand(spec["script"], theme, base)
    out, bad = perform(script, env, theme)
    saved = re.findall(r"screenshot (\S+) \((\d+x\d+) px\)", out)
    missing = sorted(set(re.findall(r"SF Symbol '([^']+)' has no substitute", out)))
    with open(os.path.join(S, "placeholders.log"), "a") as f:
        f.write(f"{name} {theme}: {' '.join(missing)}\n")
    print(f"{name} {theme}: " + (", ".join(os.path.basename(p) for p, _ in saved) or "nothing saved"), *bad, sep="\n  " if bad else "", flush=True)


# --- Developer world ---------------------------------------------------------------
shot("screen-iphone", "dev", """
until Nightly dependency audit
wait 8
shot screen-iphone
""")
shot("dev-chats", "dev", """
until Master
wait 10
openurl vendetta://topic/t-running
until chat-strip
wait 3
shot still-ios-chat
tapid chat-strip
until Run the auth suite 200 times
wait 1
shot working-line
tapat Done
gone Current work
openurl vendetta://topic/t-question
until Keep it
wait 2
shot question-buttons
openurl vendetta://topic/t-approval
until approval-Deny
wait 2
shot approval
openurl vendetta://topic/t-checkout
until behind a flag
wait 2
shot voice-note
""")
shot("voice-mode", "dev", """
until Master
taptext Voice
wait 2
tapid alert-Allow
wait 2
tapid alert-Allow
until Speak now
wait 3
shot voice-mode
""")
shot("listen", "dev", """
until Master
wait 10
openurl vendetta://topic/t-review
until Webhook retries
wait 1
holdid message-{id 9 2.5} 2
until Listen
tapat Listen
until listen-bar
gone Preparing the voice
wait 4
shot listen
""", env={"MUX_NARRATION": os.path.join(ASSETS, "listen.mp3")})
shot("dashboard", "dev", """
until Master
openurl vendetta://page/dashboard/overview
wait 3
gone Loading
wait 6
shot dashboard
""")
shot("alert-timer", "dev", """
until Master
wait 10
openurl vendetta://topic/t-postgres
until Look at the upgrade check
wait 2
shot alert-timer
""")
# --- Starting agents ---------------------------------------------------------------
START = {"CAPTURE_NO_KEYBOARD": "1", "MUX_NEW_AGENT": "atlas-api"}
shot("new-agent", "dev", """
until new-chat-provider
until Default model
wait 6
shot new-agent
""", env=dict(START, MUX_NEW_AGENT_DRAFT="Add_pagination_to_/v2/invoices,_50_a_page,_newest_first."))
shot("new-manager", "dev", """
until new-chat-kind
until Default model
tapid new-chat-kind
tapat Manager
until new-chat-team-model
wait 5
shot new-manager
""", env=dict(START, MUX_NEW_AGENT_DRAFT="Ship_v2_invoices:_the_API,_the_web_page_and_the_docs."))

# --- Family world ------------------------------------------------------------------
shot("family", "family", """
until Saturday dinner
wait 2
shot family-list
""")

# --- Company world -----------------------------------------------------------------
shot("company", "company", """
until Growth lead
wait 8
shot company-list
openurl vendetta://topic/t-chief
until Two things need you
wait 4
shot company-report
""", env={"MUX_GROUPING": "projects"})

# --- Friends world -----------------------------------------------------------------
shot("friends", "friends", """
until Offline map tiles
wait 10
openurl vendetta://topic/t-routes
until Sign at the fork
wait 2
shot friends-chat
""")
shot("marks-photo", "friends", """
until Master
wait 10
openurl vendetta://topic/t-routes
until message-{id 6 -6}
wait 5
tapat message-{id 6 -6}
until viewer-mark
tapid viewer-mark
until marks-send
wait 2
drag 100 324 300 440 1
until Is this the fork
wait 2
shot marks-photo-ios
""", env={"CAPTURE_NOTES": "Is this the fork before the hut?"}, themes=("dark",))

# --- Video world -------------------------------------------------------------------
# The viewer on Lena's first cut. Taps on the filmstrip seek; the drag draws the box.
shot("marks-video", "video-review", """
until Teaser cut
wait 10
openurl vendetta://topic/t-media
until video-expand
wait 1
tapid video-expand
until viewer-mark
wait 2
tapid viewer-mark
until Suggest a change to cue 1
wait 12
shot cue-sheet
tapid marks-cues-toggle
wait 3
tap 319 600
wait 12
drag 150 280 352 322 1
until Wrong logo here
tap 170 600
wait 3
tapid marks-in
wait 2
tap 271 600
wait 3
tapid marks-out
until Cut this in half
wait 1
tapid mark-row-2
wait 4
shot marks-video
""", env=dict(MEDIA, CAPTURE_NOTES="Wrong logo here|Cut this in half"), themes=("dark",))


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    if "--list" in sys.argv:
        print("\n".join(SHOTS))
        sys.exit(0)
    theme = sys.argv[sys.argv.index("--theme") + 1] if "--theme" in sys.argv else "both"
    args = [a for a in args if a not in ("dark", "light", "both")]
    os.makedirs(OUT, exist_ok=True)
    for name in (SHOTS if "--all" in sys.argv else args):
        for each in SHOTS[name]["themes"]:
            if theme in ("both", each):
                run(name, each)
