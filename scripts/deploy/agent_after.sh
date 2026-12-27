#!/usr/bin/env bash
# Updates a remote host: over SSH when the host sets `ssh` (the script runs in `bash -s`, so the
# login shell does not matter), else by creating an ephemeral Vendetta agent on --place.
# `start` mode runs in the foreground (create_agent requires a terminal); it detaches `ssh` mode, which
# runs the script, or `poll` mode, which waits for the agent's reply. The log ends with `agent-done STATUS`.
# Usage: agent_after.sh COMMIT TAG STATE_DIR HOST_JSON start|ssh|poll [AGENT_KEY]
set -euo pipefail
# Absolute, so the detached poller finds this script from any working directory.
self="$(readlink -f "$0")"
. "${self%/*}/remote.sh"

commit="${1:?}"
tag="${2:?}"
state_dir="${3:?}"
host_json="${4:?}"
mode="${5:-start}"
key="${6:-}"

short="${commit:0:12}"

# Paths among them are the remote host's own: never expanded here. The log is named for the place, so
# settings that cannot be read are said once it is open.
vars=$(fields "$host_json" place provider=omp login=claude cwd worker_id coord_ssh:coordinator_ssh \
    host_ssh:ssh launchd_csv:launchd_labels) || vars="place= cwd="
eval "$vars"
run="$state_dir/logs/agent-${place//\//_}-$tag"
open_log agent "Deploy $tag: the update of ${place:-a host} to $short" "$run.log" "$mode"
[ -n "$place" ] || fail "the host's settings cannot be read, or name no place"
worktree="${cwd%/}-wt/deploy-agent"
# A file per run that began here and is not known to have ended well: a worker on the commit is not a
# whole install.
unfinished="$state_dir/unfinished-${place//\//_}"

installed() {
    local out
    if [ -n "$coord_ssh" ]; then
        out=$(ssh -n "${ssh_options[@]}" "$coord_ssh" 'XDG_RUNTIME_DIR=/run/user/$(id -u) ~/.local/bin/vendetta coordinator workers --json')
    else
        out=$(vendetta coordinator workers --json)
    fi
    python3 -c '
import json, sys
d = json.loads(sys.argv[1])
workers = d["workers"] if isinstance(d, dict) else d
wid = sys.argv[2]
print(next(("%s %s" % (w["state"], w.get("revision") or "-") for w in workers if w.get("id") == wid), "absent -"))
' "$out" "$worker_id"
}

# The update, as run on the host. A look every 5 s says whether to install:
#
#   service manager says             agents are listed        agents are not listed
#   ------------------------------   ----------------------   -----------------------------------------
#   a process                        none mid-turn: install   wait; once agents were listed, start over
#   no process, on a used service    else wait, start over    count the look: install at the 12th
#   no process, on an unused one     (whatever it says)       wait, start over
#   no answer                                                 wait, start over
#
# The 12 looks are a minute without a process and without a listing: agents outlive a restart of their
# worker, so a shorter gap proves nothing. Until agents were listed, a process neither counts nor starts
# over, so a crash loop is repaired after a few minutes. A service is used when it is enabled or active in
# systemd, or loaded, or installed and not disabled, in launchd: a worker can also run without one.
update_script() {
    local launchd_check="" down_looks=$((${VENDETTA_TEST_WORKER_DOWN_MS:-60000} / 5000))
    if [ -n "$launchd_csv" ]; then
        launchd_check="for n in ${launchd_csv//,/ }; do launchctl print gui/\$(id -u)/\$n >/dev/null 2>&1 || { echo \"\$n is not loaded\"; exit 15; }; done"
    fi
    locked_script "$worktree" <<EOF
# On a Mac install.sh writes its PATH into the workers' launchd jobs: theirs goes first and stays.
P=\$(plutil -extract EnvironmentVariables.PATH raw -o - "\$HOME/Library/LaunchAgents/dev.vendetta.notify.plist" 2>/dev/null) || P=
PATH=\$(printf %s "\$P:\$PATH" | awk -v RS=: -v ORS=: '\$0 != "" && !seen[\$0]++')
export PATH=\${PATH%:}
C=$commit
W=$worktree
REPO=$cwd
LOG="\${XDG_STATE_HOME:-\$HOME/.local/state}/vendetta/host-deploy.log"
mkdir -p "\${LOG%/*}"
git -C "\$REPO" fetch -q origin main 9>&- || exit 10
[ -d "\$W" ] || git -C "\$REPO" worktree add -q --detach "\$W" \$C || exit 11
git -C "\$W" checkout -q --detach \$C || exit 12
U=/run/user/\$(id -u)
[ ! -d "\$U" ] || export XDG_RUNTIME_DIR="\${XDG_RUNTIME_DIR:-\$U}"
# The process of this host's own worker, as its service manager has it: 0 when a used service has none, and
# nothing when the service is not used or the manager does not answer.
worker_pid() {
  local out rc domain
  if [ "\$(uname)" = Darwin ]; then
    domain="gui/\$(id -u)"
    out=\$(launchctl print "\$domain/dev.vendetta.notify" 2>/dev/null); rc=\$?
    if [ "\$rc" = 0 ]; then
      printf '%s\n' "\$out" | awk '\$1 == "pid" { p = \$3; exit } END { print p + 0 }'
    elif [ "\$rc" = 113 ] && [ -e "\$HOME/Library/LaunchAgents/dev.vendetta.notify.plist" ]; then  # not loaded
      out=\$(launchctl print-disabled "\$domain" 2>/dev/null) || return 0
      printf '%s\n' "\$out" | grep -qE '"dev.vendetta.notify" => (disabled|true)' || echo 0
    fi
  else
    systemctl --user show vendetta-notify.service -p ActiveState -p UnitFileState -p MainPID 2>/dev/null \\
      | awk -F= '{ v[\$1] = \$2 }
          END { if (v["UnitFileState"] ~ /^enabled/ || v["ActiveState"] ~ /^(de)?activ/) print v["MainPID"] }'
  fi
}
down=0 listed=""
for i in \$(seq 1 720); do
  busy=\$(vendetta agent list 2>/dev/null | python3 -c 'import json,sys
d=json.load(sys.stdin); d=d["agents"] if isinstance(d,dict) else d
print(sum(1 for a in d if not a.get("worker") and a.get("state")=="running" and "Host update" not in (a.get("title") or "") and "TestFlight" not in (a.get("title") or "")))' 2>/dev/null)
  [ "\$busy" = 0 ] && break
  if [ -n "\$busy" ]; then
    down=0 listed=1
  else
    pid=\$(worker_pid)
    case "\$pid" in
      0) down=\$((down + 1)) ;;
      "") down=0 ;;
      *) [ -z "\$listed" ] || down=0 ;;
    esac
    [ "\$down" -lt $down_looks ] || { echo "the worker does not run: installing"; busy=0; break; }
  fi
  sleep 5
