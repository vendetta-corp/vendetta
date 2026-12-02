#!/bin/bash
# The resources plugin's page in isim, on the app's own mock with its fixtures (MUX_RESOURCES,
# MockResources.swift): the hosts collapsed, each title line with its dot, subtitle, and gauges;
# arch opened to its meters, history, cores, agents, processes, and machines; mac only its
# machines; studio unreachable, a title line with nothing to open; one host, open; a host still
# measuring; the home menu's Resources entry with its status in place of a count; the figures
# moving every 2 s. Phone light and dark, and an iPad. One case at a time, each its own isim
# process capped at 6 GB, driven from here and waiting on the screen. With SHOTS set, the
# screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] [CASES="list open …"] ios/scripts/isim-resources.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario resources "${1:-}"
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

page=vendetta://page/resources/resources
up="drag 200 700 200 250 1; wait 2"
# Each step waits for what it needs on the screen, as isim's frames and the in-app mock
# share the main thread and take longer the busier the machine is.
open() { until_says Master; to "openurl $page"; until_has ui-section-studio; }

list() {
  open
  look list; to "shot $out/list.png"
}
opened() {
  open
  # isim gives the page's first control (arch's title line) the page's identifier: tapped by its subtitle.
  to "taptext 16 cores · up 3 d 4 h · load 18.20"
  until_says Processes
  # The open case, dark, and wide share these steps: each keeps its own files.
  local c=$case_name drag=$up
  # On an iPad the page is right of the chats.
  [[ $c == wide* ]] && drag="drag 900 1100 900 400 1; wait 2"
  look $c; to "shot $out/$c-top.png; $drag"
  look $c-more; to "shot $out/$c-more.png; $drag"
  look $c-end; to "shot $out/$c-end.png"
}
others() {
  open
  to "tapid ui-section-mac; wait 1; tapid ui-section-edge"
  until_says "No agent in a scope"
  look others; to "shot $out/others.png; $up"
  look others-more; to "shot $out/others-more.png"
}
single() {
  until_says Master; to "openurl $page"; until_says "16 cores"
  until_says Processes
  look single; to "shot $out/single.png; $up"
  look single-more; to "shot $out/single-more.png"
}
measuring() {
  until_says Master; to "openurl $page"; until_says Measuring
  look measuring; to "shot $out/measuring.png"
}
menu() {
  until_says Master
  to "tapid menu"
  until_has resources
  look menu; to "shot $out/menu.png; tapid resources"
  until_has ui-section-studio
  look menu-page
}
live() {
  open
  look live-before
  # The CPU gauge's figure moves off the fixture's within a few ticks.
  wait_for not grep -q 'text=91%$'
  look live; to "shot $out/live.png"
}

want() { [ -z "${CASES:-}" ] || [[ " $CASES " == *" $1 "* ]]; }
still=MUX_RESOURCES_TICK=0
want list && { drive list list MUX_RESOURCES=1 $still; cases_done; }
want open && { drive open opened MUX_RESOURCES=1 $still; cases_done; }
want others && { drive others others MUX_RESOURCES=1 $still; cases_done; }
want dark && { ISIM_DARK=1 drive dark opened MUX_RESOURCES=1 $still; cases_done; }
want wide && { ISIM_DEVICE=ipadpro13 drive wide opened MUX_RESOURCES=1 $still; cases_done; }
want wide-dark && { ISIM_DARK=1 ISIM_DEVICE=ipadpro13 drive wide-dark opened MUX_RESOURCES=1 $still; cases_done; }
want single && { drive single single MUX_RESOURCES=single $still; cases_done; }
want measuring && { drive measuring measuring MUX_RESOURCES=measuring $still; cases_done; }
want menu && { drive menu menu MUX_RESOURCES=1 $still; cases_done; }
want live && { drive live live MUX_RESOURCES=1; cases_done; }

if [ -n "${CASES:-}" ]; then
  if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi
  exit 0
fi

# The hosts collapsed: each title line, arch's warnings above them, nothing of a host's details.
check has list plugin-page-resources-resources
check says list "16 cores"
check has list ui-section-edge
check has list ui-section-mac
check says list "Unreachable since 14:02"
check says list "Not supported on macOS yet"
check says list "27.2 GiB free on /"
check not says list Processes
# arch opened: its meters, history, cores, tables, and machines; a stopped machine listed.
check says open "Swap"
check says open "Download"
check says open "15 of 16 busy"
check says open-end "website"
check says open-end "Machines"
# Its gauges on the title line, whether open or not.
check says open "91%"
# mac shows its machines; edge says it has no agent in a scope.
check says others "ios-build"
check says others "No agent in a scope"
# One host is open; one measuring is its title line alone.
check says single "Processes"
check says measuring "Measuring"
check not says measuring "Processes"
# The menu: Resources with its status, which opens the page.
check has menu resources
check says menu "88%"
check has menu-page ui-section-studio
# The figures move.
check says live-before "91%"

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
