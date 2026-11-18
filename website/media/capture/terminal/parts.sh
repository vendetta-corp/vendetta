#!/bin/sh
# The telling part of a terminal clip that has no layout for a phone, as a still a phone can
# read: sh media/capture/terminal/parts.sh. Each is cut from the clip's published poster.
set -eu
cd "$(dirname "$0")/../../.."
part() { # slug  crop (WxH+X+Y of the poster)  alt
  out="site/public/media/$1-part.png"
  magick "site/public/media/$1.jpg" -crop "$2" +repage "$out"
  size=$(magick identify -format '"width": %w, "height": %h' "$out")
  cat > "media/manifest/$1-part.json" <<JSON
{
  "slug": "$1-part",
  "kind": "still",
  "surface": "terminal",
  "src": "/media/$1-part.png",
  $size,
  "alt": "$3",
  "frame": "terminal"
}
JSON
  echo "part $1-part"
}
part tab-labels 960x420+0+240 "Part of a tmux window: the status bar, with a tab per agent labelled with its provider, state, and title"
part chooser-preview 1040x760+0+470 "Part of the chooser: the selected agent's terminal in the preview, with a prompt being typed into it"
