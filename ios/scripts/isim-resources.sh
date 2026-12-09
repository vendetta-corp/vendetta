#!/bin/bash
# The resources plugin's page in isim, on the app's own mock with its fixtures (MUX_RESOURCES,
# MockResources.swift): the hosts collapsed, each title line with its dot, subtitle, and gauges;
# arch opened to its meters, history, cores, agents, processes, and sandboxes; mac only its
# sandboxes; studio unreachable, a title line with nothing to open; one host, open; a host still
# measuring; the home menu's Resources entry with its status in place of a count; the figures
# moving every 2 s; a worker an install left on its old build leading the Overview's notices
# (MUX_REPLACED_WORKER), and its banner over the chats in Advanced and Simple. Phone light and
# dark, and an iPad. One case at a time, each its own isim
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
# share the main thread and take longer the busier the host is.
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
  # The CPU gauge's figure moves off the fixture's within a few ticks.
  wait_for not grep -q 'text=91%$'
  look live; to "shot $out/live.png"
}
# The Overview: on an iPad on its side its strip's Hosts row, on a phone arch's warnings first; each opens the page.
overview() {
  until_says Master
  # Landscape: the Overview is wide enough beside the chats for its strip.
  to "rotate left; wait 3"
  until_has ui-row-strip:resources
  look overview; to "shot $out/overview.png; tapid ui-row-strip:resources"
  until_has ui-section-studio
  look overview-open; to "shot $out/overview-open.png"
}
notices() {
  until_says Master; to "openurl vendetta://page/dashboard/overview"
  until_says "27.2 GiB free on /"
  look notices; to "shot $out/notices.png; taptext 27.2 GiB free on /"
  until_has ui-section-studio
  look notices-open
}
# A worker an install left on its old build (MUX_REPLACED_WORKER): its notice leads the Overview's.
worker() {
  until_says Master; to "openurl vendetta://page/dashboard/overview"
  # The app's own banner says "Restart the worker" too: wait for the page's notice.
  until_says "It still runs the old build"
  look worker; to "shot $out/worker.png"
}
# The same worker's banner over the chats, Advanced and Simple; a tap says how to restart it.
banner() {
  until_has worker-outdated-banner
  look $case_name; to "shot $out/$case_name.png; tapid worker-outdated-banner"
  until_says "systemctl --user restart vendetta-notify"
  look $case_name-told; to "shot $out/$case_name-told.png"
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
want overview && { ISIM_DEVICE=ipadpro13 drive overview overview MUX_RESOURCES=1 $still; cases_done; }
want notices && { drive notices notices MUX_RESOURCES=1 $still; cases_done; }
want worker && { drive worker worker MUX_REPLACED_WORKER=1; cases_done; }
want banner && { drive banner banner MUX_REPLACED_WORKER=1; cases_done; }
want banner-simple && { drive banner-simple banner MUX_REPLACED_WORKER=1 MUX_SIMPLE=1; cases_done; }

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
# arch opened: its meters, history, cores, tables, and sandboxes; a stopped sandbox listed.
check says open "Swap"
check says open "Download"
check says open "15 of 16 busy"
check says open-end "website"
check says open-end "Sandboxes"
# Its gauges on the title line, whether open or not.
check says open "91%"
# mac shows its sandboxes; edge says it has no agent in a scope.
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
# The figures move, and nothing else does.
check not grep -q 'text=91%$' "$out/live.txt"
check has live ui-section-studio
# The Overview's Hosts row and warnings open the page (plugin_page).
check says overview "Hosts"
check says overview "97%"
check has overview-open ui-section-studio
check has notices-open ui-section-studio
check says worker "Restart the worker"
check says worker "It still runs the old build"
check says banner "Restart the worker: it runs the old build"
check says banner-told "systemctl --user restart vendetta-notify"
check says banner-simple "Restart the worker: it runs the old build"
check says banner-simple-told "systemctl --user restart vendetta-notify"

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
