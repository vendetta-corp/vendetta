#!/bin/bash
# Each login a harness uses, chosen per agent (#370), in isim on the app's own mock
# (-UITestScenario paired): a new omp agent's chips offer its Claude and Codex logins, each
# its default; Claude's picked as the coordinator's starts the agent with it, and the chat's
# Usage & Context reads its logins. One capped isim process. With SHOTS set, the screenshots
# are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-logins.sh [--build]
set -uo pipefail
ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario logins "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

start() {
  until_says Master
  until_has project-new-vendetta; to "tapid project-new-vendetta"
  until_has new-chat-provider; to "tapid new-chat-provider"
  until_has menu-omp; to "tapid menu-omp"
  until_has new-chat-login-codex
  look chips; to "shot $out/chips.png; tapid new-chat-login-claude"
  until_has menu-Coordinator
  look menu; to "shot $out/menu.png; tapid menu-Coordinator"
  until_says "Claude login"
  to "type Check the logins"
  until_says "Check the logins"
  look picked; to "shot $out/picked.png; tapid start-agent"
  # The new chat opens; its Usage & Context reads the logins it started with.
  for _ in 1 2 3; do
    until_has chat-actions
    to "tapid chat-actions"
    until_has "menu-Usage & Context"
    to "tapid menu-Usage & Context"
    VENDETTA_TEST_ISIM_WAIT_MS=40000 until_has agent-info-logins 2>/dev/null && break
  done
  until_has agent-info-logins
  look info; to "shot $out/info.png"
}
drive start start
cases_done

check has chips new-chat-login-claude
check has chips new-chat-login-codex
check says chips "This worker"
check says menu "This worker (default)"
check says picked "Coordinator"
check says info "Logins · Claude: Coordinator · Codex: Coordinator"

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi

[ $failed = 0 ] && echo "isim logins passed" || echo "isim logins FAILED"
exit $failed
