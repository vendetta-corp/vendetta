#!/bin/bash
# The composer's Queue in isim, on the app's own mock (-UITestScenario paired):
# a running chat with text typed shows Queue beside Send; tapping it queues the
# text, and Stop and the mic come back; holding Send opens no menu and sends;
# Simple mode has no Queue; the working line's "Sending the last queued message"
# gives way to its symbol and number rather than widen the chat past the screen. One isim process per case, all at once, each capped at 8 GB,
# driven from here and waiting on the screen.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-composer-queue.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario composer "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
# The queue's sheet lists it after the two the mock starts with.
listed() { grep -q 'UILabel .* text=after this$' "$1" && grep -q 'text=Then run the full suite on CI$' "$1"; }
# The held send went: its text shows in the chat.
sent() { grep -q 'UILabel .* text=held send$' "$1"; }

# Each step waits for what it needs on the screen, as isim's frames and the in-app mock
# share the main thread and take longer the busier the machine is.
open() { until_says Master; to "openurl vendetta://topic/t-running"; until_has "$1"; }
queue() {
  open queue-turn
  look typed; to "shot $out/typed.png; tapid queue-turn"
  until_has stop-turn
  look queued; to "shot $out/queued.png; tapid queue-bar"
  wait_for listed
  look sheet
}
hold() {
  open send
  to "holdid send 1.2"
  wait_for sent
  look held; to "shot $out/held.png"
}
simple() { open send; look simple; to "shot $out/simple.png"; }
sending() {
  until_says Master; to "openurl vendetta://topic/t-notes"; until_has queue-bar
  look sending; to "shot $out/sending.png"
}
# Every case at once, each its own isim process with its own device data; then the checks.
drive queue queue MUX_DRAFT="after this"
drive hold hold MUX_DRAFT="held send"
drive simple simple MUX_DRAFT="simple" MUX_SIMPLE=1
drive sending sending MUX_QUEUE_SENDING=t-notes
cases_done

check has typed queue-turn
check has typed send
check not has typed stop-turn
check not has queued queue-turn
check has queued stop-turn
check not has queued send
check listed "$out/sheet.txt"

# No menu opens: the hold is a press, which sends, and the box empties.
check has held stop-turn
check not has held queue-turn
check sent "$out/held.txt"

check has simple send
check not has simple queue-turn

# The short form shows: the words did not fit beside the working lead.
check has sending queue-bar
check not grep -q 'UILabel .* text=Sending the last queued message$' "$out/sending.txt"

[ $failed = 0 ] && echo "isim composer queue passed" || echo "isim composer queue FAILED"
exit $failed
