#!/bin/bash
# Makes the demo worlds' media (voice notes, the launch film cut, photos) into worlds/assets.
# Everything is generated here: synthetic speech, drawn frames, no outside footage.
set -euo pipefail
cd "$(dirname "$0")/assets"
B=/usr/share/fonts/noto/NotoSans-Bold.ttf
R=/usr/share/fonts/noto/NotoSans-Regular.ttf
tmp=$(mktemp -d)

say() { # say FILE.m4a "text" [voice]
  espeak-ng -v "${3:-en-us}" -s 150 -w "$tmp/say.wav" "$2"
  ffmpeg -loglevel error -y -i "$tmp/say.wav" -c:a aac -b:a 48k "$1"
}
say voice-mara.m4a "The schema still has tables from the old login flow. Clean up whatever nothing reads any more."
say voice-mara-flag.m4a "Put the new checkout flow behind a flag, and keep the old one as the default until Friday."
say voice-ani.m4a "We're out of olive oil, and I need lemons for Saturday." en-us+f3
say voice-lena.m4a "Make a fifteen second teaser from Tuesday's screen recordings. Open on the week view." en-us+f2
say voice-lena-note.m4a "Wrong logo here." en-us+f2
# What Listen plays: a reply read aloud, as one piece.
espeak-ng -v en-us -s 155 -w "$tmp/listen.wav" "Two are ready. Number 412 needs a test. 398, pagination for orders, is ready. 405, structured request logs, is ready. 412, webhook retries, has no test for the backoff."
ffmpeg -loglevel error -y -i "$tmp/listen.wav" -c:a libmp3lame -b:a 64k listen.mp3

# Lena's launch film cut: three drawn scenes, 14 seconds, with a misspelt logo on the end card to mark.
card() { # card OUT SECONDS BG FILTERS
  ffmpeg -loglevel error -y -f lavfi -i "color=c=$3:s=1280x720:r=30:d=$2" -vf "$4" -c:v libx264 -pix_fmt yuv420p -profile:v main "$1"
}
card "$tmp/a.mp4" 4 0x10151f "drawtext=fontfile=$B:text='Northlight':fontcolor=white:fontsize=110:x=(w-text_w)/2:y=250,drawtext=fontfile=$R:text='Plan the week in one view':fontcolor=0x9fb3c8:fontsize=44:x=(w-text_w)/2:y=410"
days="drawbox=x=80:y=150:w=200:h=440:color=0xe7ecf2:t=fill,drawbox=x=300:y=150:w=200:h=440:color=0xe7ecf2:t=fill,drawbox=x=520:y=150:w=200:h=440:color=0xe7ecf2:t=fill,drawbox=x=740:y=150:w=200:h=440:color=0xe7ecf2:t=fill,drawbox=x=960:y=150:w=200:h=440:color=0xe7ecf2:t=fill"
tasks="drawbox=x=96:y=200:w=168:h=56:color=0x2f6fed:t=fill,drawbox=x=316:y=200:w=168:h=56:color=0x1f9d6b:t=fill,drawbox=x=316:y=270:w=168:h=56:color=0x2f6fed:t=fill,drawbox=x=756:y=200:w=168:h=56:color=0xe08a1e:t=fill,drawbox=x='536+(t/5)*220':y='340-(t/5)*140':w=168:h=56:color=0xd64545:t=fill"
card "$tmp/b.mp4" 5 0xf7f9fc "$days,$tasks,drawtext=fontfile=$B:text='Mon        Tue        Wed        Thu        Fri':fontcolor=0x44546a:fontsize=30:x=150:y=100,drawtext=fontfile=$R:text='Drag a task onto a day':fontcolor=0x10151f:fontsize=40:x=(w-text_w)/2:y=630"
card "$tmp/c.mp4" 5 0x10151f "drawbox=x=500:y=210:w=80:h=80:color=0x2f6fed:t=fill,drawtext=fontfile=$B:text='Nothlight 2':fontcolor=white:fontsize=84:x=600:y=205,drawtext=fontfile=$R:text='Out today':fontcolor=0x9fb3c8:fontsize=44:x=(w-text_w)/2:y=400"
printf "file '%s'\n" "$tmp/a.mp4" "$tmp/b.mp4" "$tmp/c.mp4" > "$tmp/list.txt"
ffmpeg -loglevel error -y -f concat -safe 0 -i "$tmp/list.txt" -c copy -movflags +faststart launch-cut.mp4
cat > launch-cut.narration.vtt <<'VTT'
WEBVTT

00:00:00.300 --> 00:00:03.800
Your week used to live in five different tabs.

00:00:04.200 --> 00:00:08.800
Now you drag a task onto a day and it stays there.

00:00:09.200 --> 00:00:13.600
Northlight 2 is out today.
VTT
cat > launch-cut.onscreen.vtt <<'VTT'
WEBVTT

00:00:00.300 --> 00:00:03.800
Plan the week in one view

00:00:04.200 --> 00:00:08.800
Drag a task onto a day

00:00:09.200 --> 00:00:13.600
Out today
VTT
# A whoosh for the cut, to mark on its waveform.
ffmpeg -loglevel error -y -f lavfi -i "anoisesrc=d=1.6:c=pink:a=0.6" -af "afade=t=in:d=0.5,afade=t=out:st=0.7:d=0.9,highpass=f=400" -c:a aac -b:a 64k whoosh.m4a

# Photos: a trail sign and a recipe card, drawn.
magick -size 1500x1000 gradient:'#7fa77a-#3d5f45' \
  \( -size 1500x260 gradient:'#9cc3e6-#d8e8f2' \) -gravity north -composite -gravity northwest \
  -fill '#5b4028' -draw 'rectangle 720,330 780,1000' \
  -fill '#f1e3b6' -stroke '#5b4028' -strokewidth 8 -draw 'polygon 420,300 1020,300 1090,370 1020,440 420,440' \
  -stroke none -fill '#3a2a18' -font "$B" -pointsize 56 -annotate +455+346 'Eagle Ridge  4.2 km' \
  -fill '#f1e3b6' -stroke '#5b4028' -strokewidth 8 -draw 'polygon 480,500 1060,500 1060,620 480,620 410,560' \
  -stroke none -fill '#3a2a18' -pointsize 54 -annotate +505+538 'Stone Hut  1.5 km' \
  -quality 88 trail-sign.jpg
magick -size 1200x1500 xc:'#f6efe2' -fill '#2b2118' -font "$B" -pointsize 84 -annotate +90+170 'Lemon chicken' \
  -font "$R" -pointsize 50 -fill '#4a3d30' -annotate +90+300 '1 whole chicken' -annotate +90+380 '3 lemons' \
  -annotate +90+460 '4 cloves garlic' -annotate +90+540 'Fresh thyme' -annotate +90+620 '500 g baby potatoes' \
  -annotate +90+700 'Olive oil, salt, pepper' -fill '#8a7a66' -pointsize 40 -annotate +90+840 'Oven 200 °C, 1 h 20 min' \
  -fill none -stroke '#c9b99f' -strokewidth 6 -draw 'rectangle 40,40 1160,1460' -quality 88 recipe.jpg
rm -r "$tmp"
ls -la
