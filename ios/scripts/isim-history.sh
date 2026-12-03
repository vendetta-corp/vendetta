#!/bin/bash
# A chat whose history could not be read, in isim on the app's own mock (-UITestScenario paired).
# Docs pass, with none of its messages, says "Couldn't load this chat's history" with Retry,
# never "No messages yet"; Retry reads "Loading history", then its messages arrive. Pantry
# check, with its newest message, shows the row above it; its Retry fails again and Retry
# returns. Two driven isim processes, capped, waiting on the screen.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-history.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario history "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

empty() {
  until_says Master; to "openurl vendetta://topic/t-docs"; until_has chat-history-retry
  look empty-failed; to "shot $out/empty-failed.png; tapid chat-history-retry"
  until_has chat-history-retrying
  look empty-retrying; to "shot $out/empty-retrying.png"
  until_says "Go through the docs and fix anything out of date"
  wait_for not grep -q "id=chat-history-"
  look empty-read
}

some() {
  until_says Master; to "openurl vendetta://topic/t-pantry"; until_has chat-history-retry
  look some-failed; to "shot $out/some-failed.png; tapid chat-history-retry"
  until_has chat-history-retrying
  look some-retrying
  until_has chat-history-retry
  look some-again
}

drive empty empty MUX_HISTORY_FAILED=t-docs MUX_HISTORY_RETRY_MS=8000
drive some some MUX_HISTORY_FAILED=t-pantry MUX_HISTORY_KEEP=1 MUX_HISTORY_RETRY=fail MUX_HISTORY_RETRY_MS=8000
cases_done

check says empty-failed "Couldn't load this chat's history"
check has empty-failed chat-history-retry
check not says empty-failed "No messages yet"
check says empty-retrying "Loading history"
check not has empty-retrying chat-history-retry
check not says empty-retrying "No messages yet"
check says empty-read "Go through the docs and fix anything out of date"
check says some-failed "Couldn't load this chat's history"
check says some-failed "Rice, olive oil, and coffee are running low"
check not says some-failed "What is running low in the pantry"
check says some-retrying "Loading history"
check says some-again "Couldn't load this chat's history"
check has some-again chat-history-retry

[ $failed = 0 ] && echo "isim history passed" || echo "isim history FAILED"
exit $failed
