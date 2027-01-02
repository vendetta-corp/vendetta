#!/usr/bin/env bash
# Streamed over SSH to a remote coordinator/proxy host: counts the Claude proxy's and the shared
# logins' upstream connections that moved bytes, or opened, within a 2-second window.
# Prints "<active> <open_conns>"; active 0 means quiet. Works with mawk and gawk.
set -uo pipefail

# Match the proxies by their binary paths: process names are cut to 15 characters.
procs=$(ps -u "$(id -u)" -o pid=,args=) || exit 1
pids=$(awk '$2 ~ /\/vendetta-(claude-proxy|shared-logins)$/ {print $1}' <<<"$procs" | paste -sd'|' -)
if [ -z "$pids" ]; then
    echo "0 0"
    exit 0
fi

# One line per connection: "LOCAL:PORT ACKED RECEIVED".
snap() {
    local all
    all=$(ss -tnpi state established) || return 1
    grep -E -A1 "pid=($pids)," <<<"$all" | awk '
        /users:/ { peer = $3 }
        /bytes_/ {
            a = 0; r = 0
            for (i = 1; i <= NF; i++) {
                if ($i ~ /^bytes_acked:/) { split($i, x, ":"); a = x[2] }
                if ($i ~ /^bytes_received:/) { split($i, x, ":"); r = x[2] }
            }
            print peer, a, r
        }' | sort
    return 0
}

# Connections that cannot be read are not quiet ones.
one=$(snap) || exit 1
sleep 2
two=$(snap) || exit 1
moved=$(join <(printf '%s\n' "$one") <(printf '%s\n' "$two") | awk '$2 != $4 || $3 != $5' | grep -c . || true)
new=$(comm -13 <(printf '%s\n' "$one" | cut -d' ' -f1) <(printf '%s\n' "$two" | cut -d' ' -f1) | grep -c . || true)
echo "$((moved + new)) $(printf '%s\n' "$two" | grep -c . || true)"
