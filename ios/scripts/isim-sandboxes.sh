#!/bin/bash
# Sandbox projects in isim, on the app's own mock with sharing (MUX_SHARING): garden's sandbox
# runs on the SSH host lab, and its Sandbox sheet says so; with MUX_UPDATING=garden it is being
# made again on a new image, as updating every sandbox does: the sheet reads Updating with the
# job's progress and offers none of its actions, and its chat's badge says updating; a new
# project offers where it runs, this host or an SSH host; half-made, sent with no memory limit
# (memory null), is listed and its sheet offers Finish creating.
# One isim process per case, all at once, driven from here and waiting on the screen. With SHOTS
# set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-sandboxes.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario sandboxes "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

panel() {
  until_says Master; to "openurl vendetta://project/garden"
  until_has project-actions
  to "tapid project-actions"
  # "Sandbox…" ends in no word character: matched as a fixed string.
  wait_for grep -qF "id=menu-Sandbox…"
  to "tapid menu-Sandbox…"
  until_has sandbox-state
}
ssh_host() { panel; until_says lab; look host; to "shot $out/host.png"; }
updating() {
  panel; until_has sandbox-updating; until_says "Update each sandbox"
  look updating; to "shot $out/updating.png"
}
# half-made has no memory limit anywhere: the worker sends memory null, which the list keeps.
unfinished() {
  until_says Master; until_has project-menu-half-made
  to "tapid project-menu-half-made"
  wait_for grep -qF "id=menu-Open Project"
  to "tapid menu-Open Project"
  until_has project-actions
  to "tapid project-actions"
  wait_for grep -qF "id=menu-Sandbox…"
  to "tapid menu-Sandbox…"
  until_has sandbox-finish
  look unfinished; to "shot $out/unfinished.png"
}
picker() {
  until_says Master; to "tapid chats-layout"
  until_has new-sandbox-project
  to "tapid new-sandbox-project"
  until_has sandbox-host-picker
  look picker; to "shot $out/picker.png; taptext This host"
  until_has menu-studio
  look hosts; to "shot $out/hosts.png; tapid menu-lab"
  until_says "on the host lab"
  look picked; to "shot $out/picked.png"
}
drive host ssh_host MUX_SHARING=1
drive updating updating MUX_SHARING=1 MUX_UPDATING=garden
drive picker picker MUX_SHARING=1
drive unfinished unfinished MUX_SHARING=1
cases_done

check says host "Runs on"
check says host "lab"
check has host sandbox-start
check says updating "Updating"
check says updating "Update each sandbox when it is idle"
check says updating "Runs on"
check not has updating sandbox-start
check not has updating sandbox-finish
check not has updating sandbox-update-simple
check not has updating sandbox-remove
check not says updating "timed out"
check not says updating "Not finished"
check says unfinished "never finished"
check has unfinished sandbox-finish
check says picker "This host"
check has hosts menu-studio
check says picked "Its sandbox runs on the host lab, over SSH."

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi
exit $failed
