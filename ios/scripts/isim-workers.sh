#!/bin/bash
# Workers in isim on the app's own mock (MockFleet, UITestScenario.swift): every chat's row and
# header show its worker's icon (desk Linux, vm macOS; isim opens no context menu on a hold, so
# the long press that names it is not driven here); Settings →
# Workers lists both and the admin gives desk an emoji; paired with worker desk itself
# (MUX_FLEET_WORKER), vm's chat reads but takes no input, its menu keeping what reads it and Mute.
# One isim process per case, all at once, driven from here and waiting on the screen. With SHOTS
# set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-workers.sh [--build]
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario workers "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -qF "$2" "$out/$1.txt"; }
closed() { ! grep -q "id=worker-icon-emoji\b" "$1" && grep -qF 🦀 "$1"; }

icons() {
  until_has worker-icon-vm
  look list; to "shot $out/list.png; openurl vendetta://topic/t-running"
  until_has chat-title
  look header; to "shot $out/header.png"
}
settings() {
  until_says Master; to "openurl vendetta://workers"
  until_has worker-row-desk
  look workers; to "shot $out/workers.png; tapid worker-row-desk"
  until_has worker-icon-emoji
  look sheet; to "shot $out/sheet.png; tapid worker-icon-emoji; type abc"
  until_has worker-icon-emoji-problem
  look bad; to "key backspace; key backspace; key backspace; type 🦀"
  wait_for grep -q "id=worker-icon-emoji-use\b"
  look typed; to "tapid worker-icon-emoji-use"
  # Saved: the sheet closes and desk's row shows the emoji.
  wait_for closed
  look picked; to "shot $out/picked.png"
}
readonly_chat() {
  until_has worker-icon-vm
  to "openurl vendetta://topic/t-running"
  until_says "can't be reached from here, so this chat is read-only"
  look readonly; to "shot $out/readonly.png; tapid chat-actions"
  until_has menu-Unmute
  look menu; to "shot $out/menu.png"
}

drive icons icons MUX_FLEET=1
drive settings settings MUX_FLEET=1 MUX_SHARING=1
drive readonly readonly_chat MUX_FLEET_WORKER=1
cases_done

check has list worker-icon-desk
check has header worker-icon-vm
check has workers worker-row-vm
check says workers macOS
check has bad worker-icon-emoji-problem
check not has picked worker-icon-emoji
check says picked 🦀
check not has readonly composer
check has readonly unreachable-composer-note
check has menu menu-Usage
check not has menu menu-Interrupt
check not has menu menu-Restart
check not has menu menu-Keep
check not has menu menu-Rename
[ -n "${SHOTS:-}" ] && mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null
exit $failed
