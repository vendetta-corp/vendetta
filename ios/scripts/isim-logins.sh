#!/bin/bash
# Each login a harness uses, chosen per agent (#370), in isim on the app's own mock
# (-UITestScenario paired): a new omp manager's sheet offers its Claude and Codex logins, each
# its default, and Claude's picked as the coordinator's reads so. One capped isim process. With SHOTS set, the screenshots
# are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-logins.sh [--build]
set -uo pipefail
ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario logins "${1:-}"

has() { grep -qF "id=$2" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

# Opens menu $1 until its row $2 shows: a tap while the screen still settles can be lost.
pick() {
  for _ in 1 2 3; do
    to "tapid $1"
    VENDETTA_TEST_ISIM_WAIT_MS=30000 until_has "$2" 2>/dev/null && return
  done
  until_has "$2"
}

# A new manager's sheet (from chosen chats), whose choices the keyboard does not cover in isim.
start() {
  until_says Master; to "tapid home-more"
  wait_for grep -qE "id=(select-agents|menu-Select Agents)\b"
  to "tapid select-agents; tapid menu-Select Agents"
  until_has selection-count; to "taptext Training coach"
  until_has selection-new-manager; to "tapid selection-new-manager"
  until_has new-agent-provider
  pick new-agent-provider menu-OMP
  to "tapid menu-OMP"
  until_has new-agent-login-codex
  look chips; to "shot $out/chips.png"
  pick new-agent-login-claude menu-Coordinator
  look menu; to "shot $out/menu.png; tapid menu-Coordinator"
  wait_for grep -q "text=Coordinator"
  look picked; to "shot $out/picked.png"
}
drive start start
cases_done

check has chips new-agent-login-claude
check has chips new-agent-login-codex
check says chips "Claude login"
check says chips "This worker"
check says chips "Codex login"
check has menu "menu-This worker (default)"
check says picked "Coordinator"
check not says picked "This worker"

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi

[ $failed = 0 ] && echo "isim logins passed" || echo "isim logins FAILED"
exit $failed
