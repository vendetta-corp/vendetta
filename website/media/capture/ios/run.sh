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
ISIM_SHOT_SCALE=${ISIM_SHOT_SCALE:-3} ISIM_TIMEOUT=${ISIM_TIMEOUT:-240} capped "$TOOLS/isim_run.sh" "$script" --device "${DEVICE:-iphone17pro}" "$@"
