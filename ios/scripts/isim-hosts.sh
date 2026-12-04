#!/bin/bash
# Hosts made as VMs and a new sandbox project's runtime, in isim on the app's own mock
# (MUX_HOSTS, MockHosts.swift) through its coordinator (MUX_FLEET): desk, the worker the app is
# relayed through, made lab (a running VM) and quick (a stopped micro VM) and makes more; vm makes
# none. Hosts lists both workers; New Host makes one and shows its steps until it links; lab's
# page stops it; quick's Destroy confirms, runs, and closes the page; with MUX_HOSTS=busy lab's
# Destroy is refused and names its agents; with MUX_HOSTS=remote a host vm made, which another
# device is starting, shows that job from vm's jobs and its end; New Project offers Container, VM, and Micro VM with a
# VM's sizes; with MUX_HOSTS=nokvm every VM kind says why it cannot run.
# One isim process per case, all at once, driven from here and waiting on the screen. With SHOTS
# set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-hosts.sh [--build]
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario hosts "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -qF "$2" "$out/$1.txt"; }
name_ok() { ! grep -q "id=host-name-problem\b" "$1"; }

hosts() {
  until_says Master; to "openurl vendetta://settings"
  until_says Connections
  to "drag 200 700 200 250 1"
  until_has settings-hosts
  look settings; to "tapid settings-hosts"
  until_has host-row-lab; until_says "Makes no hosts"
  look list; to "shot $out/list.png"
}
new_host() {
  hosts
  to "tapid hosts-new"
  until_has host-name
  to "tapid host-name; type Build_1"
  until_has host-name-problem
  look bad-name; to "key backspace; key backspace; type 1"
  wait_for name_ok
  to "taptext VM"
  until_has "menu-Micro VM"
  to "tapid menu-Micro VM"
  until_says "starts in seconds, runs agents only"
  look form; to "shot $out/form.png; tapid host-create"
  until_says "is linked. Its agents show"
  look made; to "shot $out/made.png; taptext Done"
  until_has host-row-build1
  look listed
}
stop() {
  until_says Master; to "openurl vendetta://hosts/lab"
  until_has host-state
  look page; to "shot $out/page.png; tapid host-stop"
  wait_for grep -q "id=host-start\b"
  look stopped; to "shot $out/stopped.png"
}
destroy() {
  until_says Master; to "openurl vendetta://hosts/quick"
  until_has host-destroy
  to "tapid host-destroy"
  until_has "alert-Destroy quick"
  look confirm; to "shot $out/confirm.png; tapid alert-Destroy quick"
  until_has host-row-lab
  look destroyed
}
busy() {
  until_says Master; to "openurl vendetta://hosts/lab"
  until_has host-destroy
  to "tapid host-destroy"
  until_has "alert-Destroy lab"
  to "tapid alert-Destroy lab"
  until_says "Review the cache PR"
  look busy; to "shot $out/busy.png"
}
runtime() {
  until_says Master; to "tapid chats-layout"
  until_has new-sandbox-project
  to "tapid new-sandbox-project"
  until_has sandbox-runtime-picker
  look runtimes; to "shot $out/runtimes.png; taptext Container"
  until_has "menu-Micro VM"
  look runtime-menu; to "tapid menu-Micro VM"
  until_has sandbox-cpus
  look micro; to "shot $out/runtime.png"
}
nokvm() {
  until_says Master; to "tapid chats-layout"
  until_has new-sandbox-project
  to "tapid new-sandbox-project"
  until_says "can't run here"
  look nokvm-project; to "shot $out/nokvm-project.png; taptext Cancel"
  to "openurl vendetta://hosts"
  until_says "Makes no hosts"
  look nokvm-hosts
}
remote() {
  until_says Master; to "openurl vendetta://hosts/vm/edge"
  until_says "Wait for its worker to link"
  look following; to "shot $out/following.png"
  until_has host-stop
  look followed
}
fleet="MUX_SHARING=1 MUX_FLEET=1"
drive hosts hosts $fleet MUX_HOSTS=1
drive new new_host $fleet MUX_HOSTS=1
drive stop stop $fleet MUX_HOSTS=1
drive destroy destroy $fleet MUX_HOSTS=1
drive busy busy $fleet MUX_HOSTS=busy
drive runtime runtime $fleet MUX_HOSTS=1
drive nokvm nokvm $fleet MUX_HOSTS=nokvm
drive remote remote $fleet MUX_HOSTS=remote
cases_done

check has settings settings-hosts
check says list "desk"
check says list "Micro VM · Stopped"
check says list "4 CPUs · 8 GB · 40 GB"
check says list "VM folder: 13.7 GB of 40 GB used"
check says list "Makes no hosts: no /dev/kvm."
check has list host-row-quick
check has bad-name host-name-problem
check says form "VM folder:"
check says made "Wait for its worker to link"
check has listed host-row-build1
check says page "Running"
check says page "12.4 GB of 40 GB"
check has page host-update
check not has page host-start
check says stopped "Stopped"
check says confirm "Its worker leaves the fleet"
check not has destroyed host-row-quick
check says busy "Fix login"
check says busy "Stop them first."
check says runtimes "Container"
check has runtime-menu "menu-VM"
check has micro sandbox-memory
check has micro sandbox-disk
check says micro "Micro VM: starts in seconds."
check not has nokvm-project sandbox-runtime-picker
check says nokvm-project "VM can't run here: no /dev/kvm."
check says nokvm-hosts "Makes no hosts: no /dev/kvm."
check says following "Busy"
check says following "Start the VM"
check not has following host-destroy
check says followed "Running"

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/ 2>/dev/null; fi
exit $failed
