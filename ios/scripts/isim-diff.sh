#!/bin/bash
# The diff plugin's pages in isim, on the app's own mock (-UITestScenario paired):
# the Changes list opens; Branch vs main, Commits, and Uncommitted each show, and
# the segmented control moves between them; a commit opens from Commits; a lazy
# lockfile loads its hunks by patch; a line and a file marked and sent reach the
# chat with their page marks; a thread shows under its line. One isim process per
# case, each capped at 8 GB. With SHOTS set, the cases' screenshots are copied there.
#
# Usage: [S=<scratch dir on /home>] [SHOTS=<dir>] ios/scripts/isim-diff.sh [--build]
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md); --build
# shims and builds this checkout's app into $S first.
set -uo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
# A scratch folder on /home (isim builds there), this checkout's own unless S names one.
S=${S:-$HOME/.cache/vendetta-isim/$(basename "$repo")}
mkdir -p "$S"
tools=~/.local/share/vendetta-ios/tools
out=$S/out-diff
mkdir -p "$out"
if [ "${1:-}" = --build ]; then
  export ISIM_KIT_DIR
  ISIM_KIT_DIR=$(bash "$tools/isim_kit.sh" "$repo") || exit 1
  S=$S ISIM_SRC=$repo/ios bash "$tools/isim_build.sh" | grep -E "error:|done:" || exit 1
fi
failed=0

# run NAME SCRIPT: one capped isim process; its view dumps land in $out/NAME*.txt.
run() {
  local name=$1 script=$2
  env S="$S" systemd-run --user --scope -q -p MemoryMax="${ISIM_MEMORY_MAX:-8G}" \
    bash "$tools/isim_run.sh" "$script" --device iphone17pro > "$out/$name.log" 2>&1
}
has() { grep -q "id=$2\b" "$out/$1.txt"; }
says() { grep -q "text=.*$2" "$out/$1.txt"; }
check() {
  if "$@"; then echo "ok   $*"; else echo "FAIL $*"; failed=1; fi
}
not() { ! "$@"; }

change=vendetta://page/diff/change-c7f3a
# Nothing is touched by its place on the screen: a control by its identifier (the views'
# segments by the markers over them), the first row by its title, as isim gives the first
# control the page's identifier.
run list "wait 8; openurl vendetta://page/diff/changes; wait 4; dump views $out/list.txt; shot $out/list.png; taptext Backoff for the link; wait 4; dump views $out/list-open.txt; quit"
check has list plugin-page-diff-changes
check has list ui-row-row:b21e0
check says list "Backoff for the link"
check has list-open plugin-page-diff-change-c7f3a
# A change's row reads its title over one line of project, branch, state, counts, and age.
check says list "link-backoff"
check not has list ui-row-rev:3

# The revision picker: the latest shows; its sheet lists every revision, and one picked opens in place.
run picker "wait 6; openurl $change; wait 5; dump views $out/picker.txt; tapid ui-picker; wait 3; dump views $out/picker-open.txt; shot $out/picker-open.png; tapid ui-pick-1; wait 5; dump views $out/picker-r2.txt; shot $out/picker-r2.png; quit"
check says picker "Revision 3 · latest"
check has picker-open ui-picker-sheet
check says picker-open "Revision 2"
check says picker-open "Revision 1"
check has picker-r2 plugin-page-diff-change-c7f3a-r2
check says picker-r2 "r3 is newer"

run branch "wait 6; openurl $change; wait 5; dump views $out/branch.txt; shot $out/branch.png; tapid ui-segment-1; wait 4; dump views $out/commits.txt; shot $out/commits.png; tapid ui-row-commit:3b9c2f71a0d4; wait 9; dump views $out/commit.txt; shot $out/commit.png; quit"
check has branch diff-views
check has branch diff-file-f:0
check has branch diff-line-h:0:0-0
# The headerless part goes on from the hunk before it: its first line is old 52, new 55.
continues() { grep -A14 'id=diff-line-h:0:1-0$' "$out/branch.txt" | grep -q 'text=55$'; }
check continues
check has branch diff-thread-t:0
check has branch diff-thread-t:1
check has commits plugin-page-diff-commits-c7f3a
check has commits ui-row-commit:8e1d4c0b7a6f
check has commit plugin-page-diff-commit-c7f3a-3b9c2f71a0d4
# Its one file; isim names the page's first control for the page, here the file's header.
check says commit "crates/link/src/link.rs"
check not has commit diff-file-f:1
# A commit is its own screen over Commits: the navigation's back, no button back.
check not says commit "Back to commits"

run work "wait 6; openurl $change; wait 5; tapid ui-segment-2; wait 5; dump views $out/work.txt; shot $out/work.png; quit"
check has work plugin-page-diff-work-c7f3a
check says work "Not committed yet"
check has work diff-file-f:0

# The lockfile starts closed and lazy: opened, it loads, and its hunks arrive by patch.
run lazy "wait 6; openurl $change; wait 5; tapid diff-file-f:0; wait 1; tapid diff-file-f:1; wait 1; tapid diff-file-f:2; wait 1; dump views $out/lazy-closed.txt; tapid diff-file-f:3; wait 0.3; dump views $out/lazy-loading.txt; wait 4; dump views $out/lazy.txt; shot $out/lazy.png; quit"
check has lazy-closed diff-reason-f:3
check not has lazy-closed diff-line-h:3:0-0
check has lazy diff-line-h:3:0-0
check not has lazy diff-loading-f:3

# A range on a hunk and the whole file, sent: the chat opens once the mock takes them and shows
# them, confirmed. isim redraws every ancestor of a view whose observed property changes, so with
# the chat over the diff page each chat event redraws the hidden page too (about 10 s each), and
# the in-app mock answers on the main actor: a chat opened before the send is taken misses the
# send's 30 s confirmation in isim, not on a phone.
run marks "wait 6; openurl $change; wait 5; tapid diff-line-h:0:0-4; wait 1; tapid diff-line-h:0:0-2; wait 1; type Read this from the config; wait 1; dump views $out/drafting.txt; shot $out/drafting.png; key return; wait 1; tapid diff-comment-f:0; wait 1; type Split this file; wait 1; key return; wait 1; dump views $out/drafted.txt; shot $out/drafted.png; tapid page-marks-send; wait 12; dump views $out/sent.txt; shot $out/sent.png; quit"
check has drafting page-note
check says drafting "old 42 to new 42"
check has drafted page-marks-tray
check says drafted "Send 2 marks"
check has sent page-mark-note-1
check has sent page-mark-note-2
check says sent "old 42 to new 42"
# The range went as lines 2 to 4 of its hunk: the mock words them from the labels it holds.
check says sent "link.rs · old 42 to new 42"
check says sent "Split this file"
check not has sent delivery-sending

if [ -n "${SHOTS:-}" ]; then
  mkdir -p "$SHOTS"
  cp "$out/list.png" "$SHOTS/changes-list.png"
  cp "$out/branch.png" "$SHOTS/branch-vs-main.png"
  cp "$out/commits.png" "$SHOTS/commits.png"
  cp "$out/work.png" "$SHOTS/uncommitted.png"
  cp "$out/drafting.png" "$SHOTS/line-selected-draft.png"
  cp "$out/sent.png" "$SHOTS/chat-page-marks.png"
fi

[ $failed = 0 ] && echo "isim diff passed" || echo "isim diff FAILED"
exit $failed
