#!/bin/bash
# Claude's models by name and version, in isim on the app's own mock (-UITestScenario paired): a
# running chat's Switch model under Usage & Context lists Opus 5.5, Fable 5.2, Sonnet 5.5,
# Haiku 5.5, and Fable 5.2 (1M context), never an id, and a pick shows by its name.
# Each case is its own capped isim process. With SHOTS set, the screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-model-picker.sh [--build]
set -uo pipefail
ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario model-picker "${1:-}"

says() { grep -q "text=.*$2" "$out/$1.txt"; }
offers() { grep -qF "id=menu-$2" "$out/$1.txt"; }

# The Usage sheet reads the launch options before it offers a switch, and the switch's answer
# comes back as a toast: each step waits for the screen, as isim and its mock take their time
# (the answer once took 24 s), and the toast is read while it shows.
switch() {
  until_says Master
  to "openurl vendetta://topic/t-running"
  # A tap on the menu while it still opens can be lost: asked again until the sheet shows.
  for _ in 1 2 3; do
    until_has chat-actions
    to "tapid chat-actions"
    until_has "menu-Usage & Context"
    to "tapid menu-Usage & Context"
    VENDETTA_TEST_ISIM_WAIT_MS=40000 until_has usage-model 2>/dev/null && break
  done
  until_has usage-model
  to "tapid usage-model"
  wait_for grep -qF "id=menu-Fable 5.2 (1M context)"
  look switch; to "shot $out/switch.png; tapid menu-Fable 5.2 (1M context)"
  until_says "Switches to Fable 5.2 (1M context)"
  look picked; to "shot $out/picked.png"
}
drive switch switch
cases_done

for model in "Opus 5.5" "Fable 5.2" "Sonnet 5.5" "Haiku 5.5" "Fable 5.2 (1M context)"; do
  check offers switch "$model"
done
check not offers switch "claude-opus-5-5"
# The pick shows by its name, not its id.
check says picked "Fable 5.2 (1M context)"
check not says picked "claude-fable-5-2"

if [ -n "${SHOTS:-}" ]; then
  mkdir -p "$SHOTS"
  cp "$out/switch.png" "$SHOTS/ios-switch-model.png"
  cp "$out/picked.png" "$SHOTS/ios-switch-picked.png"
fi

[ $failed = 0 ] && echo "isim model picker passed" || echo "isim model picker FAILED"
exit $failed
