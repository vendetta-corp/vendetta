#!/usr/bin/env bash
# Sends one small Claude request through each proxy socket in turn until STOP_FILE exists or the
# round, process ROUND_PID, is gone, and prints every failure (HTTP status other than 200, or no
# answer) and the totals. Its own requests never hold a gate busy: the round starts it once the
# first has opened, and STOP_FILE.pause holds it while a later one waits.
# Usage: request_probe.sh STOP_FILE ROUND_PID MODEL SOCKET...
set -uo pipefail

stop="${1:?}"
round="${2:?}"
model="${3:?}"
shift 3
body=$(printf '{"model":"%s","max_tokens":8,"messages":[{"role":"user","content":"Reply with exactly: ok"}]}' "$model")
ok=0
bad=0
while [ ! -e "$stop" ] && [[ "$(ps -o stat= -p "$round")" == [!Z]* ]]; do
    [ ! -e "$stop.pause" ] || { sleep 1; continue; }
    for sock in "$@"; do
        code=$(curl -sS --max-time 60 --unix-socket "$sock" -o /dev/null -w '%{http_code}' \
            -H 'content-type: application/json' -H 'anthropic-version: 2023-06-01' \
            http://localhost/v1/messages -d "$body" 2>&1)
        if [ "$code" = 200 ]; then
            ok=$((ok + 1))
        else
            bad=$((bad + 1))
            echo "$(date +%T.%3N) $sock ${code//$'\n'/ }"
        fi
    done
done
echo "requests ok=$ok failed=$bad"
