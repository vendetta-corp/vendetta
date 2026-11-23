#!/bin/sh
# The use-case films' shared music bed: the promo's track (see build-bgm.sh and SOURCES.md),
# cut shorter on bar lines.
#   sh media/films/promo/audio/build-bgm-short.sh OUT_DIR
# Track bars 12-23 (four bars of drums coming in, eight of the full mix), then bars 56-63 (the
# track's own ending: a thinner bar, three full bars, a four-bar fade), joined on the bar line
# the way build-bgm.sh joins: 6 ms early, with 5 ms fades. 80 beats, 36.9 s.
set -eu
out=$1
url=https://assets.mixkit.co/music/371/371.mp3
sum=e241cba000ce12e52cadd4c9956274e391ef1f66d1e48a5dd40bfc21645aa489
src="$out/cat-walk.source.mp3"
mkdir -p "$out"
[ -f "$src" ] || curl -sfL -o "$src" "$url"
echo "$sum  $src" | sha256sum -c - >/dev/null
# The source grid (analysis/source/grid_drift.json, 1x-kickfit): beat 0 at T0, a beat every T seconds.
T0=0.24027323153339103
T=0.46155287488626057
at() { awk -v t0="$T0" -v t="$T" -v b="$1" -v d="${2:-0}" 'BEGIN { printf "%.6f", t0 + b * t + d }'; }
a0=$(at 48); a1=$(at 96 -0.006); b0=$(at 224 -0.006); b1=$(at 256)
alen=$(awk -v a="$a0" -v b="$a1" 'BEGIN { printf "%.6f", b - a }')
ffmpeg -v error -y -i "$src" -filter_complex "
 [0:a]atrim=$a0:$a1,asetpts=PTS-STARTPTS,afade=t=out:st=$(awk -v l="$alen" 'BEGIN { printf "%.6f", l - 0.005 }'):d=0.005[a];
 [0:a]atrim=$b0:$b1,asetpts=PTS-STARTPTS,afade=t=in:st=0:d=0.005[b];
 [a][b]concat=n=2:v=0:a=1,aresample=48000[o]" -map "[o]" -c:a pcm_s16le "$out/bgm-short.wav"
