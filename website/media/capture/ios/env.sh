# Sourced by the other scripts. Everything this capture writes stays under $S and the
# product worktree $WT; nothing is shared with the product's own simulator runs.
export S=${S:-$HOME/.cache/vendetta-site-ios}
export WT=${WT:-$HOME/projects/vendetta-wt/site-ios}
export TOOLS=${TOOLS:-$HOME/.local/share/vendetta-ios/tools}
export ISIM_SRC=$WT/ios
export ISIM_KIT_DIR=$WT/target/isim/kit
export ISIM_DATA=$S/isim-data
export HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
export SITE=$(cd "$HERE/../../.." && pwd)
mkdir -p "$S" "$ISIM_DATA" "$S/shots"
# Runs a command at low priority with a memory cap.
capped() { nice -n 15 systemd-run --user --scope -q -p MemoryMax=8G "$@"; }
# Waits until the machine has room: load under 24 and 10 GB available.
guard() {
  while :; do
    load=$(cut -d' ' -f1 /proc/loadavg | cut -d. -f1)
    avail=$(awk '/MemAvailable/ {print int($2/1048576)}' /proc/meminfo)
    if [ "$load" -lt 24 ] && [ "$avail" -ge 10 ]; then return 0; fi
    echo "waiting: load $load, ${avail}G available" >&2
    sleep 30
  done
}
