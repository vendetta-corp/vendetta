#!/usr/bin/env bash
# Generic Vendetta deploy round driven by [deploy] in config.toml.
# Usage:
#   round.sh COMMIT_OR_REF TAG [--config PATH] [--dry-run] [--skip-tier] [--tier-only]
#   round.sh --rollback TAG [--config PATH] [--dry-run]
set -euo pipefail

SCRIPT_DIR="$(dirname "$(readlink -f "$0")")"
. "$SCRIPT_DIR/remote.sh"
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
export VENDETTA_DEPLOY_ROUND=1
# Detached steps alert the agent that runs the round (if any) when they fail.
export DEPLOY_AGENT="${DEPLOY_AGENT:-$(vendetta agent key 2>/dev/null || true)}"
export WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-wayland-1}"
if [ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}" ] && [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -d "$XDG_RUNTIME_DIR/hypr" ]; then
    HYPRLAND_INSTANCE_SIGNATURE=$(ls -t "$XDG_RUNTIME_DIR/hypr" 2>/dev/null | head -1 || true)
    export HYPRLAND_INSTANCE_SIGNATURE
fi

commit_ref=""
tag=""
config_path="${VENDETTA_DEPLOY_CONFIG:-}"
dry_run="${DRY_RUN:-0}"
skip_tier="${SKIP_TIER:-0}"
tier_only="${TIER_ONLY:-0}"
rollback_tag=""
orig_args=("$@")

while [ $# -gt 0 ]; do
    case "$1" in
        --config) config_path="$2"; shift 2 ;;
        --dry-run) dry_run=1; shift ;;
        --skip-tier) skip_tier=1; shift ;;
        --tier-only) tier_only=1; shift ;;
        --rollback) rollback_tag="$2"; shift 2 ;;
        -h|--help)
            sed -n '2,6p' "$0"
            exit 0
            ;;
        -*)
            echo "FAIL [args]: unknown flag $1" >&2
            exit 2
            ;;
        *)
            if [ -z "$commit_ref" ]; then
                commit_ref="$1"
            elif [ -z "$tag" ]; then
                tag="$1"
            else
                echo "FAIL [args]: unexpected argument $1" >&2
                exit 2
            fi
            shift
            ;;
    esac
done

