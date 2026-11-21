#!/bin/bash
# Secrets in isim, on the app's own mock (-UITestScenario paired, MUX_SECRETS): Settings
# lists the worker's Secrets with its badge and opens its page; YOLO asks before turning
# on; a grant's Revoke asks first. Deploy's chat shows an open read with its reason and
# command, whose Always asks first, an open save whose vault chips pick Work, and the settled cards, one opened.
# A press settling a card is VendettaTests' (testASecretRequestIsACardAnsweredInPlace):
# on a loaded machine isim redraws a chat's edit too late to wait for, the permission
# card's as well. isim names a row's first control for the row, so those controls are
# found by their words. One isim process per case, each capped at 6 GB. With
# SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<scratch dir on /home>] [SHOTS=<dir>] ios/scripts/isim-secrets.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# shims and builds this checkout's app into $S first.
set -uo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
# A scratch folder on /home (isim builds there), this checkout's own unless S names one.
S=${S:-$HOME/.cache/vendetta-isim/$(basename "$repo")}
mkdir -p "$S"
tools=~/.local/share/vendetta-ios/tools
out=$S/out-secrets
mkdir -p "$out"
if [ "${1:-}" = --build ]; then
  export ISIM_KIT_DIR
  ISIM_KIT_DIR=$(bash "$tools/isim_kit.sh" "$repo") || exit 1
  S=$S ISIM_SRC=$repo/ios bash "$tools/isim_build.sh" | grep -E "error:|done:" || exit 1
fi
failed=0

# run NAME CARDS SCRIPT [OPTIONS]: one capped isim process with MUX_SECRETS=CARDS
# (1 for every card, or settled, read, save); its dumps land in $out/NAME*.txt.
run() {
  local name=$1 cards=$2 script=$3
  shift 3
  env S="$S" MUX_SECRETS="$cards" systemd-run --user --scope -q -p MemoryMax="${ISIM_MEMORY_MAX:-6G}" \
    bash "$tools/isim_run.sh" "$script" --device iphone17pro "$@" > "$out/$name.log" 2>&1
}
has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }
check() {
  if "$@"; then echo "ok   $*"; else echo "FAIL $*"; failed=1; fi
}
not() { ! "$@"; }

chat=vendetta://topic/t-approval
page=vendetta://page/vendetta/secrets

export ISIM_TIMEOUT=${ISIM_TIMEOUT:-480}
run settings 1 "wait 8; openurl vendetta://settings; wait 8; dump views $out/settings.txt; shot $out/settings.png; tapid settings-ui-vendetta-secrets; wait 15; dump views $out/page.txt; shot $out/page.png; quit"
check has settings settings-ui-vendetta-secrets
check says settings "Secrets"
check has page plugin-page-vendetta-secrets
check says page "Waiting for you"
check says page "Password managers"
check has page toggle-secrets-vault:pass:v-work

run actions 1 "wait 8; openurl $page; wait 12; tapid toggle-secrets-yolo; wait 2; dump views $out/yolo-ask.txt; shot $out/yolo-ask.png; taptext Turn on YOLO; wait 8; dump views $out/yolo-on.txt; tapid toggle-secrets-grant:g-release-action-0; wait 2; dump views $out/revoke-ask.txt; shot $out/revoke-ask.png; quit"
check says yolo-ask "Turn on YOLO?"
yolo_on() { grep -q 'id=toggle-secrets-yolo text=on' "$out/yolo-on.txt"; }
check yolo_on
check says revoke-ask "Revoke GitHub PAT · password?"

run read read "wait 8; openurl $chat; wait 10; dump views $out/read.txt; shot $out/read.png; tapid secret-choice-always; wait 4; dump views $out/always-ask.txt; shot $out/always-ask.png; quit"
check says read "This session"
check has read secret-choice-once
check has read secret-deny
check has read secret-command
check says read "publish v2.4.0"
check says read "Agent "
# Always asks first: an allow entry outlives the request.
check says always-ask "Always allow"
check has always-ask "alert-Always Allow"

run save save "wait 8; openurl $chat; wait 10; dump views $out/save.txt; shot $out/save.png; tapid secret-vault-v-work; wait 6; dump views $out/save-work.txt; shot $out/save-work.png; quit"
check has save secret-vault-v-work
check says save "Save to"

run settled settled "wait 8; openurl $chat; wait 10; dump views $out/settled.txt; shot $out/settled.png; taptext Allowed · this session; wait 6; dump views $out/settled-open.txt; shot $out/settled-open.png; quit"
check says settled "Expired"
check says settled "Denied"
check says settled "Allowed · this session"
check says settled-open "publish the docs package"
check not has settled-open secret-command

if [ -n "${SHOTS:-}" ]; then
  mkdir -p "$SHOTS"
  cp "$out"/*.png "$SHOTS"/
fi
[ "$failed" = 0 ] && echo "isim secrets: all passed" || echo "isim secrets: failures above"
exit "$failed"
