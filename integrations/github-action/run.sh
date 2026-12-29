#!/usr/bin/env bash
# What a run's machine does (docs/plugin-authoring.md, "Runs"), one step of action.yml each:
#   hide      masks what Vendetta sent, before anything can print it
#   install   tmux, Claude Code and Vendetta, and the worker's config
#   agents    joins the coordinator and waits; the first agent's exit code is the step's
#   leave     stops the worker and leaves the coordinator, whatever came before
# Logs may be public: it prints states alone, never what a program it ran said once it knows
# the coordinator.
set -euo pipefail

# Seconds: between two looks at the agents, with none left, and until the first one.
EVERY="${VENDETTA_TEST_RUN_EVERY_S:-2}"
IDLE="${VENDETTA_TEST_RUN_IDLE_S:-10}"
FIRST="${VENDETTA_TEST_RUN_FIRST_S:-300}"
# And how long a worker that joined has to link.
LINK="${VENDETTA_TEST_RUN_LINK_S:-90}"

fail() {
    printf '::error::%s\n' "$1"
    exit 1
}

# FILTER of the spec: the workflow's input `run`, read from the event's file alone. jq repeats
# what it cannot read, so it says nothing.
spec() {
    jq -er ".inputs.run | fromjson | $1" "$GITHUB_EVENT_PATH" 2>/dev/null
}

mask() {
    local text="$1"
    [[ -n "$text" ]] || return 0
    text="${text//'%'/%25}"
    text="${text//$'\r'/%0D}"
    printf '::add-mask::%s\n' "${text//$'\n'/%0A}"
}

hide() {
    local run url address
    command -v jq >/dev/null || fail 'This runner has no jq'
    run="$(jq -er '.inputs.run | select(. != "")' "$GITHUB_EVENT_PATH" 2>/dev/null)" \
        || fail 'Vendetta starts this workflow: start an agent on a GitHub run instead'
    mask "$run"
    mask "$(spec .enroll.code)"
    url="$(spec .enroll.url)"
    mask "$url"
    # An error may name the host alone.
    address="${url#*://}"
    address="${address%%/*}"
    mask "$address"
    mask "${address%:*}"
}

# Merges FILTER into the JSON file FILE.
merge() {
    local file="$1" now='{}'
    mkdir -p "$(dirname "$file")"
    [[ ! -s "$file" ]] || now="$(cat "$file")"
    jq "$2" <<<"$now" >"$file.new"
    mv -f "$file.new" "$file"
}

# Runs the rest as WHAT, its words shown only when it fails.
quietly() {
    local what="$1" said
    shift
    said="$("$@" 2>&1 </dev/null)" || {
        tail -n 20 <<<"$said"
        fail "$what could not be installed"
    }
}

install_tmux() {
    command -v tmux || sudo apt-get install -y -qq tmux \
        || { sudo apt-get update -qq && sudo apt-get install -y -qq tmux; }
}

install_claude() {
    command -v claude || curl -fsSL --retry 3 https://claude.ai/install.sh | bash
}

# The folder of GitHub's build of COMMIT, or of its newest one of main from build.yml, found, downloaded and
# checked as a deploy does; else why not.
build_of() {
    local said
    said="$(GH_REPO=vendetta-corp/vendetta python3 "$(dirname "$0")/../../scripts/deploy/deploy.py" "$@" --download --any-build 2>&1)" && {
        printf '%s' "${said##*$'\n'}"
        return
    }
    said="${said##*$'\n'}"
    said="${said#deploy: }"
    said="${said##*gh: }"      # GitHub's own words, not what was asked,
    printf '%s' "${said##*'": '}"  # nor the address a request that got no answer names first
    return 1
}

