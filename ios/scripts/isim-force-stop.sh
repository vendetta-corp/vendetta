#!/bin/bash
# Stop, then Force stop, in isim on the app's own mock (-UITestScenario paired): Payment
# retries' agent runs on after Stop, so its chat's menu counts "Stopping 0:0x", then offers
# Force stop, which asks first and ends it; the chat then shows it exited. One driven isim
# process, capped, waiting on the screen.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-force-stop.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario force-stop "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
# The open menu's Stop item, as the dump names it.
item() { grep -o 'id=menu-\(Stop agent\|Stopping 0:[0-9][0-9]\|Force stop\)' "$out/$1.txt" | head -1; }
ticked() { [[ $(item stopping) == *Stopping* ]] && [ -n "$(item ticked)" ] && [ "$(item stopping)" != "$(item ticked)" ]; }

# An open menu is drawn as it was opened: close it and open it again (the chat again first, as a
# tap outside may land on an alert) until it shows ITEM, in $out/NAME.txt.
menu_until() {
  local want=$1 name=$2 end=$((SECONDS + ${VENDETTA_TEST_ISIM_WAIT_MS:-120000} / 1000))
  while :; do
    to "tap 30 500; wait 1; openurl vendetta://topic/t-payments; wait 1; tapid chat-actions"
    look "$name"
    grep -q "id=$want" "$out/$name.txt" && return 0
    [ $SECONDS -ge $end ] && { echo "$case_name: no $want" >&2; return 1; }
  done
}

stops() {
  until_says Master; to "openurl vendetta://topic/t-payments"; until_has chat-actions
  to "tapid chat-actions"; until_has "menu-Stop agent"
  look menu; to "shot $out/stop-menu.png; tapid menu-Stop agent"
  until_has "alert-Stop agent"
  look asking; to "shot $out/stop-asking.png; tapid alert-Stop agent"
  # The agent runs on: the menu counts, and opened again reads a later time, or Force stop.
  menu_until "menu-Stopping 0:0" stopping; to "shot $out/stopping.png"
  menu_until "menu-\\(Stopping 0:0[1-9]\\|Force stop\\)" ticked; to "shot $out/ticked.png"
  # Past ten seconds the same item is Force stop, and asks first.
  menu_until "menu-Force stop" force-menu; to "shot $out/force-menu.png; tapid menu-Force stop"
  until_has "alert-Force stop"
  look force-asking; to "shot $out/force-asking.png; tapid alert-Force stop"
  # Exited: auto-delete counts down, as only for a stopped chat.
  until_says "Deletes in"
  menu_until "menu-Delete agent" ended; to "shot $out/ended.png"
}
# The Stop is stamped a minute ahead, so the menu stays "Stopping 0:00" that long however slow isim runs.
drive stops stops MUX_STOPPING_LEAD_MS=60000
cases_done

check has menu "menu-Stop agent"
check has asking "alert-Stop agent"
check ticked
check has force-menu "menu-Force stop"
check grep -q 'text=Force stop this agent?' "$out/force-asking.txt"
check grep -q "text=It didn't exit when stopped" "$out/force-asking.txt"
check not has ended "menu-Force stop"
check grep -q "text=.*Deletes in" "$out/ended.txt"
check not grep -q 'id=menu-Stopping' "$out/ended.txt"

[ $failed = 0 ] && echo "isim force stop passed" || echo "isim force stop FAILED"
exit $failed
