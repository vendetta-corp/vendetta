#!/bin/bash
# Placement rules, the Login row, and where settings come from, in isim on the app's own mock
# (UITestScenario's launch options: on gpu-box, shop's default place, Codex is refused and omp
# may not use this worker's Claude login; MockSecrets' rows: Discord's approvals from the
# coordinator, Telegram's set here over a shared value, YOLO, host-only, saying nothing). new-chat: shop's new chat says what gpu-box
# refuses, a refused harness takes no pick, OMP preselects the place's login, the refused login
# shows in the Login menu, and ChatGPT · Coordinator lists only its models. place: picking This
# host drops the refusals and lets Codex be picked. manager: the manager's sheet from a chosen
# shop chat shows the same lines and Login menu. settings: the Secrets page's rows say "From
# coordinator" and "Set here", and Override here turns Discord's into "Set here".
# One isim process per case, two at a time, driven from here and waiting on the screen. With SHOTS
# set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] [CASES="new-chat place manager settings"] ios/scripts/isim-placement.sh [--build]
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario placement "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -qF "$2" "$out/$1.txt"; }
discord_here() { grep "id=toggle-secrets-approval:discord-source" "$1" | grep -q "Set here"; }
# Scrolls down a screen until ID shows, for wait_for.
scrolled_to() { grep -q "id=$1\b" "$2" || { to "drag 200 800 200 120 1"; return 1; }; }
# shop's new chat, once the projects are read: a chat opened before them shows none, so it closes and opens again.
open_shop() {
  local try
  for try in 1 2 3; do
    until_has project-new-shop; to "tapid project-new-shop"
    VENDETTA_TEST_ISIM_WAIT_MS=45000 until_has new-chat-place && return 0
    to "tapid new-chat-cancel"
  done
  return 1
}
codex_line_gone() { ! grep -qF "Codex can't start here" "$1"; }

new_chat() {
  open_shop
  until_has new-chat-login
  look shop; to "shot $out/new-chat-shop.png; tapid new-chat-provider"
  until_has "menu-Codex"
  look harness; to "shot $out/harness-menu.png; tapid menu-Codex"
  wait_for grep -q "id=new-chat-placement\b"
  look harness-kept; to "shot $out/harness-kept.png"
  # A refused item's tap may leave the menu open.
  has harness-kept menu-OMP || to "tapid new-chat-provider"
  until_has "menu-OMP"; to "tapid menu-OMP"
  until_says "only from the coordinator"
  look omp; to "shot $out/omp-login-chip.png; tapid new-chat-login"
  until_has "menu-ChatGPT · Coordinator"
  look login; to "shot $out/login-row.png; tapid menu-ChatGPT · Coordinator"
  until_says "ChatGPT · Coordinator"
  to "tapid new-chat-model"
  until_has "menu-GPT-5.5"
  look models; to "shot $out/models-on-chatgpt.png"
}
place() {
  open_shop
  until_says "Codex can't start here"
  look gpu; to "shot $out/place-gpu.png; tapid new-chat-place"
  until_has new-chat-place-host
  to "tapid new-chat-place-host"
  wait_for codex_line_gone
  look host; to "shot $out/place-host.png; tapid new-chat-provider"
  until_has "menu-Codex"; to "tapid menu-Codex"
  until_says "ChatGPT · This worker"
  look codex; to "shot $out/place-host-codex.png"
}
manager() {
  until_has home-more; to "tapid home-more"
  until_has "menu-Select Agents"; to "tapid menu-Select Agents"
  until_has topic-t-store; to "tapid topic-t-store"
  until_has selection-new-manager; to "tapid selection-new-manager"
  until_has new-agent-login
  look sheet; to "shot $out/manager-sheet.png; tapid new-agent-provider"
  until_has "menu-OMP"; to "tapid menu-OMP"
  until_says "only from the coordinator"
  to "tapid new-agent-login"
  until_has "menu-ChatGPT · Coordinator"
  look manager-login; to "shot $out/manager-login.png"
}
settings() {
  until_says Master; to "openurl vendetta://page/vendetta/secrets"
  until_has "toggle-secrets-yolo"
  wait_for scrolled_to "toggle-secrets-approval:telegram-source"
  until_has "toggle-secrets-approval:discord-action-0"
  look settings; to "shot $out/settings-sources.png; tapid toggle-secrets-approval:discord-action-0"
  wait_for discord_here
  look overridden; to "shot $out/settings-overridden.png"
}

want() { [ -z "${CASES:-}" ] || [[ " $CASES " == *" $1 "* ]]; }

# Two at a time: four isim processes at once leave the mock's project list too slow to arrive.
want new-chat && drive new-chat new_chat ISIM_SOFTWARE_KEYBOARD=0
want settings && drive settings settings ISIM_SOFTWARE_KEYBOARD=0 MUX_SECRETS=1
cases_done
want place && drive place place ISIM_SOFTWARE_KEYBOARD=0
want manager && drive manager manager ISIM_SOFTWARE_KEYBOARD=0
cases_done

if want new-chat; then
  check says shop "Codex can't start here: Codex stays off the GPU box"
  check says harness-kept "Claude"
  check says omp "Claude · Coordinator"
  check says login "Claude · This worker"
  check has models "menu-GPT-5.5"
  check not has models "menu-Opus 5.5"
fi
if want place; then
  check says gpu "Codex can't start here"
  check not says host "Codex can't start here"
  check says codex "ChatGPT · This worker"
fi
if want manager; then
  check says sheet "Codex can't start here"
  check says manager-login "Claude · Coordinator"
fi
if want settings; then
  check says settings "From coordinator"
  check says settings "Set here"
  check says settings "Override here"
  check says settings "Reset to shared"
  check not says overridden "From coordinator"
fi

[ -n "${SHOTS:-}" ] && mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/
exit $failed