install_all() {
    local version commit build="" why todo claude
    version="$(spec '.version // ""')" || true
    if [[ ! "$version" =~ ^v[0-9]+\.[0-9]+\.[0-9]+ ]]; then
        commit="$(spec '.commit // ""')" || true
        if [[ ! "$commit" =~ ^[0-9a-f]{40}$ ]]; then
            why='the Vendetta that started this run names neither a release nor a commit'
        elif build="$(build_of "$commit")"; then
            why='the Vendetta that started this run runs it'
        else
            why="this run could not get the build of ${commit:0:9}, which the Vendetta that started it runs (${build:0:120})"
            build=""
        fi
        [[ -n "$build" ]] || build="$(build_of)" || {
            todo='install a release of Vendetta on the computer that started it'
            # GitHub is down, limits the rate or cut the download short: another version would not help.
            [[ ! "$build" =~ HTTP\ (429|5[0-9][0-9])|rate\ limit|connect|time(d\ )?out|EOF|SHA256SUMS ]] || todo='start it again in a while'
            fail "This run could not get a build of Vendetta's main from GitHub (${build:0:120}): $todo"
        }
        version="main-$(basename "$build" | cut -c1-9)"
        printf "Taking GitHub's build %s: %s.\n" "$version" "$why"
    fi
    export PATH="$HOME/.local/bin:$PATH"
    printf '%s\n' "$HOME/.local/bin" >>"$GITHUB_PATH"
    quietly 'Claude Code' install_claude &
    claude=$!
    quietly tmux install_tmux
    wait "$claude"
    # After Claude Code, which it finds on PATH and sets up.
    [[ -z "$build" ]] || export VENDETTA_RELEASE_URL="file://$build"
    VENDETTA_VERSION="$version" quietly "Vendetta $version" \
        bash "$(dirname "$0")/../get.sh" --plugins tmux --yes
    # It starts the worker, which may run only once it joined.
    stop_worker
    mkdir -p "$HOME/.config/vendetta"
    spec .config >"$HOME/.config/vendetta/config.toml"
    # The machine is the agents' own: they ask for no permission, as in a sandbox.
    merge "$HOME/.claude/settings.json" \
        '.permissions.defaultMode //= "bypassPermissions" | .skipDangerousModePermissionPrompt //= true'
    merge "$HOME/.claude.json" '.hasSeenAutoDefaultNudge //= true'
    printf 'Vendetta %s is installed.\n' "$version"
}

has_service() {
    systemctl --user cat vendetta-notify.service >/dev/null 2>&1
}

stop_worker() {
    ! has_service || systemctl --user stop vendetta-notify.service || true
    vendetta notify stop >/dev/null 2>&1 || true
}

start_worker() {
    if has_service; then
        systemctl --user start vendetta-notify.service
    else
        vendetta notify start
    fi >/dev/null 2>&1
}

join() {
    local url name said
    url="$(spec .enroll.url)"
    name="$(spec .enroll.worker_name)"
    said="$(spec .enroll.code | vendetta coordinator join "$url" - --name "$name" 2>&1)" && return
    [[ "$said" != *'coordinator refused'* ]] \
        || fail "The coordinator refused this run: its code is over after 10 minutes, or once used"
    fail "This run did not reach the coordinator: does the workflow join its network first, and may it reach it there?"
}

# Joining needs no common link protocol, linking does. A worker steps down to an older coordinator's by itself.
linked() {
    local began=$SECONDS
    until [[ "$(vendetta coordinator status --json 2>/dev/null | jq -r .state 2>/dev/null)" == linked ]]; do
        ((SECONDS - began < LINK)) \
            || fail "The coordinator let this run join, but did not link it within $LINK seconds: it was away, or may be too old for the Vendetta installed here. Start the agent again in a while; if that fails too, update the computer the coordinator runs on"
        sleep "$EVERY"
    done
}

# This machine's own agents: the fleet's have a `worker`. Fails while the worker does not
# answer.
own() {
    vendetta agent list 2>/dev/null \
        | jq -ec '[.agents[] | select(.worker == null)]' 2>/dev/null
}

# What tmux runs as it opens a pane; ours have an index of their own beside the terminal plugin's.
OPENS=(after-new-session after-new-window after-split-window)

# The pane of the first agent Vendetta started here, which it marks before the agent runs.
first_pane() {
    tmux list-panes -a -f '#{@vendetta_launch}' -F '#{pane_id}' 2>/dev/null | sort -t % -k 2n | head -n 1
}

# What tmux knows of pane PANE's end, as DEAD:STATUS:SIGNAL.
pane_end() {
    tmux display-message -p -t "$1" '#{pane_dead}:#{pane_dead_status}:#{pane_dead_signal}' 2>/dev/null || true
}

