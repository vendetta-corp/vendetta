#!/usr/bin/env python3
"""Writes the demo worlds the app's mock shows (MUX_WORLD), one JSON file each, into worlds/.
Invented people and projects only. Run after editing; the app reads the file at launch."""
import json, os

HERE = os.path.dirname(os.path.abspath(__file__))
READ = "9000000000000000000"


def msg(n, topic, sender, minute, text="", **extra):
    return {"n": n, "topic": topic, "from": sender, "min": minute, "text": text, **extra}


def progress(n, topic, minute, responses, **extra):
    return msg(n, topic, "agent", minute, "", format="progress", responses=responses, **extra)


def topic(id, title, state, group, read=True, **extra):
    value = {"id": id, "title": title, "state": state, "group": group, **extra}
    if read:
        value["read"] = READ
    return value


def question(n, topic, minute, token, header, prompt, options, recommended=0, **extra):
    """A one-question card that submits on a pick. Options are (label, detail)."""
    text = f"Question 1 of 1\n{header}\n{prompt}\n\nChoose one option.\n".replace("\n\n" + prompt, "\n" + prompt)
    cards, rows = [], []
    for index, (label, detail) in enumerate(options):
        data = f"q:{token}:0:pick-0:{index}"
        text += f"\n{index + 1}. {label}{' (recommended)' if index == recommended else ''}\n{detail}\n"
        cards.append({"number": index + 1, "label": label, "detail": detail, "recommended": index == recommended,
                      "selected": False, "data": data})
        rows.append([{"text": str(index + 1), "data": data}])
    actions = [{"text": "Other / custom", "data": f"q:{token}:0:custom-0"},
               {"text": "Cancel", "data": f"q:{token}:0:cancel-0", "role": "cancel"}]
    rows += [[actions[0]], [actions[1]]]
    return msg(n, topic, "agent", minute, text, format="question", buttons=rows, question={
        "step": 1, "steps": 1, "review": False, "prompt": f"{header}\n{prompt}".strip(), "multi": False, "freeform": False,
        "options": cards, "actions": actions, "extras": [], "submits_on_pick": True}, **extra)


def answered(topic, header, prompt, choice):
    item = {"question": prompt, "choices": [choice]}
    if header:
        item["header"] = header
    return {"topic": topic, "from": "agent", "format": "plain", "text": f"Question answered.\n\nQuestion 1\n{header}\n{prompt}\nChoice: {choice}\n",
            "answered": {"cancelled": False, "items": [item]}}


def plan(done, items, title="Todo", phase="Plan"):
    out = []
    for index, text in enumerate(items):
        out.append({"text": text, "status": "done" if index < done else "active" if index == done else "pending"})
    return {"title": title, "done": done, "total": len(items), "phases": [{"name": phase, "items": out}]}


def voice(n, topic, minute, blob, seconds, transcript, **extra):
    return msg(n, topic, "owner", minute, "", kind="voice", transcript=transcript,
               blobs=[{"id": blob, "mime": "audio/mp4", "size": 24000, "duration": seconds}], **extra)


# Text the built-in fixtures use in frames a world does not replace.
COMMON_RENAME = [
    ["Search the homelab gateway's tools", "Search the repository's issues"], ["gateway:search", "github:search"],
    ["desk.tail1234.ts.net", "workstation.example.ts.net"],
]

# ---------------------------------------------------------------------------------
# Developer: Mara, backend developer; hub, atlas-api, atlas-web, infra.
# ---------------------------------------------------------------------------------
DROP = ("Cleanup", "Drop sessions_old? It has 0 rows.")
dev_steps = plan(2, ["Reproduce the failure on CI", "Find the cause", "Fix the lease race", "Run the auth suite 200 times",
                     "Open the pull request"])
