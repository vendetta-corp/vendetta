#!/bin/bash
# A question card in isim, on the app's own mock (-UITestScenario paired): tapping
# Other / custom puts the composer in reply to the card, saying "Your answer";
# a message sent while the question waits shows Waiting beside the one card.
# One isim process per case, all at once, each capped at 8 GB, driven from here
# and waiting on the screen. SHOTS=DIR keeps the screenshots there too.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-question.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario question "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=$2$" "$out/$1.txt"; }
# The live card, by its Cancel: the card's own identifier is not in the dump.
cards() { [ "$(grep -c 'id=action-Cancel\b' "$out/$1.txt")" = "$2" ]; }
# The composer's placeholder, and its quote of the card (what it asks) beside the card's own.
replying() { grep -q 'text=Your answer$' "$1" && [ "$(grep -c 'text=Backend$' "$1")" = 2 ]; }
held() { grep -q 'id=receipt-waiting\b' "$1" && grep -q 'text=Also check evictions$' "$1"; }

open() { until_says Master; to "openurl vendetta://topic/t-question"; until_has action-Cancel; }
custom() {
  open
  to "taptext Other / custom"
  wait_for replying
  look custom; to "shot $out/custom.png"
}
hold() {
  open
  until_has send
  to "tapid send"
  wait_for held
  look held; to "shot $out/held.png"
}
drive custom custom
drive hold hold MUX_DRAFT="Also check evictions" MUX_DRAFT_CHAT=t-question
cases_done

check replying "$out/custom.txt"
check cards custom 1
check not says custom "Reply to this message with your custom answer (up to 16 KiB)."
check held "$out/held.txt"
check cards held 1
check not has held receipt-read

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/custom.png "$out"/held.png "$SHOTS"/; fi
[ $failed = 0 ] && echo "isim question passed" || echo "isim question FAILED"
exit $failed
