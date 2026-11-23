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

# The Usage sheet reads the launch options before it offers a switch; isim takes its time.
run switch "wait 8; openurl vendetta://topic/t-running; wait 6; tapid chat-actions; wait 3; tapid menu-Usage & Context; wait 60; tapid usage-model; wait 4; dump views $out/switch.txt; shot $out/switch.png; tapid menu-Fable 5.2 (1M context); wait 30; dump views $out/picked.txt; shot $out/picked.png; quit"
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
