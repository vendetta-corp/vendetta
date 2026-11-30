#!/bin/bash
# A chat's working subagents in isim, on the app's own mock (-UITestScenario paired):
# Cart totals' strip above the composer lists its three, each with its time and call;
# a tap opens one's sheet with its type, model, status, and what it is doing.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-subagents.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario subagents "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=$2\$" "$out/$1.txt"; }

strip() {
  until_says Master; to "openurl vendetta://topic/t-thinking"; until_has subagents-header
  look strip; to "shot $out/strip.png; tapid subagent-a-totals"
  until_has subagent-title
  look sheet; to "shot $out/sheet.png"
}
drive strip strip
cases_done

check has strip subagents-header
check says strip "3 subagents working"
check says strip "Find where cart totals round"
check says strip "Check tax rules for the EU"
check has sheet subagent-doing
check says sheet "claude-sonnet-5-5"
check says sheet "Reading the totals module"
exit $failed
