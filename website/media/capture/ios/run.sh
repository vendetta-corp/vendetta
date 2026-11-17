#!/bin/bash
# Runs the built app headless on its mock and plays a simulator script.
# Usage: [WORLD=dev] [MUX_...=...] run.sh "SCRIPT" [--dark] [--device NAME]
# Screenshots named in the script land where the script says; use absolute paths.
set -uo pipefail
. "$(dirname "$0")/env.sh"
if pgrep -u "$USER" -f "isim-runtime" > /dev/null && pgrep -u "$USER" -af "isim run" | grep -q "$S"; then
  echo "one of this capture's simulators is already running" >&2; exit 1
fi
if [ -n "${WORLD:-}" ]; then export MUX_WORLD=$HERE/worlds/$WORLD.json; fi
script=$1; shift
# As the owner's isim_run.sh, keeping the simulator's lines about symbols it cannot draw.
cd "$S/isim-app" && ISIM_DATA=$S/isim-mock-data ISIM_SHOT_SCALE=${ISIM_SHOT_SCALE:-3} ISIM_ANIMATIONS=${ISIM_ANIMATIONS:-0} ISIM_SKIP_LAUNCH_SCREEN=1 \
  capped timeout "${ISIM_TIMEOUT:-240}" ~/.local/bin/isim run build/Vendetta.app --headless --device "${DEVICE:-iphone17pro}" "$@" \
  --script "$script" -UITestScenario paired 2>&1 | grep -v -E 'ontconfig|badge|launch screen|scenes:|UserNotifications|remote notifications|SpringBoard|isim shell|warning'
