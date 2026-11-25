#!/bin/bash
# Chats in isim, on the app's own mock (-UITestScenario paired) with a chat beside the Master in
# Chats (MUX_CHATS=1) and shop pinned (MUX_PINS): home lists the Master, then Chats with that
# chat, then the pinned project above the rest; the projects view lists Chats first too; a new
# chat from home, or from Chats' own New Agent, picks Chats.
# One isim process per case, all at once, each capped (ISIM_MEMORY_MAX, 6G here), driven from
# here and waiting on the screen. With SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-chats.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario chats "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }
# Views dump top to bottom, so a list's rows come in the order they show.
at() { grep -n -m1 "$2" "$out/$1.txt" | cut -d: -f1; }
# The new chat's project chip reads TEXT.
chip() { grep -A20 "id=new-chat-project" "$out/$1.txt" | grep -m1 "text=" | grep -q "text=$2"; }
above() {
  local a b
  a=$(at "$1" "$2") b=$(at "$1" "$3")
  [ -n "$a" ] && [ -n "$b" ] && [ "$a" -lt "$b" ]
}

home() { until_has project-Chats; until_has project-shop; look home; to "shot $out/home.png"; }
view() {
  until_says Master; to "tapid chats-layout"
  until_has project-row-Chats
  look view; to "shot $out/view.png"
}
new() {
  # New Agent is in home's floating menu.
  until_says Master; to "tapid menu"
  wait_for grep -qE "id=(new-agent|menu-New Agent)\b"
  to "tapid new-agent; tapid menu-New Agent"
  until_says "What should it do"
  until_has new-chat-project
  look new; to "shot $out/new.png"
}
# Chats' own New Agent opens on Chats too.
here() {
  until_has project-new-Chats; to "tapid project-new-Chats"
  until_has new-chat-project
  look here; to "shot $out/here.png"
}
# Every case at once, each its own isim process with its own device data; then the checks.
drive home home MUX_CHATS=1 MUX_PINS=shop
drive view view MUX_CHATS=1 MUX_PINS=shop
drive new new MUX_CHATS=1 MUX_PINS=shop
drive here here MUX_CHATS=1
cases_done

# Home: the Master, then Chats with its chat (never the Master's row), then pinned shop, then the rest.
check has home topic-master
check above home "id=topic-master\b" "id=project-Chats\b"
check above home "id=project-Chats\b" "text=.*Weekend trip ideas"
check above home "text=.*Weekend trip ideas" "id=project-shop\b"
check above home "id=project-shop\b" "id=project-vendetta\b"
# The projects view: Chats first, above pinned shop.
check above view "id=project-row-Chats\b" "id=project-row-shop\b"
# A new chat picks Chats, from home and from Chats itself. (isim's keyboard covers Start; that a
# chat in Chats sends no project or folder is AppModelTests/testANewChatInChatsSendsNoProjectOrFolder.)
check chip new Chats
check chip here Chats

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi
exit $failed
