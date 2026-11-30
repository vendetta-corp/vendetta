#!/bin/bash
# A project whose chats are all gone, in isim, on the app's own mock (-UITestScenario paired)
# with MUX_GROUPS naming a group with no chats, as auto-delete leaves one: home's tree lists it,
# the projects view has its row, and it opens to No Agents with New Agent, which starts there;
# New Agent in one whose folder Vendetta does not know picks no project rather than another;
# back from a project's Tasks or Schedules shortcut returns to the project.
# One isim process per case, all at once, each capped at 8 GB, driven from here and waiting on
# the screen. With SHOTS set, the cases'
# screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-projects.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario projects "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

# Each step waits for what it needs on the screen, as isim's frames and the in-app mock
# share the main thread and take longer the busier the machine is.
tree() { until_has project-aquarium; look tree; to "shot $out/tree.png"; }
view() {
  until_says Master; to "tapid chats-layout"
  until_has project-row-aquarium
  look view; to "shot $out/view.png; openurl vendetta://project/aquarium"
  until_says "No Agents"
  look entered; to "shot $out/entered.png; taptext New Agent"
  until_says "What should it do"
  until_says aquarium
  look new; to "shot $out/new.png"
}
none() { until_says Master; to "tapid chats-layout"; until_has project-row-vendetta; look none; }
unknown() {
  until_says Master; to "openurl vendetta://project/reef"
  until_says "New Agent"
  to "taptext New Agent"
  # The picker reads Projects… until the mock's projects arrive.
  until_says "No project"
  look unknown; to "shot $out/unknown.png"
}
# A project's Tasks and Schedules shortcuts open over the project: back returns to it, not home.
# isim's dumps hold every screen on the stack, so the project's bar stays while its list shows.
shortcut() {
  until_says Master; to "openurl vendetta://project/vendetta"
  until_has project-pin
  # The project's floating menu button, which isim's dump lists without its identifier.
  to "tap 355 840"
  until_has project-$1
  to "tapid project-$1"
  until_has $1-list
  look $1-open; to "shot $out/$1-open.png"
  to "tapid isim-nav-back"
  wait_for not grep -q "id=$1-list\b"
  look $1-back; to "shot $out/$1-back.png"
}
tasks() { shortcut tasks; }
schedules() { shortcut schedules; }
# Every case at once, each its own isim process with its own device data; then the checks.
drive tree tree MUX_GROUPS=aquarium
drive view view MUX_GROUPS=aquarium
drive none none
drive unknown unknown MUX_GROUPS=reef
drive tasks tasks
drive schedules schedules
cases_done

check has tree project-aquarium
check has view project-row-aquarium
check says view "aquarium"
check says entered "No Agents"
check says entered "New Agent"
check says new "aquarium"
# Without the group, nothing lists it; Chats, the Master's project, is listed.
check not has none project-row-aquarium
check has view project-row-Chats
# A project Vendetta knows no folder for starts nowhere else: its new chat picks none.
check says unknown "No project"
# Back from a project's Tasks or Schedules is the project, the list gone from over it.
for list in tasks schedules; do
  check has $list-open $list-list
  check has $list-back project-pin
  check not has $list-back $list-list
done

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi
exit $failed
