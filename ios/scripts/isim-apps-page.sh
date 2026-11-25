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
  open $apps ui-row-open-u:gym-log-3f9a1c
  until_has "ui-row-open-a:local/stretches"
  look phone; to "shot $out/phone-top.png; $up"
  look phone-market; to "shot $out/phone-market.png; $up; $up"
  look phone-sources; to "shot $out/phone-sources.png"
}
dark() {
  open $apps ui-row-open-u:gym-log-3f9a1c
  to "shot $out/dark-top.png; $up"
  look dark-market; to "shot $out/dark-market.png"
}
wide() {
  open $apps ui-row-open-u:gym-log-3f9a1c
  until_has "ui-row-open-a:local/stretches"
  look wide; to "shot $out/wide-top.png; $up"
  look wide-market; to "shot $out/wide-market.png"
}
filter() {
  open $apps ui-row-open-u:gym-log-3f9a1c
  to "$up; $up; $up"
  until_has "ui-row-s:ana"
  to "tapid ui-row-open-s:ana"
  wait_for not grep -q 'id=ui-row-open-a:local/stretches\b'
  look filtered; to "$up; wait 1"
  to "shot $out/filtered.png"
}
page() {
  open vendetta://page/apps/app-vendetta_gym-log "ui-section-Notes for the agent"
  look page; to "shot $out/page.png; tapid ui-section-Notes for the agent"
  until_says "A session log for the owner"
  look page-notes; to "shot $out/page-notes.png"
}
review() {
  open vendetta://page/apps/app-ana_climbing-log ui-button-allow
  look review; to "shot $out/review.png"
}
fields() {
  open $apps ui-row-open-u:gym-log-3f9a1c
  to "$up; $up; $up; $up"
  until_has ui-button-add-source
  to "tapid ui-button-add-source"
  # An ask with fields is a sheet: its text fields, the review switch, then Add.
  until_has ui-ask-field-review
  look ask; to "shot $out/ask.png; tapid ui-ask-field-name; type bo; tapid ui-ask-field-url; type https://bo.example/apps/index.json; tapid ui-ask-field-review"
  until_says "https://bo.example"
  look ask-typed; to "shot $out/ask-typed.png; tapid ui-ask-0"
  until_has ui-row-s:bo
  look added-row; to "shot $out/added.png"
}
asks() {
  open $apps ui-row-open-u:gym-log-3f9a1c
  to "$up; $up; $up"
  until_has ui-row-actions-s:ana
  to "tapid ui-row-actions-s:ana"
  # isim draws an open menu's rows as menu-LABEL.
  until_has menu-Remove
  to "tapid menu-Remove"
  until_says "Remove ana?"
  look asking; to "shot $out/asking.png; tapid alert-Remove"
  wait_for not grep -q 'id=ui-row-s:ana\b'
  look removed; to "shot $out/removed.png"
}
chat() {
  open $apps ui-row-open-u:gym-log-3f9a1c
  to "tapid ui-row-actions-u:gym-log-3f9a1c"
  until_has "menu-Open chat"
  look chat-menu; to "shot $out/chat-menu.png; tapid menu-Open chat"
  until_says "Training coach"
  look chat; to "shot $out/chat.png"
}

# One case at a time: each is its own isim process, and only one runs on this machine.
# CASES picks some (by name, such as "wide phone"); the checks run only when every case did.
want() { [ -z "${CASES:-}" ] || [[ " $CASES " == *" $1 "* ]]; }
want menu-main && { drive menu-main menu_main; cases_done; }
want menu && { drive menu menu MUX_APPS=1; cases_done; }
want phone && { drive phone phone MUX_APPS=1; cases_done; }
want dark && { ISIM_DARK=1 drive dark dark MUX_APPS=1; cases_done; }
want wide && { ISIM_DEVICE=ipadpro13 drive wide wide MUX_APPS=1; cases_done; }
want filter && { drive filter filter MUX_APPS=1; cases_done; }
want page && { drive page page MUX_APPS=1; cases_done; }
want review && { drive review review MUX_APPS=1; cases_done; }
want fields && { drive fields fields MUX_APPS=1; cases_done; }
want asks && { drive asks asks MUX_APPS=1; cases_done; }
want chat && { drive chat chat MUX_APPS=1; cases_done; }

if [ -n "${CASES:-}" ]; then
  if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
  exit 0
fi

# The menu: Apps is one more place, in its order, with the others where they were.
check has menu-main dock-settings
check not has menu-main apps
check has menu apps
check has menu-apps plugin-page-apps-apps

# The Apps page: In use rows with the app's icon, its name, and a line under it; the
# marketplace by source, Yours first, each app with its summary.
check has phone ui-row-open-u:gym-log-3f9a1c
check says phone "Gym log"
check says phone "Training coach"
check has phone-market "ui-row-open-a:vendetta/gym-log"
check says phone-market "Log a session set by set"
check has wide "ui-row-open-a:local/stretches"

# A source picked: the other sources' grids and their titles draw nothing.
check has filtered "ui-row-open-a:ana/climbing-log"
check not has filtered "ui-row-open-a:local/stretches"
check not has filtered "ui-row-open-a:vendetta/gym-log"

# An app's page: the notes for the agent closed until opened.
check has page "ui-section-Notes for the agent"
check not says page "A session log for the owner"
check says page-notes "A session log for the owner"

# A reviewed source's app waits for the owner: its notice and Allow; no Install anywhere.
check says review "Waiting for you"
check has review ui-button-allow
check not says review "Install"

# Add source's fields, typed and sent: the plugin added the source it read from them.
check has ask ui-ask-field-name
check has ask ui-ask-field-url
check has ask ui-ask-field-review
check says ask-typed '"bo"'
check says ask-typed "https://bo.example/apps/index.json"
check has added-row ui-row-s:bo
# The switch went with the fields: the new source reviews each app.
# Counted, not grep -q: under pipefail an early exit fails the pipe it ends.
# A row's spans keep their words together with no-break spaces: matched by one word.
bo_reviews() { [ "$(grep -A30 'id=ui-row-s:bo\b' "$out/added-row.txt" | grep -c 'Reviews')" -gt 0 ]; }
check bo_reviews

# A row action asks first; its choice runs it.
check says asking "Remove ana?"
check not has removed ui-row-s:ana
check has removed ui-row-s:kim

# Open chat: the chat messaging named for the row.
check has chat-menu "menu-Open chat"
check says chat "Training coach"

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
