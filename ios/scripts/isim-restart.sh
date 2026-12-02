#!/bin/bash
# Restart in isim on the app's own mock (-UITestScenario paired): Review the release checklist's
# Claude runs an older build, so its chat says "Claude 2.1.330 · update available" with Restart,
# which restarts it and the line goes. Fix flaky tests works, so its menu's Restart is refused
# as busy and asks first; confirmed, it restarts. One driven isim process, capped, waiting on
# the screen.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-restart.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario restart "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }

restarts() {
  until_says Master; to "openurl vendetta://topic/t-checklist"; until_has update-restart
  # The harness is named once the history came.
  until_says "Claude 2.1.330 · update available"
  look stale; to "shot $out/stale.png; tapid update-restart"
  # Restarted on the newest build: the line goes.
  wait_for not grep -q "id=update-text\b"
  look restarted; to "shot $out/restarted.png"
  # Working: Restart is refused as busy, asks, and confirmed restarts it.
  to "openurl vendetta://topic/t-running"; until_has chat-actions
  to "tapid chat-actions"; until_has "menu-Restart"
  look menu; to "tapid menu-Restart"
  until_has "alert-Restart"
  look asking; to "shot $out/asking.png; tapid alert-Restart"
  until_says "Restarted Fix flaky tests"
  look forced
}
drive restarts restarts
cases_done

check grep -q 'text=Claude 2.1.330 · update available' "$out/stale.txt"
check has stale update-restart
check not has restarted update-text
check has menu "menu-Restart"
check grep -q 'text=Restart Fix flaky tests?' "$out/asking.txt"
check grep -q 'text=It is working or waiting on a question' "$out/asking.txt"
check grep -q 'text=Restarted Fix flaky tests' "$out/forced.txt"

[ $failed = 0 ] && echo "isim restart passed" || echo "isim restart FAILED"
exit $failed
