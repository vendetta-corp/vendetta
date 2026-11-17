#!/bin/sh
# Stages what the web capture scripts own: their manifests (surface web or web-phone) and those slugs' files.
set -eu
cd "$(dirname "$0")/../../.."
for manifest in $(grep -lE '"surface": "web(-phone)?"' media/manifest/*.json); do
  slug=$(basename "$manifest" .json)
  git add "$manifest"
  for file in site/public/media/"$slug".mp4 site/public/media/"$slug".jpg site/public/media/"$slug".png site/public/media/"$slug"-dark.png site/public/media/"$slug"-light.png; do
    [ -e "$file" ] && git add "$file"
  done
done
git add media/capture/web media/worlds media/README.md media/.gitignore
