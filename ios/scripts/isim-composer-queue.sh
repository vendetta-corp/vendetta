#!/bin/bash
# The composer's Queue in isim, on the app's own mock (-UITestScenario paired):
# a running chat with text typed shows Queue beside Send; tapping it queues the
# text, and Stop and the mic come back; holding Send opens no menu and sends;
# Simple mode has no Queue. One isim process per case, each capped at 8 GB.
#
# Usage: [S=<scratch dir on /home>] ios/scripts/isim-composer-queue.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# shims and builds this checkout's app into $S first.
set -uo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
# A scratch folder on /home (isim builds there), this checkout's own unless S names one.
S=${S:-$HOME/.cache/vendetta-isim/$(basename "$repo")}
mkdir -p "$S"
tools=~/.local/share/vendetta-ios/tools
mkdir -p "$S/out"
if [ "${1:-}" = --build ]; then
  export ISIM_KIT_DIR
  ISIM_KIT_DIR=$(bash "$tools/isim_kit.sh" "$repo") || exit 1
  S=$S ISIM_SRC=$repo/ios bash "$tools/isim_build.sh" | grep -E "error:|done:" || exit 1
fi
failed=0

# run NAME SCRIPT [env...]: one capped isim process; its view dumps land in $S/out/NAME-*.txt.
run() {
  local name=$1 script=$2
  shift 2
  # A scope runs in this environment: the app sees the MUX_ variables.
  env S="$S" "$@" systemd-run --user --scope -q -p MemoryMax="${ISIM_MEMORY_MAX:-8G}" \
    bash "$tools/isim_run.sh" "$script" --device iphone17pro > "$S/out/$name.log" 2>&1
}
has() { grep -q "id=$2\b" "$S/out/$1.txt"; }
check() {
  if "$@"; then echo "ok   $*"; else echo "FAIL $*"; failed=1; fi
}
not() { ! "$@"; }

open="wait 4; openurl vendetta://topic/t-running; wait 4"
run queue "$open; dump views $S/out/typed.txt; shot $S/out/typed.png; tapid queue-turn; wait 5; dump views $S/out/queued.txt; shot $S/out/queued.png; wait 10; tapid queue-bar; wait 5; dump views $S/out/sheet.txt; quit" MUX_DRAFT="after this"
check has typed queue-turn
check has typed send
check not has typed stop-turn
check not has queued queue-turn
check has queued stop-turn
check not has queued send
# The queue's sheet lists it after the two the mock starts with (the mock answers slowly in isim).
listed() { grep -q 'UILabel .* text=after this$' "$S/out/sheet.txt" && grep -q 'text=Then run the full suite on CI$' "$S/out/sheet.txt"; }
check listed

run hold "$open; holdid send 1.2; wait 2; dump views $S/out/held.txt; shot $S/out/held.png; quit" MUX_DRAFT="held send"
# No menu opens: the hold is a press, which sends, and the box empties.
check has held stop-turn
check not has held queue-turn
sent() { grep -q 'UILabel .* text=held send$' "$S/out/held.txt"; }
check sent

run simple "$open; dump views $S/out/simple.txt; shot $S/out/simple.png; quit" MUX_DRAFT="simple" MUX_SIMPLE=1
check has simple send
check not has simple queue-turn

[ $failed = 0 ] && echo "isim composer queue passed" || echo "isim composer queue FAILED"
exit $failed
