#!/bin/bash
# A long chat opens on its newest message, in isim on the app's own mock (-UITestScenario
# paired, MUX_LONG_CHAT): its newest reply shows with no jump button; opened in place of
# another chat that was scrolled up, it is a chat of its own and opens on its newest message
# too. One driven isim process, capped, waiting on the screen. Jumping back from far up is
# ChatScrollTests': an isim drag coasts on past the top for minutes.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-chat-end.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario chat-end "${1:-}"

newest="Status 23"
opens() {
  until_says Master; to "openurl vendetta://topic/t-long"; until_says "$newest"
  look opened
  # Another chat in its place, scrolled up, then this one again: each opens on its own end.
  to "openurl vendetta://topic/t-running"; until_has chat-actions
  to "drag 200 250 200 700 1"
  to "openurl vendetta://topic/t-long"; until_says "$newest"
  look reopened
}
drive opens opens MUX_LONG_CHAT=24 MUX_LONG_ITEMS=0
cases_done
for view in opened reopened; do
  check grep -q "text=.*$newest" "$out/$view.txt"
  check not grep -q "id=jump-to-latest" "$out/$view.txt"
done

[ $failed = 0 ] && echo "isim chat end passed" || echo "isim chat end FAILED"
exit $failed
