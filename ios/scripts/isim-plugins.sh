#!/bin/bash
# Settings → Plugins in isim, on the app's own mock (-UITestScenario paired, MUX_PLUGINS: the page
# src/plugins/install/page.rs builds on a joined worker, MockPluginsPage.swift): "For all your
# workers" with each worker's state, the fleet's Install ask, this worker's Waiting for you and
# Failed with Retry, and installed plugins' sources with Override here / Reset to shared; dark too.
# One isim process per case, all at once, each capped at 6 GB, driven from here and waiting on the
# screen. With SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<folder of an isim build, target/ios-linux>] [SHOTS=<dir>] ios/scripts/isim-plugins.sh [--build]
set -uo pipefail
export ISIM_MEMORY_MAX=${ISIM_MEMORY_MAX:-6G}
. "$(dirname "$0")/isim-scenario.sh"
scenario plugins "${1:-}"

page=vendetta://page/vendetta/plugins
open() { until_says Master; to "openurl $1"; }

# The page's scroll offset in isim's dump of its scroll view.
offset() { grep -o 'SUIScrollView.*text=offset [0-9]*' "$1" | head -1 | grep -o '[0-9]*$'; }
# A drag that moved the page has stopped: past $from, and the same in two dumps running.
settled() {
  local now; now=$(offset "$1")
  [ -n "$now" ] && [ "$now" -gt "$from" ] && [ "$now" = "$last" ] && return 0
  last=$now; return 1
}
scroll() {
  local views=$out/.$case_name.views
  look "$views"; from=$(offset "$views"); last=
  to "drag 200 700 200 250 1"; wait_for settled
}
# Where the view of id $2 draws in the dump $1, plus $3 and $4 points: a tap's "X Y".
at() {
  python3 - "$@" <<'EOF'
import re, sys
dump, want, dx, dy = sys.argv[1], sys.argv[2], float(sys.argv[3]), float(sys.argv[4])
stack = []
for line in open(dump):
    m = re.match(r'( *)\S.*?\((-?[\d.]+) (-?[\d.]+); [\d.]+ x [\d.]+\)', line)
    if not m:
        continue
    indent = len(m.group(1))
    while stack and stack[-1][0] >= indent:
        stack.pop()
    x, y = (stack[-1][1], stack[-1][2]) if stack else (0, 0)
    x, y = x + float(m.group(2)), y + float(m.group(3))
    stack.append((indent, x, y))
    if re.search(rf'id={re.escape(want)}( |$)', line):
        print(f'{x + dx:.0f} {y + dy:.0f}')
        break
EOF
}

top() {
  open $page; until_says "For all your workers"
  look top; to "shot $out/top.png"
  scroll
  look bottom; to "shot $out/bottom.png"
}
install() {
  open $page; until_has "toggle-plugins-fleet:4-status"
  # The fleet row's Install takes the page's id in isim's dump (a plugin page's first control
  # does), so it is tapped where it draws: 37 right of and 52 below its row's status.
  look install-row
  to "tap $(at "$out/install-row.txt" toggle-plugins-fleet:4-status 37 52)"
  until_says "Install alert-log on"
  look install; to "shot $out/install.png"
}
dark() { open $page; until_says "For all your workers"; look dark; to "shot $out/dark.png"; }

drive top top MUX_PLUGINS=1
drive install install MUX_PLUGINS=1
ISIM_DARK=1 drive dark dark MUX_PLUGINS=1
cases_done

says() { grep -q "text=.*$2" "$out/$1.txt"; }
# A dialog's message is one label over lines: its later lines carry no `text=`.
shows() { grep -q "$2" "$out/$1.txt"; }
check says top "For all your workers"
check says top "Waiting for you"
check says top "can't: no macOS build"
check says top "a: installed · b: installing"
check says install "Install alert-log on a and b?"
check shows install "Workers that turn it on later install it too."
if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
