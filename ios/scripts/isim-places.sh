#!/bin/bash
# Projects across places in isim, on the app's own mock (-UITestScenario paired), with some of
# vendetta's chats in its worktree (MUX_CHECKOUTS=1): home and vendetta's screen group its chats
# by checkout, headed by branch, each row with its folder and branch; a new agent in shop offers its default place, gpu-box, which clones it first, and
# its place picker lists every place with its system, tags, and checkout, mac-mini refusing with
# why; peak-coach's default refuses, so Start waits; shop's settings show its name, colour, and
# default place, its Default badge on one line on the narrowest iPhone; a file waiting for trust
# names the project; a new manager for peak-coach's chat offers its places too, its refusing default
# holding Start until another is picked; with the fleet's workers (MUX_FLEET_PLACES=1), shop's
# picker lists computers, mac (macOS, no checkout, cloning there first) and edge (not linked,
# refused), then shop's own new sandbox, which reads as one.
# One isim process per case, all at once, each capped (ISIM_MEMORY_MAX, 6G here), driven from
# here and waiting on the screen. With SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-places.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario places "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }
at() { grep -n -m1 "$2" "$out/$1.txt" | cut -d: -f1; }
above() {
  local a b
  a=$(at "$1" "$2") b=$(at "$1" "$3")
  [ -n "$a" ] && [ -n "$b" ] && [ "$a" -lt "$b" ]
}

home() { until_has checkout-places; look home; to "shot $out/home.png"; }
checkouts() {
  until_says Master; to "openurl vendetta://project/vendetta"
  until_has project-checkout-places
  look "$case_name"; to "shot $out/$case_name.png"
}
# A new agent from the project's + on home.
new_in() {
  until_has "project-new-$1"; to "tapid project-new-$1"
  until_says "What should it do"
  until_has new-chat-place
}
clone() {
  new_in shop
  look "$case_name"; to "shot $out/$case_name.png; tapid new-chat-place"
  until_has new-chat-place-mac-mini
  look "$case_name-picker"; to "shot $out/$case_name-picker.png"
}
fleet() {
  new_in shop
  to "tapid new-chat-place"
  until_has new-chat-place-edge
  look fleet-picker; to "shot $out/fleet-picker.png; tapid new-chat-place-shop"
  until_says "In a new sandbox"
  look fleet-sandbox; to "shot $out/fleet-sandbox.png; tapid new-chat-place"
  until_has new-chat-place-mac; to "tapid new-chat-place-mac"
  until_says "On mac"
  look fleet; to "shot $out/fleet.png"
}
refused() { new_in peak-coach; until_has new-chat-place-note; look refused; to "shot $out/refused.png"; }
settings() {
  until_says Master; to "openurl vendetta://project/shop"
  until_has project-actions; to "tapid project-actions"
  wait_for grep -qE "id=(project-settings|menu-Project Settings…)\b"
  to "tapid project-settings; tapid menu-Project Settings…"
  until_has project-settings-name
  look settings; to "shot $out/settings.png"
}
# vendetta pinned, so its section shows first.
# A new manager from chosen chats: the sheet's Place row, and its picker.
manager() {
  until_says Master; to "tapid home-more"
  wait_for grep -qE "id=(select-agents|menu-Select Agents)\b"
  to "tapid select-agents; tapid menu-Select Agents"
  until_has selection-count; to "taptext Training coach"
  until_has selection-new-manager; to "tapid selection-new-manager"
  until_has new-agent-place
  look manager; to "shot $out/manager.png; tapid new-agent-place"
  until_has new-chat-place-host; to "tapid new-chat-place-host"
  until_says "On This computer"
  look manager-host; to "shot $out/manager-host.png"
}
drive manager manager
drive home home MUX_CHECKOUTS=1 MUX_PINS=vendetta
drive checkouts checkouts MUX_CHECKOUTS=1
# The narrowest iPhone: a row's folder is cut from its start, its branch whole.
ISIM_DEVICE=iphonese drive narrow-checkouts checkouts MUX_CHECKOUTS=1
drive clone clone
# The narrowest iPhone: the place picker's Default badge keeps its word whole.
ISIM_DEVICE=iphonese drive narrow clone
# A project file waiting for trust: trust is the project's.
trust() {
  until_says Master; to "openurl vendetta://project/blog"
  until_says "vendetta.toml"
  look trust; to "shot $out/trust.png"
}
drive trust trust
drive refused refused
drive fleet fleet MUX_FLEET_PLACES=1
drive settings settings
cases_done

# Home: vendetta's chats under each checkout's branch, shop's (one checkout) under none.
check has home checkout-vendetta
check has home checkout-places
not has home checkout-shop
# vendetta's screen: a section per checkout, headed by its branch; each row its folder and branch.
check has checkouts project-checkout-vendetta
check has checkouts project-checkout-places
check says checkouts "~/projects/vendetta · main"
check says checkouts "~/projects/vendetta-wt/places · places"
check says narrow-checkouts "…/.*chat-router/src · places"
# shop starts on gpu-box, cloning first; the picker lists every place, mac-mini with why.
check says clone "gpu-box"
check says clone "On gpu-box"
check says clone "Clones shop there first"
check says clone-picker "This computer"
check says clone-picker "forge.example does not answer from mac-mini"
# peak-coach's default refuses: the note says why.
check says refused "On mac-mini"
check says refused "Can.t start here: forge.example does not answer from mac-mini"
# The fleet's workers: mac clones there first, edge says why it cannot start.
check says fleet-picker "macOS"
check says fleet-picker "Clones it there first"
check says fleet-picker "Not linked to the coordinator now"
check says fleet-picker "New sandbox for shop"
check says fleet-picker "On this computer · Linux"
check has fleet-picker new-chat-places-sandboxes
check says fleet-sandbox "Makes a sandbox for shop on this computer first"
check says fleet "On mac"
check says fleet "Clones shop there first"
# The narrowest iPhone's picker shows the Default badge (that it keeps one line, its screenshot shows).
check says narrow-picker "Default"
# A file waiting for trust says the project's.
check says trust "Nothing in it runs until you trust this project."
# The manager sheet: peak-coach's default refuses, with why; This computer picked instead.
check says manager "On mac-mini"
check says manager "Can.t start here: forge.example does not answer from mac-mini"
check says manager-host "On This computer"
check says manager-host "In ~/projects/peak-coach"
# Settings: name, colours, and places, the default checked.
check has settings project-settings-color-0
check has settings project-settings-place-gpu-box
check has settings project-settings-save

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi
exit $failed
