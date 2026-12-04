#!/bin/bash
# The MCP gateway in isim, on the app's own mock (-UITestScenario paired, MUX_TOOLS naming a sample
# the worker's page builder wrote, web/mock/fixtures/tools/STATE.json): Settings lists MCP gateway
# and opens its page; the page lists the servers in every state, the other workers, and who gets
# what; a row opens a tool picker grouped by worker and server, as a person's MCP tools row does; a server's All switch locks its
# tools on; Add a server asks for its name, URL, and token item; the empty and off pages; dark too.
# One isim process per case, all at once, each capped at 6 GB, driven from here and waiting on the screen. With SHOTS set, the cases'
# screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-tools.sh [--build]
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario tools "${1:-}"

has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }

samples=$repo/web/mock/fixtures/tools
gateway=vendetta://page/vendetta/mcp-gateway
picker=vendetta://page/vendetta/tools-ana

# Each step waits for what it needs on the screen (isim-scenario.sh): a page answers through the
# in-app mock on isim's main thread, slower the busier the host is, so no fixed wait is enough.
# Drags until ID is on the screen: a List lays out only the rows in view.
scrolled_to() { grep -q "id=$1\b" "$2" || { to "drag 200 760 200 200 1"; return 1; }; }
open() { until_says Master; to "openurl $1"; }

settings() { open vendetta://settings; until_says "MCP gateway"; look settings; to "shot $out/settings.png"; }
person() {
  open vendetta://people/ana
  wait_for scrolled_to share-mcp
  look person; to "shot $out/person.png; tapid share-mcp"
  until_says "Tools for Ana"
  look person-tools; to "shot $out/person-tools.png"
}
gateway() {
  open $gateway; until_says "Who gets what"
  look gateway; to "shot $out/gateway.png; drag 200 760 200 200 1; wait 3; shot $out/gateway-2.png; drag 200 760 200 200 1; wait 3; shot $out/gateway-3.png"
  look gateway-end
}
gateway_dark() { open $gateway; until_says "On this worker"; to "shot $out/gateway-dark.png"; look gateway-dark; }
locked() { grep -q 'id=toggle-tools-ana-tool:homelab/posthog_query text=on' "$1"; }
picker() {
  open $picker; until_says "plane_workitem"
  look picker; to "shot $out/picker.png; tapid toggle-tools-ana-all:homelab"
  wait_for locked
  look picker-all; to "shot $out/picker-all.png"
}
picker_dark() {
  open $picker; until_says "All tools of github"
  to "drag 200 760 200 200 1; wait 3; drag 200 760 200 200 1; wait 3; shot $out/picker-dark.png"
  look picker-dark
}
add() {
  open $gateway; until_says "Add a server"
  to "taptext Add a server"
  until_says "Token in your password manager"
  look add; to "shot $out/add.png"
}
empty() { open $gateway; until_says "No MCP servers yet"; look empty; to "shot $out/empty.png"; }
off() { open $gateway; until_says "The tools plugin is off"; look off; to "shot $out/off.png"; }
secrets() {
  open vendetta://page/vendetta/secrets; until_says "Credentials"
  to "drag 200 760 200 200 1; wait 3; shot $out/secrets-compare.png"
  look secrets
}

ready=MUX_TOOLS=$samples/ready.json
drive settings settings $ready
drive person person $ready MUX_SHARING=1
drive gateway gateway $ready
ISIM_DARK=1 drive gateway-dark gateway_dark $ready
drive picker picker $ready
ISIM_DARK=1 drive picker-dark picker_dark $ready
drive add add $ready
drive empty empty MUX_TOOLS=$samples/empty.json
ISIM_DARK=1 drive off off MUX_TOOLS=$samples/off.json
drive secrets secrets MUX_SECRETS=1
cases_done

check says settings "MCP gateway"
check says person "MCP tools"
check says person-tools "Tools for Ana"
check says gateway "On this worker"
check says gateway "Needs sign-in"
check says gateway "Waiting for its token"
check says gateway "Other workers"
check says gateway "Who gets what"
check says picker "All tools of github"
check says picker "plane_workitem"
all_locks() { grep -q 'id=toggle-tools-ana-tool:homelab/posthog_query text=on' "$out/picker-all.txt"; }
check all_locks
check says add "Token in your password manager"
check says empty "No MCP servers yet"
check says off "The tools plugin is off"
if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
