#!/bin/bash
# Runs the built app headless on its mock, under a memory cap, taking script commands from a FIFO (play.py).
# Usage: [WORLD=dev] [MUX_...=...] run.sh FIFO [--dark]
set -uo pipefail
. "$(dirname "$0")/env.sh"
[ -n "${WORLD:-}" ] && export MUX_WORLD=$HERE/worlds/$WORLD.json
# isim's web engine draws the pages (docs/dev/apps-ios-checks.md).
. "$REPO/ios/scripts/isim-scenario.sh"
control=$1; shift
rm -rf "$S/isim-mock-data"
cd "$S/build/isim-app" && ISIM_DATA=$S/isim-mock-data ISIM_SHOT_SCALE=${ISIM_SHOT_SCALE:-3} ISIM_ANIMATIONS=${ISIM_ANIMATIONS:-0} ISIM_SKIP_LAUNCH_SCREEN=1 \
  systemd-run --user --scope -q ${VENDETTA_IN_SLICE:+--slice=vendetta_tests.slice} -p MemoryMax=8G \
  timeout "${ISIM_TIMEOUT:-600}" ~/.local/bin/isim run build/Vendetta.app --headless --device "${DEVICE:-iphone17pro}" "$@" \
  --control "$control" -UITestScenario paired 2>&1 | grep -v -E 'ontconfig|badge|launch screen|scenes:|UserNotifications|remote notifications|SpringBoard|isim shell|warning'
