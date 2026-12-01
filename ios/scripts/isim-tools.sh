#!/bin/bash
# The MCP gateway in isim, on the app's own mock (-UITestScenario paired, MUX_TOOLS naming a sample
# the worker's page builder wrote, web/mock/fixtures/tools/STATE.json): Settings lists MCP gateway
# and opens its page; the page lists the servers in every state, the other workers, and who gets
# what; a row opens a tool picker grouped by worker and server, as a person's MCP tools row does; a server's All switch locks its
# tools on; Add a server asks for its name, URL, and token item; the empty and off pages; dark too.
# One isim process per case, all at once, each capped at 6 GB. With SHOTS set, the cases'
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

export ISIM_TIMEOUT=${ISIM_TIMEOUT:-480}
run settings "wait 8; openurl vendetta://settings; wait 8; dump views $out/settings.txt; shot $out/settings.png; quit" MUX_TOOLS=$samples/ready.json
run person "wait 8; openurl vendetta://people/ana; wait 10; drag 200 760 200 200 1; wait 3; dump views $out/person.txt; shot $out/person.png; tapid share-mcp; wait 10; dump views $out/person-tools.txt; shot $out/person-tools.png; quit" MUX_TOOLS=$samples/ready.json MUX_SHARING=1
run gateway "wait 8; openurl $gateway; wait 12; dump views $out/gateway.txt; shot $out/gateway.png; drag 200 760 200 200 1; wait 3; shot $out/gateway-2.png; drag 200 760 200 200 1; wait 3; shot $out/gateway-3.png; quit" MUX_TOOLS=$samples/ready.json
ISIM_DARK=1 run gateway-dark "wait 8; openurl $gateway; wait 12; shot $out/gateway-dark.png; quit" MUX_TOOLS=$samples/ready.json
run picker "wait 8; openurl $picker; wait 12; dump views $out/picker.txt; shot $out/picker.png; tapid toggle-tools-ana-all:homelab; wait 4; dump views $out/picker-all.txt; shot $out/picker-all.png; quit" MUX_TOOLS=$samples/ready.json
ISIM_DARK=1 run picker-dark "wait 8; openurl $picker; wait 12; drag 200 760 200 200 1; wait 3; drag 200 760 200 200 1; wait 3; shot $out/picker-dark.png; quit" MUX_TOOLS=$samples/ready.json
run add "wait 8; openurl $gateway; wait 12; taptext Add a server; wait 4; dump views $out/add.txt; shot $out/add.png; quit" MUX_TOOLS=$samples/ready.json
run empty "wait 8; openurl $gateway; wait 12; dump views $out/empty.txt; shot $out/empty.png; quit" MUX_TOOLS=$samples/empty.json
ISIM_DARK=1 run off "wait 8; openurl $gateway; wait 12; dump views $out/off.txt; shot $out/off.png; quit" MUX_TOOLS=$samples/off.json
run secrets "wait 8; openurl vendetta://page/vendetta/secrets; wait 12; drag 200 760 200 200 1; wait 3; shot $out/secrets-compare.png; quit" MUX_SECRETS=1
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