done
if [ "\$busy" != 0 ]; then
  if [ -n "\$busy" ]; then why="\$busy agents are still mid-turn"
  elif [ "\$pid" = 0 ]; then why="the worker went down only just now"
  elif [ -n "\$pid" ]; then why="the worker runs, but does not list its agents (\$(vendetta agent list 2>&1 >/dev/null | head -1))"
  else why="its agents cannot be listed, and the service manager does not answer or does not run the worker"; fi
  echo "not installed after 60 min: \$why"
  exit 14
fi
( cd "\$W" && ./install.sh 9>&- ) </dev/null > "\$LOG" 2>&1 || { tail -20 "\$LOG"; exit 13; }
$launchd_check
sleep 10
vendetta notify status | head -1
EOF
}

# Only a verified update sets result to 0.
if [ "$mode" = "start" ]; then
    [ "${cwd#/}" != "$cwd" ] || fail "host $place needs an absolute cwd (its own path)"
    now_state=$(installed) || fail "cannot read the coordinator's workers"
    echo "start $(date +%T) $commit; host $place now: $now_state"
    if [[ "$now_state" == "linked $short"* ]]; then
        if [ -z "$(ls -A "$unfinished" 2>/dev/null)" ]; then
            echo "already on $short"
            result=0
            exit 0
        fi
        echo "on $short, but its last update did not finish: again"
    fi
    # Over SSH an install that left the worker down can be repaired.
    if [ -z "$host_ssh" ] && [[ "$now_state" != linked* ]]; then
        fail "$place ($worker_id) is not linked ($now_state)"
    fi

    if [ -n "$host_ssh" ]; then
        echo "over ssh $host_ssh"
        detach "deploy-agent-$place-$tag" -- bash "$self" "$commit" "$tag" "$state_dir" "$host_json" ssh \
            || fail "not started; the update tagged $tag may still be running"
        trap - EXIT
        exit 0
    fi
    script=$(update_script)
    # Its own name, so that a rerun never reads an earlier agent's reply.
    name="Host update $place $short $(date +%H%M%S)"
    printf '%s\n' "$script" > "$run.script"
    prompt="You are the host update for a deploy. Save the script below to a temporary file via mktemp, run it in the background, and poll its output every 30 s until it exits. Change nothing else, and do not edit the script. Reply with its last 20 lines of output exactly as printed; the last one is \`script-exit\` and a number.

\`\`\`bash
$script
\`\`\`"
    out=$(vendetta agent create --place "$place" --provider "$provider" --login "$login" --cwd "$cwd" --ephemeral --name "$name" --prompt "$prompt" 2>&1 || true)
    key=$(python3 -c '
import json, sys
d = json.loads(sys.argv[1])
agents = d["agents"] if isinstance(d, dict) else d
title = sys.argv[2]
print(next((a["conversation_key"] for a in agents if (a.get("title") or "") == title), ""))
' "$(vendetta agent list 2>/dev/null)" "$name")

    if [ -z "$key" ]; then
        echo "$out" | tail -5
        fail "no agent started on $place"
    fi
    echo "agent $key"
    detach "deploy-agent-$place-$tag" -- bash "$self" "$commit" "$tag" "$state_dir" "$host_json" poll "$key" \
        || fail "not started; the update tagged $tag may still be running"
    trap - EXIT
    exit 0
fi

mkdir -p "$unfinished"
earlier=0
[ ! -e "$unfinished/$tag" ] || earlier=1
touch "$unfinished/$tag"
status=0
if [ "$mode" = "ssh" ]; then
    update_script > "$run.script"
    over_ssh "$host_ssh" "$run.script" "$run.ssh.log" || status=$?
else
    over_agent "$place" "$key" || status=$?
fi
if [ "$status" = 0 ]; then
    for _ in $(seq 1 12); do
        now=$(installed) || now="not known"
        [[ "$now" == "linked $short"* ]] && { result=0; break; }
        sleep 5
    done
    if [ "$result" = 0 ]; then
        # It finished what the runs before it left; one that began since speaks for itself.
        find "$unfinished" -type f ! -newer "$unfinished/$tag" -delete
    else
        reason="installed, but $place is not linked at $short (it is $now)"
        echo "FAIL: $reason"
    fi
elif [ "$status" = 9 ] && [ "$earlier" = 0 ]; then
    rm -f "$unfinished/$tag"
fi
exit "$result"
