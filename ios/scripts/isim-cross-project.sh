#!/bin/bash
# A member whose only manager runs in another project, in isim, on the app's own mock
# (-UITestScenario paired): Deploy (shop) is on Release lead's team (vendetta). Shop's page
# lists Deploy at its top marked "Managed by Release lead", whose tap opens Release lead's
# chat; vendetta's page lists Deploy beneath Release lead marked with its project, shop.
# One isim process per case, all at once, each capped, driven from here and waiting on the
# screen. With SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-cross-project.sh [--build]
set -uo pipefail
ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario cross-project "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }
# Within CASE ID TEXT: a view inside ID's subtree (deeper-indented lines after it) reads TEXT,
# however many wrapper views SwiftUI puts between them.
within() {
  awk -v id="id=$2" -v text="text=$3" '
    function depth(l) { match(l, /^ */); return RLENGTH }
    on && depth($0) <= d { on = 0 }
    on && index($0, text) { found = 1; exit }
    !on && $0 ~ (id "([^A-Za-z0-9_-]|$)") { on = 1; d = depth($0) }
    END { exit !found }' "$out/$1.txt"
}

list() { until_says Master; look list; to "shot $out/list.png"; }
shop() {
  until_says Master; to "openurl vendetta://project/shop"
  until_has managed-by
  look shop; to "shot $out/shop.png; tapid managed-by"
  until_has chat-title
  look opened; to "shot $out/opened.png"
}
vendetta() {
  until_says Master; to "openurl vendetta://project/vendetta"
  until_has elsewhere-project
  look vendetta; to "shot $out/vendetta.png"
}
drive list list
drive shop shop
drive vendetta vendetta
cases_done

# Home: Deploy heads shop, managed by Release lead, and shows shop beneath it in vendetta.
check says list "Managed by Release lead"
check has list elsewhere-project
# Shop's page: Deploy at the top, managed by Release lead; Storefront lead's team as before.
check says shop "Managed by Release lead"
check has shop topic-t-approval
check has shop topic-t-store
# The mark opened Release lead's chat (the lists stay beneath it in the dump).
check within opened chat-title "Release lead"
# Vendetta's page: Deploy beneath Release lead, with its project.
check has vendetta topic-t-approval
check has vendetta elsewhere-project
check within vendetta elsewhere-project shop

if [ -n "${SHOTS:-}" ]; then
  mkdir -p "$SHOTS"
  for name in list shop opened vendetta; do cp "$out/$name.png" "$SHOTS/ios-cross-project-$name.png"; done
fi

[ $failed = 0 ] && echo "isim cross project passed" || echo "isim cross project FAILED"
exit $failed
