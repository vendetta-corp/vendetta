#!/bin/bash
# History's sections and the search's ranking, in isim on the app's own mock (-UITestScenario
# paired). History lists the unmuted, live then exited, and the muted below them under "Muted":
# Fix flaky tests and Review the release checklist, muted, sit there, Release lead above.
# The search: the list's field opens it, with nothing typed the chats visited last first;
# typed, names rank before the muted; Messages finds what was said; an ended conversation
# shows under Exited and asks before it resumes. Driven isim processes, capped, all at once.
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

# Whether view id $2 shows above view id $3.
above_id() {
  local a b
  a=$(grep -n "id=$2\b" "$out/$1.txt" | head -1 | cut -d: -f1)
  b=$(grep -n "id=$3\b" "$out/$1.txt" | head -1 | cut -d: -f1)
  [ -n "$a" ] && [ -n "$b" ] && [ "$a" -lt "$b" ]
}

history() {
  # isim's segmented controls show no labels: History is the second segment.
  until_says Master; to "tap 214 178"; until_says Live
  look history-top; to "shot $out/history-top.png"
  # The muted are at the list's end.
  to "drag 200 700 200 150 1; wait 2"; until_has history-muted
  look history; to "shot $out/history.png"
}

popup() {
  until_says Master; to "openurl vendetta://topic/t-lead"; until_says "Release lead"
  to "openurl vendetta://topic/t-question"; until_says Refactor
  # The list's field, back on the list, opens the search.
  to "openurl vendetta://search"; until_has search-field
  look popup; to "shot $out/popup.png"
  to "openurl vendetta://search/release"; until_says "Review the release"
  look typed; to "shot $out/typed.png"
}

messages() {
  until_says Master; to "openurl vendetta://search/retry"; until_has search-scope
  to "tap 200 197"; until_says Messages
  look messages; to "shot $out/messages.png"
}

exited() {
  until_says Master; to "openurl vendetta://search/coach"; until_says Exited
  look exited; to "shot $out/exited.png"
  to "tapid search-option-resume:h-3"; until_says "Resume Personal coach"
  look resume; to "shot $out/resume.png"
}

drive history history
drive popup popup
drive messages messages
drive exited exited
cases_done

check says history-top "Release lead"
check has history history-muted
check says history Muted
check above history Muted "Fix flaky tests"
check above history Muted "Review the release checklist"
check has popup search-field
check above_id popup search-option-chat:t-lead search-option-chat:t-question
check above_id typed search-option-chat:t-lead search-option-chat:t-checklist
check says messages Messages
check says exited Exited
check says exited "Personal coach"
check says resume "Resume Personal coach"

[ $failed = 0 ] && echo "isim search passed" || echo "isim search FAILED"
exit $failed
