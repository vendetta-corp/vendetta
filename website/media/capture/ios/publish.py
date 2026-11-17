#!/usr/bin/env python3
"""Copies approved captures from $S/shots into site/public/media and writes their manifests.

  publish.py SLUG [SLUG...]      publish.py --all

A slug is published only if it has an entry in ASSETS below (alt text is written by hand, after
looking at the capture). Stills are published as shot, 1206x2622, with no retouching."""
import json, os, shutil, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
SITE = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
S = os.environ.get("S", os.path.expanduser("~/.cache/vendetta-site-ios"))
MEDIA = os.path.join(SITE, "site", "public", "media")
MANIFEST = os.path.join(SITE, "media", "manifest")

# slug: alt text. Stills have <slug>-dark.png and, where shot, <slug>-light.png.
ASSETS = {
    "screen-iphone": "The iPhone app's chat list for a developer: the Master on top, then atlas-api with one agent waiting on an approval, one asking whether to drop a table, one running, and one ready",
    "still-ios-chat": "A chat with a running agent on iPhone: its replies, a Rust snippet, its tool calls, and the working line above the composer showing the command running now and the elapsed time",
    "working-line": "The working line opened on iPhone: the Bash command running now and the agent's own plan, two steps done, one in progress, two to go",
    "question-buttons": "A question card on iPhone under the owner's voice note: Drop sessions_old? It has 0 rows, with Drop it marked recommended, Keep it, and Other",
    "approval": "An approval card on iPhone: the agent wants to run the sessions migration on staging; the command and the reason are shown above Allow once and Deny",
    "voice-note": "A sent voice note on iPhone with its waveform, length, and transcript, and the agent's reply to it",
    "listen": "The Listen player bar on iPhone reading a reply aloud, with a scrubber, pause, skip back and forward, and speed",
    "voice-mode": "Voice mode with the Master on iPhone: a sheet over the chat list with a microphone, Speak now, and Send Now",
    "marks-video": "The marks editor on a video on iPhone: a box drawn around the logo on one frame, and an In and Out segment on the filmstrip, both listed as marks",
    "cue-sheet": "The narration cue sheet on iPhone: the video frame, its filmstrip, and the three narration lines with their times, each with a menu to suggest a change",
    "new-agent": "The new agent composer on iPhone: a first message field, the project, an ephemeral switch, and chips for Agent, Claude, model, and effort",
    "new-manager": "The new chat composer on iPhone set to Manager: What should it get done?, the project, and chips for provider, model, and effort",
    "add-person": "The Add Person sheet on iPhone with a display name typed and the name it becomes",
    "share-project": "The Share sheet for the trail-maps project on iPhone: Rui chosen as the person to share with, and Tom listed under Shared with",
    "simple-mode": "The chat list in Simple mode on iPhone: chats by project with their state, and only chats and settings in the dock",
    "advanced-mode": "The same account in Advanced on iPhone: counts per state, history, the overview, tasks, and schedules in the dock",
    "alert-timer": "A chat on iPhone with a finished timer, an alarm alert saying the oven is hot, and a running countdown to baste the chicken with a cancel button",
    "live-activity": "The app's Live Activity views in its built-in test gallery, not a real lock screen: the lock screen card, the expanded Dynamic Island, and the compact forms, showing one agent that needs you and Claude's usage",
    "beat-family": "The shared Grocery list chat on Peter's iPhone: a pinned Groceries page, Ani's message from her own phone, a scheduled question to both, and the agent's replies",
    "beat-friends": "The shared trail-maps chat on Dessi's iPhone: messages marked From Tom and From Rui, Rui's photo of a trail sign, and the agent answering each by name",
    "beat-company": "A founder's chat list on iPhone: the Chief of staff managing an Engineering lead and a Growth lead, with their members folded under each and one approval waiting",
    "company-report": "The Monday report on iPhone: a schedule's prompt to the Chief of staff and its reply with a paragraph each for engineering, growth, and support",
    "family-list": "The chat list on Peter's iPhone with the groceries container project, shared with one person, and its two chats",
}
# slug: (alt text, seconds). Clips have <slug>.mp4 and <slug>.jpg in $S/clips.
CLIPS = {}


def size(path):
    out = subprocess.run(["magick", "identify", "-format", "%w %h", path], capture_output=True, text=True, check=True).stdout.split()
    return int(out[0]), int(out[1])


# Slugs published from another capture's files.
SOURCES = {"beat-family": "family-chat", "beat-friends": "friends-chat", "beat-company": "company-list"}


def still(slug):
    source = SOURCES.get(slug, slug)
    dark, light = (os.path.join(S, "shots", f"{source}-{theme}.png") for theme in ("dark", "light"))
    if not os.path.exists(dark):
        raise SystemExit(f"{slug}: no capture at {dark}")
    shutil.copyfile(dark, os.path.join(MEDIA, f"{slug}-dark.png"))
    width, height = size(dark)
    manifest = {"slug": slug, "kind": "still", "surface": "iphone", "src": f"/media/{slug}-dark.png"}
    if os.path.exists(light):
        shutil.copyfile(light, os.path.join(MEDIA, f"{slug}-light.png"))
        manifest["srcLight"] = f"/media/{slug}-light.png"
    manifest.update({"width": width, "height": height, "alt": ASSETS[slug], "frame": "phone"})
    return manifest


def clip(slug):
    alt, seconds = CLIPS[slug]
    video, poster = os.path.join(S, "clips", f"{slug}.mp4"), os.path.join(S, "clips", f"{slug}.jpg")
    shutil.copyfile(video, os.path.join(MEDIA, f"{slug}.mp4"))
    shutil.copyfile(poster, os.path.join(MEDIA, f"{slug}.jpg"))
    width, height = size(poster)
    return {"slug": slug, "kind": "clip", "surface": "iphone", "src": f"/media/{slug}.mp4", "poster": f"/media/{slug}.jpg",
            "width": width, "height": height, "seconds": seconds, "alt": alt, "frame": "phone"}


def main():
    names = list(ASSETS) + list(CLIPS) if sys.argv[1:] == ["--all"] else sys.argv[1:]
    os.makedirs(MEDIA, exist_ok=True)
    os.makedirs(MANIFEST, exist_ok=True)
    for slug in names:
        manifest = clip(slug) if slug in CLIPS else still(slug)
        with open(os.path.join(MANIFEST, slug + ".json"), "w") as f:
            json.dump(manifest, f, indent=2, ensure_ascii=False)
            f.write("\n")
        print("published", slug)


if __name__ == "__main__":
    main()
