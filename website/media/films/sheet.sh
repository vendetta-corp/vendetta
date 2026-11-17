#!/bin/sh
# A contact sheet of a render, one frame a second: sh sheet.sh FILE.mp4 OUT.jpg [columns] [tile width]
set -eu
cols=${3:-5}
seconds=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$1" | cut -d. -f1)
rows=$(( (seconds + cols) / cols ))
ffmpeg -v error -y -i "$1" -vf "fps=1,scale=${4:-480}:-1,tile=${cols}x${rows}" -frames:v 1 -q:v 4 "$2"
