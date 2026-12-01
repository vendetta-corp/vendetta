#!/bin/bash
# A tapped push opens the chat it names, in isim on the app's own mock (-UITestScenario paired).
# isim delivers no notification, so the mock hands over a tap as the notification center would:
# MUX_PUSH_TAP=TOPIC[,fleet=KEY] at launch, before any chat is listed (a cold start), and
# vendetta://mock-push-tap/TOPIC[?fleet=KEY] while the app runs. Cases: a cold start opens the
# chat once the snapshot lists it; under a coordinator and worker (MUX_FLEET=1) a push naming
# another endpoint's id opens its chat by its fleet key; a tap while another chat is open moves
# there; a root-chat push opens the root chat; a push shown in the app as a banner opens its chat
# when tapped. Backgrounding and the system's own delivery are out of isim's reach.
# One isim process per case, all at once, each capped (ISIM_MEMORY_MAX, 6G here).
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-push-open.sh [--build]
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario push-open "${1:-}"

# The open chat's header names NAME (its label is a few lines inside the title's view).
titled() { grep -A8 "id=chat-title\b" "$2" | grep -q "text=$1\b"; }
open_chat() { wait_for titled "$1"; }

cold() {
  open_chat "Refactor"; look cold
}
fleet_cold() {
  open_chat "Training coach"; look fleet-cold
}
warm() {
  until_says Master; to "openurl vendetta://topic/t-coach"; open_chat "Training coach"
  to "openurl vendetta://mock-push-tap/t-other-endpoint?fleet=fleet-t-question"; open_chat "Refactor"; look warm
  to "openurl vendetta://mock-push-tap/root"; until_has chat-actions; look warm-root
}
banner() {
  until_says Master; to "openurl vendetta://topic/t-question"; open_chat Refactor
  # The banner goes after 5 s, sooner than isim dumps the views: the tap follows at once.
  to "openurl vendetta://mock-push/t-coach; wait 1; tapid push-banner"; open_chat "Training coach"; look banner-open
}
drive cold cold MUX_PUSH_TAP=t-question
drive fleet fleet_cold MUX_FLEET=1 MUX_PUSH_TAP=t-other-endpoint,fleet=fleet-t-coach
drive warm warm MUX_FLEET=1
drive banner banner
cases_done

check titled Refactor "$out/cold.txt"
check titled "Training coach" "$out/fleet-cold.txt"
check titled Refactor "$out/warm.txt"
check titled Vendetta "$out/warm-root.txt"
check titled "Training coach" "$out/banner-open.txt"
exit $failed
