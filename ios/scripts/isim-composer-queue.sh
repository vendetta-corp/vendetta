#!/bin/bash
# The composer's Queue in isim, on the app's own mock (-UITestScenario paired):
# a running chat with text typed shows Queue beside Send; tapping it queues the
# text, and Stop and the mic come back; holding Send opens no menu and sends;
# Simple mode has no Queue. One isim process per case, all at once, each capped at 8 GB.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-composer-queue.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario composer "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }

open="wait 4; openurl vendetta://topic/t-running; wait 4"
# Every case at once, each its own isim process with its own device data; then the checks.
run queue "$open; dump views $out/typed.txt; shot $out/typed.png; tapid queue-turn; wait 5; dump views $out/queued.txt; shot $out/queued.png; wait 10; tapid queue-bar; wait 5; dump views $out/sheet.txt; quit" MUX_DRAFT="after this"
run hold "$open; holdid send 1.2; wait 2; dump views $out/held.txt; shot $out/held.png; quit" MUX_DRAFT="held send"
run simple "$open; dump views $out/simple.txt; shot $out/simple.png; quit" MUX_DRAFT="simple" MUX_SIMPLE=1
cases_done

check has typed queue-turn
check has typed send
check not has typed stop-turn
check not has queued queue-turn
check has queued stop-turn
check not has queued send
# The queue's sheet lists it after the two the mock starts with (the mock answers slowly in isim).
listed() { grep -q 'UILabel .* text=after this$' "$out/sheet.txt" && grep -q 'text=Then run the full suite on CI$' "$out/sheet.txt"; }
check listed

# No menu opens: the hold is a press, which sends, and the box empties.
check has held stop-turn
check not has held queue-turn
sent() { grep -q 'UILabel .* text=held send$' "$out/held.txt"; }
check sent

check has simple send
check not has simple queue-turn

[ $failed = 0 ] && echo "isim composer queue passed" || echo "isim composer queue FAILED"
exit $failed
