#!/usr/bin/env bash
# Streamed over SSH to a remote host after the switch: checks that BIN_DIR holds the binaries built in
# BUILD_DIR and that no process runs a replaced one, then records COMMIT there. Prints what is wrong, or
# `verified` as its last line.
# Usage: remote_verify.sh BUILD_DIR BIN_DIR COMMIT BINARY...
set -uo pipefail

build_dir="${1/#\~/$HOME}"
bin_dir="${2/#\~/$HOME}"
commit="$3"
shift 3

bad=0
for name in "$@"; do
    cmp -s "$build_dir/$name" "$bin_dir/$name"
    case $? in
        0) ;;
        1) echo "$name differs from the build"; bad=1 ;;
        *) echo "$name cannot be compared with the build"; bad=1 ;;
    esac
done
# A Claude proxy or the shared logins that handed their sockets to the new one end once their last
# requests have, within 10 minutes (DRAIN in plugins/claude-proxy): they alone are waited for.
for _ in $(seq 1 130); do
    stale="" ending=1
    pids=$(pgrep -u "$(id -u)" -f "$bin_dir/vendetta")
    [ $? -le 1 ] || { echo "cannot read what runs"; bad=1; }
    for pid in $pids; do
        exe=$(readlink "/proc/$pid/exe")
        [[ "$exe" == *deleted* ]] || continue
        stale+="$pid runs a replaced binary: $(tr '\0' ' ' < "/proc/$pid/cmdline" | cut -c1-80)"$'\n'
        [[ "$exe" == */vendetta-claude-proxy\ * || "$exe" == */vendetta-shared-logins\ * ]] || ending=0
    done
    [ -n "$stale" ] && [ "$bad" = 0 ] && [ "$ending" = 1 ] || break
    sleep 5
done
[ -z "$stale" ] || { printf '%s' "$stale"; bad=1; }
[ "$bad" = 0 ] && echo "$commit" > "$bin_dir/.vendetta-commit" && echo verified
