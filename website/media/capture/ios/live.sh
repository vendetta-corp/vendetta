#!/bin/bash
# A simulator that stays up and takes script commands, for working out a shot.
# Usage: [WORLD=dev] [MUX_...] live.sh start [--dark]   runs until `live.sh send quit` or 15 minutes pass
#        live.sh send "COMMANDS"                       newline- or ;-separated script commands
set -uo pipefail
. "$(dirname "$0")/env.sh"
case "${1:-}" in
start)
  shift
  if [ -n "${WORLD:-}" ]; then export MUX_WORLD=$HERE/worlds/$WORLD.json; fi
  guard
  rm -f "$S/ctl"; mkfifo "$S/ctl"
  cd "$S/isim-app" && ISIM_DATA=$S/isim-mock-data ISIM_SHOT_SCALE=${ISIM_SHOT_SCALE:-3} ISIM_ANIMATIONS=${ISIM_ANIMATIONS:-0} ISIM_SKIP_LAUNCH_SCREEN=1 \
    capped timeout "${ISIM_TIMEOUT:-900}" ~/.local/bin/isim run build/Vendetta.app --headless --device "${DEVICE:-iphone17pro}" "$@" \
    --control "$S/ctl" -UITestScenario paired 2>&1 | grep -v -E 'ontconfig|badge|launch screen|scenes:|UserNotifications|remote notifications|SpringBoard|isim shell' ;;
send)
  pgrep -u "$USER" -f "isim-runtime" > /dev/null && [ -p "$S/ctl" ] || { echo "no live simulator" >&2; exit 1; }
  printf '%s\n' "$2" > "$S/ctl" ;;
*) echo "usage: live.sh start|send" >&2; exit 2 ;;
esac
