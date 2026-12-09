#!/bin/bash
# Falling back to a worker in isim, on the app's own mock (-UITestScenario paired) as a coordinator
# with worker desk (MUX_FLEET=1): online on the coordinator, no banner; the coordinator goes down
# (vendetta://mock-fleet/down) and the app moves to desk, the banner saying "Direct to desk"; it
# comes back (vendetta://mock-fleet/up) and the app moves back, the banner gone. Through the
# coordinator, which names two workers, project headers wear their chats' workers (vm on a few,
# desk on the rest), and every chat its own before its folder (#381); direct to desk, which
# names its own chats and no other worker's, vm's chats show dimmed and unreachable: one open there says so in
# its header and in the composer's place, and its menu has no terminal and no stop; back on the
# coordinator it takes input again. With the coordinator up, a `workers` event that says it no
# longer hears vm marks vm's chat unreachable the same way, the note saying vm isn't linked. Desk names
# no worker for vm's chats, as a worker's own app does: they are vm's as the coordinator named them.
# Back on a coordinator that names no chat's fleet_key yet, the open chat and its draft stay. In
# Simple mode the project headers name their workers. A new chat in Chats there picks among the workers. One whose
# projects read was refused (MUX_PROJECTS_FAIL=1) says so where its place goes, and Try Again brings the place. Short timers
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
# A new chat in Chats offers the coordinator's workers that take one: desk, vm, and build on vm.
chats_place() {
  until_has project-new-Chats; to "tapid project-new-Chats"
  until_has new-chat-place; look chats-new; to "shot $out/chats-new.png; tapid new-chat-place"
  until_has new-chat-place-vm/build; look chats-picker; to "shot $out/chats-picker.png; tapid new-chat-place-vm/build"
  until_says "On build on vm"; look chats-build; to "shot $out/chats-build.png"
}
# Its projects never read, the new chat says why in the place line and reads them again on Try Again.
no_places() {
  until_has project-new-Chats; to "tapid project-new-Chats"
  until_has new-chat-places-retry; look noplaces-error; to "shot $out/noplaces-error.png; tapid new-chat-places-retry"
  until_has new-chat-place; look noplaces-back; to "shot $out/noplaces-back.png"
}
# Direct to desk, a chat on vm is out of reach until the coordinator is back.
unreachable() {
  until_says Master; to "openurl vendetta://topic/t-running"; until_has chat-actions
  to "openurl vendetta://mock-fleet/down"
  until_says "Direct to desk"; until_has unreachable-composer-note; look unreach-chat; to "shot $out/unreach-chat.png"
  to "openurl vendetta://mock-fleet/up"
  wait_for gone; until_has composer; look unreach-back; to "shot $out/unreach-back.png"
  to "openurl vendetta://mock-fleet/down"
  until_has unreachable-composer-note; to "tapid chat-actions"; until_has "menu-Search in Chat"
  look unreach-menu; to "shot $out/unreach-menu.png"
}
# QA: a coordinator whose snapshot lists no workers, its chats on two: the marks show all the same.
unlisted() {
  until_says Master; until_has worker-mark-vm; look unlisted; to "shot $out/unlisted.png"
}
# QA: direct to desk, which names vm's chats' worker by its id: the marks say vm, never the id.
id_names() {
  until_says Master; until_has worker-mark-vm; to "openurl vendetta://mock-fleet/down"
  until_says "Direct to desk"; until_has worker-mark-vm-unreachable; look idnames; to "shot $out/idnames.png"
}
# The coordinator answers but no longer hears vm (a `workers` event): vm's chat is out of reach there too.
vm_off() {
  until_says Master; to "openurl vendetta://topic/t-running"; until_has chat-actions
  to "openurl vendetta://mock-fleet/vm-down"
  until_has unreachable-composer-note; look vmoff-chat; to "shot $out/vmoff-chat.png"
  to "openurl vendetta://mock-fleet/vm-up"
  until_has composer; look vmoff-back; to "shot $out/vmoff-back.png"
}
# QA: back on the coordinator, which names no chat's fleet_key until its worker lists them again:
# the open chat and its draft stay, and stay once it names them.
late_keys() {
  until_says Master; to "openurl vendetta://topic/t-thinking"; until_has composer
  to "tapid composer; type Kept across the switch"; until_says "Kept across the switch"
  to "openurl vendetta://mock-fleet/down"; until_says "Direct to desk"
  # The coordinator's snapshot is in once vm's chats show their place: direct, they are unreachable.
  to "openurl vendetta://mock-fleet/up"; wait_for gone; until_has place-vm; to "wait 2"; look late-back; to "shot $out/late-back.png"
  to "openurl vendetta://mock-fleet/keys"; to "wait 2"; look late-named; to "shot $out/late-named.png"
}
# QA: Simple mode through the coordinator: each project's header names its chats' workers.
simple_marks() {
  until_says Master; until_has worker-mark-vm; look simple; to "shot $out/simple.png"
}
timers=(MUX_FLEET=1 VENDETTA_TEST_FALLBACK_MS=3000 VENDETTA_TEST_RETRY_MS=5000)
drive light fleet "${timers[@]}"
ISIM_DARK=1 drive dark fleet "${timers[@]}"
# Opened at launch, behind the launch reads isim's slow frames queue: its projects read may wait past 45 s.
drive chats chats_place MUX_FLEET=1 VENDETTA_TEST_REQUEST_MS=240000
drive noplaces no_places MUX_FLEET=1 MUX_PROJECTS_FAIL=1 VENDETTA_TEST_REQUEST_MS=240000
drive unreach unreachable "${timers[@]}"
drive unlisted unlisted MUX_FLEET=1 MUX_FLEET_UNLISTED=1
drive idnames id_names "${timers[@]}" MUX_FLEET_ID_NAMES=1
drive vmoff vm_off "${timers[@]}"
drive latekeys late_keys "${timers[@]}" MUX_FLEET_LATE_KEYS=1
drive simple simple_marks MUX_FLEET=1 MUX_SIMPLE=1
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
  # Every row says where its agent runs (#381).
  check has "$c-up" place-desk
  check has "$c-up" place-vm
  # Direct to desk: desk's chats still name it; vm's say they can't be reached.
  check has "$c-direct" place-desk
  check has "$c-direct" worker-mark-vm-unreachable
  check has "$c-back" worker-mark-vm
