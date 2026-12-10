#!/bin/bash
# The app's real-tier smoke in isim, on its own mock (-UITestScenario paired): what the unit
# tests (VendettaTests) can't show, that the app launches and its main screens draw and answer
# taps. Four cases, each its own isim process under ISIM_MEMORY_MAX (6G), all at once, driven
# from here and waiting on the screen:
#   chat      a chat opens from the list, a message typed and sent shows in it
#   question  Claude's dialog (MUX_DIALOG) is a card; a double tap on Not now sends it once
#   page      the Overview plugin page draws its lanes and agents' cards
#   fleet     through a coordinator (MUX_FLEET) the list marks each chat's worker; the
#             coordinator down, the banner says Direct to desk; back up, it goes
# What each screen shows, by state, is VendettaTests' (AppModelTests, PluginPageModelTests).
# With SHOTS set, the screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-smoke.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps-ios-checks.md).
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario smoke "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

chat() {
  until_says Master; look list; to "shot $out/list.png"
  to "openurl vendetta://topic/t-thinking"; until_has composer
  to "tapid composer; type Smoke check from isim"; until_has send
  to "tapid send"
  until_says "Smoke check from isim"; look chat; to "shot $out/chat.png"
}
# The press reaching the mock, in this case's log: isim then spends minutes laying out the
# answered chat (its main thread starved, no dump in time), so the screen after it is
# AppModelTests' (testAClaudeDialogIsACardWithoutCancelAnsweredByOnePick).
until_pressed() {
  local end=$((SECONDS + ${VENDETTA_TEST_ISIM_WAIT_MS:-120000} / 1000))
  until grep -q 'MOCK dialog press:' "$out/$case_name.log"; do
    [ $SECONDS -ge $end ] && { echo "$case_name: no press reached the mock" >&2; return 1; }
    sleep 0.2
  done
}
question() {
  until_says Master; to "openurl vendetta://topic/t-dialog"; until_has option-3
  look dialog; to "shot $out/dialog.png; tapid option-3; tapid option-3"
  until_pressed
}
page() {
  until_says Master; to "openurl vendetta://page/dashboard/overview"
  until_has lane-tab-working; to "tapid lane-tab-working"
  until_has card-conv-t-store; look page; to "shot $out/page.png"
}
gone() { ! grep -q "text=.*Direct to desk" "$1"; }
fleet() {
  until_says Master; until_has worker-mark-vm; look fleet-up; to "shot $out/fleet-up.png"
  to "openurl vendetta://mock-fleet/down"
  until_says "Direct to desk"; look fleet-direct; to "shot $out/fleet-direct.png"
  to "openurl vendetta://mock-fleet/up"
  wait_for gone; until_has worker-mark-vm; look fleet-back; to "shot $out/fleet-back.png"
}
drive chat chat
drive question question MUX_DIALOG=1
drive page page
drive fleet fleet MUX_FLEET=1 VENDETTA_TEST_FALLBACK_MS=3000 VENDETTA_TEST_RETRY_MS=5000
cases_done

check has list topic-master
check has chat composer
check says chat "Smoke check from isim"

check says dialog "Not now"
check has dialog option-3
check not grep -q "id=action-" "$out/dialog.txt"
check [ "$(grep -c 'MOCK dialog press:' "$out/question.log")" = 1 ]

check has page card-conv-t-store
check has page lane-tab-working

check has fleet-up worker-mark-vm
check has fleet-up worker-mark-desk
check not has fleet-up connection-banner
check has fleet-direct connection-banner
check has fleet-direct worker-mark-vm-unreachable
check not says fleet-back "Direct to"

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi
[ $failed = 0 ] && echo "isim smoke passed" || echo "isim smoke FAILED"
exit $failed
