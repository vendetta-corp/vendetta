#!/bin/bash
# A running chat whose turn began fifteen minutes ago, by the worker, in isim on the app's own
# mock (-UITestScenario paired, MUX_TURN_STARTED): its working line counts from that start
# ("Working · 15m …"), never from this open, and still counts from it once the chat is opened
# again: isim is slow enough that a minute or more may pass by then, so later minutes count too.
# One driven isim process, capped, waiting on the screen.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-turn-start.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario turn-start "${1:-}"

opens() {
  until_says Master; to "openurl vendetta://topic/t-running"; until_has working-elapsed; until_says "1[5-9]m "
  look first; to "shot $out/turn-start.png"
  # Away and back: the same start, never a timer started at this open.
  to "openurl vendetta://topic/t-payments"; until_has chat-actions
  to "openurl vendetta://topic/t-running"; until_has working-elapsed; until_says "1[5-9]m "
  look again
}
drive opens opens MUX_TURN_STARTED=t-running
cases_done
check grep -q "id=working-elapsed" "$out/first.txt"
check grep -Eq "text=.*1[5-9]m [0-9]+s" "$out/first.txt"
check grep -Eq "text=.*1[5-9]m [0-9]+s" "$out/again.txt"

[ $failed = 0 ] && echo "isim turn start passed" || echo "isim turn start FAILED"
exit $failed