dev = {
    "groups": [{"id": "g-hub", "name": "hub"}, {"id": "g-api", "name": "atlas-api"},
               {"id": "g-web", "name": "atlas-web"}, {"id": "g-infra", "name": "infra"}],
    "topics": [
        topic("t-master", "Master", "idle", "g-hub", master=True),
        topic("t-running", "Fix flaky auth tests", "running", "g-api"),
        topic("t-question", "Clean up old tables", "question", "g-api", read=False),
        topic("t-review", "Review open PRs", "idle", "g-api"),
        topic("t-approval", "Sessions migration", "approval", "g-api", read=False, reload_pending=False),
        topic("t-checkout", "Checkout redesign", "idle", "g-web"),
        topic("t-react", "Upgrade to React 19", "running", "g-web"),
        topic("t-postgres", "Postgres 17 upgrade", "running", "g-infra"),
        topic("t-audit", "Nightly dependency audit", "idle", "g-infra"),
    ],
    "tools": {
        "t-running": [{"name": "Bash", "detail": "cargo test -p atlas-auth -- --test-threads=1"}],
        "t-react": [{"name": "Bash", "detail": "pnpm tsc --noEmit"}],
        "t-postgres": [{"name": "Bash", "detail": "pg_upgrade --check"}],
    },
    "teams": {}, "muted": [], "kept": [],
    "queues": {"t-running": [{"id": "1", "text": "Then run the full suite on CI"}]},
    "pins": {},
    "sessions": [{"name": "atlas-api", "cwd": "/home/mara/projects/atlas-api"},
                 {"name": "atlas-web", "cwd": "/home/mara/projects/atlas-web"},
                 {"name": "infra", "cwd": "/home/mara/projects/infra"}, {"name": "hub", "cwd": "/home/mara/projects/hub"}],
    "server": "wss://workstation.example.ts.net/v1", "project_files": [], "tasks": [], "schedules": [],
    "approvals": [
        {"key": "check", "n": 91, "min": 6.4, "decision": "allowed", "approval": {
            "tool": "Bash", "title": "Check the migration against staging",
            "code": "sqlx migrate info --database-url \"$STAGING_DATABASE_URL\"",
            "reason": "Reading the staging database needs approval."}},
        {"key": "deploy", "n": 94, "min": 7, "approval": {
            "tool": "Bash", "title": "Run the sessions migration on staging",
            "code": "sqlx migrate run \\\n  --source migrations \\\n  --database-url \"$STAGING_DATABASE_URL\"",
            "reason": "Changing the staging database needs approval."}},
    ],
    "blobs": {"b-voice-mara": {"file": "assets/voice-mara.m4a", "mime": "audio/mp4"},
              "b-voice-flag": {"file": "assets/voice-mara-flag.m4a", "mime": "audio/mp4"}},
    "messages": [
        msg(1, "t-master", "owner", 5, "What needs me right now?"),
        msg(2, "t-master", "agent", 5.5, "Two agents need you: **Clean up old tables** asks whether to drop `sessions_old`, and "
            "**Sessions migration** needs approval to run the migration on staging."),
        # atlas-api: the running chat, with its plan.
        msg(3, "t-running", "owner", 2, "The auth suite fails about one run in five on CI. Find out why and fix it."),
        progress(4, "t-running", 4, [
            "I'll reproduce it first by running the auth tests in a loop.\n\n⏺ Bash(cargo test -p atlas-auth -- --test-threads=1)",
            "It fails about one run in five: the session expiry test races the lease timer. Arming the timer once the lease is stored closes the window.\n\n"
            "```rust\nlet lease = store.acquire(id).await?;\n// Arm once the lease is stored.\ntimer.arm(lease.expires_at());\n```\n\n⏺ Edit(crates/auth/src/session.rs)",
        ], plan=dev_steps),
        # atlas-api: the question.
        msg(5, "t-question", "owner", 3, "The schema still has tables from the old login flow. Clean up whatever nothing reads any more."),
        progress(6, "t-question", 4, [
            "Three tables have no readers left: `login_tokens`, `sessions_tmp`, and `sessions_old`. The first two are already empty and unreferenced, so I dropped them in a migration.",
            "`sessions_old` still has a foreign key from `audit_log`, though no rows point at it.",
        ]),
        question(7, "t-question", 4.5, "demo", DROP[0], DROP[1],
                 [("Drop it", "Removes the table and the unused foreign key"), ("Keep it", "Leave it for the next cleanup")]),
        # atlas-api: review done.
        msg(8, "t-review", "owner", 1, "Review the open PRs and tell me what's ready to merge."),
        msg(9, "t-review", "agent", 2.5, "Two are ready; **#412** needs a test.\n\n- **#398** Pagination for `/v2/orders`: ready\n"
            "- **#405** Structured request logs: ready\n- **#412** Webhook retries: no test covers the backoff"),
        # atlas-api: waiting on approval.
        msg(10, "t-approval", "owner", 6, "Move sessions to the new table and run the migration on staging."),
        progress(11, "t-approval", 6.3, ["The migration copies live sessions into `sessions_v2` in batches and keeps the old table until the copy is checked."]),
        # atlas-web.
        msg(20, "t-checkout", "owner", -34, "The new checkout is ready for a first look. What's the safest way to ship it?"),
        msg(21, "t-checkout", "agent", -33, "Behind a flag, off by default, so it reaches production without changing anything for customers."),
        voice(12, "t-checkout", -30, "b-voice-flag", 6, "Put the new checkout flow behind a flag, and keep the old one as the default until Friday."),
        msg(13, "t-checkout", "agent", -22, "The new flow is behind `checkout_v2`, off by default, and the old one stays the default. I left a note in the release checklist to flip it on Friday. Tests pass."),
        msg(14, "t-react", "owner", 2, "Upgrade atlas-web to React 19."),
        progress(15, "t-react", 6, ["I'll run the React 19 codemods, then fix what's left.", "Codemods ran; two type errors left."]),
        # infra.
        msg(16, "t-postgres", "owner", -2, "Rehearse the Postgres 17 upgrade on last night's staging snapshot."),
        progress(17, "t-postgres", 1, ["Restoring the snapshot.", "Restored into a scratch cluster; running the upgrade check."]),
        msg(22, "t-postgres", "agent", 1.5, "The snapshot is restored: the upgrade check can start.", format="plain", alert="chime"),
        msg(23, "t-postgres", "owner", 2, "Good. Give it 25 minutes, then tell me how the check went."),
        msg(24, "t-postgres", "agent", 2.2, "Look at the upgrade check", format="plain", timer={"id": "timer-check", "ends_in": 1368, "state": "running"}),
        msg(18, "t-audit", "owner", -52, "Audit the dependencies for new advisories.", origin={"kind": "schedule", "name": "nightly-audit"}),
        msg(19, "t-audit", "agent", -48, "No new advisories; two minor updates are ready in a branch."),
    ],
    "on": {
        "press:a:deploy:allow": [
            {"after": 0.4, "state": {"t-approval": "running"}, "tools": {"t-approval": [{"name": "Bash", "detail": "sqlx migrate run --source migrations"}]}, "lanes": True},
            {"after": 8, "message": {"topic": "t-approval", "from": "agent", "format": "progress", "responses": [
                "The migration ran on staging: 48,210 sessions copied into `sessions_v2` in three batches. Checking the counts match."]}},
        ],
        "press:q:demo:0:pick-0:0": [
            {"cleared": [7, 4.5]},
            {"message": answered("t-question", DROP[0], DROP[1], "Drop it")},
            {"state": {"t-question": "running"}, "tools": {"t-question": [{"name": "Bash", "detail": "sqlx migrate add drop_sessions_old"}]}, "lanes": True},
            {"after": 3.0, "message": {"topic": "t-question", "from": "agent", "format": "progress", "responses": [
                "Dropping `sessions_old` and its foreign key in one migration.\n\n⏺ Bash(sqlx migrate add drop_sessions_old)"]}},
        ],
    },
    "rename": COMMON_RENAME + [
        ['"mock-device"', '"Mara\u2019s iPhone"'], ['"vendetta-master"', '"hub"'], ['"vendetta"', '"atlas-api"'], ['"shop"', '"atlas-web"'], ['"peak-coach"', '"infra"'],
    ],
}


