#!/bin/bash
# A project whose chats are all gone, in isim, on the app's own mock (-UITestScenario paired)
# with MUX_GROUPS naming a group with no chats, as auto-delete leaves one: home's tree lists it,
# the projects view has its row, and it opens to No Agents with New Agent, which starts there.
# One isim process per case, all at once, each capped at 8 GB. With SHOTS set, the cases'
# screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-projects.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario projects "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

run tree "wait 8; dump views $out/tree.txt; shot $out/tree.png; quit" MUX_GROUPS=aquarium
run view "wait 8; tapid chats-layout; wait 3; dump views $out/view.txt; shot $out/view.png; openurl vendetta://project/aquarium; wait 4; dump views $out/entered.txt; shot $out/entered.png; taptext New Agent; wait 4; dump views $out/new.txt; shot $out/new.png; quit" MUX_GROUPS=aquarium
run none "wait 8; tapid chats-layout; wait 3; dump views $out/none.txt; quit"
cases_done

check has tree project-aquarium
check has view project-row-aquarium
check says view "aquarium"
check says entered "No Agents"
check says entered "New Agent"
check says new "aquarium"
# Without the group, nothing lists it; the Master's group, which holds its chat, is no project.
check not has none project-row-aquarium
check not has view project-row-vendetta-master

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi
exit $failed
