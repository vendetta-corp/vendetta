#!/bin/bash
# A chat running only for background work its ended turn left, in isim on the app's own mock
# (-UITestScenario paired, MUX_BACKGROUND): its working line says "Background · 2 jobs · 12m",
# the time since the turn ended by the worker, with no turn's timer, and still counts from it
# once the chat is opened again: isim is slow enough that a minute or more may pass by then. One driven isim process, capped, waiting on the screen.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-background.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario background "${1:-}"

opens() {
  until_says Master; to "openurl vendetta://topic/t-running"; until_says "Background · 2 jobs · 1[2-9]m"
  look first; to "shot $out/background.png"
  # Away and back: the same words, never a timer started at this open.
  to "openurl vendetta://topic/t-payments"; until_has chat-actions
  to "openurl vendetta://topic/t-running"; until_says "Background · 2 jobs · 1[2-9]m"
  look again
}
drive opens opens MUX_BACKGROUND=t-running
cases_done
check grep -q "Background · 2 jobs · 1[2-9]m" "$out/first.txt"
check not grep -q "id=working-elapsed" "$out/first.txt"
check grep -q "Background · 2 jobs · 1[2-9]m" "$out/again.txt"
check not grep -q "id=working-elapsed" "$out/again.txt"

[ $failed = 0 ] && echo "isim background passed" || echo "isim background FAILED"
exit $failed
