#!/bin/bash
# People and sharing in isim, on the app's own mock (-UITestScenario paired): People lists
# You, Everyone, and each person with their one line; a person shows the address with Connect a
# device, projects both ways, Sharing, and their settings; a waiting address is one Fix row and
# a sheet; Everyone, my project, and a person's project show their lists; the pickers tick at
# once, show what Everyone gives, and say why one can't be shared; Passwords finds single
# items; adding a person ends on their Connect card; sharing a project offers moving a host
# project into a container first. Two batches of six isim processes, each capped at 6 GB. With
# SHOTS set, the cases' screenshots are copied there.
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
export ISIM_TIMEOUT=${ISIM_TIMEOUT:-300}

run list "wait 8; openurl vendetta://people; wait 6; dump views $out/list.txt; shot $out/list.png; quit"
run person "wait 8; openurl vendetta://person/nora; wait 6; dump views $out/person.txt; shot $out/person.png; $up; dump views $out/person-2.txt; shot $out/person-2.png; $up; dump views $out/person-3.txt; shot $out/person-3.png; quit"
run connect "wait 8; openurl vendetta://person/nora; wait 6; tapid person-connect; wait 4; dump views $out/connect.txt; shot $out/connect.png; quit"
run fix "wait 8; openurl vendetta://person/vasil; wait 6; dump views $out/fix-row.txt; shot $out/fix-row.png; tapid person-fix; wait 4; dump views $out/fix.txt; shot $out/fix.png; quit"
run everyone "wait 8; openurl vendetta://everyone; wait 6; dump views $out/everyone.txt; shot $out/everyone.png; quit"
run mine "wait 8; openurl vendetta://sharing/vendetta; wait 6; dump views $out/mine.txt; shot $out/mine.png; quit"
cases_done

run theirs "wait 8; openurl vendetta://sharing/pinebox/nora; wait 6; dump views $out/theirs.txt; shot $out/theirs.png; quit"
run skills "wait 8; openurl vendetta://person/nora; wait 6; $up; tapid share-skills; wait 4; dump views $out/skills.txt; shot $out/skills.png; tapid pick-skill:copywriting; wait 3; dump views $out/skills-ticked.txt; shot $out/skills-ticked.png; quit"
run passwords "wait 8; openurl vendetta://person/nora; wait 6; $up; tapid share-passwords; wait 4; dump views $out/passwords.txt; shot $out/passwords.png; type cloud; wait 4; dump views $out/passwords-search.txt; shot $out/passwords-search.png; quit"
run add "wait 8; openurl vendetta://people; wait 6; tapid people-add; wait 3; type Ana; wait 1; tapid add-person-add; wait 2; dump views $out/add-progress.txt; wait 4; dump views $out/add.txt; shot $out/add.png; quit"
run share "wait 8; openurl vendetta://person/vasil; wait 6; tapid person-share-project; wait 4; dump views $out/share.txt; shot $out/share.png; tapid share-project-vendetta; wait 4; dump views $out/share-done.txt; shot $out/share-done.png; quit"
run with "wait 8; openurl vendetta://sharing/xdealer; wait 6; tapid project-share-with; wait 4; dump views $out/with.txt; shot $out/with.png; quit"
cases_done

check says list "You"
check says list "Everyone"
check says list "writing-plans"
check has list people-person-nora
check says list "Claude · Git · Voice · 4 more · 2 projects"
check says list "Address not live yet"

check says person "vendetta-nora.example.ts.net"
check has person person-connect
check says person "Nora's · shared with you"
check says person "Yours · Nora can open it"
check has person person-share-project
check says person-2 "For every project Nora makes"
check has person-3 person-own-master
check has person-3 person-remove

check has connect connect-code
check has connect connect-copy-invite
check has connect connect-new-code

check has fix-row person-needs-fixing
check not has fix-row person-connect
check says fix "Define the service in Tailscale"
check says fix "arch.example.ts.net:8746"

check says everyone "people you add later"
check says everyone "writing-plans"

check says mine "Shared with"
check has mine project-unshare-nora
check says mine "gateway"
check not has mine share-claude

check says theirs "From Nora"
check says theirs "humanizer"
check says theirs "Extra for pinebox"
check has theirs project-add-extra
check has theirs project-leave

check says skills "On from Everyone"
check says skills "Another source has a skill named cloudflare"
ticked() { grep -q 'id=pick-skill:copywriting.*selected' "$out/skills-ticked.txt" || grep -A3 'id=pick-skill:copywriting' "$out/skills-ticked.txt" | grep -q 'checkmark.circle.fill'; }
check ticked

check says passwords "Whole vaults"
check says passwords "Single items"
check says passwords "GitHub PAT"
check says passwords-search "Cloudflare API token"

check has add-progress add-person-progress
check has add connect-code
check says add "Connect Ana"

check says share "vendetta"
check says share "move it into a container first"
check says share-done "vendetta"
check says share-done "Yours · Vasil can open it"

check has with share-with-nora
check has with share-with-vasil

if [ -n "${SHOTS:-}" ]; then
  mkdir -p "$SHOTS"
  cp "$out"/*.png "$SHOTS"/
fi
[ "$failed" = 0 ] && echo "isim people: all passed" || echo "isim people: failures above"
exit "$failed"
