#!/usr/bin/env python3
"""Copies approved captures from $S/shots into site/public/media and writes their manifests.

  publish.py SLUG [SLUG...]      publish.py --all

A slug is published only if it has an entry in ASSETS below (alt text is written by hand, after
looking at the capture). Stills are published as shot, 1206x2622, with no retouching but their
corners: each is cut to the screen's rounded corners, so a frame drawn around it meets the screen."""
import json, os, shutil, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
SITE = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
S = os.environ.get("S", os.path.expanduser("~/.cache/vendetta-site-ios"))
MEDIA = os.path.join(SITE, "site", "public", "media")
MANIFEST = os.path.join(SITE, "media", "manifest")

# slug: alt text. Stills have <slug>-dark.png and, where shot, <slug>-light.png.
ASSETS = {
    "screen-iphone": "The iPhone app's chat list for a developer: the Master on top, then atlas-api with one agent waiting on an approval, one asking whether to drop a table, one running, and one ready",
    "still-ios-chat": "A chat with a running agent on iPhone: its replies, a Rust snippet, its tool calls, and the working line above the composer",
    "working-line": "The working line opened on iPhone: the agent's progress on the fix, one step done, one in progress, one blocked, and the checks still to run",
    "question-buttons": "A question card on iPhone under the agent's findings: Drop sessions_old? It has 0 rows, with Drop it marked recommended, Keep it, and Other",
    "approval": "An approval card on iPhone: the agent wants to run the sessions migration on staging; the command and the reason are shown above Allow once and Deny",
    "voice-note": "A sent voice note on iPhone with its waveform, length, and transcript, and the agent's reply to it",
    "listen": "The Listen player bar on iPhone reading a reply aloud, with a scrubber, pause, skip back and forward, and speed",
    "voice-mode": "Voice mode with the Master on iPhone: a sheet over the chat list with a microphone, Speak now, and Send Now",
    "marks-video": "The marks editor on a video on iPhone: a box drawn around the logo on one frame with the note Wrong logo here, and an In and Out segment on the filmstrip with the note Cut this in half",
    "cue-sheet": "The narration cue sheet on iPhone: the video frame, its filmstrip, and the three narration lines with their times, each with a menu to suggest a change",
    "new-agent": "The new agent composer on iPhone: a first message field, the project, an ephemeral switch, and chips for Agent, Claude, model, and effort",
    "new-manager": "The new chat composer on iPhone set to Manager: What should it get done?, the project, and chips for provider, model, and effort",
    "add-person": "The Add person sheet on iPhone with a name typed, and what the person gets: their own Vendetta on this host, with Claude, Git, and Voice",
    "share-project": "Sharing trail-maps on iPhone: the Share sheet offers Rui; Tom has the project already",
    "simple-mode": "The chat list in Simple mode on iPhone: chats by project with their state, and no counts or history",
    "advanced-mode": "The same account in Advanced on iPhone: counts per state, and Chats and History",
    "alert-timer": "A chat with an agent on iPhone: a chime alert saying the snapshot is restored, and a running 25-minute countdown to look at the upgrade check, with a cancel button",
    "marks-photo-ios": "The marks editor on a photo on iPhone: a box drawn on the trail sign with the note Is this the fork before the hut?, listed as mark 1",
    "end-share": "The trail-maps project's sharing on iPhone: shared with Tom and Rui, each with Stop sharing, and what agents in the project get",
    "beat-family": "The shared Grocery list chat on Peter's iPhone: a pinned Groceries page, Ani's message from her own phone, a scheduled question to both, and the agent's replies",
    "beat-friends": "The shared trail-maps chat on Dessi's iPhone: messages marked From Tom and From Rui, Rui's photo of a trail sign, and the agent answering each by name",
    "beat-company": "A founder's chat list on iPhone: the Chief of staff managing an Engineering lead and a Growth lead, with their members folded under each and one approval waiting",
    "company-report": "The Monday report on iPhone: a schedule's prompt to the Chief of staff and its reply with a paragraph each for engineering, growth, and support",
    "family-list": "The chat list on Peter's iPhone with the groceries sandbox project, shared with one person, and its two chats",
}
# slug: (alt text, seconds). Clips have <slug>.mp4 and <slug>.jpg in $S/clips.
CLIPS = {
    "question-arrives": "On iPhone, an agent adding rate limiting is working; it asks where the limiter should keep its counters, Redis is chosen, and it works on. Shown as a sequence of states.",
    "question-buttons": "On iPhone, an agent cleaning up old tables asks whether to drop sessions_old; Drop it is chosen and the agent continues. Shown as a sequence of states.",
    "approval": "On iPhone, an approval card shows the migration command an agent wants to run on staging; after Allow once the card reads Allowed and the agent reports the result. Shown as a sequence of states.",
    "working-line": "On iPhone, the working line above the composer opens to the command running now and the agent's plan. Shown as a sequence of states.",
    "listen": "On iPhone, a reply is held, Listen is chosen from its menu, and the player bar reads it aloud. Shown as a sequence of states.",
    "marks-video": "On iPhone, a video opens in the marks editor: a box is drawn around the misspelt logo with a note, then an In and Out segment is marked with a second note. Shown as a sequence of states.",
    "share-project": "On iPhone, the trail-maps project's menu opens the Share sheet; Rui is chosen as the person to share with, above Tom who has it already. Shown as a sequence of states.",
    "simple-advanced": "On iPhone, the chat list in Simple mode, then Settings where Advanced is switched on, then the same list with counts, history, and the full dock. Shown as a sequence of states.",
    "voice-note": "On iPhone, the microphone is held and a voice note is recorded; it appears in the chat with its waveform and length, then its transcript, and the agent replies. Shown as a sequence of states.",
    "cue-sheet": "On iPhone, the marks editor lists a video's three narration lines with their times; one line's menu opens with Change, Remove, Add After, Add at Play Head, and Note. Shown as a sequence of states.",
    "new-agent": "On iPhone, the new agent composer with a first message typed and chips for type, provider, model, and effort; the provider menu opens with Claude, Codex, OMP, and OpenCode. Shown as a sequence of states.",
    "screen-iphone": "On iPhone, the chat list while an agent is working; it turns to a question, and the list shows the question and the count of agents that need you. Shown as a sequence of states.",
}