def person(name, text_origin="app"):
    return {"kind": "person", "name": name, "via": {"kind": text_origin}}


def instance(name, display, port, projects, link="linked"):
    return {"name": name, "display_name": display, "port": port, "web_url": f"https://workstation.example.ts.net:{port}",
            "state": "ready", "worker_running": True, "endpoint_up": True, "current": True, "link": link, "projects": projects}


def container(name, owner, shares=(), agents=1, state="running"):
    return {"name": name, "state": state, "repo": f"/home/{owner}/projects/{name}", "origin": "new", "image_current": True,
            "memory": "4g", "agents": agents, "shares": [{"id": id, "name": to} for id, to in shares]}


MACHINE = lambda name: {"name": name, "state": "running"}
SERVER = "wss://workstation.example.ts.net/v1"

# ---------------------------------------------------------------------------------
# Family: Peter hosts, Ani joins; the grocery list.
# ---------------------------------------------------------------------------------
family = {
    "server": SERVER, "project_files": [], "tasks": [], "schedules": [],
    "groups": [{"id": "g-hub", "name": "home"}, {"id": "g-groceries", "name": "groceries", "machine": MACHINE("groceries")}],
    "topics": [
        topic("t-master", "Master", "idle", "g-hub", master=True),
        topic("t-grocery", "Grocery list", "idle", "g-groceries", machine=MACHINE("groceries")),
        topic("t-dinner", "Saturday dinner", "idle", "g-groceries", machine=MACHINE("groceries")),
    ],
    "teams": {}, "muted": [], "kept": ["conv-t-grocery"], "tools": {}, "queues": {},
    "sessions": [{"name": "groceries", "cwd": "/home/peter/projects/groceries"}],
    "pins": {"t-grocery": [{"page": "2026-11-17-groceries", "title": "Groceries", "blob": "page-list"}]},
    "pages": {"page-list": {"page": "2026-11-17-groceries", "title": "Groceries", "blob": "page-list"}},
    "page_state": {"2026-11-17-groceries": {"done": {"rice": True, "coffee": True, "milk": True}}},
    "blobs": {
        "page-list": {"file": "assets/groceries.html", "mime": "text/html"},
        "b-voice-ani": {"file": "assets/voice-ani.m4a", "mime": "audio/mp4"},
        "b-recipe": {"file": "assets/recipe.jpg", "mime": "image/jpeg"},
    },
    "people": [
        {"name": "peter", "display_name": "Peter", "admin": True, "me": True, "state": "linked"},
        {"name": "ani", "display_name": "Ani", "admin": False, "me": False, "state": "linked"},
    ],
    "given": [{"id": "s-groceries", "project": "groceries", "person": "ani", "name": "Ani", "ago_min": 50}],
    "received": [], "received_groups": [], "received_topics": [],
    "instances": [instance("ani", "Ani", 8801, [])],
    "projects": {"peter": [container("groceries", "peter", [("s-groceries", "Ani")], agents=2)], "ani": []},
    "shared_projects": {"g-groceries": "groceries"},
    "messages": [
        msg(1, "t-master", "agent", 1, "Good evening. Nothing needs you."),
        voice(2, "t-grocery", -200, "b-voice-ani", 4, "We're out of olive oil, and I need lemons for Saturday.", origin=person("Ani")),
        msg(3, "t-grocery", "agent", -199, "Added **olive oil** and **lemons**. The list has 10 items; it's pinned at the top.",
            blobs=[{"id": "page-list", "mime": "text/html", "size": 3100, "file_name": "2026-11-17-groceries.html"}]),
        msg(4, "t-grocery", "owner", -120, "", kind="image", origin=person("Ani"),
            blobs=[{"id": "b-recipe", "mime": "image/jpeg", "size": 71000, "width": 1200, "height": 1500, "file_name": "recipe.jpg"}]),
        msg(5, "t-grocery", "owner", -119.8, "This is Saturday's dinner. Add what we don't have.", origin=person("Ani")),
        msg(6, "t-grocery", "agent", -119, "Ani, the lemon chicken needs **fresh thyme**, **baby potatoes**, and a **whole chicken**. I added all three; you already have garlic."),
        msg(7, "t-grocery", "owner", -30, "Ask both of us: anything for the weekend?", origin={"kind": "schedule", "name": "friday-list"}),
        msg(8, "t-grocery", "agent", -29.5, "Peter, Ani: anything for the weekend? I'll close the list at 18:00."),
        msg(9, "t-grocery", "owner", -12, "Coffee. We have two days left."),
        msg(10, "t-grocery", "agent", -11.5, "Added **coffee**. Rice and oat milk are ticked off already."),
        msg(11, "t-dinner", "owner", 2, "The chicken is in. Start a 20 minute timer, then remind me to baste it."),
        msg(12, "t-dinner", "agent", 2.2, "Baste the chicken", format="plain", timer={"id": "timer-baste", "ends_in": 1127, "state": "running"}),
        msg(13, "t-dinner", "agent", -58, "Preheat to 200 °C", format="plain", timer={"id": "timer-preheat", "ends_in": -3000, "state": "done"}, alert="chime"),
        msg(14, "t-dinner", "agent", -45, "The oven is hot: the chicken can go in.", format="plain", alert="alarm"),
    ],
    "rename": COMMON_RENAME + [['"mock-device"', '"Peter’s iPhone"']],
}