# Run from a copy of scripts/deploy taken at the start: detached steps re-run these scripts
# minutes later, and a checkout that moves meanwhile must not change them.
if [ -z "${VENDETTA_DEPLOY_SNAPSHOT:-}" ]; then
    snap_tag="${tag:-rollback-$rollback_tag}"
    snap="${XDG_STATE_HOME:-$HOME/.local/state}/vendetta/deploy/scripts-$snap_tag"
    rm -rf "$snap" && mkdir -p "$snap" && cp -p "$SCRIPT_DIR"/*.sh "$SCRIPT_DIR"/*.py "$snap"/
    VENDETTA_DEPLOY_REPO="${VENDETTA_DEPLOY_REPO:-$(python3 "$SCRIPT_DIR/config.py" repo 2>/dev/null || true)}" \
        VENDETTA_DEPLOY_SNAPSHOT=1 exec bash "$snap/round.sh" "${orig_args[@]}"
fi

cfg_args=()
[ -n "$config_path" ] && cfg_args=(--config "$config_path")
cfg_json=$(python3 "$SCRIPT_DIR/config.py" "${cfg_args[@]}" dump-json)

vars=$(fields "$cfg_json" REPO:repo WORKTREE:worktree BIN_DIR:bin_dir STATE_DIR:state_dir COMMIT_FILE:commit_file \
    WORKER_UNIT:worker_unit WEB_URL:web_url REMOTE_BRANCH:remote_branch SLICE:slice LOAD_JOBS:load_jobs \
    QUIET_WAIT:quiet_wait_secs BUSY_MAX:busy_max_active BUSY_WAIT:busy_wait_secs)
eval "$vars"
[ -n "$REPO" ] || REPO=$(git -C "$SCRIPT_DIR" rev-parse --show-toplevel)
[ -n "$WORKTREE" ] || WORKTREE="$REPO"

LOG_DIR="$STATE_DIR/logs"
mkdir -p "$LOG_DIR"

# A round is gentle: one cargo build at a time (the tier's, then each host's), CARGO_BUILD_JOBS at
# half the cores, every heavy step at nice 19 and idle IO in the tests slice.
export CARGO_BUILD_JOBS="$LOAD_JOBS"
# The scope already puts the step in the slice, so tests/slot inside it must not open its own:
# exec'd from the same PID, its scope name would collide with this one.
gentle() {
    if command -v systemd-run >/dev/null 2>&1; then
        VENDETTA_IN_SLICE=1 systemd-run --user --scope --quiet --collect --slice="$SLICE" nice -n 19 ionice -c3 "$@"
    else
        nice -n 19 ionice -c3 "$@"
    fi
}

run_cmd() {
    if [ "$dry_run" = 1 ]; then
        echo "[dry-run] $*"
    else
        "$@"
    fi
}

ssh_hosts_json() {
    python3 -c '
import json, sys
hosts = json.loads(sys.argv[1])["hosts"]
for name, h in hosts.items():
    if h.get("role") == "ssh":
        print(json.dumps({"name": name, **h}))
' "$cfg_json"
}

local_host_json() {
    python3 -c '
import json, sys
hosts = json.loads(sys.argv[1])["hosts"]
for name, h in hosts.items():
    if h.get("role") == "local":
        print(json.dumps({"name": name, **h}))
        break
' "$cfg_json"
}

agent_hosts_json() {
    python3 -c '
import json, sys
hosts = json.loads(sys.argv[1])["hosts"]
for name, h in hosts.items():
    if h.get("role") == "agent":
        print(json.dumps({"name": name, **h}))
' "$cfg_json"
}

# Loops over these go through an array, never `while read`: what a loop runs (ssh) can swallow its stdin.
# One line per SSH host: "DEST BIN_DIR STAGE_DIR UNIT BIN1,BIN2,...".
ssh_hosts_lines() {
    python3 -c '
import json, sys
for h in json.loads(sys.argv[1])["hosts"].values():
    if h.get("role") == "ssh":
        bins = ",".join(p.removesuffix("-plugin") for p in h.get("packages", ["vendetta"]))
        print(h["ssh"], h.get("bin_dir", "~/.local/bin"), h.get("remote_stage_dir", "~/src/vendetta-remote"),
              h.get("unit", "vendetta-coordinator.service"), bins)
' "$cfg_json"
}

binary_names() {
    (grep -E '^bin ' "$WORKTREE/integrations/binaries.txt" | awk '{print $2}'; echo vendetta-hud; echo vendetta-dictation-hyprland) | awk '!s[$0]++'
}

combined_active_check() {
    python3 -c '
import json, shlex, sys
hosts = json.loads(sys.argv[1])["hosts"]
script, ssh_options = sys.argv[2:]
checks = []
for h in hosts.values():
    if h.get("role") == "ssh":
        checks.append("ssh " + ssh_options + " " + shlex.quote(h["ssh"]) + " bash -s < " + shlex.quote(script))
# Each host prints "ACTIVE OPEN"; quiet ("0 ...") only when every host is quiet.
if checks:
    print("{ " + " && ".join(checks) + "; } | awk '\''{a += $1; o += $2} END {if (NR == 0) exit 1; print a, o}'\''")
' "$cfg_json" "$SCRIPT_DIR/remote_active.sh" "${ssh_options[*]}"
}

# Runs CMD in the window gate_then.sh finds by CHECK: gated CHECK -- CMD...
gated() {
    bash "$SCRIPT_DIR/gate_then.sh" "$QUIET_WAIT" "$BUSY_MAX" "$BUSY_WAIT" "$@"
}

step_rollback() {
    local rtag="$1"
    local rdir="$STATE_DIR/rollback-$rtag"
    if [ ! -d "$rdir/bin" ]; then
        echo "FAIL [rollback]: no staged rollback at $rdir" >&2
        exit 1
    fi
    echo "step_rollback: restoring binaries from $rdir"
    local chk
    chk=$(combined_active_check)
    run_cmd gated "$chk" -- true \
        || { echo "FAIL [rollback]: nothing restored" >&2; exit 1; }
    if [ "$dry_run" != 1 ]; then
        # Each SSH host's binaries and unit file staged by that round go back too, in the same window.
        local pids=() dests=() failed="" i log="$LOG_DIR/rollback-$rtag"
        mapfile -t hosts < <(ssh_hosts_lines)
        for host in "${hosts[@]}"; do
            read -r dest rbin rstage unit bins <<<"$host"
            ssh "${ssh_options[@]}" "$dest" bash -s -- "$rtag" "$rbin" "$unit" \
                < "$SCRIPT_DIR/remote_restore.sh" > "$log-${#pids[@]}.log" 2>&1 &
            pids+=($!) dests+=("$dest")
        done
        if ! cp -f "$rdir/bin/"* "$BIN_DIR/"; then
            failed+="; this host: copying its binaries"
        elif [ -f "$rdir/commit" ] && ! cp -f "$rdir/commit" "$COMMIT_FILE"; then
            failed+="; this host: writing $COMMIT_FILE"
        elif ! systemctl --user restart "$WORKER_UNIT"; then
            failed+="; this host: restarting $WORKER_UNIT"
        elif ! python3 "$SCRIPT_DIR/exe_check.py" --bin-dir "$BIN_DIR" --unit "$WORKER_UNIT"; then
            failed+="; this host: the worker runs a replaced binary"
        fi
        for i in "${!pids[@]}"; do
            if wait "${pids[i]}"; then
                echo "${dests[i]}: $(tail -1 "$log-$i.log")"
            else
                failed+="; ${dests[i]}: $(tail -1 "$log-$i.log")"
            fi
        done
        [ -z "$failed" ] || { echo "FAIL [rollback]: ${failed#; }" >&2; exit 1; }
    fi
    echo "rollback-done $rtag"
}

if [ -n "$rollback_tag" ]; then
    step_rollback "$rollback_tag"
    exit 0
fi

if [ -z "$commit_ref" ] || [ -z "$tag" ]; then
    echo "usage: round.sh COMMIT_OR_REF TAG [--config PATH] [--dry-run] [--skip-tier] [--tier-only]" >&2
    exit 2
fi

ROLLBACK_DIR="$STATE_DIR/rollback-$tag"
COMMIT=$(git -C "$REPO" rev-parse "$commit_ref") || {
    echo "FAIL [checkout]: cannot resolve $commit_ref in $REPO" >&2
    exit 1
}

step_checkout() {
    local head status
    head=$(git -C "$WORKTREE" rev-parse HEAD) || { echo "FAIL [checkout]: invalid worktree $WORKTREE" >&2; exit 1; }
    if [ "$head" != "$COMMIT" ]; then
        echo "FAIL [checkout]: $WORKTREE is at $head, expected $COMMIT" >&2
        exit 1
    fi
    status=$(git -C "$WORKTREE" status --porcelain)
    if [ -n "$status" ]; then
        echo "FAIL [checkout]: $WORKTREE is dirty" >&2
        printf '%s\n' "$status" >&2
        exit 1
    fi
    LAST=$(cat "$COMMIT_FILE" 2>/dev/null || true)
    if ! git -C "$WORKTREE" cat-file -e "${LAST:-none}^{commit}" 2>/dev/null; then
        LAST="origin/main"
    fi
    echo "checkout ok: $COMMIT (diff base $LAST)"
}

step_builds() {
    local lhost
    lhost=$(local_host_json)
    if [ -n "$lhost" ] && python3 -c 'import json,sys; sys.exit(0 if json.loads(sys.argv[1]).get("build", True) else 1)' "$lhost"; then
        if [ "$dry_run" = 1 ]; then
            echo "[dry-run] build_local.sh $WORKTREE"
        else
            echo "build local: start $(date +%T)"
            gentle bash "$SCRIPT_DIR/build_local.sh" "$WORKTREE" > "$LOG_DIR/build-$tag.log" 2>&1 \
                || { tail -5 "$LOG_DIR/build-$tag.log" >&2; echo "FAIL [build]: local (see $LOG_DIR/build-$tag.log)" >&2; exit 1; }
            echo "build local: done $(date +%T)"
        fi
    fi
    mapfile -t hosts < <(ssh_hosts_json)
    for hjson in "${hosts[@]}"; do
        local hname ssh_dest target glibc rstage rbin pkgs
        hname=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["name"])' "$hjson")
        ssh_dest=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["ssh"])' "$hjson")
        target=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("target",""))' "$hjson")
        glibc=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("glibc",""))' "$hjson")
        rstage=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("remote_stage_dir","~/src/vendetta-remote"))' "$hjson")
        rbin=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("bin_dir","~/.local/bin"))' "$hjson")
        pkgs=$(python3 -c 'import json,sys; print(",".join(json.loads(sys.argv[1]).get("packages",["vendetta"])))' "$hjson")
        if [ "$dry_run" = 1 ]; then
            echo "[dry-run] build_ssh.sh $WORKTREE $ssh_dest $target $glibc $rstage $rbin $pkgs"
        else
            echo "build $hname: start $(date +%T)"
            gentle bash "$SCRIPT_DIR/build_ssh.sh" "$WORKTREE" "$ssh_dest" "$target" "$glibc" "$rstage" "$rbin" "$pkgs" \
                > "$LOG_DIR/sshbuild-$hname-$tag.log" 2>&1 \
                || { tail -5 "$LOG_DIR/sshbuild-$hname-$tag.log" >&2; echo "FAIL [build]: $hname (see $LOG_DIR)" >&2; exit 1; }
            echo "build $hname: done $(date +%T)"
        fi
    done
}

step_tier() {
    [ "$skip_tier" = 1 ] && { echo "tier skipped (--skip-tier)"; return 0; }
    local round_flag=""
    [ -f "$WORKTREE/tests/run.py" ] && grep -q "'--round'" "$WORKTREE/tests/run.py" && round_flag="--round"
    if [ "$dry_run" = 1 ]; then
        echo "[dry-run] tests/run.py --tier deploy --changed $LAST $round_flag --run"
        return 0
    fi
    cd "$WORKTREE"
    local cmd=(env "VENDETTA_TEST_CONTAINER_CPUS=$LOAD_JOBS" E2E_SHARDS=4 "CARGO_BUILD_JOBS=$LOAD_JOBS"
        python3 tests/run.py --tier deploy --changed "$LAST" $round_flag --run)
    if command -v systemd-run >/dev/null 2>&1; then
        gentle "${cmd[@]}" > "$LOG_DIR/tier-$tag.log" 2>&1 || {
            grep -E 'of [0-9]+ passed|^flaky|^failed|^slower:|^trend:' "$LOG_DIR/tier-$tag.log" | cut -c1-200 || true
            echo "FAIL [tier]: deploy tier failed (see $LOG_DIR/tier-$tag.log); triage then --skip-tier" >&2
            exit 1
        }
    else
        "${cmd[@]}" > "$LOG_DIR/tier-$tag.log" 2>&1 || {
            echo "FAIL [tier]: deploy tier failed (see $LOG_DIR/tier-$tag.log)" >&2
            exit 1
        }
    fi
    grep -E 'of [0-9]+ passed|^flaky|^failed|^slower:|^trend:' "$LOG_DIR/tier-$tag.log" | cut -c1-200 || true
}

step_stage_rollback() {
    mkdir -p "$ROLLBACK_DIR/bin"
    if [ -f "$COMMIT_FILE" ]; then
        cp -f "$COMMIT_FILE" "$ROLLBACK_DIR/commit"
    fi
    if [ "$dry_run" = 1 ]; then
        echo "[dry-run] staged rollback dir $ROLLBACK_DIR"
        return 0
    fi
    local rel="$WORKTREE/target/release"
    local b
    # The ones this commit's install removes too: the version before it runs them.
    mapfile -t names < <(binary_names; awk '$1 == "gone" {print $2}' "$WORKTREE/integrations/binaries.txt")
    for b in "${names[@]}"; do
        [ -f "$BIN_DIR/$b" ] && cp -f "$BIN_DIR/$b" "$ROLLBACK_DIR/bin/$b"
    done
    echo "rollback staged at $ROLLBACK_DIR"
    mapfile -t hosts < <(ssh_hosts_lines)
    for host in "${hosts[@]}"; do
        read -r dest rbin rstage unit bins <<<"$host"
        ssh "${ssh_options[@]}" "$dest" "r=~/.cache/vendetta-deploy/rollback-$tag; rm -rf \$r && mkdir -p \$r && for b in ${bins//,/ }; do [ ! -f $rbin/\$b ] || cp -p $rbin/\$b \$r/ || exit 1; done; [ ! -f ~/.config/systemd/user/$unit ] || cp -p ~/.config/systemd/user/$unit \$r/ || exit 1; ls \$r | wc -l" \
            | sed "s|^|rollback staged on $dest: |" || { echo "FAIL [rollback]: cannot stage on $dest" >&2; exit 1; }
    done
}

step_stage() {
    if [ "$dry_run" = 1 ]; then
        echo "[dry-run] wait builds and stage changed binaries into $BIN_DIR/.rename-stage"
        return 0
    fi
    # The builds ran to completion in step_builds, one at a time.
    local rel="$WORKTREE/target/release"
    local stage="$BIN_DIR/.rename-stage"
    mkdir -p "$stage"
    rm -f "$stage"/*
    mapfile -t names < <(binary_names)
    for b in "${names[@]}"; do
        [ -f "$rel/$b" ] || continue
        cmp -s "$rel/$b" "$BIN_DIR/$b" || { cp -f "$rel/$b" "$stage/$b"; echo "staged $b"; }
    done

    mapfile -t hosts < <(ssh_hosts_json)
    for hjson in "${hosts[@]}"; do
        local ssh_dest unit unit_file
        ssh_dest=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["ssh"])' "$hjson")
        unit=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("unit",""))' "$hjson")
        unit_file=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("unit_file",""))' "$hjson")
        if [ -n "$unit" ] && [ -n "$unit_file" ] && [ -f "$WORKTREE/$unit_file" ]; then
            if ! ssh "${ssh_options[@]}" "$ssh_dest" "cat .config/systemd/user/$unit" 2>/dev/null | cmp -s - "$WORKTREE/$unit_file"; then
                scp -q "${ssh_options[@]}" "$WORKTREE/$unit_file" "$ssh_dest:.config/systemd/user/$unit"
                ssh "${ssh_options[@]}" "$ssh_dest" 'XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user daemon-reload'
                echo "updated remote unit $unit on $ssh_dest"
            fi
        fi
    done
}

step_switch() {
    local chk
    chk=$(combined_active_check)
    if [ "$dry_run" = 1 ]; then
        echo "[dry-run] gate_then.sh $QUIET_WAIT $BUSY_MAX $BUSY_WAIT '$chk' -- swap ssh hosts, move staged binaries, restart $WORKER_UNIT"
        return 0
    fi
    rm -f "$LOG_DIR/watch-$tag.stop"
    # It and the request probes below end with the round, however that ends.
    python3 "$SCRIPT_DIR/watch_claude.py" "$LOG_DIR/watch-$tag.stop" $$ > "$LOG_DIR/watch-$tag.log" 2>&1 &
    WATCH_PID=$!

    local swap_cmds=()
    mapfile -t hosts < <(ssh_hosts_json)
    for hjson in "${hosts[@]}"; do
        local ssh_dest rbin unit
        ssh_dest=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["ssh"])' "$hjson")
        rbin=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("bin_dir","~/.local/bin"))' "$hjson")
        unit=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("unit","vendetta-coordinator.service"))' "$hjson")
        swap_cmds+=("ssh ${ssh_options[*]} $(printf '%q' "$ssh_dest") bash -s -- $(printf '%q' "$unit") $(printf '%q' "$rbin") < $(printf '%q' "$SCRIPT_DIR/remote_swap.sh")")
    done

    # Claude requests through [deploy.probes] sockets, from the gate's window until after the
    # post-install restart: their failures are the requests a restart cut.
    local req_cmd=""
    REQ_SOCKETS=$(python3 -c 'import json,os,sys; print(" ".join(os.path.expanduser(x) for x in json.loads(sys.argv[1]).get("probes",{}).get("sockets",[])))' "$cfg_json")
    if [ -n "$REQ_SOCKETS" ]; then
        local model
        model=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("probes",{}).get("request_model","claude-haiku-4-5"))' "$cfg_json")
        rm -f "$LOG_DIR/requests-$tag.stop" "$LOG_DIR/requests-$tag.stop.pause" "$LOG_DIR/requests-$tag.log"
        req_cmd="bash '$SCRIPT_DIR/request_probe.sh' '$LOG_DIR/requests-$tag.stop' $$ '$model' $REQ_SOCKETS > '$LOG_DIR/requests-$tag.log' 2>&1 &"
    fi

    # In the gate's window: each remote host's swap, and this host's (the worker restarts only
    # when one of its binaries is staged), at once; the stop observer starts just before.
    gated "$chk" -- bash -c "
        set -uo pipefail
        $req_cmd
        e=0
        pids=()
        for cmd in ${swap_cmds[*]@Q}; do eval \"\$cmd\" & pids+=(\$!); done
        if [ -d '$BIN_DIR/.rename-stage' ] && [ -n \"\$(ls -A '$BIN_DIR/.rename-stage')\" ]; then
            for f in '$BIN_DIR/.rename-stage'/*; do mv -f \"\$f\" '$BIN_DIR/'\"\$(basename \"\$f\")\"; done
            main=\$(systemctl --user show '$WORKER_UNIT' -p MainPID --value 2>/dev/null || echo 0)
            [ \"\$main\" -gt 0 ] 2>/dev/null && python3 '$SCRIPT_DIR/stop_observer.py' \"\$main\" '$LOG_DIR/stop-$tag' &
            systemctl --user restart '$WORKER_UNIT'; e=\$?
            echo \"\$(date -u +%T) worker restart exit \$e\"
        else
            echo 'nothing staged here: worker not restarted'
        fi
        for p in \"\${pids[@]}\"; do wait \"\$p\" || e=1; done
        exit \$e
    " > "$LOG_DIR/switch-$tag.log" 2>&1 || {
        cat "$LOG_DIR/switch-$tag.log" >&2
        echo "FAIL [switch]: switch failed" >&2
        exit 1
    }

    grep -E '(quiet|busy) window|remote-swap|worker restart|nothing staged' "$LOG_DIR/switch-$tag.log" | cut -c1-160 || true
    local s=""
    for _ in $(seq 1 60); do
        s=$(vendetta coordinator status 2>&1 | head -1 || true)
        case "$s" in linked*|standalone*) break ;; esac
        sleep 1
    done
    echo "coordinator: ${s:-no answer}"
}

step_install() {
    if [ "$dry_run" = 1 ]; then
        echo "[dry-run] tests/slot ./install.sh"
        return 0
    fi
    cd "$WORKTREE"
    gentle tests/slot ./install.sh > "$LOG_DIR/install-$tag.log" 2>&1 || {
        tail -20 "$LOG_DIR/install-$tag.log" >&2
        echo "FAIL [install]: install.sh failed" >&2
        exit 1
    }
    if grep -q "web client was not built" "$LOG_DIR/install-$tag.log"; then
        echo "FAIL [install]: install.sh skipped web client" >&2
        exit 1
    fi
}

step_web() {
    local remotes=()
    mapfile -t hosts < <(ssh_hosts_json)
    for hjson in "${hosts[@]}"; do
        if python3 -c 'import json,sys; sys.exit(0 if json.loads(sys.argv[1]).get("web") else 1)' "$hjson"; then
            remotes+=(--remote "$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["ssh"])' "$hjson")")
        fi
    done
    local url_args=()
    [ -n "$WEB_URL" ] && url_args=(--url "$WEB_URL")
    if [ "$dry_run" = 1 ]; then
        echo "[dry-run] tests/slot scripts/deploy-web.sh ${url_args[*]} ${remotes[*]}"
        return 0
    fi
    cd "$WORKTREE"
    gentle tests/slot scripts/deploy-web.sh "${url_args[@]}" "${remotes[@]}" > "$LOG_DIR/web-$tag.log" 2>&1 || {
        tail -10 "$LOG_DIR/web-$tag.log" >&2
        echo "FAIL [web]: deploy-web.sh failed" >&2
        exit 1
    }
    tail -1 "$LOG_DIR/web-$tag.log"
}

step_after_install() {
    if [ "$dry_run" = 1 ]; then
        echo "[dry-run] exe_check.py; gated restart of $WORKER_UNIT if stale"
        return 0
    fi
    local out main chk
    out=$(python3 "$SCRIPT_DIR/exe_check.py" --bin-dir "$BIN_DIR" || true)
    grep -q ' current$' <<<"$out" || { echo "FAIL [after_install]: exe_check.py could not run: $out" >&2; exit 1; }
    main=$(systemctl --user show "$WORKER_UNIT" -p MainPID --value 2>/dev/null || echo 0)
    if grep -qE "^STALE [0-9]+ vendetta $WORKER_UNIT " <<<"$out" || grep -qE "^STALE $main " <<<"$out"; then
        echo "worker runs a replaced binary: restarting once the gate opens"
        chk=$(combined_active_check)
        touch "$LOG_DIR/requests-$tag.stop.pause"
        gated "$chk" -- bash -c "rm -f '$LOG_DIR/requests-$tag.stop.pause'; exec systemctl --user restart '$WORKER_UNIT'"
        python3 "$SCRIPT_DIR/exe_check.py" --bin-dir "$BIN_DIR" --unit "$WORKER_UNIT" | tail -3 || {
            echo "FAIL [after_install]: the worker still runs a replaced binary" >&2
            exit 1
        }
    fi
    # Other stale processes (person workers, detached jobs) restart on their own: listed only.
    grep '^STALE' <<<"$out" | grep -v " $WORKER_UNIT " | cut -c1-120 || true
    sleep 5
    out=$(vendetta notify status 2>&1) || { echo "FAIL [after_install]: cannot read the worker's status: $out" >&2; exit 1; }
    if grep -i "replaced" <<<"$out" | grep -vi "attach pane"; then
        echo "FAIL [after_install]: the worker reports a replaced binary" >&2
        exit 1
    fi
}

# Stops the request probes 20 s after the last restart and reports what they saw.
step_requests() {
    [ -n "${REQ_SOCKETS:-}" ] && [ "$dry_run" != 1 ] || return 0
    sleep 20
    touch "$LOG_DIR/requests-$tag.stop"
    for _ in $(seq 1 90); do grep -q '^requests ok=' "$LOG_DIR/requests-$tag.log" 2>/dev/null && break; sleep 1; done
    grep -v '^requests ok=' "$LOG_DIR/requests-$tag.log" | head -20 | cut -c1-200 || true
    grep '^requests ok=' "$LOG_DIR/requests-$tag.log" || echo "requests: no summary (see $LOG_DIR/requests-$tag.log)"
}

step_verify() {
    if [ "$dry_run" = 1 ]; then
        echo "[dry-run] verify binaries on local and ssh hosts, write $COMMIT_FILE"
        return 0
    fi
    local rel="$WORKTREE/target/release"
    local ok=0 bad=""
    mapfile -t names < <(binary_names)
    for b in "${names[@]}"; do
        [ -f "$rel/$b" ] || continue
        if cmp -s "$rel/$b" "$BIN_DIR/$b"; then ok=$((ok + 1)); else bad="$bad $b"; fi
    done
    [ -z "$bad" ] || { echo "FAIL [verify]: local binaries differ:$bad" >&2; exit 1; }
    echo "verify local: $ok binaries match"
    echo "$COMMIT" > "$COMMIT_FILE"

    mapfile -t hosts < <(ssh_hosts_json)
    for hjson in "${hosts[@]}"; do
        local vars ssh_dest rstage rbin target packages out
        vars=$(fields "$hjson" ssh_dest:ssh "rstage:remote_stage_dir=~/src/vendetta-remote" \
            "rbin:bin_dir=~/.local/bin" target packages=vendetta)
        eval "$vars"
        [ -n "$target" ] || rstage+="/target/release"
        packages="${packages//-plugin,/,}"
        packages="${packages%-plugin}"
        echo "verify $ssh_dest: comparing binaries; a Claude proxy still ending gets up to 11 min"
        # shellcheck disable=SC2086 # one word per binary
        out=$(ssh "${ssh_options[@]}" "$ssh_dest" bash -s -- "$rstage" "$rbin" "$COMMIT" ${packages//,/ } \
            < "$SCRIPT_DIR/remote_verify.sh" 2>&1) || true
        [ "$(tail -1 <<<"$out")" = verified ] || { echo "FAIL [verify]: $ssh_dest: ${out:-no answer}" >&2; exit 1; }
        echo "verify $ssh_dest: binaries match, none stale"
    done
}

step_probes() {
    if [ "$dry_run" = 1 ]; then
        echo "[dry-run] stop watch_claude.py (0 bad samples), run ephemeral Claude probes"
        return 0
    fi
    touch "$LOG_DIR/watch-$tag.stop"
    if [ -n "${WATCH_PID:-}" ]; then
        wait "$WATCH_PID" || { echo "FAIL [watch_claude]: bad status samples detected (see $LOG_DIR/watch-$tag.log)" >&2; exit 1; }
    fi
    local targets_json
    targets_json=$(python3 -c 'import json,sys; print(json.dumps(json.loads(sys.argv[1]).get("probes",{}).get("targets",[])))' "$cfg_json")
    local count
    count=$(python3 -c 'import json,sys; print(len(json.loads(sys.argv[1])))' "$targets_json")
    [ "$count" = 0 ] && { echo "probes: none configured"; return 0; }

    local provider timeout_secs
    provider=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("probes",{}).get("provider","claude"))' "$cfg_json")
    timeout_secs=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("probes",{}).get("timeout_secs",120))' "$cfg_json")

    mapfile -t targets < <(python3 -c '
import json, os, sys
for t in json.loads(sys.argv[1]):
    print(t.get("name","probe"), t.get("project",""), os.path.expanduser(t["cwd"]), sep="\x1f")
' "$targets_json")
    for target in "${targets[@]}"; do
        IFS=$'\x1f' read -r pname pproj pcwd <<<"$target"
        local args=(--provider "$provider" --ephemeral --cwd "$pcwd" --name "deploy probe $pname" --prompt "Reply with exactly: probe-ok")
        [ -n "$pproj" ] && args+=(--project "$pproj")
        vendetta agent create "${args[@]}" > "$LOG_DIR/probe-create-$pname-$tag.log" 2>&1 \
            || echo "warning: probe $pname not created (see $LOG_DIR/probe-create-$pname-$tag.log)" >&2
    done

    # Every configured target must reply: an agent another place starts can list a few seconds late.
    local probes=() expected=$count ok=0 deadline=$(( $(date +%s) + timeout_secs ))
    : > "$LOG_DIR/probes-$tag.txt"
    while [ "$(date +%s)" -lt "$deadline" ]; do
        vendetta agent list 2>/dev/null | python3 -c '
import json, sys
d = json.load(sys.stdin)
a = d if isinstance(d, list) else d.get("agents", [])
for x in a:
    if (x.get("title") or "").startswith("deploy probe"):
        print(x.get("conversation_key"))
' > "$LOG_DIR/probes-$tag.list"
        # Keep every key seen: a probe that replied stays counted.
        sort -u "$LOG_DIR/probes-$tag.list" "$LOG_DIR/probes-$tag.txt" 2>/dev/null > "$LOG_DIR/probes-$tag.new"
        mv -f "$LOG_DIR/probes-$tag.new" "$LOG_DIR/probes-$tag.txt"
        mapfile -t probes < "$LOG_DIR/probes-$tag.txt"
        ok=$(for k in "${probes[@]}"; do
            vendetta agent transcript "$k" --limit 2 2>&1 | grep -o "probe-ok" | head -1 || true
        done | grep -c "probe-ok" || true)
        [ "$ok" -ge "$expected" ] && break
        sleep 2
    done
    rm -f "$LOG_DIR/probes-$tag.list"
    for k in "${probes[@]}"; do
        for _ in 1 2 3; do
            vendetta agent delete "$k" >/dev/null 2>&1 && break || sleep 5
        done
    done
    local left=0
    for _ in $(seq 1 20); do
        left=$(vendetta agent list 2>/dev/null | grep -c '"deploy probe ' || true)
        [ "$left" = 0 ] && break
        sleep 1
    done
    [ "$left" = 0 ] || echo "warning: $left probe agents left (ephemeral: removed when idle)"
    [ "$ok" -ge "$expected" ] || { echo "FAIL [probes]: $ok of $expected probes replied" >&2; exit 1; }
    echo "probes ok: $ok of $expected"
}

step_push() {
    if [ "$dry_run" = 1 ]; then
        echo "[dry-run] git -C $WORKTREE push origin ${COMMIT}:${REMOTE_BRANCH}"
        return 0
    fi
    if git -C "$WORKTREE" push origin "${COMMIT}:${REMOTE_BRANCH}" > "$LOG_DIR/push-$tag.log" 2>&1; then
        echo "pushed $COMMIT to $REMOTE_BRANCH"
    # Refused because the branch moved on: with the round's commit in it, there is nothing to push.
    elif git -C "$WORKTREE" fetch -q origin "$REMOTE_BRANCH" >> "$LOG_DIR/push-$tag.log" 2>&1 \
        && git -C "$WORKTREE" merge-base --is-ancestor "$COMMIT" FETCH_HEAD; then
        echo "$REMOTE_BRANCH already has $COMMIT: nothing to push"
    else
        cat "$LOG_DIR/push-$tag.log" >&2
        echo "FAIL [push]: origin rejected push" >&2
        exit 1
    fi
}

# Starts a step that goes on after the round. The round's own work is done, so a failed start does not
# fail it: the step says why, here too.
start_after() {
    local what="$1"
    shift
    run_cmd "$@" </dev/null || echo "warning: not started: $what" >&2
}

step_optional_after() {
    local people_enabled ci_url ci_wait people_jobs
    people_enabled=$(python3 -c 'import json,sys; print(1 if json.loads(sys.argv[1]).get("people",{}).get("enabled") else 0)' "$cfg_json")
    if [ "$people_enabled" = 1 ]; then
        ci_url=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("people",{}).get("ci_workflow_url",""))' "$cfg_json")
        ci_wait=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("people",{}).get("ci_wait_secs",1800))' "$cfg_json")
        people_jobs=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("people",{}).get("build_jobs",4))' "$cfg_json")
        start_after "the people update" detach "deploy-people-$tag" --slice="$SLICE" -p Nice=19 -- \
            bash "$SCRIPT_DIR/people_after.sh" "$COMMIT" "$tag" "$STATE_DIR" "$BIN_DIR" "$people_jobs" "$ci_url" "$ci_wait"
    fi

    local tf_json ios_after ios_wt tf_enabled checks
    tf_json=$(python3 -c 'import json,sys; print(json.dumps(json.loads(sys.argv[1]).get("testflight",{})))' "$cfg_json")
    ios_after=$(python3 -c 'import json,sys; print(1 if json.loads(sys.argv[1]).get("ios_after_checks") else 0)' "$tf_json")
    ios_wt="${VENDETTA_WORKTREES:-$(dirname "$REPO")/$(basename "$REPO")-wt}/deploy-ios"
    if [ "$ios_after" = 1 ]; then
        if [ "$dry_run" = 1 ]; then
            echo "[dry-run] ios_after.sh $REPO $ios_wt $COMMIT $LAST $tag $STATE_DIR"
        elif ! checks=$(python3 "$WORKTREE/tests/run.py" --tier deploy --changed "$LAST" --after 2>&1); then
            echo "warning: the iOS checks were not started: $(tail -1 <<<"$checks")" >&2
        elif grep -q '^Checks:' <<<"$checks"; then
            start_after "the iOS checks" detach "deploy-ios-$tag" --slice="$SLICE" -p Nice=19 -- \
                bash "$SCRIPT_DIR/ios_after.sh" "$REPO" "$ios_wt" "$COMMIT" "$LAST" "$tag" "$STATE_DIR"
        fi
    fi

    mapfile -t hosts < <(agent_hosts_json)
    for hjson in "${hosts[@]}"; do
        start_after "a host update" \
            bash "$SCRIPT_DIR/agent_after.sh" "$COMMIT" "$tag" "$STATE_DIR" "$hjson" start
    done

    tf_enabled=$(python3 -c 'import json,sys; print(1 if json.loads(sys.argv[1]).get("enabled") else 0)' "$tf_json")
    if [ "$tf_enabled" = 1 ]; then
        start_after "TestFlight" \
            bash "$SCRIPT_DIR/tf_after.sh" "$REPO" "$COMMIT" "$LAST" "$tag" "$STATE_DIR" "$tf_json" start
    fi
}

step_checkout
step_tier
step_builds
[ "$tier_only" = 1 ] && { echo "tier-only done"; exit 0; }
step_stage_rollback
step_stage
step_switch
step_install
step_web
step_after_install
step_requests
step_verify
step_probes
step_push
step_optional_after

echo "round-done $tag $COMMIT"
