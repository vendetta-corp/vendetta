#!/bin/bash
# Falling back to a worker in isim, on the app's own mock (-UITestScenario paired) as a coordinator
# with worker desk (MUX_FLEET=1): online on the coordinator, no banner; the coordinator goes down
# (vendetta://mock-fleet/down) and the app moves to desk, the banner saying "Direct to desk"; it
# comes back (vendetta://mock-fleet/up) and the app moves back, the banner gone. Through the
# coordinator, which names two workers, project headers wear their chats' workers (vm on a few,
# desk on the rest), a chat its own only where its project spans both, and Master always; direct
# to desk, which names none, nothing does. A new chat in Chats there picks among the workers. Short timers
# (VENDETTA_TEST_FALLBACK_MS, VENDETTA_TEST_RETRY_MS) keep it quick. A light and a dark case.
# One isim process per case, all at once, each capped (ISIM_MEMORY_MAX, 6G here), driven from
# here and waiting on the screen. With SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-fleet.sh [--build]
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario fleet "${1:-}"

says() { grep -q "text=.*$2" "$out/$1.txt"; }
has() { grep -q "id=$2\b" "$out/$1.txt"; }
gone() { ! grep -q "text=.*Direct to desk" "$1"; }

fleet() {
  local c=$case_name
  until_says Master; look "$c-up"; to "shot $out/$c-up.png"
  to "openurl vendetta://mock-fleet/down"
  until_says "Direct to desk"; look "$c-direct"; to "shot $out/$c-direct.png"
  to "tapid connection-banner"
  until_says "talks to desk directly"; to "shot $out/$c-why.png"
  to "openurl vendetta://mock-fleet/up"
  wait_for gone; until_has worker-mark-vm; look "$c-back"; to "shot $out/$c-back.png"
}
# A new chat in Chats offers the coordinator's workers that take one: desk, vm, and box on vm.
chats_place() {
  until_has project-new-Chats; to "tapid project-new-Chats"
  until_has new-chat-place; look chats-new; to "shot $out/chats-new.png; tapid new-chat-place"
  until_has new-chat-place-vm/box; look chats-picker; to "shot $out/chats-picker.png; tapid new-chat-place-vm/box"
  until_says "On box on vm"; look chats-box; to "shot $out/chats-box.png"
}
timers=(MUX_FLEET=1 VENDETTA_TEST_FALLBACK_MS=3000 VENDETTA_TEST_RETRY_MS=5000)
drive light fleet "${timers[@]}"
ISIM_DARK=1 drive dark fleet "${timers[@]}"
drive chats chats_place MUX_FLEET=1
cases_done

for c in light dark; do
  check not has "$c-up" connection-banner
  check not says "$c-up" "Direct to"
  check says "$c-direct" "Direct to desk"
  check has "$c-direct" connection-banner
  check not says "$c-back" "Direct to"
  check says "$c-back" Master
  check has "$c-up" worker-mark-vm
  check has "$c-up" worker-mark-desk
  check not grep -q "id=worker-mark" "$out/$c-direct.txt"
  check has "$c-back" worker-mark-vm
done

check says chats-new "On desk"
check has chats-picker new-chat-place-vm
check not has chats-picker new-chat-place-mac
check says chats-picker "box on vm"
check says chats-box "On box on vm"

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi
exit $failed