# ---------------------------------------------------------------------------------
# Friends: Dessi hosts; Tom and Rui join; trail-maps.
# ---------------------------------------------------------------------------------
friends = {
    "server": SERVER, "project_files": [], "tasks": [], "schedules": [],
    "groups": [{"id": "g-hub", "name": "home"}, {"id": "g-trail", "name": "trail-maps", "machine": MACHINE("trail-maps")}],
    "topics": [
        topic("t-master", "Master", "idle", "g-hub", master=True),
        topic("t-routes", "Eagle Ridge loop", "running", "g-trail", machine=MACHINE("trail-maps")),
        topic("t-offline", "Offline map tiles", "idle", "g-trail", machine=MACHINE("trail-maps")),
    ],
    "teams": {}, "muted": [], "kept": [], "queues": {}, "pins": {},
    "tools": {"t-routes": [{"name": "Edit", "detail": "data/waypoints.geojson"}]},
    "sessions": [{"name": "trail-maps", "cwd": "/home/dessi/projects/trail-maps"}],
    "blobs": {"b-sign": {"file": "assets/trail-sign.jpg", "mime": "image/jpeg"}},
    "media": {"b-sign": {"id": "b-sign", "mime": "image/jpeg", "size": 48000, "width": 1500, "height": 1000, "file_name": "trail-sign.jpg"}},
    "people": [
        {"name": "dessi", "display_name": "Dessi", "admin": True, "me": True, "state": "linked"},
        {"name": "tom", "display_name": "Tom", "admin": False, "me": False, "state": "linked"},
        {"name": "rui", "display_name": "Rui", "admin": False, "me": False, "state": "linked"},
    ],
    "given": [{"id": "s-trail-tom", "project": "trail-maps", "person": "tom", "name": "Tom", "ago_min": 2900},
              {"id": "s-trail-rui", "project": "trail-maps", "person": "rui", "name": "Rui", "ago_min": 2890}],
    "received": [], "received_groups": [], "received_topics": [],
    "instances": [instance("tom", "Tom", 8801, []), instance("rui", "Rui", 8802, [])],
    "projects": {"dessi": [container("trail-maps", "dessi", [("s-trail-tom", "Tom"), ("s-trail-rui", "Rui")], agents=2)], "tom": [], "rui": []},
    "shared_projects": {"g-trail": "trail-maps"},
    "messages": [
        msg(1, "t-master", "agent", 1, "Good morning. Tom and Rui are both in trail-maps."),
        msg(2, "t-routes", "owner", -40, "Add the Eagle Ridge loop from Saturday's GPX track, with the hut as a waypoint."),
        msg(3, "t-routes", "agent", -37, "The loop is in: **11.8 km**, 640 m of climbing, with **Stone Hut** at km 4.2."),
        msg(4, "t-routes", "owner", -20, "The ridge section felt longer than the map says. Can you check the distance?", origin=person("Tom")),
        msg(5, "t-routes", "agent", -18, "Tom, you're right: the track cuts two switchbacks. Following the path it's **4.6 km** to the ridge, not 4.2. I updated the profile."),
        msg(6, "t-routes", "owner", -6, "", kind="image", origin=person("Rui"),
            blobs=[{"id": "b-sign", "mime": "image/jpeg", "size": 48000, "width": 1500, "height": 1000, "file_name": "trail-sign.jpg"}]),
        msg(7, "t-routes", "owner", -5.8, "Sign at the fork. Add it as a waypoint?", origin=person("Rui")),
        progress(8, "t-routes", -5, ["Rui, I read the sign as **Eagle Ridge 4.2 km** and **Stone Hut 1.5 km**. Adding the fork as a waypoint with both distances.\n\n⏺ Edit(data/waypoints.geojson)"]),
        msg(9, "t-offline", "owner", -300, "Package the map tiles for the whole valley so the app works without signal."),
        msg(10, "t-offline", "agent", -280, "Tiles for zoom 10 to 16 are packaged: 84 MB."),
    ],
    "rename": COMMON_RENAME + [['"mock-device"', '"Dessi’s iPhone"']],
}

