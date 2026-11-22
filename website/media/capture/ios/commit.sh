#!/bin/bash
# Stages and commits this capture's own files only. Usage: commit.sh "message" SLUG...
set -euo pipefail
cd "$(dirname "$0")/../../.."
message=$1; shift
files=(media/capture/ios)
for slug in "$@"; do
  for f in "media/manifest/$slug.json" site/public/media/"$slug"{-dark.png,-light.png,.mp4,.jpg}; do
    [ -f "$f" ] && files+=("$f")
  done
done
for try in 1 2 3 4 5; do
  if git add -- "${files[@]}" && git commit -q -m "$message" -m "Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>" -- "${files[@]}"; then
    git log --oneline | head -1; exit 0
  fi
  sleep 3
done
exit 1
