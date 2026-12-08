#!/bin/bash
# History's sections and the search's ranking, in isim on the app's own mock (-UITestScenario
# paired). History lists the unmuted, live then exited, and the muted below them under "Muted":
# Fix flaky tests and Review the release checklist, muted, sit there, Release lead above.
# One driven isim process, capped, waiting on the screen.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-search.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario search "${1:-}"
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }
# Whether text $2 shows above text $3 on the screen.
above() {
  local a b
  a=$(grep -n "text=.*$2" "$out/$1.txt" | head -1 | cut -d: -f1)
  b=$(grep -n "text=.*$3" "$out/$1.txt" | head -1 | cut -d: -f1)
  [ -n "$a" ] && [ -n "$b" ] && [ "$a" -lt "$b" ]
}

history() {
  until_says Master; to "taptext History"; until_says "Release lead"
  look history-top; to "shot $out/history-top.png"
  # The muted are at the list's end.
  to "drag 200 700 200 150 1; wait 2"; until_has history-muted
  look history; to "shot $out/history.png"
}

drive history history
cases_done

check says history-top "Release lead"
check has history history-muted
check says history Muted
check above history Muted "Fix flaky tests"
check above history Muted "Review the release checklist"

[ $failed = 0 ] && echo "isim search passed" || echo "isim search FAILED"
exit $failed