# ---------------------------------------------------------------------------------
# Video: Lena makes product videos; launch-film.
# ---------------------------------------------------------------------------------
CUT = {"id": "m-vid-cut", "mime": "video/mp4", "size": 46897, "width": 1280, "height": 720, "duration_ms": 14000, "file_name": "teaser-v1.mp4",
       "subtitles": [
           {"id": "m-sub-cut-narration", "file_name": "teaser-v1.narration.vtt", "role": "narration", "label": "Narration", "cues": 3},
           {"id": "m-sub-cut-onscreen", "file_name": "teaser-v1.onscreen.vtt", "role": "onscreen", "label": "On-screen text", "language": "en", "cues": 3}]}
WHOOSH = {"id": "m-aud-whoosh", "mime": "audio/mp4", "size": 14169, "duration_ms": 1600, "file_name": "whoosh.m4a"}
video = {
    "server": SERVER, "project_files": [], "tasks": [], "schedules": [],
    "groups": [{"id": "g-hub", "name": "home"}, {"id": "g-film", "name": "launch-film"}],
    "topics": [
        topic("t-master", "Master", "idle", "g-hub", master=True),
        topic("t-media", "Teaser cut", "running", "g-film"),
        topic("t-sound", "Sound effects", "idle", "g-film"),
    ],
    "teams": {}, "muted": [], "kept": [], "queues": {}, "pins": {},
    "tools": {"t-media": [{"name": "Bash", "detail": "ffmpeg -i timeline-v2.mov -c:v libx264 -crf 18 teaser-v2.mp4"}]},
    "sessions": [{"name": "launch-film", "cwd": "/home/lena/projects/launch-film"}],
    "videos": {"m-vid-cut": "launch-cut.mp4", "m-sub-cut-narration": "launch-cut.narration.vtt",
               "m-sub-cut-onscreen": "launch-cut.onscreen.vtt", "m-aud-whoosh": "whoosh.m4a"},
    "media": {"m-vid-cut": CUT, "m-aud-whoosh": WHOOSH},
    "blobs": {"b-voice-lena": {"file": "assets/voice-lena.m4a", "mime": "audio/mp4"},
              "b-voice-lena-note": {"file": "assets/voice-lena-note.m4a", "mime": "audio/mp4"}},
    "messages": [
        msg(1, "t-master", "agent", 1, "Good morning. **Teaser cut** is rendering the second version."),
        voice(2, "t-media", -30, "b-voice-lena", 6, "Make a fifteen second teaser from Tuesday's screen recordings. Open on the week view."),
        msg(3, "t-media", "agent", -22, "Here is the first cut: 14 seconds, three scenes, with narration and on-screen text as tracks."),
        msg(4, "t-media", "agent", -21.9, "", kind="video", format="plain", blobs=[CUT]),
        msg(5, "t-media", "owner", -12, "Two fixes.", reply_ref=[4, -21.9], marked=[CUT], marks=[
            {"number": 1, "blob": "m-vid-cut", "note": "", "at_ms": 11000,
             "rect": {"x": 0.37, "y": 0.26, "w": 0.48, "h": 0.2}},
            {"number": 2, "blob": "m-vid-cut", "note": "Cut this in half", "start_ms": 4200, "end_ms": 8800},
        ], spoken=[{"mark": 1, "blob": {"id": "b-voice-lena-note", "mime": "audio/mp4", "size": 11000, "duration": 2}, "transcript": "Wrong logo here."}]),
        msg(6, "t-media", "owner", -10, "And the script.", reply_ref=[4, -21.9], marked=[CUT], marks=[
            {"number": 1, "blob": "m-vid-cut", "track": "m-sub-cut-narration", "cue": 1, "cue_edit": "change", "start_ms": 300, "end_ms": 3800,
             "suggest": "Your week lives in five tabs.", "note": ""},
        ]),
        progress(7, "t-media", -8, [
            "Fixing the logo on the end card and halving the drag section.\n\n⏺ Edit(timeline/teaser.otio)",
            "Re-voiced the first line with your wording. Rendering the second cut now.\n\n⏺ Bash(ffmpeg -i timeline-v2.mov -c:v libx264 -crf 18 teaser-v2.mp4)",
        ], plan=plan(4, ["Fix the logo on the end card", "Halve the drag section", "Re-voice the first line", "Mix the whoosh down 6 dB",
                         "Render the second cut", "Check loudness"])),
        msg(8, "t-sound", "owner", -90, "I need a whoosh for the cut at 0:04. Keep it soft."),
        msg(9, "t-sound", "agent", -88, "One soft whoosh, 1.6 seconds:"),
        msg(10, "t-sound", "agent", -87.9, "", kind="audio", format="plain", blobs=[WHOOSH]),
    ],
    "rename": COMMON_RENAME + [['"mock-device"', '"Lena’s iPhone"']],
}

