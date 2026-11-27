#!/bin/bash
# The Apps page's previews in isim with its web engine, on the app's own mock with its apps
# (MUX_APPS): the marketplace as a gallery of cards on an iPhone (two across) and an iPad,
# the whole gallery scrolled to its end and back with no page loaded twice, an app's page
# with its preview above (iPhone) or beside (iPad) what it does, and the iPhone's chrome dark
# (isim's engine draws pages light whatever the mode). One case at a time, each its own isim
# process capped at 6 GB; each case's memory peak is reported. With SHOTS set, the
# screenshots are copied there.
#
# Usage: ISIM_WEBKIT_HELPER=... [S=<isim build>] [SHOTS=<dir>] [CASES="..."] ios/scripts/isim-apps-gallery.sh [--build]
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario apps-gallery "${1:-}"
[ -n "${ISIM_WEBKIT_HELPER:-}" ] || { echo "isim-apps-gallery: set ISIM_WEBKIT_HELPER to isim's web engine" >&2; exit 2; }
# isim's engine takes seconds a page, more on a page as heavy as Apps: a case runs long.
export ISIM_WEBKIT_DEBUG=1 ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G} ISIM_TIMEOUT=${ISIM_TIMEOUT:-2400}

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

# Until the case's log has COUNT lines matching PATTERN.
until_count() {
  local end=$((SECONDS + ${VENDETTA_TEST_ISIM_WAIT_MS:-240000} / 1000))
  until [ "$(grep -caE -- "$2" "$out/$case_name.log")" -ge "$1" ]; do
    [ $SECONDS -ge $end ] && { echo "$case_name: $(grep -caE -- "$2" "$out/$case_name.log") of $1 $2" >&2; return 1; }
    sleep 0.5
  done
}
# The case's memory high-water mark: its scope's cgroup, the app, the web engine and its processes.
peak() {
  local pid cgroup
  pid=$(pgrep -f "$S/isim-data/$case_name/control" | head -1)
  [ -n "$pid" ] || return
  cgroup=$(sed -n 's/^0:://p' "/proc/$pid/cgroup")
  cat "/sys/fs/cgroup$cgroup/memory.peak" 2>/dev/null > "$out/$case_name.peak"
}

apps=vendetta://page/apps/apps
up="drag 200 700 200 250 1; wait 2"
taken="preview picture .* taken"
open() { until_says Master; to "openurl $1"; until_has "$2"; }

# The marketplace's first cards, its whole length a screen at a time (each screen's cards
# drawn before the next), and back to the top, where the pictures are kept.
phone() {
  open $apps ui-row-open-u:gym-log-3f9a1c
  to "$up"
  until_has "page-preview-preview-local-stretches"
  until_count 2 "$taken"
  to "wait 1"
  look phone; to "shot $out/phone-gallery.png"
  local n=2
  for step in 1 2 3 4 5 6; do
    to "$up"
    n=$((n + 2))
    VENDETTA_TEST_ISIM_WAIT_MS=${STEP_WAIT_MS:-120000} until_count $n "$taken" || true
    if [ $step = 3 ]; then to "wait 1"; look phone-mid; to "shot $out/phone-gallery-mid.png"; fi
  done
  # isim draws a pair of the Apps page's previews a minute or more apart.
  VENDETTA_TEST_ISIM_WAIT_MS=${ALL_WAIT_MS:-1200000} until_count 14 "$taken"
  to "wait 1"
  look phone-end; to "shot $out/phone-gallery-end.png"
  for _ in 1 2 3 4 5 6 7 8 9; do to "drag 200 250 200 700 1; wait 2"; done
  to "$up; wait 3"
  look phone-back; to "shot $out/phone-gallery-back.png"
  peak
}
dark() {
  open $apps ui-row-open-u:gym-log-3f9a1c
  to "$up"
  until_count 4 "$taken"
  to "wait 1"
  look dark; to "shot $out/dark-gallery.png"
  peak
}
wide() {
  open $apps ui-row-open-u:gym-log-3f9a1c
  to "$up"
  until_count 6 "$taken"
  to "wait 1"
  look wide; to "shot $out/wide-gallery.png"
  peak
}
page() {
  open vendetta://page/apps/app-vendetta_gym-log page-preview-preview-vendetta-gym-log
  until_count 1 "$taken"
  to "wait 1"
  look page; to "shot $out/page.png"
  peak
}
page_wide() {
  open vendetta://page/apps/app-vendetta_gym-log page-preview-preview-vendetta-gym-log
  until_count 1 "$taken"
  to "wait 1"
  look page-wide; to "shot $out/page-wide.png"
  peak
}

# One case at a time: each is its own isim process, and only one runs on this machine.
want() { [ -z "${CASES:-}" ] || [[ " $CASES " == *" $1 "* ]]; }
want phone && { drive phone phone MUX_APPS=1; cases_done; }
want dark && { ISIM_DARK=1 drive dark dark MUX_APPS=1; cases_done; }
want wide && { ISIM_DEVICE=ipadpro13 drive wide wide MUX_APPS=1; cases_done; }
want page && { drive page page MUX_APPS=1; cases_done; }
want page_wide && { ISIM_DEVICE=ipadpro13 drive page_wide page_wide MUX_APPS=1; cases_done; }

for name in phone dark wide page page_wide; do
  want $name || continue
  [ -s "$out/$name.peak" ] && echo "$name: peak memory $(( $(cat "$out/$name.peak") / 1048576 )) MiB"
  echo "$name: pictures taken $(grep -caE "$taken" "$out/$name.log"), failed $(grep -caE "preview picture .* failed" "$out/$name.log")"
done
# A page the engine loaded twice in one run, by the name its HTML carries.
twice() { grep -a 'isim-webkit <- html' "$out/$1.log" | grep -oE 'data-name="[^"]+"' | sort | uniq -d | grep -q .; }
if want phone; then
  # The whole gallery: every app that may run drew its card, each page fetched once.
  check test "$(grep -caE "$taken" "$out/phone.log")" -ge 14
  check not twice phone
  check has phone page-preview-preview-local-stretches
fi
if want wide; then check has wide page-preview-preview-vendetta-board; fi
if want page; then check has page page-preview-preview-vendetta-gym-log; fi
if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
