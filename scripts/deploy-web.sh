#!/usr/bin/env bash
# Builds the web client from this checkout, installs it where the app plugin serves it, copies
# it to each --remote host, and checks that each serves this build: fails, never skips.
#
#   scripts/deploy-web.sh [--remote SSH_HOST]... [--url URL]
#
# URL (default http://127.0.0.1:8743/) is this host's app endpoint; its index must name the
# same bundle the build did. Run it through tests/slot: the build compiles the kit to wasm.
# install.sh skips the web client when its tools are missing (a note, not an error); a deploy
# runs this after install.sh so a missing tool or a stale folder fails the round. docs/dev/deploy.md.
set -euo pipefail
root="$(git -C "$(dirname -- "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)"
cd -- "$root"
remotes=() url="http://127.0.0.1:8743/"
while [ $# -gt 0 ]; do
    case "$1" in
        --remote) remotes+=("$2"); shift 2 ;;
        --url) url="$2"; shift 2 ;;
        *) echo "usage: $0 [--remote SSH_HOST]... [--url URL]" >&2; exit 2 ;;
    esac
done
# shellcheck source=../install.sh
source ./install.sh
missing="$(web_missing web)"
if [ -n "$missing" ]; then
    printf 'deploy-web: the web client cannot be built here; it needs:\n%s\n' "$(sed 's/^/  - /' <<<"$missing")" >&2
    exit 1
fi
revision="$(git rev-parse --short=12 HEAD)"
[ -z "$(git status --porcelain -- web)" ] || { echo "deploy-web: web/ has uncommitted changes" >&2; exit 1; }
rm -rf -- web/dist
install_web web
built="$(sha256sum web/dist/index.html | cut -c1-16)"
bundle="$(grep -o 'assets/index-[A-Za-z0-9_-]*\.js' web/dist/index.html | head -1)"
data="${XDG_DATA_HOME:-$HOME/.local/share}/vendetta/web"
[ "$(sha256sum "$data/index.html" | cut -c1-16)" = "$built" ] || { echo "deploy-web: $data does not hold this build" >&2; exit 1; }
served="$(curl -fsS --max-time 10 "$url" | sha256sum | cut -c1-16)" || served="unreachable"
[ "$served" = "$built" ] || { echo "deploy-web: $url serves $served, not this build ($built)" >&2; exit 1; }
for host in "${remotes[@]}"; do
    rsync -a --delete web/dist/ "$host:.local/share/vendetta/web/"
    there="$(ssh "$host" 'sha256sum ~/.local/share/vendetta/web/index.html' | cut -c1-16)"
    [ "$there" = "$built" ] || { echo "deploy-web: $host holds $there, not this build ($built)" >&2; exit 1; }
done
echo "deploy-web: $revision $bundle index $built on this host${remotes[*]:+ and ${remotes[*]}}"