# How the process of pane PANE ended, as a shell says it; nothing while it runs, or when tmux does not know.
exit_code() {
    local dead status signal server
    IFS=: read -r dead status signal < <(pane_end "$1") || true
    if [[ "${dead:-}" == 1 && -z "$status$signal" ]]; then
        # tmux before 3.6 can miss the SIGCHLD of a process that ends as its terminal closes:
        # libutempter has the signal for that moment. Another one makes it look.
        server="$(tmux display-message -p '#{pid}' 2>/dev/null)" && kill -CHLD "$server" 2>/dev/null || true
        sleep 0.2
        IFS=: read -r dead status signal < <(pane_end "$1") || true
    fi
    # The status can be known before the pane is dead: that waits for its output to be read.
    if [[ -n "${status:-}" ]]; then
        printf '%s' "$status"
    elif [[ -n "${signal:-}" ]]; then
        [[ "$signal" == [0-9]* ]] || signal="$(kill -l "$signal")"
        printf '%s' "$((128 + signal))"
    fi
}

agents() {
    local began listed seen="" pane="" idle="" code hook dead="" status="" signal=""
    # tmux and the worker hand their environment to every agent. What is written to these files
    # shows in the log, and the last two get the job's OIDC token.
    unset GITHUB_ARTIFACTS GITHUB_ENV GITHUB_OUTPUT GITHUB_PATH GITHUB_STATE GITHUB_STEP_SUMMARY \
        ACTIONS_ID_TOKEN_REQUEST_URL ACTIONS_ID_TOKEN_REQUEST_TOKEN
    # How the worker knows where agents start; its environment, the project's own setup and
    # tokens, is theirs.
    tmux new-session -d -x 200 -y 50 -s "${GITHUB_REPOSITORY##*/}" -c "$GITHUB_WORKSPACE"
    # tmux keeps a pane, and its exit code, past its program's end: each until the first agent has
    # its own, however soon that ends.
    for hook in "${OPENS[@]}"; do
        tmux set-hook -g "$hook[861]" 'set-option -p remain-on-exit on'
    done
    join
    start_worker || fail 'The worker did not start'
    linked
    printf 'Joined: waiting for an agent.\n'
    began=$SECONDS
    while :; do
        sleep "$EVERY"
        if [[ -z "$pane" ]]; then
            pane="$(first_pane)" || pane=""
            if [[ -n "$pane" ]]; then
                printf 'An agent started.\n'
                for hook in "${OPENS[@]}"; do
                    tmux set-hook -gu "$hook[861]"
                done
            fi
        fi
        listed="$(own)" || listed=""
        if [[ -z "$listed" ]]; then
            idle=""
        elif [[ "$listed" != '[]' ]]; then
            idle=""
            seen=1
        elif [[ -n "$seen" ]] || [[ -n "$pane" && -n "$(exit_code "$pane")" ]]; then
            idle="${idle:-$SECONDS}"
            ((SECONDS - idle < IDLE)) || break
        fi
        [[ -n "$seen$idle" ]] || ((SECONDS - began < FIRST)) || fail 'No agent started here'
    done
    code=""
    [[ -z "$pane" ]] || code="$(exit_code "$pane")"
    case "$code" in
        0) printf 'The agent is done.\n' ;;
        143) printf 'The agent was stopped.\n' ;;
        '')
            [[ -z "$pane" ]] || IFS=: read -r dead status signal < <(pane_end "$pane") || true
            fail "The agent ended, and how is not known (tmux: dead ${dead:-?}, status ${status:-?}, signal ${signal:-?})" ;;
        *) fail "The agent ended with exit code $code" ;;
    esac
}

leave() {
    command -v vendetta >/dev/null || return 0
    stop_worker
    # Vendetta may say something else first, such as which plugins are not installed.
    case "$(vendetta coordinator leave 2>&1 || true)" in
        *'Left the coordinator'*) printf 'Left the coordinator.\n' ;;
        *'was not told'*) printf 'The coordinator did not hear that this run left: the worker that made it sees to that.\n' ;;
    esac
}

case "${1:-}" in
    hide) hide ;;
    install) install_all ;;
    agents) agents ;;
    leave) leave ;;
    *) printf 'Usage: run.sh hide|install|agents|leave\n' >&2; exit 2 ;;
esac
