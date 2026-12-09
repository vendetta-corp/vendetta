#!/bin/bash
# People and sharing in isim, on the app's own mock (-UITestScenario paired), which answers from
# fixtures/kit/people_overview.json (Ana, Boris, Cleo, Dana): People lists
# You, Everyone, and each person with their one line; a person shows the address with Connect a
# device, projects both ways, Sharing, and their settings; a waiting address is one Fix row and
# a sheet; Everyone, my project, and a person's project show their lists; the pickers tick at
# once, show what Everyone gives, and say why one can't be shared; Claude on a person with a running
# project says it applies at its restart; an outdated person offers Update; Passwords finds single
# items; adding a person ends on their Connect card; sharing a project offers moving a host
# project into a sandbox first; People shows your own agents' Claude source, and Coordinator
# picked for Ana sticks when her screen opens again; Codex and Antigravity are switches of their
# own, off for Ana though she has Claude. Two batches of six or seven isim processes,
# each capped at 6 GB. With SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-people.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# first builds this checkout's app there, incrementally (isim-build.sh).
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario people "${1:-}"

# Each case's dumps land in $out/NAME*.txt.
has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

# Scrolls a screen up by about two thirds.
up="drag 200 760 200 200 1; wait 2"
export ISIM_TIMEOUT=${ISIM_TIMEOUT:-420}

run list "wait 8; openurl vendetta://people; wait 20; dump views $out/list.txt; shot $out/list.png; quit"
run person "wait 8; openurl vendetta://people/ana; wait 20; dump views $out/person.txt; shot $out/person.png; $up; dump views $out/person-2.txt; shot $out/person-2.png; $up; dump views $out/person-3.txt; shot $out/person-3.png; quit"
run connect "wait 8; openurl vendetta://people/ana; wait 20; tapid person-connect; wait 12; dump views $out/connect.txt; shot $out/connect.png; quit"
run fix "wait 8; openurl vendetta://people/boris; wait 20; dump views $out/fix-row.txt; shot $out/fix-row.png; tapid person-needs-fixing; wait 12; dump views $out/fix.txt; shot $out/fix.png; quit"
run everyone "wait 8; openurl vendetta://everyone; wait 20; dump views $out/everyone.txt; shot $out/everyone.png; quit"
run mine "wait 8; openurl vendetta://project/vendetta/sharing; wait 20; dump views $out/mine.txt; shot $out/mine.png; quit"
cases_done

# Ana's Claude comes from this worker; Coordinator picked from its menu stays after leaving her.
login_steps() {
  to "wait 8; openurl vendetta://people"
  until_has share-claude-login
  look login-list; to "shot $out/login-list.png"
  to "openurl vendetta://people/ana"
  until_has person-connect
  to "$up"
  until_has share-claude-login
  look login-before; to "shot $out/login-before.png"
  to "tapid share-claude-login"
  until_has "menu-Coordinator"
  look login-menu; to "shot $out/login-menu.png"
  to "tapid menu-Coordinator"
  until_says "Coordinator"
  look login-picked; to "shot $out/login-picked.png"
  to "openurl vendetta://people/cleo"
  until_has person-update
  to "openurl vendetta://people/ana"
  until_has person-connect
  to "$up"
  until_has share-claude-login
  look login-again; to "shot $out/login-again.png"
}
drive login login_steps
run theirs "wait 8; openurl vendetta://project/ana/pinebox/sharing; wait 20; dump views $out/theirs.txt; shot $out/theirs.png; quit"
run skills "wait 8; openurl vendetta://people/ana; wait 20; $up; tapid share-skills; wait 12; dump views $out/skills.txt; shot $out/skills.png; tapid pick-skill:refero-design; wait 12; shot $out/skills-ticked.png; taptext Done; wait 6; dump views $out/skills-after.txt; shot $out/skills-after.png; quit"
run passwords "wait 8; openurl vendetta://people/ana; wait 20; $up; tapid share-passwords; wait 12; dump views $out/passwords.txt; shot $out/passwords.png; tap 200 141; wait 3; type npm; wait 12; dump views $out/passwords-search.txt; shot $out/passwords-search.png; quit"
run add "wait 8; openurl vendetta://people; wait 20; tapid people-add; wait 12; type Eva; wait 1; tapid add-person-add; wait 4; dump views $out/add-progress.txt; shot $out/add-progress.png; wait 40; dump views $out/add.txt; shot $out/add.png; quit"
run share "wait 8; openurl vendetta://people/boris; wait 20; tapid person-share-project; wait 12; dump views $out/share.txt; shot $out/share.png; tapid share-project-xdealer; wait 12; dump views $out/share-done.txt; shot $out/share-done.png; quit"
run claude "wait 8; openurl vendetta://people/ana; wait 20; $up; tapid share-claude; wait 12; tapid share-claude; wait 12; dump views $out/claude.txt; shot $out/claude.png; openurl vendetta://people/cleo; wait 20; dump views $out/cleo.txt; shot $out/cleo.png; quit"
run codex "wait 8; openurl vendetta://people/ana; wait 20; $up; dump views $out/codex-before.txt; shot $out/codex-before.png; tapid share-codex; wait 12; dump views $out/codex.txt; shot $out/codex.png; quit"
cases_done

