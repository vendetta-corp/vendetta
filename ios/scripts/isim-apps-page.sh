#!/bin/bash
# The apps plugin's screens in isim, on the app's own mock with its apps (MUX_APPS):
# the home menu without and with the Apps entry; the Apps page on a phone, light and dark,
# and on an iPad (rows with icons and a line of text, the marketplace's grids as a ruled
# list on the phone and tiles wide); a source's row filtering the marketplace to its
# grid alone; an app's page with its notes closed until opened; Add source's text fields
# reaching the plugin; a row action that asks first; and Open chat opening the chat
# messaging named. One case at a time, each its own isim process capped at 6 GB, driven
# from here and waiting on the screen. With SHOTS set, the screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-apps-page.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario apps-page "${1:-}"
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

# isim gives a page's first control the page's identifier: the first In use row is waited
# for by its actions button. Each step waits for what it needs on the screen, as isim's frames and the in-app mock
# share the main thread and take longer the busier the machine is.
apps=vendetta://page/apps/apps
up="drag 200 700 200 250 1; wait 2"
open() { until_says Master; to "openurl $1"; until_has "$2"; }

menu_main() {
  until_says Master
  to "tapid menu"
  until_has dock-settings
  look menu-main; to "shot $out/menu-main.png"
}
menu() {
  until_says Master
  to "tapid menu"
  until_has apps
  look menu; to "shot $out/menu.png; tapid apps"
  until_has plugin-page-apps-apps
  look menu-apps
}
phone() {
  open $apps ui-row-actions-u:gym-log-3f9a1c
  until_has "ui-row-a:local/stretches"
  look phone; to "shot $out/phone-top.png; $up"
  look phone-market; to "shot $out/phone-market.png; $up; $up"
  look phone-sources; to "shot $out/phone-sources.png"
}
dark() {
  open $apps ui-row-actions-u:gym-log-3f9a1c
  to "shot $out/dark-top.png; $up"
  look dark-market; to "shot $out/dark-market.png"
}
wide() {
  open $apps ui-row-actions-u:gym-log-3f9a1c
  until_has "ui-row-a:local/stretches"
  look wide; to "shot $out/wide-top.png; $up"
  look wide-market; to "shot $out/wide-market.png"
}
filter() {
  open $apps ui-row-actions-u:gym-log-3f9a1c
  to "$up; $up; $up"
  until_has "ui-row-s:ana"
  to "tapid ui-row-s:ana"
  until_has chip-source:ana
  wait_for not grep -q 'id=ui-row-a:local/stretches\b'
  look filtered; to "$up; wait 1"
  to "shot $out/filtered.png"
}
page() {
  open vendetta://page/apps/app-vendetta_gym-log "ui-section-Notes for the agent"
  look page; to "shot $out/page.png; tapid ui-section-Notes for the agent"
  until_has n:0
  look page-notes; to "shot $out/page-notes.png"
}
fields() {
  open $apps ui-row-actions-u:gym-log-3f9a1c
  to "$up; $up; $up; $up"
  until_has ui-button-add-source
  to "tapid ui-button-add-source"
  until_has ui-ask-field-name
  look ask; to "shot $out/ask.png; tapid ui-ask-field-name; type bo; tapid ui-ask-field-url; type https://bo.example/apps/index.json"
  until_says "https://bo.example"
  look ask-typed; to "shot $out/ask-typed.png; tapid ui-ask-0"
  until_says "Added bo"
  look added; to "shot $out/added.png"
  until_has ui-row-s:bo
  look added-row
}
asks() {
  open $apps ui-row-actions-u:gym-log-3f9a1c
  to "$up; $up; $up"
  until_has ui-row-actions-s:ana
  to "tapid ui-row-actions-s:ana"
  until_has ui-row-action-s:ana-1
  to "tapid ui-row-action-s:ana-1"
  until_has ui-ask-0
  look asking; to "shot $out/asking.png; tapid ui-ask-0"
  until_says "Removed ana"
  look removed
}
chat() {
  open $apps ui-row-actions-u:gym-log-3f9a1c
  to "tapid ui-row-actions-u:gym-log-3f9a1c"
  until_has ui-row-action-u:gym-log-3f9a1c-0
  look chat-menu; to "shot $out/chat-menu.png; tapid ui-row-action-u:gym-log-3f9a1c-0"
  until_says "Training coach"
  look chat; to "shot $out/chat.png"
}

# One case at a time: each is its own isim process, and only one runs on this machine.
drive menu-main menu_main; cases_done
drive menu menu MUX_APPS=1; cases_done
drive phone phone MUX_APPS=1; cases_done
ISIM_DARK=1 drive dark dark MUX_APPS=1; cases_done
ISIM_DEVICE=ipadpro13 drive wide wide MUX_APPS=1; cases_done
drive filter filter MUX_APPS=1; cases_done
drive page page MUX_APPS=1; cases_done
drive fields fields MUX_APPS=1; cases_done
drive asks asks MUX_APPS=1; cases_done
drive chat chat MUX_APPS=1; cases_done

# The menu: Apps is one more place, in its order, with the others where they were.
check has menu-main dock-settings
check not has menu-main apps
check has menu apps
check has menu-apps plugin-page-apps-apps

# The Apps page: In use rows with the app's icon, its name, and a line under it; the
# marketplace by source, Yours first, each app with its summary.
check has phone ui-row-actions-u:gym-log-3f9a1c
check says phone "Gym log"
check says phone "Training coach"
check has phone-market "ui-row-a:vendetta/gym-log"
check says phone-market "Log a session set by set"
check has wide "ui-row-a:local/stretches"

# A source picked: the other sources' grids and their titles draw nothing.
check has filtered "ui-row-a:ana/climbing-log"
check not has filtered "ui-row-a:local/stretches"
check not has filtered "ui-row-a:vendetta/gym-log"

# An app's page: the notes for the agent closed until opened.
check has page "ui-section-Notes for the agent"
check not has page n:0
check has page-notes n:0

# Add source's fields, typed and sent: the plugin added the source it read from them.
check has ask ui-ask-field-name
check has ask ui-ask-field-url
check says added "Added bo"
check has added-row ui-row-s:bo

# A row action asks first; its choice runs it.
check has asking ui-ask-0
check says removed "Removed ana"

# Open chat: the chat messaging named for the row.
check has chat-menu ui-row-action-u:gym-log-3f9a1c-0
check says chat "Training coach"

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