def size(path):
    out = subprocess.run(["magick", "identify", "-format", "%w %h", path], capture_output=True, text=True, check=True).stdout.split()
    return int(out[0]), int(out[1])


# Slugs published from another capture's files.
SOURCES = {"beat-family": "family-chat", "beat-friends": "friends-chat", "beat-company": "company-list"}


# The iPhone 17 Pro's screen corner radius as a share of its width: 62 of 402 points.
CORNER = 62 / 402


def mask(path):
    """PATH cut, in place, to the screen's rounded corners: outside them is transparent. Done twice it
    gives the same picture."""
    width, height = size(path)
    r = round(width * CORNER)
    subprocess.run(["magick", path, "(", "-size", f"{width}x{height}", "xc:black", "-fill", "white",
                    "-draw", f"roundrectangle 0,0,{width - 1},{height - 1},{r},{r}", ")",
                    "-alpha", "off", "-compose", "CopyOpacity", "-composite", "-strip", path], check=True)


def copy(shot, path):
    """SHOT written to PATH with its corners cut (mask) and quantized (pngquant, visually the same):
    the Mac Simulator's stills run to 600 KB, past the 500 KiB a tracked file may have."""
    shutil.copyfile(shot, path)
    mask(path)
    subprocess.run(["pngquant", "--quality", "80-98", "--strip", "--force", "--output", path, path], check=True)


