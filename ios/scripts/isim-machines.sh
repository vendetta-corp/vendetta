#!/bin/bash
# Container project machines in isim, on the app's own mock with sharing (MUX_SHARING): garden
# runs on the box lab, and its Container sheet says so; with MUX_UPDATING=garden it is being
# made again on a new image, as updating every machine does: the sheet reads Updating with the
# job's progress and offers none of its actions, and its chat's badge says updating; a new
# project offers where it runs, this computer or a box.
# One isim process per case, all at once, driven from here and waiting on the screen. With SHOTS
# set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-machines.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario machines "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

panel() {
  until_says Master; to "openurl vendetta://project/garden"
  until_has project-actions
  to "tapid project-actions"
  # "Container…" ends in no word character: matched as a fixed string.
  wait_for grep -qF "id=menu-Container…"
  to "tapid menu-Container…"
  until_has machine-state
}
box() { panel; until_says lab; look box; to "shot $out/box.png"; }
updating() {
  panel; until_has machine-updating; until_says "Update each machine"
  look updating; to "shot $out/updating.png"
}
picker() {
  until_says Master; to "tapid chats-layout"
  until_has new-container-project
  to "tapid new-container-project"
  until_has container-box
  look picker; to "shot $out/picker.png; taptext This computer"
  until_has menu-studio
  look boxes; to "shot $out/boxes.png; tapid menu-lab"
  until_says "runs on lab"
  look picked; to "shot $out/picked.png"
}
drive box box MUX_SHARING=1
drive updating updating MUX_SHARING=1 MUX_UPDATING=garden
drive picker picker MUX_SHARING=1
cases_done

check says box "Runs on"
check says box "lab"
check has box machine-start
check says updating "Updating"
check says updating "Update each machine when it is idle"
check says updating "Runs on"
check not has updating machine-start
check not has updating machine-finish
check not has updating machine-update-simple
check not has updating machine-remove
check not says updating "timed out"
check not says updating "Not finished"
check says picker "This computer"
check has boxes menu-studio
check says picked "Its container runs on lab, over SSH."

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi
exit $failed