done

check says chats-new "On desk"
check has chats-picker new-chat-place-vm
check not has chats-picker new-chat-place-mac
check says chats-picker "build on vm"
check says chats-build "On build on vm"

check says noplaces-error "Places unavailable: Vendetta couldn't read the projects"
check has noplaces-error new-chat-places-retry
check not has noplaces-error new-chat-place
check says noplaces-back "On desk"
check not has noplaces-back new-chat-places-error

# A chat on vm while direct to desk: unreachable in its header, the note in the composer's place.
check has unreach-chat chat-unreachable
check has unreach-chat worker-mark-vm-unreachable
check has unreach-chat unreachable-composer-note
check not has unreach-chat composer
check says unreach-chat "vm can't be reached while the coordinator is down"
check not has unreach-back unreachable-composer-note
check has unreach-back composer
check not has unreach-back chat-unreachable
check has unreach-menu "menu-Search in Chat"
check not has unreach-menu "menu-View Terminal"
check not has unreach-menu "menu-Stop agent"

# The marks count the chats' workers, not the snapshot's list; the Master's says desk.
check has unlisted worker-mark-vm
check has unlisted worker-mark-desk
check grep -q "id=topic-master" "$out/unlisted.txt"
# A worker named by its id reads by the name the coordinator gave it.
check has idnames worker-mark-vm-unreachable
check not grep -q "8899aabbccddeeff" "$out/idnames.txt"

# vm dropped off while the coordinator answers: unreachable, saying why, and back once it links.
check says vmoff-chat "vm isn't linked to the coordinator"
check has vmoff-chat worker-mark-vm-unreachable
check has vmoff-chat chat-unreachable
check not says vmoff-chat "Direct to"
check has vmoff-back composer
check not has vmoff-back unreachable-composer-note

# The open chat and its draft stay across the switch back, before and after its fleet_key shows.
for c in late-back late-named; do
  check has "$c" chat-actions
  check has "$c" composer
  check says "$c" "Kept across the switch"
  check not says "$c" "Direct to"
done

# Simple mode: a project on one worker names it in its header, one on both names both.
check grep -q "id=worker-mark-desk-vm" "$out/simple.txt"
check grep -q "id=worker-mark-desk\b" "$out/simple.txt"

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi
exit $failed
