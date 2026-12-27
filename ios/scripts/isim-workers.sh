#!/bin/bash
# Workers in isim on the app's own mock (MockFleet, UITestScenario.swift): every chat's row and
# header name its worker in words, first in its place line; paired with worker desk itself
# (MUX_FLEET_WORKER), vm's chat takes input, and with vm unlinked (MUX_VM_DOWN) it only reads,
# its menu keeping what reads it and Mute.
# One isim process per case, all at once, driven from here and waiting on the screen. With SHOTS
# set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-workers.sh [--build]
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario workers "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -qF "$2" "$out/$1.txt"; }

icons() {
  until_has place-line
  look list; to "shot $out/list.png; openurl vendetta://topic/t-running"
  until_has chat-title
  look header; to "shot $out/header.png"
}
paired_chat() {
  until_has place-line
  to "openurl vendetta://topic/t-running"
  until_has composer
  look paired; to "shot $out/paired.png"
}
readonly_chat() {
  until_says "vm offline"
  to "openurl vendetta://topic/t-running"
  until_says "vm isn't linked to the coordinator"
  look readonly; to "shot $out/readonly.png; tapid chat-actions"
  until_has menu-Unmute
  look menu; to "shot $out/menu.png"
}

drive icons icons MUX_FLEET=1
drive paired paired_chat MUX_FLEET_WORKER=1
drive readonly readonly_chat MUX_FLEET_WORKER=1 MUX_VM_DOWN=1
cases_done

check says list "desk · "
check says list "vm · "
check says header "vm"
check has paired composer
check not has paired unreachable-composer-note
check not has readonly composer
check has readonly unreachable-composer-note
check has menu menu-Usage
check not has menu menu-Interrupt
check not has menu menu-Restart
check not has menu menu-Keep
check not has menu menu-Rename
[ -n "${SHOTS:-}" ] && mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null
exit $failed
