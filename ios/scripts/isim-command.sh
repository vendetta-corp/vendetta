#!/bin/bash
# Command mode in isim on the app's mock (-UITestScenario paired): the headset button opens the
# call over the app, Deploy's open approval takes the screen, Back to call shows the Master's
# reply with three agent rows and one more; "allow" said (vendetta://mock-say) is read back with
# a countdown, "cancel" stops it, "allow" again lets it run out and the dialog's Allow once goes;
# a row opens the agent's chat as a sheet, Done closes it, End leaves. The Live Activity is the
# gallery's (WidgetKit does not run in isim). One isim process per case, all at once, each capped.
# With SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-command.sh [--build]
set -uo pipefail
ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario command "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

say() { echo "openurl vendetta://mock-say/$1"; }
run call "wait 8; tapid command-enter; wait 6; dump views $out/card.txt; shot $out/card.png; tapid command-later; wait 8; dump views $out/call.txt; shot $out/call.png; quit"
# "allow", then the owner starts speaking over the read-back (mock-hold): it stops, and the
# 3 s countdown waits for them; "cancel" ends it. "allow" again, left alone, runs out.
run voice "wait 8; tapid command-enter; wait 6; $(say allow); wait 2; dump views $out/reading.txt; openurl vendetta://mock-hold; wait 5; dump views $out/countdown.txt; shot $out/countdown.png; $(say cancel); wait 6; dump views $out/cancelled.txt; $(say allow); wait 20; dump views $out/allowed.txt; shot $out/allowed.png; quit" \
  MUX_COMMAND_QUIET=1
# Mute, then "unmute" said aloud lifts it.
run mute "wait 8; tapid command-enter; wait 6; tapid command-later; wait 4; tapid command-mute; wait 4; dump views $out/muted.txt; $(say unmute); wait 4; dump views $out/unmuted.txt; quit" \
  MUX_COMMAND_QUIET=1
run sheet "wait 8; tapid command-enter; wait 6; tapid command-later; wait 8; tapid command-row-t-running; wait 8; dump views $out/sheet.txt; shot $out/sheet.png; tapid command-sheet-done; wait 4; dump views $out/closed.txt; tapid command-end; wait 5; dump views $out/ended.txt; quit"
run live "wait 6; shot $out/live.png; quit" MUX_LIVE_GALLERY=command
cases_done

# The approval takes the screen with its two answers.
check has card command-screen
check has card command-allow
check has card command-deny
check says card "Deploy asks to run Bash"
# Back to call: the Master's sentence large, three agents it named, and one more.
check says call "Two agents are working; Deploy waits on your approval."
check has call command-row-t-approval
check has call command-row-t-running
check has call command-row-t-question
check not has call command-row-t-thinking
check says call "and 1 more"
check has call command-mute
check has call command-end
# "allow": read back, then the countdown; "cancel" stops it; "allow" again runs out and answers it.
check says reading "Reading back"
check has countdown command-pending
check says countdown "Allowing for Deploy"
check not says countdown "Reading back"
check says countdown "3 s"
check not says countdown "Speaking"
check not has cancelled command-pending
check has cancelled command-card
check not says allowed "Deploy asks to run"
# Muted, only "unmute" is heard.
check says muted "Unmute"
check not says unmuted "Unmute"
check says unmuted "Listening"
# A row opens the agent's chat as a sheet; Done closes it; End leaves for the app as it was.
check has sheet command-sheet-done
check says sheet "Run the suite and fix flakes"
check not has closed command-sheet-done
check has closed command-screen
check not has ended command-screen
check has ended command-enter

if [ -n "${SHOTS:-}" ]; then
  mkdir -p "$SHOTS"
  for shot in card call countdown allowed sheet live; do cp "$out/$shot.png" "$SHOTS/ios-command-$shot.png"; done
fi

[ $failed = 0 ] && echo "isim command mode passed" || echo "isim command mode FAILED"
exit $failed
