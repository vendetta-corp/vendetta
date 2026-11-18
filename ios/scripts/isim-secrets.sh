#!/bin/bash
# Secrets in isim, on the app's own mock (-UITestScenario paired, MUX_SECRETS): Settings
# lists the worker's Secrets with its badge and opens its page; YOLO asks before turning
# on; a grant's Revoke asks first. Deploy's chat shows an open read with its reason and
# command, an open save whose vault picker picks Work, the settled cards, and a choice
# that settles a card in place. One isim process per case, each capped at 6 GB. With
# SHOTS set, the cases' screenshots are copied there.
#
# Usage: S=<scratch dir on /home> [SHOTS=<dir>] ios/scripts/isim-secrets.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# shims and builds this checkout's app into $S first.
set -uo pipefail
S=${S:?set S to a scratch dir on /home}
tools=~/.local/share/vendetta-ios/tools
repo=$(cd "$(dirname "$0")/../.." && pwd)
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
  env S="$S" MUX_SECRETS="$cards" systemd-run --user --scope -q -p MemoryMax=6G \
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

run settings 1 "wait 8; openurl vendetta://settings; wait 4; dump views $out/settings.txt; shot $out/settings.png; tapid settings-ui-vendetta-secrets; wait 5; dump views $out/page.txt; shot $out/page.png; quit"
check has settings settings-ui-vendetta-secrets
check says settings "Secrets"
check has page plugin-page-vendetta-secrets
check says page "Waiting for you"
check says page "Password managers"
check has page toggle-secrets-vault:pass:v-work

run actions 1 "wait 8; openurl $page; wait 5; tapid toggle-secrets-yolo; wait 2; dump views $out/yolo-ask.txt; shot $out/yolo-ask.png; taptext Turn on YOLO; wait 3; dump views $out/yolo-on.txt; tapid toggle-secrets-grant:g-release-action-0; wait 2; dump views $out/revoke-ask.txt; shot $out/revoke-ask.png; quit"
check says yolo-ask "Turn on YOLO?"
yolo_on() { grep -q 'id=toggle-secrets-yolo text=on' "$out/yolo-on.txt"; }
check yolo_on
check says revoke-ask "Revoke GitHub PAT · password?"

run read read "wait 8; openurl $chat; wait 6; dump views $out/read.txt; shot $out/read.png; tapid secret-choice-once; wait 5; dump views $out/read-once.txt; shot $out/read-once.png; quit"
# isim names a row's first control for the row, so the default choice is found by its words.
check says read "This session"
check has read secret-choice-once
check has read secret-deny
check has read secret-command
check says read "publish v2.4.0"
check has read-once secret-settled-r-gh
check says read-once "Allowed · once"
check not has read-once secret-choice-once

run save save "wait 8; openurl $chat; wait 6; dump views $out/save.txt; shot $out/save.png; tapid secret-vault; wait 2; shot $out/save-menu.png; taptext Work; wait 4; dump views $out/save-work.txt; shot $out/save-work.png; quit"
check has save secret-vault
check says save "Save to"
check says save-work "Work"

run settled settled "wait 8; openurl $chat; wait 6; dump views $out/settled.txt; shot $out/settled.png; tapid secret-settled-r-npm; wait 3; dump views $out/settled-open.txt; shot $out/settled-open.png; quit"
check has settled secret-settled-r-stripe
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
