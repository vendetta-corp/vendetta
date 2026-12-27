#!/bin/bash
# Pinned chats and projects in isim, on the app's own mock, the home list By project: the pinned
# project leads the list, Needs you blocks lead the project's tree, and an exited chat pinned in
# it stays above its live siblings; the project's page shows the pinned chat first; Pin from a
# chat's menu lifts the chat to the top on the project's page. Checks on the page read only the
# rows after the home list in the dump.
# Each case its own isim process. With SHOTS set, the screenshots are copied there.
# How rows sort and move is VendettaKit's PinsTests and AppModelTests' pin test.
#
# Usage: [S=<isim build>] [SHOTS=<dir>] ios/scripts/isim-pins.sh [--build]
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario pins "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
menu_has() { grep -qF "id=menu-$2" "$out/$1.txt"; }
# Whether id $2 is drawn above id $3 in the dump.
above() {
  local a b
  a=$(grep -n "id=$2\b" "$out/$1.txt" | head -1 | cut -d: -f1)
  b=$(grep -n "id=$3\b" "$out/$1.txt" | head -1 | cut -d: -f1)
  [ -n "$a" ] && [ -n "$b" ] && [ "$a" -lt "$b" ]
}
# The project page's rows in a dump of file $1: those after the home list's grouping switch, empty
# until the page (project-view) is drawn over it.
page_rows() {
  local from rest
  from=$(grep -n "id=home-grouping\b" "$1" | tail -1 | cut -d: -f1)
  [ -n "$from" ] || return 1
  rest=$(tail -n +"$((from + 1))" "$1")
  grep -q "id=project-view\b" <<< "$rest" || return 1
  printf '%s\n' "$rest"
}
# Whether, on the project page of dump file $3, id $1 is drawn above id $2.
page_above() {
  local rows a b
  rows=$(page_rows "$3") || return 1
  a=$(grep -n "id=$1\b" <<< "$rows" | head -1 | cut -d: -f1)
  b=$(grep -n "id=$2\b" <<< "$rows" | head -1 | cut -d: -f1)
  [ -n "$a" ] && [ -n "$b" ] && [ "$a" -lt "$b" ]
}
# Whether the project page of dump file $2 draws id $1.
page_has() {
  local rows
  rows=$(page_rows "$2") || return 1
  grep -q "id=$1\b" <<< "$rows"
}
above_page() { page_above "$2" "$3" "$out/$1.txt"; }
theme=${ISIM_DARK:+-dark}
theme=${theme:--light}

# The By project list (By state has no pins; Needs you blocks lead the tree), shop pinned and
# Docs pass (exited) pinned in vendetta.
list() {
  until_has topic-t-docs
  look list$theme; to "shot $out/list$theme.png"
  to "openurl vendetta://project/vendetta"
  wait_for page_has topic-t-docs
  look project$theme; to "shot $out/project$theme.png"
}
# Pin from the chat's menu, then the list.
pin() {
  to "openurl vendetta://project/vendetta"
  wait_for page_has topic-t-boss
  look before$theme
  to "openurl vendetta://topic/t-boss"
  until_has chat-title
  to "tapid chat-title"
  wait_for grep -qF "id=menu-Pin"
  look menu$theme; to "shot $out/menu$theme.png; tapid menu-Pin"
  to "openurl vendetta://project/vendetta"
  wait_for page_above topic-t-boss topic-t-lead
  look pinned$theme; to "shot $out/pinned$theme.png"
}
# CASES picks some: list pin.
cases=${CASES:-list pin}
for name in $cases; do
  case $name in
    list) drive list list MUX_GROUPING=projects MUX_PINS=shop MUX_PINNED=t-docs ;;
    *) drive "$name" "$name" MUX_GROUPING=projects ;;
  esac
done
cases_done

ran() { [[ " $cases " == *" $1 "* ]]; }
ran list && check above "list$theme" project-shop project-vendetta
ran list && check above "list$theme" topic-t-docs topic-t-starting
ran list && check above_page "project$theme" topic-t-docs topic-t-starting
ran pin && check above_page "before$theme" topic-t-lead topic-t-boss
ran pin && check menu_has "menu$theme" Pin
ran pin && check above_page "pinned$theme" topic-t-boss topic-t-lead
if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
