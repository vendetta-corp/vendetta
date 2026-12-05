#!/bin/bash
# A voice call in isim on the app's mock (MUX_VOICE_CONVERSATION, MockVoiceCall): Voice Mode in
# the Master's chat starts a call, which connects and listens. relay: what the owner says
# (vendetta://mock-say) reaches the chat labelled Voice, the voice acknowledges it, speaks a
# progress line by nudge while the agent works, then reads its reply; a nudge's own turn never
# shows; Mute, then End brings the composer back. barge-in: the owner speaks over the voice
# (vendetta://mock-hold), which stops at once, the agent still working; "stop" then interrupts it.
# pill: in another chat the call is a pill that leads back. first-live: a call whose first event
# is already live starts listening. One isim process per case, each capped; with SHOTS set, the
# screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-voice-call.sh [--build]
set -uo pipefail
ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario voice-call "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

say() { to "openurl vendetta://mock-say/${1// //}"; }
snap() { look "$1"; to "shot $out/$1.png"; }
# The views that showed TEXT, kept as NAME, and a shot: for what shows only a moment.
seen() { until_says "$2"; cp "$out/.$case_name.views" "$out/$1.txt"; to "shot $out/$1.png"; }
call() {
  until_says Master
  to "openurl vendetta://topic/t-master"
  until_has chat-actions
  to "tapid chat-actions"
  until_has "menu-Voice Mode"
  to "tapid menu-Voice Mode"
  until_has voice-call-end
  until_says "Talk any time"
}

relay() {
  call
  snap listening
  say "Find out why the scheduler retries twice"
  until_says "passed that on"
  snap relayed
  seen progress "reading the retry code"
  until_says "It's done"
  snap reply
  to "tapid voice-call-mute"
  until_says "It doesn’t hear you"
  snap muted
  to "tapid voice-call-end"
  until_has composer
  snap ended
}

barge() {
  call
  say "Run the whole suite"
  until_says "Speaking"
  snap speaking
  to "openurl vendetta://mock-hold"
  seen cut "Pause when you’re done"
  say "stop"
  until_says "Okay, I stopped it"
  snap stopped
}

pill() {
  call
  to "openurl vendetta://topic/t-running"
  until_has voice-call-pill
  snap pill
}

first() {
  call
  snap first
}

drive relay relay MUX_VOICE_CONVERSATION=1
# The acknowledgement plays for about a minute and the agent works on, so the owner's hold
# lands inside the voice however slowly a loaded machine runs isim; no progress line takes the
# voice meanwhile. isim's slow frames space the owner's voice readings out, so each counts longer.
drive barge-in barge MUX_VOICE_CONVERSATION=1 VENDETTA_TEST_VOICE_HOLD_MS=3000 MUX_VOICE_WORD_SECONDS=5 MUX_VOICE_TURN_SECONDS=600 MUX_VOICE_PROGRESS_SECONDS=600
drive pill pill MUX_VOICE_CONVERSATION=1
drive first-live first MUX_VOICE_CONVERSATION=1 MUX_VOICE_FIRST=live
cases_done

# The call takes the composer's place, listening, with its controls.
check has listening voice-call
check has listening voice-call-mute
check has listening voice-call-focus
check has listening voice-call-end
check not has listening composer
# Relayed: the owner's words reach the chat as Voice's; the voice acknowledges.
check says relayed "Find out why the scheduler retries twice"
check says relayed "Voice"
check says relayed "passed that on"
# Progress, then the reply, each spoken by nudge; a nudge's turn never shows.
check says progress "reading the retry code"
check says reply "It's done"
check says reply "the retry counter was read before the lock"
check not says reply "⟦vt"
check not says progress "⟦vt"
check says muted "Muted"
# End: the composer is back.
check not has ended voice-call
check has ended composer
# Barge-in: the voice stops at once, the owner has the turn, the agent works on.
check says speaking "Speaking"
check not says cut "Speaking"
check says cut "Working"
check says stopped "Okay, I stopped it"
# Elsewhere, a pill.
check has pill voice-call-pill
check not has pill voice-call-end
# A first event already live.
check says first "Listening"

if [ -n "${SHOTS:-}" ]; then
  mkdir -p "$SHOTS"
  for shot in listening relayed progress reply muted ended speaking cut stopped pill first; do cp "$out/$shot.png" "$SHOTS/ios-voice-call-$shot.png"; done
fi

[ $failed = 0 ] && echo "isim voice call passed" || echo "isim voice call FAILED"
exit $failed
