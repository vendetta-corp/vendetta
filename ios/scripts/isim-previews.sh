#!/bin/bash
# Every official app's preview in isim (`vendetta://mock-previews`, the mock's gallery): each
# drawn once by the page view in preview mode and kept as a picture, light then dark. Needs
# isim's web engine (ISIM_WEBKIT_HELPER, built from isim's runtime/isim-webkit.c against the
# host's WebKitGTK 6.0). Says how many pictures were taken, how long after each page loaded,
# and the run's peak memory. With SHOTS set, the screenshots are copied there.
#
# Usage: ISIM_WEBKIT_HELPER=... [S=<isim build>] [SHOTS=<dir>] ios/scripts/isim-previews.sh [--build]
set -uo pipefail
. "$(dirname "$0")/isim-scenario.sh"
scenario previews "${1:-}"
[ -n "${ISIM_WEBKIT_HELPER:-}" ] || { echo "isim-previews: set ISIM_WEBKIT_HELPER to isim's web engine" >&2; exit 2; }
export ISIM_WEBKIT_DEBUG=1
theme=${ISIM_DARK:+-dark}
theme=${theme:--light}

# Until the run's log has COUNT lines matching PATTERN.
until_count() {
  local end=$((SECONDS + ${VENDETTA_TEST_ISIM_WAIT_MS:-180000} / 1000))
  until [ "$(grep -caE -- "$2" "$out/$case_name.log")" -ge "$1" ]; do
    [ $SECONDS -ge $end ] && { echo "$case_name: $(grep -caE -- "$2" "$out/$case_name.log") of $1 $2" >&2; return 1; }
    sleep 0.5
  done
}
# The run's memory high-water mark: its scope's cgroup, the app, the web engine and its processes.
peak() {
  local pid cgroup
  pid=$(pgrep -f "ISIM_DATA=$S/isim-data/$case_name" | head -1)
  pid=${pid:-$(pgrep -f "$S/isim-data/$case_name" | head -1)}
  [ -n "$pid" ] || return
  cgroup=$(sed -n 's/^0:://p' "/proc/$pid/cgroup")
  echo "$(cat "/sys/fs/cgroup$cgroup/memory.peak" 2>/dev/null)" > "$out/$case_name.peak"
}

gallery() {
  until_says Master
  to "openurl vendetta://mock-previews"
  until_has preview-gallery
  to "wait 1; shot $out/gallery-loading$theme.png"
  # The ones on screen first, then the rest as the grid scrolls to its end.
  until_count 5 "preview picture .* taken"
  to "wait 1"
  look gallery$theme; to "shot $out/gallery$theme.png; tapid page-preview-preview-vendetta-triage"
  until_count 15 "preview picture .* taken"
  to "wait 1"
  look gallery-end$theme; to "shot $out/gallery-end$theme.png; tapid page-preview-preview-vendetta-board"
  to "wait 2"
  look gallery-again$theme; to "shot $out/gallery-again$theme.png"
  peak
}

failed=0
drive gallery gallery MUX_APPS=1
cases_done
taken=$(grep -caE "preview picture .* taken" "$out/gallery.log")
echo "pictures taken: $taken; failed: $(grep -caE "preview picture .* failed" "$out/gallery.log")"
grep -aoE "after load [0-9.]+ seconds, its state read [0-9.]+" "$out/gallery.log" \
  | awk '{printf "%.1f s after its state was read (%.1f s after load)\n", $3 - $8, $3}' | sort -n | sed -n '1p;$p' \
  | sed '1s/^/picture: fastest /;2s/^/picture: slowest /'
[ -s "$out/gallery.peak" ] && echo "peak memory: $(( $(cat "$out/gallery.peak") / 1048576 )) MiB"
# Scrolling back draws nothing again: the pictures are kept.
check test "$taken" -ge 15
check test "$(grep -caE "isim-webkit <- html" "$out/gallery.log")" -le 15
if [ -n "${SHOTS:-}" ]; then mkdir -p "$SHOTS" && cp "$out"/*.png "$SHOTS"/; fi
exit $failed
