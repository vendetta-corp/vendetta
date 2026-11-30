#!/bin/bash
# An app in use in isim, on the app's own mock with its apps (MUX_APPS): the Apps page's
# In use row opens the gym log in the viewer with its chat folded under it, which opens as a
# sheet with Open Chat; on an iPad the chat sits beside the page; the session the agent
# writes reaches the open page; a preview runs without a chat; a page sent in a chat offers
# Save as App, which puts the ask in its chat's composer; its links open outside it. Each case its own isim process,
# one at a time, light then dark. With SHOTS set, the screenshots are copied there.
#
# Usage: [S=<isim build>] [SHOTS=<dir>] ios/scripts/isim-apps.sh [--build]
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario apps "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }
theme=${ISIM_DARK:+-dark}
theme=${theme:--light}

open() { until_says Master; to "openurl $1"; until_has "$2"; }
# isim's web engine (ISIM_WEBKIT_HELPER, built from isim's runtime/isim-webkit.c against the host's
# WebKitGTK 6.0) logs what its pages do; without it a page is a placeholder, given a moment.
[ -n "${ISIM_WEBKIT_HELPER:-}" ] && export ISIM_WEBKIT_DEBUG=1
tab=$'\t'
# Until the app's log holds PATTERN (grep -E).
until_logged() {
  local end=$((SECONDS + ${VENDETTA_TEST_ISIM_WAIT_MS:-120000} / 1000))
  until grep -qaE -- "$1" "$out/$case_name.log"; do
    [ $SECONDS -ge $end ] && { echo "$case_name: never logged $1" >&2; return 1; }
    sleep 0.3
  done
}
# The Nth page loaded (1 the first) has drawn its state.
page_drawn() {
  if [ -z "${ISIM_WEBKIT_HELPER:-}" ]; then to "wait 2"; return; fi
  until_logged "isim-webkit -> load${tab}${1:-[0-9]+}${tab}finished"
  # And its saved state answered, which it draws from.
  until_logged "isim-webkit <- js${tab}[0-9]+${tab}[0-9]+${tab}${tab}window.__vendettaSettle"
  to "wait 1"
}
# From the Apps page's In use row, as a tap there opens it.
row() {
  # The row's words carry an identifier of their own (ui-row-open-KEY), tapped as the row.
  open vendetta://page/apps/apps "ui-row-open-u:gym-log-3f9a1c"
  look apps$theme; to "shot $out/apps$theme.png; tapid ui-row-open-u:gym-log-3f9a1c"
  until_has page-view-peek
  page_drawn
  look instance$theme; to "shot $out/instance$theme.png; tapid page-view-peek"
  until_has page-view-open-chat
  look sheet$theme; to "shot $out/sheet$theme.png"
}
# The agent writes a new session while the page is open.
live() {
  open vendetta://view/gym-log-3f9a1c/t-coach page-view-peek
  page_drawn
  to "shot $out/live-before$theme.png; openurl vendetta://mock-app-session"
  # Through onchange: the page's title follows the new session, with no load of its own.
  if [ -n "${ISIM_WEBKIT_HELPER:-}" ]; then until_logged "isim-webkit -> title${tab}[0-9]+${tab}Legs"; to "wait 1"; else to "wait 2"; fi
  look live$theme; to "shot $out/live$theme.png"
}
# Inside the page: Set 2's tick taken off and put back (saved), then Send, which reaches the
# chat; the chat opens as the sheet with the message. Points as an iPhone 17 Pro lays it out.
send() {
  open vendetta://view/gym-log-3f9a1c/t-coach page-view-peek
  page_drawn
  to "tap 345 619; wait 2"
  look untick$theme; to "shot $out/untick$theme.png; tap 345 619; wait 2"
  look tick$theme; to "shot $out/tick$theme.png; tap 238 748; wait 3"
  look sent$theme; to "shot $out/sent$theme.png; tapid page-view-peek"
  until_has page-view-open-chat
  to "wait 1"
  look sent-sheet$theme; to "shot $out/sent-sheet$theme.png"
}
# On an iPad, isim takes seconds a frame: the page's fetch goes once `open` answers, so wait
# for its web view rather than a fixed time.
wide() {
  open vendetta://view/gym-log-3f9a1c/t-coach page-view-chat
  wait_for grep -q WKWebView
  page_drawn
  look wide$theme; to "shot $out/wide$theme.png"
}
preview() {
  open vendetta://preview/preview-vendetta-gym-log page-view-preview
  page_drawn
  look preview$theme; to "shot $out/preview$theme.png"
  # Set 1's tick is not saved, and Send is refused: the page says so.
  to "tap 345 578; wait 1; shot $out/preview-tick$theme.png; tap 238 808; wait 1; shot $out/preview-send$theme.png"
}
save() {
  open vendetta://view/2026-10-31-training-log page-save-as-app
  page_drawn
  look save$theme; to "shot $out/save$theme.png; tapid page-save-as-app"
  until_has page-view-open-chat
  look saved$theme; to "shot $out/saved$theme.png"
}
# A link tapped in a page opens outside it, with target="_blank" or without, and the page stays.
# Needs isim's web engine, which logs the taps.
link() {
  open vendetta://view/2026-10-31-training-log page-save-as-app
  [ -n "${ISIM_WEBKIT_HELPER:-}" ] || return 0
  page_drawn
  to "tap 90 598"
  until_logged "isim: open URL https://example.com/bench-press"
  to "tap 50 640"
  until_logged "isim: open URL https://example.com/dips"
  to "wait 2"
  look link$theme; to "shot $out/link$theme.png"
}
# An iPhone on its side.
landscape() {
  open vendetta://view/2026-10-31-training-log page-save-as-app
  to "rotate left; wait 3"
  look landscape$theme; to "shot $out/landscape$theme.png"
}
# CASES picks some: row live send preview save link wide landscape.
cases=${CASES:-row live send preview save link wide landscape}
for name in $cases; do
  case $name in
    wide) ISIM_DEVICE=ipadpro13 drive wide wide MUX_APPS=1 MUX_SYNTHETIC_TAPS=1 ;;
    # isim's taps in a page are synthetic events: counted as gestures there, as an iPhone's are.
    *) drive "$name" "$name" MUX_APPS=1 MUX_SYNTHETIC_TAPS=1 ;;
  esac
  cases_done
