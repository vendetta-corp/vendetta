#!/bin/bash
# An app in use in isim, on the app's own mock with its apps (MUX_APPS): the Apps page's
# In use row opens the gym log in the viewer with its chat folded under it, which opens as a
# sheet with Open Chat; on an iPad the chat sits beside the page; the session the agent
# writes reaches the open page; a preview runs without a chat; a page sent in a chat offers
# Save as App, which puts the ask in its chat's composer. Each case its own isim process,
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
# From the Apps page's In use row, as a tap there opens it.
row() {
  # A row with actions shows isim only its menu's identifier, and taptext finds its title but
  # not the button: the row is tapped where In use's first row sits on an iPhone 17 Pro.
  open vendetta://page/apps/apps "ui-row-actions-u:gym-log-3f9a1c"
  look apps$theme; to "shot $out/apps$theme.png; tap 60 310"
  until_has page-view-peek
  # The page draws in its web view; give its script the moment it needs.
  to "wait 2"
  look instance$theme; to "shot $out/instance$theme.png; tapid page-view-peek"
  until_has page-view-open-chat
  look sheet$theme; to "shot $out/sheet$theme.png"
}
# The agent writes a new session while the page is open.
live() {
  open vendetta://view/gym-log-3f9a1c/t-coach page-view-peek
  to "wait 2; shot $out/live-before$theme.png; openurl vendetta://mock-app-session; wait 2"
  look live$theme; to "shot $out/live$theme.png"
}
# On an iPad, isim takes seconds a frame: the page's fetch goes once `open` answers, so wait
# for its web view rather than a fixed time.
wide() {
  open vendetta://view/gym-log-3f9a1c/t-coach page-view-chat
  wait_for grep -q WKWebView
  look wide$theme; to "shot $out/wide$theme.png"
}
preview() {
  open vendetta://preview/preview-vendetta-gym-log page-view-preview
  to "wait 2"
  look preview$theme; to "shot $out/preview$theme.png"
}
save() {
  open vendetta://view/2026-10-31-training-log page-save-as-app
  to "wait 2"
  look save$theme; to "shot $out/save$theme.png; tapid page-save-as-app"
  until_has page-view-open-chat
  look saved$theme; to "shot $out/saved$theme.png"
}
# An iPhone on its side.
landscape() {
  open vendetta://view/2026-10-31-training-log page-save-as-app
  to "rotate left; wait 3"
  look landscape$theme; to "shot $out/landscape$theme.png"
}
# CASES picks some: row live preview save wide landscape.
cases=${CASES:-row live preview save wide landscape}
for name in $cases; do
  case $name in
    wide) ISIM_DEVICE=ipadpro13 drive wide wide MUX_APPS=1 ;;
    *) drive "$name" "$name" MUX_APPS=1 ;;
  esac
  cases_done
done

ran() { [[ " $cases " == *" $1 "* ]]; }
ran row && check has "apps$theme" "ui-row-actions-u:gym-log-3f9a1c"
ran row && check has "instance$theme" page-view-peek
ran row && check not has "instance$theme" page-save-as-app
ran row && check has "sheet$theme" page-view-open-chat
ran wide && check has "wide$theme" page-view-chat
ran preview && check has "preview$theme" page-view-preview
ran preview && check not has "preview$theme" page-view-peek
ran save && check has "save$theme" page-save-as-app
ran save && check has "saved$theme" page-view-open-chat
ran landscape && check has "landscape$theme" page-save-as-app
if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
