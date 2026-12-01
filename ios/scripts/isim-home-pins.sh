#!/bin/bash
# Home Screen pins in isim, on the app's own mock with its apps (MUX_APPS): an app in use goes on
# the Home Screen from its viewer's menu and shows in Settings > Home Screen; a page in a chat goes
# there from its card's menu; vendetta://pin/PAGE, as the widget opens it, shows the page full
# screen without its chat, with Done and a menu offering its chat and Remove from Home Screen.
# Each case its own isim process, one at a time. With SHOTS set, the screenshots are copied there.
# isim cannot draw WidgetKit widgets: the widget's data is VendettaKit's HomePinsTests.
#
# Usage: [S=<isim build>] [SHOTS=<dir>] ios/scripts/isim-home-pins.sh [--build]
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario home-pins "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }
menu_has() { grep -qF "id=menu-$2" "$out/$1.txt"; }
theme=${ISIM_DARK:+-dark}
theme=${theme:--light}
app=gym-log-3f9a1c
page=2026-10-31-training-log

open() { until_says Master; to "openurl $1"; until_has "$2"; }
# isim's web engine logs what its pages do; without it a page is a placeholder, given a moment.
[ -n "${ISIM_WEBKIT_HELPER:-}" ] && export ISIM_WEBKIT_DEBUG=1
tab=$'\t'
until_logged() {
  local end=$((SECONDS + ${VENDETTA_TEST_ISIM_WAIT_MS:-120000} / 1000))
  until grep -qaE -- "$1" "$out/$case_name.log"; do
    [ $SECONDS -ge $end ] && { echo "$case_name: never logged $1" >&2; return 1; }
    sleep 0.3
  done
}
page_drawn() {
  if [ -z "${ISIM_WEBKIT_HELPER:-}" ]; then to "wait 2"; return; fi
  until_logged "isim-webkit -> load${tab}[0-9]+${tab}finished"
  to "wait 1"
}

# The app in use, from its viewer's menu, then the list in Settings and the pin opened from it.
app() {
  open "vendetta://view/$app/t-coach" page-view-menu
  to "tapid page-view-menu"
  wait_for grep -qF "id=menu-Add to Home Screen"
  look app-menu$theme; to "shot $out/app-menu$theme.png; tapid menu-Add to Home Screen"
  # Once the server answered (the toast), the home event has come: the menu offers the other way.
  until_says "Added to your Home Screen pins"
  wait_for not grep -qF "id=menu-Add to Home Screen"
  to "tapid page-view-menu"
  wait_for grep -qF "id=menu-Remove from Home Screen"
  look app-added$theme; to "shot $out/app-added$theme.png; tapid page-view-menu; tapid page-view-done"
  wait_for not grep -q "id=page-view-menu\b"
  to "openurl vendetta://home-pins"
  until_has "home-pin-open-$app"
  look list$theme; to "shot $out/list$theme.png; tapid home-pin-open-$app"
  until_has pin-close
  page_drawn
  look opened$theme; to "shot $out/opened$theme.png"
}
# A page in a chat, from its card's menu.
card() {
  open vendetta://topic/t-coach page-menu
  to "tapid page-menu"
  wait_for grep -qF "id=menu-Add to Home Screen"
  look card-menu$theme; to "shot $out/card-menu$theme.png; tapid menu-Add to Home Screen"
  to "openurl vendetta://home-pins"
  until_has "home-pin-open-$page"
  look card-list$theme; to "shot $out/card-list$theme.png"
}
# The widget's link, with the app pinned already: the page alone, its menu, then Remove.
link() {
  until_says Master
  to "openurl vendetta://pin/$app"
  until_has pin-close
  page_drawn
  look pin$theme; to "shot $out/pin$theme.png; tapid pin-menu"
  wait_for grep -qF "id=menu-Remove from Home Screen"
  look pin-menu$theme; to "shot $out/pin-menu$theme.png; tapid menu-Remove from Home Screen"
  to "tapid pin-close"
  wait_for not grep -q "id=pin-close\b"
  to "openurl vendetta://home-pins"
  until_has home-pins-empty
  look emptied$theme; to "shot $out/emptied$theme.png"
}
# CASES picks some: app card link.
cases=${CASES:-app card link}
for name in $cases; do
  case $name in
    link) drive link link MUX_APPS=1 MUX_HOME=$app MUX_SYNTHETIC_TAPS=1 ;;
    *) drive "$name" "$name" MUX_APPS=1 MUX_SYNTHETIC_TAPS=1 ;;
  esac
  cases_done
done

ran() { [[ " $cases " == *" $1 "* ]]; }
ran app && check menu_has "app-menu$theme" "Add to Home Screen"
ran app && check menu_has "app-added$theme" "Remove from Home Screen"
ran app && check has "list$theme" "home-pin-open-$app"
ran app && check says "list$theme" "Full body · 2/11 sets"
# Full screen without its chat: Done, no chat folded under it, no composer.
ran app && check has "opened$theme" pin-close
ran app && check has "opened$theme" pin-menu
ran app && check not has "opened$theme" page-view-peek
ran app && check not has "opened$theme" composer-field
ran card && check menu_has "card-menu$theme" "Add to Home Screen"
ran card && check has "card-list$theme" "home-pin-open-$page"
ran link && check has "pin$theme" pin-close
ran link && check not has "pin$theme" page-view-peek
ran link && check not has "pin$theme" page-view-chat
ran link && check menu_has "pin-menu$theme" "Open Chat"
ran link && check menu_has "pin-menu$theme" "Remove from Home Screen"
ran link && check has "emptied$theme" home-pins-empty
if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