done

ran() { [[ " $cases " == *" $1 "* ]]; }
ran row && check has "apps$theme" "ui-row-open-u:gym-log-3f9a1c"
ran row && check has "apps$theme" "ui-row-open-a:vendetta/gym-log"
ran row && check has "instance$theme" page-view-peek
ran row && check not has "instance$theme" page-save-as-app
ran row && check has "sheet$theme" page-view-open-chat
ran wide && check has "wide$theme" page-view-chat
# The new session reached the page shown, which loaded once.
if [ -n "${ISIM_WEBKIT_HELPER:-}" ] && ran live; then
  check grep -qaE "isim-webkit -> title${tab}[0-9]+${tab}Legs" "$out/live.log"
  check test "$(grep -caE "isim-webkit <- html" "$out/live.log")" -eq 1
fi
ran preview && check has "preview$theme" page-view-preview
ran preview && check not has "preview$theme" page-view-peek
if [ -n "${ISIM_WEBKIT_HELPER:-}" ] && ran preview; then
  check grep -qa '"message":"This is a preview: saving is off"' "$out/preview.log"
  check grep -qa '"message":"This is a preview: sending is off"' "$out/preview.log"
fi
if [ -n "${ISIM_WEBKIT_HELPER:-}" ] && ran send; then
  check grep -qaE '"id":"[0-9]+","ok":true' "$out/send.log"
  check says sent-sheet$theme "Full body · 2026-01-05 · 2/11 sets"
  check says sent-sheet$theme "from Gym log"
fi
ran save && check has "save$theme" page-save-as-app
ran save && check has "saved$theme" page-view-open-chat
# Each link opened once, outside the page, which never loaded anything else and stays open.
if [ -n "${ISIM_WEBKIT_HELPER:-}" ] && ran link; then
  check test "$(grep -ca "isim: open URL https://example.com/bench-press" "$out/link.log")" -eq 1
  check test "$(grep -ca "isim: open URL https://example.com/dips" "$out/link.log")" -eq 1
  check test "$(grep -caE "isim-webkit <- html" "$out/link.log")" -eq 1
  check has "link$theme" page-save-as-app
fi
ran landscape && check has "landscape$theme" page-save-as-app
if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