def still(slug):
    source = SOURCES.get(slug, slug)
    dark, light = (os.path.join(S, "shots", f"{source}-{theme}.png") for theme in ("dark", "light"))
    if not os.path.exists(dark):
        raise SystemExit(f"{slug}: no capture at {dark}")
    copy(dark, os.path.join(MEDIA, f"{slug}-dark.png"))
    width, height = size(dark)
    # A slug that is also a clip keeps its still as <slug>-still; the files keep the plain name.
    manifest = {"slug": slug + "-still" if slug in CLIPS else slug, "kind": "still", "surface": "iphone", "src": f"/media/{slug}-dark.png"}
    if os.path.exists(light):
        copy(light, os.path.join(MEDIA, f"{slug}-light.png"))
        manifest["srcLight"] = f"/media/{slug}-light.png"
    manifest.update({"width": width, "height": height, "alt": ASSETS[slug], "frame": "phone"})
    return manifest


def clip(slug):
    info = json.load(open(os.path.join(S, "clips", f"{slug}.json")))
    video, poster = os.path.join(S, "clips", f"{slug}.mp4"), os.path.join(S, "clips", f"{slug}.jpg")
    shutil.copyfile(video, os.path.join(MEDIA, f"{slug}.mp4"))
    shutil.copyfile(poster, os.path.join(MEDIA, f"{slug}.jpg"))
    width, height = size(poster)
    manifest = {"slug": slug, "kind": "clip", "surface": "iphone", "src": f"/media/{slug}.mp4", "poster": f"/media/{slug}.jpg",
                "width": width, "height": height, "seconds": info["seconds"], "alt": CLIPS[slug], "frame": "phone"}
    if info["marks"]:
        manifest["marks"] = info["marks"]
    return manifest

# The repository's docs and README show some stills smaller, dark: path from the repository root, the
# capture, and the width it is scaled to.
REPO = os.path.dirname(SITE)
DOCS = {
    "docs/images/ios-list.png": ("screen-iphone", 804),
    "docs/images/ios-chat.png": ("still-ios-chat", 804),
    "docs/images/ios-question.png": ("question-buttons", 804),
    "docs/images/ios-dashboard.png": ("dashboard", 804),
    "website/docs/src/assets/product/ios-list.png": ("screen-iphone", 804),
    "website/docs/src/assets/product/ios-chat.png": ("still-ios-chat", 804),
    "website/docs/src/assets/product/ios-question.png": ("question-buttons", 804),
    "website/docs/src/assets/product/ios-dashboard.png": ("dashboard", 804),
    "docs/images/readme/iphone-screen-iphone.png": ("screen-iphone", 600),
    "docs/images/readme/iphone-question-buttons.png": ("question-buttons", 600),
    "docs/images/readme/iphone-approval.png": ("approval", 600),
}


def docs():
    for path, (source, width) in DOCS.items():
        shot = os.path.join(S, "shots", f"{source}-dark.png")
        if not os.path.exists(shot):
            raise SystemExit(f"{path}: no capture at {shot}")
        subprocess.run(["magick", shot, "-resize", f"{width}x", "-strip", os.path.join(REPO, path)], check=True)
        mask(os.path.join(REPO, path))
        print("published", path)


def main():
    names = list(ASSETS) + list(CLIPS) if sys.argv[1:2] == ["--all"] else [a for a in sys.argv[1:] if not a.startswith("--")]
    os.makedirs(MEDIA, exist_ok=True)
    os.makedirs(MANIFEST, exist_ok=True)
    for slug in names:
        if "--still" in sys.argv and slug not in ASSETS:
            continue
        manifest = clip(slug) if slug in CLIPS and "--still" not in sys.argv else still(slug)
        with open(os.path.join(MANIFEST, manifest["slug"] + ".json"), "w") as f:
            json.dump(manifest, f, indent=2, ensure_ascii=False)
            f.write("\n")
        print("published", slug)
    if "--all" in sys.argv or "--docs" in sys.argv:
        docs()


if __name__ == "__main__":
    main()
