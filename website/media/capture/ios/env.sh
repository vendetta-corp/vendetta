# Sourced by the other scripts. Everything a capture writes is under $S, one folder per checkout as in play.py:
# the slot keeps captures apart within a checkout only.
export HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
export REPO=$(cd "$HERE/../../../.." && pwd)
export S=${S:-$HOME/.cache/vendetta-site-ios/$(basename "$REPO")}
export LINUX_CHECK_OUT=$S/build
mkdir -p "$S/build" "$S/shots"
