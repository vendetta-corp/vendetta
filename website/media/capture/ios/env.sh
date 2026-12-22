# Sourced by the other scripts. Everything a capture writes is under $S.
export S=${S:-$HOME/.cache/vendetta-site-ios}
export HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
export REPO=$(cd "$HERE/../../../.." && pwd)
export LINUX_CHECK_OUT=$S/build
mkdir -p "$S/build" "$S/shots"