# ---------------------------------------------------------------------------------
# Company: Ilya, founder; northwind, with a chief, leads, and members.
# ---------------------------------------------------------------------------------
PRICING = {"page": "2026-11-16-pricing-options", "title": "Pricing options", "blob": "page-pricing"}
company = {
    "server": SERVER, "project_files": [], "tasks": [], "schedules": [],
    "groups": [{"id": "g-hub", "name": "home"}, {"id": "g-nw", "name": "northwind"}],
    "topics": [
        topic("t-master", "Master", "idle", "g-hub", master=True),
        topic("t-chief", "Chief of staff", "idle", "g-nw", read=False),
        topic("t-eng", "Engineering lead", "running", "g-nw"),
        topic("t-growth", "Growth lead", "idle", "g-nw", read=False),
        topic("t-support", "Support lead", "idle", "g-nw"),
        topic("t-sync", "Calendar sync bug", "running", "g-nw"),
        topic("t-approval", "Booking API release", "approval", "g-nw", read=False, reload_pending=False),
        topic("t-pricing", "Pricing page test", "idle", "g-nw"),
        topic("t-inbox", "Inbox triage", "idle", "g-nw"),
    ],
    "teams": {"t-chief": ["t-eng", "t-growth", "t-support"], "t-eng": ["t-sync", "t-approval"], "t-growth": ["t-pricing"], "t-support": ["t-inbox"]},
    "muted": ["t-eng", "t-growth", "t-support", "t-sync", "t-approval", "t-pricing", "t-inbox"], "kept": [], "queues": {},
    "tools": {"t-eng": [{"name": "Bash", "detail": "vendetta agent list"}], "t-sync": [{"name": "Bash", "detail": "pytest tests/sync -k recurring"}]},
    "sessions": [{"name": "northwind", "cwd": "/home/ilya/projects/northwind"}],
    "pins": {"t-growth": [PRICING]}, "pages": {"page-pricing": PRICING},
    "blobs": {"page-pricing": {"file": "assets/pricing.html", "mime": "text/html"}},
    "approvals": [{"key": "deploy", "n": 94, "min": 3, "approval": {
        "tool": "Bash", "title": "Push the release and its tag",
        "code": "git push origin main &&\ngit tag -a v4.2.0 -m 'Release 4.2.0' &&\ngit push origin v4.2.0",
        "reason": "Pushing to a remote needs approval."}}],
    "messages": [
        msg(1, "t-master", "agent", 1, "Good morning. The Monday report is in, and one release waits for your approval."),
        msg(2, "t-chief", "owner", -6, "Collect last week's work from each lead and report.", origin={"kind": "schedule", "name": "monday"}),
        msg(3, "t-chief", "agent", -2, "**Week 46**\n\n**Engineering.** Booking API 4.2 is ready and waits for your approval to push. The recurring-event sync bug is reproduced; a fix is in review.\n\n"
            "**Growth.** Three pricing options compared on October's 412 trials. The growth lead needs your pick before the test starts.\n\n"
            "**Support.** 38 conversations, median first reply 2 h 10 min. Six were about calendar sync; they're linked to the bug.\n\n"
            "Two things need you: the release approval and the pricing choice."),
        msg(4, "t-growth", "owner", -50, "Compare the three pricing options on October's trials and tell me which to test.",
            origin={"kind": "agent", "name": "Chief of staff", "topic": "t-chief"}),
        msg(5, "t-growth", "agent", -44, "Per booking converts best but earns least per account. The flat team plan is the best balance. The comparison is on the page; pick one there and I'll start the test.",
            blobs=[{"id": "page-pricing", "mime": "text/html", "size": 2600, "file_name": "2026-11-16-pricing-options.html"}]),
        msg(6, "t-eng", "owner", -50, "Report last week's engineering work and what's blocked.", origin={"kind": "agent", "name": "Chief of staff", "topic": "t-chief"}),
        progress(7, "t-eng", -3, ["Asking both members for their state.\n\n⏺ Bash(vendetta agent list)"]),
        msg(8, "t-support", "owner", -50, "Report last week's support numbers.", origin={"kind": "agent", "name": "Chief of staff", "topic": "t-chief"}),
        msg(9, "t-support", "agent", -46, "38 conversations, median first reply 2 h 10 min. Six about calendar sync."),
        msg(10, "t-sync", "owner", -90, "Recurring events drift by an hour after the clock change. Reproduce it and fix it.", origin={"kind": "agent", "name": "Engineering lead", "topic": "t-eng"}),
        progress(11, "t-sync", -4, ["Reproduced: the recurrence rule is expanded in UTC. Running the sync tests with the fix.\n\n⏺ Bash(pytest tests/sync -k recurring)"]),
        msg(12, "t-approval", "owner", 1, "Cut the 4.2 release once the tests pass.", origin={"kind": "agent", "name": "Engineering lead", "topic": "t-eng"}),
        progress(13, "t-approval", 2.5, ["All 312 tests pass. Tagging and pushing 4.2.0."]),
        msg(14, "t-pricing", "agent", -40, "Ready to start once a pricing option is picked."),
        msg(15, "t-inbox", "owner", -200, "New support email: calendar sync is off by an hour.", origin={"kind": "schedule", "name": "support-inbox"}),
        msg(16, "t-inbox", "agent", -198, "Tagged as calendar sync and linked to the open bug. Replied with the workaround."),
    ],
    "rename": COMMON_RENAME + [['"mock-device"', '"Ilya’s iPhone"']],
}

