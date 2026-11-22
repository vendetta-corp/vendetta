#!/bin/bash
# Measures how fast the simulator saves screenshots: fps.sh SCALE EXT [DIR]  (DIR defaults to tmpfs)
. "$(dirname "$0")/env.sh"
export LC_ALL=C
scale=$1; ext=$2; dir=${3:-$XDG_RUNTIME_DIR/vendetta-site-ios-fps}
mkdir -p "$dir"; find "$dir" -name "f*.$ext" -delete
script="wait 4"$'\n'"openurl vendetta://topic/t-running"$'\n'"wait 3"
for i in $(seq -w 1 40); do script+=$'\n'"shot $dir/f$i.$ext"; done
WORLD=dev ISIM_SHOT_SCALE=$scale ISIM_TIMEOUT=120 "$HERE/run.sh" "$script"$'\n'"quit" > /dev/null 2>&1
n=$(ls "$dir"/f*."$ext" 2>/dev/null | wc -l)
[ "$n" -lt 2 ] && { echo "scale $scale .$ext: $n frames saved"; exit 0; }
first=$(stat -c %.Y "$(ls "$dir"/f*."$ext" | head -1)"); last=$(stat -c %.Y "$(ls "$dir"/f*."$ext" | tail -1)")
python3 -c "print(f'scale $scale .$ext in $dir: $n frames, {($n-1)/($last-$first):.1f} a second, $(file -b "$(ls "$dir"/f*."$ext" | head -1)" | cut -c1-40)')"
