#!/bin/bash
# The Overview's Top level and team trees, and Team working, in isim on the app's own mock
# (-UITestScenario paired): All agents lists every card, members included; Top level keeps
# the managers and those with no manager, and Storefront lead's tree opens two levels, its
# disclosure counting members and those working; the chat list shows the idle managers whose
# teams work as Team working; Tax rules, at its usage limit, says so and when it resets in its
# project's list and its chat. One isim process per case, all at once, each capped.
# With SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-team-tree.sh [--build]
set -uo pipefail
ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario team-tree "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

overview=vendetta://page/dashboard/overview
store=agent:conv-t-store
checkout=team:conv-t-store:conv-t-checkout
# A tap on Top level lands only once the Overview has finished pushing in, which takes
# isim up to 18 s.
run all "wait 8; openurl $overview; wait 12; tapid lane-tab-working; wait 3; dump views $out/all.txt; shot $out/all.png; quit"
run top "wait 8; openurl $overview; wait 18; tapid filter-level-top; wait 3; tapid lane-tab-working; wait 3; dump views $out/top.txt; shot $out/top.png; quit"
# Narrowed to shop in the Filter sheet, Storefront lead's tree opened two levels.
run tree "wait 8; openurl $overview; wait 18; tapid filter-level-top; wait 3; tapid ui-filter; wait 3; tapid filter-shop; wait 2; taptext Done; wait 3; tapid lane-tab-working; wait 3; tapid tree-$store; wait 3; tapid tree-$checkout; wait 3; dump views $out/tree.txt; shot $out/tree.png; quit"
run list "wait 8; dump views $out/list.txt; shot $out/list.png; quit"
run limited-list "wait 8; openurl vendetta://project/shop; wait 6; drag 200 700 200 250 1; wait 2; dump views $out/limited-list.txt; shot $out/limited-list.png; quit"
run limited-chat "wait 8; openurl vendetta://topic/t-tax; wait 6; dump views $out/limited-chat.txt; shot $out/limited-chat.png; quit"
cases_done

# All agents: members have their own cards, no tree is offered.
check has all card-conv-t-checkout
check has all card-conv-t-store
check not has all tree-$store
# Top level: members leave the lanes; the manager's disclosure counts its tree.
check has top card-conv-t-store
check not has top card-conv-t-checkout
check has top tree-$store
check says top "4 members"
check says top "2 working"
check says top "Team working"
# Opened two levels: Checkout lead's card, then its two.
check has tree card-conv-t-checkout
check has tree tree-$checkout
check has tree card-conv-t-payments
check has tree card-conv-t-tax
# Holiday banner, unknown, has its Ready card and so its place in the tree.
check has tree card-conv-t-banner
# The chat list: Release lead and Storefront lead are idle while their teams work.
check says list "Team working"
# Tax rules hit its usage limit: neither failed nor idle, and when it resets.
check says limited-list "Usage limit · Resets in 2h"
# Its chat's bar above the message box says it too.
check has limited-chat limit-bar

if [ -n "${SHOTS:-}" ]; then
  mkdir -p "$SHOTS"
  cp "$out/all.png" "$SHOTS/ios-overview-all.png"
  cp "$out/top.png" "$SHOTS/ios-overview-top-level.png"
  cp "$out/tree.png" "$SHOTS/ios-overview-tree-open.png"
  cp "$out/list.png" "$SHOTS/ios-chat-list-team-working.png"
  cp "$out/limited-list.png" "$SHOTS/ios-chat-list-limited.png"
  cp "$out/limited-chat.png" "$SHOTS/ios-chat-limited.png"
fi

[ $failed = 0 ] && echo "isim team tree passed" || echo "isim team tree FAILED"
exit $failed
