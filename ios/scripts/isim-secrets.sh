#!/bin/bash
# Secrets in isim, on the app's own mock (-UITestScenario paired, MUX_SECRETS): Settings
# lists the worker's Secrets with its badge and opens its page; YOLO asks before turning
# on; a grant's Revoke asks first. Deploy's chat shows an open read with its reason and
# command, whose Always asks first, an open save whose vault chips pick Work, the settled cards, one opened,
# an ask with its masked field (isim's keyboard covers it once typing: the dump shows what it holds),
# an ask settled as sent, a confirmation's changes, and agents_may's confirmation with what each name does. That Send carries the value is VendettaTests'
# (testAnAsksSendCarriesTheValueAndAConfirmationsDenyNone).
# Another plugin's settings page (MUX_BACKUPS) asks with a multi-line field (its button found by its words,
# as isim names a page's first control for the page): lines typed into it,
# Return between them, reach the plugin as lines.
# A press settling a card is VendettaTests' (testASecretRequestIsACardAnsweredInPlace):
# on a loaded host isim redraws a chat's edit too late to wait for, the permission
# card's as well. isim names a row's first control for the row, so those controls are
# found by their words. One isim process per case, all at once, each capped at 6 GB. With
# SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] [CASES="backups …"] ios/scripts/isim-secrets.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario secrets "${1:-}"

# A case's MUX_SECRETS is 1 for every card, or settled, read, save, ask, sent, confirm, owner; its dumps land in $out/NAME*.txt.
has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

chat=vendetta://topic/t-approval
page=vendetta://page/vendetta/secrets

export ISIM_TIMEOUT=${ISIM_TIMEOUT:-480}
# CASES picks some by name; the checks run only when every case did.
want() { [ -z "${CASES:-}" ] || [[ " $CASES " == *" $1 "* ]]; }
# Every case at once, each its own isim process with its own device data; then the checks.
# The skipped lines typed with Return before, between, and after, so they stand as lines wherever the cursor lands.
want backups && run backups "wait 8; openurl vendetta://page/backup/backups; wait 12; dump views $out/backups.txt; taptext Edit what to skip; wait 4; dump views $out/backups-ask.txt; shot $out/backups-ask.png; tapid ui-ask-field-skip; wait 2; key return; type dist; key return; type logs; key return; wait 2; shot $out/backups-typed.png; tapid ui-ask-0; wait 10; dump views $out/backups-saved.txt; shot $out/backups-saved.png; quit" MUX_BACKUPS=1
want ask && run ask "wait 8; openurl $chat; wait 10; dump views $out/ask.txt; shot $out/ask.png; tap 200 604; wait 2; type 246810; wait 2; dump views $out/ask-typed.txt; shot $out/ask-typed.png; quit" MUX_SECRETS=ask
want sent && run sent "wait 8; openurl $chat; wait 10; dump views $out/sent.txt; shot $out/sent.png; taptext Sent; wait 6; dump views $out/sent-open.txt; shot $out/sent-open.png; quit" MUX_SECRETS=sent
want confirm && run confirm "wait 8; openurl $chat; wait 10; dump views $out/confirm.txt; shot $out/confirm.png; quit" MUX_SECRETS=confirm
want owner && run owner "wait 8; openurl $chat; wait 10; dump views $out/owner.txt; shot $out/owner.png; quit" MUX_SECRETS=owner
[ -n "${CASES:-}" ] && { cases_done; exit 0; }
run settings "wait 8; openurl vendetta://people; wait 30; dump views $out/settings.txt; shot $out/settings.png; tapid settings-ui-vendetta-secrets; wait 15; dump views $out/page.txt; shot $out/page.png; quit" MUX_SECRETS=1
run actions "wait 8; openurl $page; wait 12; tapid toggle-secrets-yolo; wait 2; dump views $out/yolo-ask.txt; shot $out/yolo-ask.png; taptext Turn on YOLO; wait 8; dump views $out/yolo-on.txt; tapid toggle-secrets-grant:g-release-action-0; wait 2; dump views $out/revoke-ask.txt; shot $out/revoke-ask.png; quit" MUX_SECRETS=1
run read "wait 8; openurl $chat; wait 10; dump views $out/read.txt; shot $out/read.png; tapid secret-choice-always; wait 4; dump views $out/always-ask.txt; shot $out/always-ask.png; quit" MUX_SECRETS=read
run save "wait 8; openurl $chat; wait 10; dump views $out/save.txt; shot $out/save.png; tapid secret-vault-v-work; wait 6; dump views $out/save-work.txt; shot $out/save-work.png; quit" MUX_SECRETS=save
run settled "wait 8; openurl $chat; wait 10; dump views $out/settled.txt; shot $out/settled.png; taptext Allowed · this session; wait 6; dump views $out/settled-open.txt; shot $out/settled-open.png; quit" MUX_SECRETS=settled
cases_done

check has settings settings-ui-vendetta-secrets
check says settings "Passwords"
check says page "Credentials"
check has page plugin-page-vendetta-secrets
check says page "Waiting for you"
check says page "Password managers"
check has page toggle-secrets-vault:pass:v-work

check says yolo-ask "Turn on YOLO?"
yolo_on() { grep -q 'id=toggle-secrets-yolo text=on' "$out/yolo-on.txt"; }
check yolo_on
check says revoke-ask "Revoke GitHub PAT · password?"

check says read "This session"
check has read secret-choice-once
check has read secret-deny
check has read secret-command
check says read "publish v2.4.0"
check says read "Agent "
# Always asks first: an allow entry outlives the request.
check says always-ask "Always allow"
check has always-ask "alert-Always Allow"

check has save secret-vault-v-work
check says save "Save to"

# The multi-line field: it starts with the plugin's lines, and sends what was typed as lines of their own.
check says backups "Skips line 2: “target”"
check has backups-ask ui-ask-field-skip
check says backups-saved "Skips line [0-9]*: “dist”"
check says backups-saved "Skips line [0-9]*: “logs”"
check says backups-saved "Skips line 5: "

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
check says owner "what agents may do in your place"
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
