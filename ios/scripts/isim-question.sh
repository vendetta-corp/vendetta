#!/bin/bash
# A question card in isim, on the app's own mock (-UITestScenario paired): tapping
# Other / custom puts the composer in reply to the card, saying "Your answer";
# a message sent while the question waits shows Waiting beside the one card;
# one sent while the agent runs a turn shows Waiting with Send now, and with Cancel,
# which takes it back and marks it Cancelled; Claude's own
# dialog (MUX_DIALOG) is a card of three options and no Cancel, which one tap on
# Not now answers once, its card then answered. A press on a card that can no
# longer be answered (MUX_UNANSWERABLE) is refused: the question's card loses its
# buttons saying a message answers it now (its agent exited), and the approval's
# says its agent restarted.
# One isim process per case, all at once, each capped at 8 GB, driven from here
# and waiting on the screen. SHOTS=DIR keeps the screenshots there too.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] ios/scripts/isim-question.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario question "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=$2$" "$out/$1.txt"; }
# The live card, by its Cancel: the card's own identifier is not in the dump.
cards() { [ "$(grep -c 'id=action-Cancel\b' "$out/$1.txt")" = "$2" ]; }
# The composer's placeholder, and its quote of the card (what it asks) beside the card's own.
replying() { grep -q 'text=Your answer$' "$1" && [ "$(grep -c 'text=Backend$' "$1")" = 2 ]; }
held() { grep -q 'id=receipt-waiting\b' "$1" && grep -q 'text=Also check evictions$' "$1"; }

open() { until_says Master; to "openurl vendetta://topic/t-question"; until_has action-Cancel; }
custom() {
  open
  to "taptext Other / custom"
  wait_for replying
  look custom; to "shot $out/custom.png"
}
hold() {
  open
  until_has send
  to "tapid send"
  wait_for held
  look held; to "shot $out/held.png"
}
# Send now: a prompt waiting while the mock plays a turn (MUX_MIDTURN), beside Send now.
waiting_now() { grep -q 'text=Send now$' "$1" && grep -q 'text=Actually, shorter please$' "$1"; }
# Pressed: the turn stops, the prompt is read and goes as the next turn.
sent_now() { grep -q 'id=receipt-read\b' "$1" && ! grep -q 'text=Send now$' "$1"; }
now() {
  until_says Master; to "openurl vendetta://topic/t-checklist"
  wait_for waiting_now
  look now; to "shot $out/now.png; taptext Send now"
  wait_for sent_now
  look sent
}
# Cancel: the same waiting prompt, Claude holding it, beside Send now; taken back, it shows Cancelled.
waiting_cancel() { grep -q 'id=receipt-cancel\b' "$1" && grep -q 'text=Actually, shorter please$' "$1"; }
cancelled() { grep -q 'id=receipt-cancelled\b' "$1" && ! grep -q 'id=receipt-cancel\b' "$1"; }
cancel() {
  until_says Master; to "openurl vendetta://topic/t-checklist"
  wait_for waiting_cancel
  look cancel; to "shot $out/cancel.png; tapid receipt-cancel"
  wait_for cancelled
  look cancelled; to "shot $out/cancelled.png"
}
# Claude's dialog: no action row at all; tapped twice, one press reaches the mock.
# The row's own id names the first option's control, so its text says it is there.
answered() { grep -q 'text=Answered$' "$1"; }
dialog() {
  until_says Master; to "openurl vendetta://topic/t-dialog"; until_has option-3
  look dialog; to "shot $out/dialog.png; tapid option-3; tapid option-3"
  wait_for answered
  look dialog-answered; to "shot $out/dialog-answered.png"
}
# A pick on the question its exited agent asked: the card says a message answers it.
exited() { grep -q 'text=The agent exited. Send a message to continue its conversation.$' "$1"; }
unanswered() {
  open
  look unanswered-open; to "shot $out/unanswered-open.png; tapid option-2"
  wait_for exited
  look unanswered; to "shot $out/unanswered.png"
}
# Allow once on an approval whose agent restarted: refused, its card says so.
restarted() { grep -q 'text=No longer answerable: the agent restarted.$' "$1"; }
approval() {
  until_says Master; to "openurl vendetta://topic/t-approval"; until_has "approval-Allow once"
  to "taptext Allow once"
  wait_for restarted
  look approval; to "shot $out/approval.png"
}
drive custom custom
drive dialog dialog MUX_DIALOG=1
drive hold hold MUX_DRAFT="Also check evictions" MUX_DRAFT_CHAT=t-question
drive now now MUX_MIDTURN="Actually, shorter please" MUX_TURN_SECONDS=600
drive unanswered unanswered MUX_UNANSWERABLE=exited
drive approval approval MUX_UNANSWERABLE=restarted
drive cancel cancel MUX_MIDTURN="Actually, shorter please" MUX_TURN_SECONDS=600
cases_done

check replying "$out/custom.txt"
check cards custom 1
check not says custom "Reply to this message with your custom answer (up to 16 KiB)."
check held "$out/held.txt"
check cards held 1
check not has held receipt-read
check waiting_now "$out/now.txt"
check has now receipt-waiting
check sent_now "$out/sent.txt"
check exited "$out/unanswered.txt"
check has unanswered answerable-note
check not has unanswered action-Cancel
check restarted "$out/approval.txt"
check not has approval "approval-Allow once"
check waiting_cancel "$out/cancel.txt"
check says cancel "Send now"
check cancelled "$out/cancelled.txt"
check not has cancelled receipt-waiting
check not has cancelled receipt-resend
check says cancelled "Cancelled"
check says dialog "How does this work?"
check has dialog option-2
check has dialog option-3
check says dialog "Not now"
check grep -q "text=.*Turn on the mods Claude writes in this session?" "$out/dialog.txt"
check not grep -q "id=action-" "$out/dialog.txt"
check answered "$out/dialog-answered.txt"
check says dialog-answered "Not now"
check not has dialog-answered option-2
check not has dialog-answered option-3
check [ "$(grep -c 'MOCK dialog press: dlg:mods:pick:2' "$out/dialog.log")" = 1 ]
check [ "$(grep -c 'MOCK dialog press:' "$out/dialog.log")" = 1 ]

if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/custom.png "$out"/held.png "$out"/now.png "$out"/cancel.png "$out"/cancelled.png "$out"/dialog.png "$out"/dialog-answered.png "$SHOTS"/; fi
[ $failed = 0 ] && echo "isim question passed" || echo "isim question FAILED"
exit $failed
