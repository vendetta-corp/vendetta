#!/bin/bash
# Secret requests in isim, on the app's own mock (-UITestScenario paired, MUX_SECRETS): Deploy's chat shows an open read with its reason and
# command, whose Always asks first, an open save whose vault chips pick Work, the settled cards, one opened,
# an ask with its masked field (isim's keyboard covers it once typing: the dump shows what it holds),
# an ask settled as sent, a confirmation's changes, and agents_may's confirmation with what each name does. That Send carries the value is VendettaTests'
# (testAnAsksSendCarriesTheValueAndAConfirmationsDenyNone).
# A press settling a card is VendettaTests' (testASecretRequestIsACardAnsweredInPlace):
# on a loaded host isim redraws a chat's edit too late to wait for, the permission
# card's as well. isim names a row's first control for the row, so those controls are
# found by their words. One isim process per case, all at once, each capped at 6 GB. With
# SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] [CASES="ask …"] ios/scripts/isim-secrets.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario secrets "${1:-}"

# A case's MUX_SECRETS is 1 for every card, or settled, read, save, ask, sent, confirm, owner, computers, command, commandallowed; its dumps land in $out/NAME*.txt.
has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

chat=vendetta://topic/t-approval

export ISIM_TIMEOUT=${ISIM_TIMEOUT:-480}
# CASES picks some by name; the checks run only when every case did.
want() { [ -z "${CASES:-}" ] || [[ " $CASES " == *" $1 "* ]]; }
# Every case at once, each its own isim process with its own device data; then the checks.
# The tap lands in the field's box, above its line of text: all of the box writes.
want ask && run ask "wait 8; openurl $chat; wait 10; dump views $out/ask.txt; shot $out/ask.png; tap 200 609; wait 2; type 246810; wait 2; dump views $out/ask-typed.txt; shot $out/ask-typed.png; quit" MUX_SECRETS=ask
want sent && run sent "wait 8; openurl $chat; wait 10; dump views $out/sent.txt; shot $out/sent.png; taptext Sent; wait 6; dump views $out/sent-open.txt; shot $out/sent-open.png; quit" MUX_SECRETS=sent
want confirm && run confirm "wait 8; openurl $chat; wait 10; dump views $out/confirm.txt; shot $out/confirm.png; quit" MUX_SECRETS=confirm
want command && run command "wait 8; openurl $chat; wait 10; dump views $out/command.txt; shot $out/command.png; quit" MUX_SECRETS=command
want commandallowed && run commandallowed "wait 8; openurl $chat; wait 10; dump views $out/commandallowed.txt; shot $out/commandallowed.png; quit" MUX_SECRETS=commandallowed
want owner && run owner "wait 8; openurl $chat; wait 10; dump views $out/owner.txt; shot $out/owner.png; quit" MUX_SECRETS=owner
want computers && run computers "wait 14; dump views $out/computers.txt; shot $out/computers.png; quit" MUX_SECRETS=computers
[ -n "${CASES:-}" ] && { cases_done; exit 0; }
run read "wait 8; openurl $chat; wait 10; dump views $out/read.txt; shot $out/read.png; tapid secret-choice-always; wait 4; dump views $out/always-ask.txt; shot $out/always-ask.png; quit" MUX_SECRETS=read
run save "wait 8; openurl $chat; wait 10; dump views $out/save.txt; shot $out/save.png; tapid secret-vault-v-work; wait 6; dump views $out/save-work.txt; shot $out/save-work.png; quit" MUX_SECRETS=save
run settled "wait 8; openurl $chat; wait 10; dump views $out/settled.txt; shot $out/settled.png; taptext Allowed · this session; wait 6; dump views $out/settled-open.txt; shot $out/settled-open.png; quit" MUX_SECRETS=settled
cases_done

check says read "This session"
check has read secret-choice-once
check has read secret-deny
check has read secret-command
check says read "publish v2.4.0"
check says read "Agent "
# Always asks first: an allow entry outlives the request.
check says always-ask "Always allow"
check has always-ask "alert-Always allow"

check has save secret-vault-v-work
check says save "Save to"

check says ask "asks you for"
check says ask "GitHub 2FA code"
check says ask "To type into"
check has ask secret-deny
check has ask secret-choice-once
typed() { grep -q 'text="246810" (editing) contentType=one-time-code' "$out/ask-typed.txt"; }
check typed
check says sent "Sent"
check not says sent "246810"
check says sent-open "To type into"
check not says sent-open "Type it here"

check says confirm "asks you to confirm"
check says confirm "Proton Pass: see Agents"
check says confirm "Allow shop to read GitHub PAT"
check says confirm "Confirm"
# What waits in the computers' own settings tops the Inbox, with no chat opened.
check says computers "ask you to confirm"
check says computers "harnesses.claude.args (new)"
check has computers secret-deny
check says command "asks you to confirm"
check says command "running workflow_remove"
check says command "Command"
check says command "careful"
check says command "Allow"
check has command secret-deny
check not says command "Config"
check says commandallowed "Allowed"
check not says commandallowed "Confirmed"
check says owner "what agents may do"
check says owner "trust_project (new)"
check says owner "lets it start agents and schedules"
check says owner "agents never approve"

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
