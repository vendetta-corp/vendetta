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
ASSETS = {}
# slug: (alt text, seconds). Clips have <slug>.mp4 and <slug>.jpg in $S/clips.
CLIPS = {}


def size(path):
    out = subprocess.run(["magick", "identify", "-format", "%w %h", path], capture_output=True, text=True, check=True).stdout.split()
    return int(out[0]), int(out[1])


def still(slug):
    dark, light = (os.path.join(S, "shots", f"{slug}-{theme}.png") for theme in ("dark", "light"))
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