check says list "You"
check says list "3 projects · 1 shared with Ana"
check says list "writing-plans"
check has list people-person-ana
check says list "Claude · Git · Voice · 4 more · 2 projects"
check says list "Address not live yet"
check says list "Setting up: their Master"

check says person "vendetta-ana.example.ts.net"
check says person "GitHub ana-k"
check has person person-connect
check says person "Ana's · shared with you"
check says person "Yours · Ana can open it"
check has person person-share-project
check says person-2 "For every project Ana makes"
check has person-3 person-own-master
check has person-3 person-remove

check says connect "K7Q-2MX"
check has connect connect-copy-invite
check has connect connect-new-code

check has fix-row person-needs-fixing
check not has fix-row person-connect
check says fix "Define the service in Tailscale"
check says fix "host.example.ts.net:8745"

check says everyone "people you add later"
check says everyone "writing-plans"

check says mine "Shared with"
check has mine project-unshare-ana
check says mine "gateway"
check has mine share-claude-login
check says mine "Default · Coordinator"
check has mine share-codex
check has mine share-agy

check says theirs "From Ana"
check says theirs "humanizer"
check says theirs "Extra for pinebox"
check has theirs project-add-extra
check has theirs project-leave

check says skills "From Everyone"
check says skills "named like a credential"
check says skills-after "humanizer, refero-design"

check says passwords "Whole vaults"
check says passwords "Single items"
check says passwords "GitHub PAT"
check says passwords-search "npm token"

check has add-progress add-person-progress
check says add "Connect Eva"
check has add connect-code

check says share "xdealer"
check says share "move it into a sandbox first"
check says share-done "Yours · Boris can open it"

check says claude "Applies when pinebox restarts"

check has codex-before share-codex
check has codex-before share-agy
check says codex-before "Your ChatGPT login, through you"
check says codex "Your ChatGPT login, from this worker"
check has cleo person-update
check says cleo "Offline"

check says login-list "Your agents here"
check says login-list "Agents this worker starts on its own host"
check says login-before "This worker"
check not says login-before "Your login, from this worker"
check grep -qF "id=menu-Default (Coordinator)" "$out/login-menu.txt"
check has login-menu "menu-This worker"
check says login-picked "Coordinator"
check not says login-picked "This worker"
check says login-again "Coordinator"
check not says login-again "This worker"

if [ -n "${SHOTS:-}" ]; then
  mkdir -p "$SHOTS"
  cp "$out"/*.png "$SHOTS"/
fi
[ "$failed" = 0 ] && echo "isim people: all passed" || echo "isim people: failures above"
exit "$failed"
