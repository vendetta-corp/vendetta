#!/usr/bin/env bash
# Runs CMD once CHECK_CMD (which prints "ACTIVE ...") reports no active request. With many agents working
# that moment may never come: after QUIET_SECS the first sample with at most MAX_ACTIVE does, for
# MAX_SECS more, then it gives up. Without a CHECK_CMD it runs CMD at once.
# Usage: gate_then.sh QUIET_SECS MAX_ACTIVE MAX_SECS CHECK_CMD_OR_EMPTY -- CMD...
set -euo pipefail

quiet_secs="${1:?}"
max_active="${2:?}"
max_secs="${3:?}"
check_cmd="${4:-}"
shift 4
[ "${1:-}" = "--" ] && shift

if [ -n "$check_cmd" ]; then
    t0=$(date +%s)
    least=""
    while true; do
        r=$(eval "$check_cmd") || { echo "FAIL [gate_then]: active check failed: $check_cmd" >&2; exit 1; }
        # A round that was killed switches nothing, reaped by its own parent (Z) or not.
        [[ "$(ps -o stat= -p "$PPID")" == [!Z]* ]] || { echo "FAIL [gate_then]: the round is gone: nothing run" >&2; exit 1; }
        active=${r%% *}
        waited=$(( $(date +%s) - t0 ))
        [ "$active" = 0 ] && { window="quiet window ($r)"; break; }
        [ "$waited" -ge "$quiet_secs" ] && [ "$active" -le "$max_active" ] \
            && { window="busy window ($r, at most $max_active active after ${waited}s)"; break; }
        [ -n "$least" ] && [ "$least" -le "$active" ] || least=$active
        if [ "$waited" -ge $((quiet_secs + max_secs)) ]; then
            echo "TIMEOUT [gate_then]: no quiet window in ${quiet_secs}s, none with at most $max_active active in ${max_secs}s more (least $least, last $r)" >&2
            exit 2
        fi
        sleep 1
    done
    echo "$(date -u +%H:%M:%S) $window: running $*"
fi

"$@"
