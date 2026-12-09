#!/bin/bash
# An exited chat whose conversation can't continue, in isim on the app's own mock
# (-UITestScenario paired): Old migration shows why in place of the composer, with Delete,
# which asks first. One driven isim process, capped, waiting on the screen.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-ended.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario ended "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

ended() {
  until_says Master; to "openurl vendetta://topic/t-legacy"; until_has ended-delete
  look ended; to "shot $out/ended.png; tapid ended-delete"
  until_says "This deletes the chat"
  look asking; to "shot $out/asking.png"
}

drive ended ended MUX_ENDED=t-legacy
cases_done

check says ended "its saved conversation is gone"
check has ended ended-delete
check not has ended composer
check says asking "This deletes the chat"

[ $failed = 0 ] && echo "isim ended passed" || echo "isim ended FAILED"
exit $failed