# The developer world a moment earlier, for clips: the cleanup agent is still working, and asks 14 seconds in.
def asking(world, title, messages, card, token, header, prompt, choice, then, tool):
    """`world` with t-question working on `messages`; its `card` arrives 14 s after the app connects."""
    out = dict(world)
    out["topics"] = [dict(t, title=title, state="running", read=READ) if t["id"] == "t-question" else t for t in world["topics"]]
    out["messages"] = [m for m in world["messages"] if m["topic"] != "t-question"] + messages + [dict(card, hidden=True)]
    out["tools"] = dict(world["tools"], **{"t-question": [tool]})
    out["on"] = dict(world["on"])
    out["on"]["connect"] = [{"after": 14, "show": [card["n"], card["min"]], "state": {"t-question": "question"}, "lanes": True}]
    out["on"][f"press:q:{token}:0:pick-0:0"] = [
        {"cleared": [card["n"], card["min"]]},
        {"message": answered("t-question", header, prompt, choice)},
        {"state": {"t-question": "running"}, "tools": {"t-question": [tool]}, "lanes": True},
        {"after": 16, "message": {"topic": "t-question", "from": "agent", "format": "progress", "responses": [then]}},
    ]
    return out


dev_ask = asking(
    dev, "Clean up old tables", [m for m in dev["messages"] if m["topic"] == "t-question" and m["n"] != 7],
    question(7, "t-question", 9.9, "demo", DROP[0], DROP[1],
             [("Drop it", "Removes the table and the unused foreign key"), ("Keep it", "Leave it for the next cleanup")]),
    "demo", DROP[0], DROP[1], "Drop it",
    "Dropping `sessions_old` and its foreign key in one migration.\n\n⏺ Bash(sqlx migrate add drop_sessions_old)",
    {"name": "Grep", "detail": "sessions_old in crates/"})
