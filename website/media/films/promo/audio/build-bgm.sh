#!/bin/sh
# The promo's music bed: fetches the track from its publisher (it is not kept in this
# repository), checks it, and cuts it to the film on bar lines.
#   sh media/films/promo/audio/build-bgm.sh OUT_DIR
# Track bars 6-7 (pads and the rise), 12-29 (drums in, then the full mix), then 56-63 (the
# track's own ending), joined on bar lines.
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
a0=$(at 24); a1=$(at 32 -0.006); b0=$(at 48 -0.006); b1=$(at 120 -0.006); c0=$(at 224 -0.006); c1=$(at 256)
len() { awk -v a="$1" -v b="$2" 'BEGIN { printf "%.6f", b - a - 0.005 }'; }
ffmpeg -v error -y -i "$src" -filter_complex "
 [0:a]atrim=$a0:$a1,asetpts=PTS-STARTPTS,afade=t=out:st=$(len $a0 $a1):d=0.005[a];
 [0:a]atrim=$b0:$b1,asetpts=PTS-STARTPTS,afade=t=in:st=0:d=0.005,afade=t=out:st=$(len $b0 $b1):d=0.005[b];
 [0:a]atrim=$c0:$c1,asetpts=PTS-STARTPTS,afade=t=in:st=0:d=0.005[c];
 [a][b][c]concat=n=3:v=0:a=1,aresample=48000[o]" -map "[o]" -c:a pcm_s16le "$out/bgm.wav"