# The hero film's take, in the web take's words (media/worlds/dev-hero.ts).
RATE = "Where should the limiter keep its counters?"
dev_hero = asking(
    dev, "Add rate limiting", [
        msg(5, "t-question", "owner", 4, "Add rate limiting to the public API, per API key."),
        msg(6, "t-question", "agent", 5, "The API runs as three replicas, so a limit kept in memory would be three times the configured rate."),
    ],
    question(7, "t-question", 9.9, "rate", "", RATE,
             [("Redis", "Shared by all replicas"), ("Postgres", "No new service"), ("In process", "Simplest, per replica")]),
    "rate", "", RATE, "Redis", "Redis it is. I'm writing the limiter layer with a sliding window per key now.",
    {"name": "Read", "detail": "deploy/compose.yaml"})
dev_hero["messages"] = [dict(m, text=m["text"].replace("**Clean up old tables** asks whether to drop `sessions_old`", "**Add rate limiting** is reading the deploy config")) if m["topic"] == "t-master" else m for m in dev_hero["messages"]]

# Before the voice note about the flag, for recording one. The mock transcribes every note alike.
FLAG = "Put the new checkout flow behind a flag, and keep the old one as the default until Friday."
dev_voice = dict(dev, messages=[m for m in dev["messages"] if not (m["topic"] == "t-checkout" and m["n"] in (12, 13))],
                 rename=dev["rename"] + [["Please check why the scheduler retries twice", FLAG],
                                         ["Got it: **voice**", "The new flow is behind `checkout_v2`, off by default, and the old one stays the default until Friday."]])

# The same conversation when the first cut has just arrived, for the viewer shots.
video_review = dict(video, messages=[m for m in video["messages"] if not (m["topic"] == "t-media" and m["n"] > 4)], tools={},
                    topics=[topic("t-master", "Master", "idle", "g-hub", master=True), topic("t-media", "Teaser cut", "idle", "g-film"),
                            topic("t-sound", "Sound effects", "idle", "g-film")])

def overview(me, display, project, shares, people):
    """The People page's overview (the app's MockPeople): ME sharing PROJECT with SHARES
    (name, display name) among PEOPLE (name, display name)."""
    shared = {name for name, _ in shares}
    return {
        "me": {"name": me, "display_name": display, "admin": True,
               "line": "1 project" + (f" · shared with {', '.join(d for _, d in shares)}" if shares else ""),
               "projects": [{"name": project, "sandbox": True, "state": "running", "shared_with": [
                   {"person": name, "display_name": d, "share": f"s-{project}-{name}"} for name, d in shares]}]},
        "people": [{"name": name, "display_name": d, "status": "online", "setup": None, "fix": None, "account": None,
                    "address": {"state": "live", "url": f"https://vendetta-{name}.example.ts.net/"},
                    "line": "Claude · Git · Voice" + (" · 1 project" if name in shared else ""), "project_sharing": {},
                    "projects": [{"name": project, "owner": "me", "share": f"s-{project}-{name}", "state": "running"}] if name in shared else []}
                   for name, d in people],
        "projects": {project: []},
    }


family["people_overview"] = overview("peter", "Peter", "groceries", [("ani", "Ani")], [("ani", "Ani")])
friends["people_overview"] = overview("dessi", "Dessi", "trail-maps", [("tom", "Tom"), ("rui", "Rui")], [("tom", "Tom"), ("rui", "Rui")])
# Before Rui has the project, for the share sheet.
friends_share = dict(friends, given=friends["given"][:1],
                     projects={"dessi": [container("trail-maps", "dessi", [("s-trail-tom", "Tom")], agents=2)], "tom": [], "rui": []},
                     people_overview=overview("dessi", "Dessi", "trail-maps", [("tom", "Tom")], [("tom", "Tom"), ("rui", "Rui")]))

# Before Ani is added, for the Add Person sheet.
family_new = dict(family, people=family["people"][:1], given=[], instances=[],
                  projects={"peter": [container("groceries", "peter", agents=2)]}, shared_projects={},
                  people_overview=overview("peter", "Peter", "groceries", [], []))

WORLDS = {"family-new": family_new, "dev": dev, "dev-ask": dev_ask, "dev-voice": dev_voice, "dev-hero": dev_hero, "family": family, "friends": friends, "friends-share": friends_share, "video": video,
          "video-review": video_review, "company": company}


if __name__ == "__main__":
    os.makedirs(os.path.join(HERE, "worlds"), exist_ok=True)
    for name, world in WORLDS.items():
        with open(os.path.join(HERE, "worlds", name + ".json"), "w") as f:
            json.dump(world, f, indent=1, ensure_ascii=False)
            f.write("\n")
        print(name, len(world["messages"]), "messages")
