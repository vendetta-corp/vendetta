#!/usr/bin/env bash
# One machine's side of deploy.py, which copies it there: host.sh STEP COMMIT.
#   facts    what runs there now, for deploy.py to compare; changes nothing
#   take     checks what was copied to ~/.cache/vendetta-deploy/COMMIT and unpacks it beside the install
#   install  keeps what is installed in before/, installs the commit, restarts what ran the old programs
#   back     puts before/ back
#   done     the commit stays: older copies go
#   people   brings people's workers and sandboxes to the install
# install, back and people run detached: neither a lost connection nor the worker's restart ends them.
# bash 3.2, macOS's.
set -euo pipefail
step="$1" commit="${2:-}"
root="$HOME/.cache/vendetta-deploy" here="$HOME/.cache/vendetta-deploy/$commit"
bin="$HOME/.local/bin" config="$HOME/.config/vendetta" share="$HOME/.local/share/vendetta"
state="$HOME/.local/state" units="$HOME/.config/systemd/user" agents="$HOME/Library/LaunchAgents"
coordinator="" mac=""
[[ ! -d "$state/vendetta-coordinator" ]] || coordinator=1
[[ "$(uname -s)" != Darwin ]] || mac=1
[[ -n "$mac" ]] || export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
export SHELL="${SHELL:-/bin/bash}" GIT_TERMINAL_PROMPT=0

# The worker's own PATH: an install finds the providers with it, and on a Mac writes it into the launchd jobs.
if [[ -n "$mac" ]]; then
    path="$(/usr/bin/plutil -extract EnvironmentVariables.PATH raw -o - "$agents/dev.vendetta.notify.plist" 2>/dev/null)" || path=""
else
    path="$(sed -n 's/^Environment="PATH=\(.*\)"$/\1/p' "$units/vendetta-notify.service" 2>/dev/null | sed 's/%%/%/g' || true)"
fi
export PATH="${path:-$bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin}"

run() { # COMMAND...: at most 20 s, as a stopped worker answers nothing
    if command -v timeout >/dev/null; then timeout 20 "$@"; else perl -e 'alarm 20; exec @ARGV' "$@"; fi
}

# The services running here that hold vendetta's programs, people's among them.
services() {
    systemctl --user list-units --type=service --state=running --plain --no-legend 'vendetta-*' 2>/dev/null \
        | awk '{ print $1 }' | grep -v '^vendetta-deploy-' || true
}

# The services whose program was replaced under them.
replaced() {
    local unit
    for unit in $(services); do
        case "$(readlink "/proc/$(systemctl --user show "$unit" -p MainPID --value)/exe" 2>/dev/null)" in
            "$bin"/*deleted*) printf '%s\n' "$unit" ;;
        esac
    done
}

record() { sed -n "s/^$1 = \"\\(.*\\)\"\$/\\1/p" "$config/install.toml" 2>/dev/null | head -n 1 || true; }

facts() {
    local running name
    running="$(cat "$bin/.vendetta-commit" 2>/dev/null || true)"
    [[ -n "$coordinator" || -z "$(record revision)" ]] || running="$(record revision)"
    echo "@@system"; uname -sm
    echo "@@commit"; echo "$running"
    echo "@@coordinator"; echo "$coordinator"
    echo "@@people"; ls -d "$state"/vendetta/people/*/state 2>/dev/null | wc -l || true
    echo "@@replaced"; [[ -n "$mac" ]] || replaced
    echo "@@differs"  # programs that are not the commit's
    if [[ -n "$commit" && -d "$here/programs" ]]; then
        for name in "$here"/programs/*; do
            [[ ! -e "$bin/${name##*/}" ]] || cmp -s "$name" "$bin/${name##*/}" || echo "${name##*/}"
        done
    fi
    if [[ -n "$coordinator" ]]; then
        echo "@@active"; systemctl --user is-active vendetta-coordinator.service || true
        echo "@@plugins"; ps -o args= --ppid "$(systemctl --user show vendetta-coordinator.service -p MainPID --value)" 2>/dev/null \
            | sed -n 's|.*/\(vendetta-[a-z-]*\)$|\1=running|p' | sort -u || true
        echo "@@workers"; run "$bin/vendetta" coordinator workers --json 2>/dev/null || true
    else
        echo "@@link"; run "$bin/vendetta" coordinator status --json 2>/dev/null || true
        echo; echo "@@plugins"; run "$bin/vendetta" notify status 2>/dev/null | grep -oE '[a-z-]+=[a-z]+' | sort -u || true
        echo "@@agents"; run "$bin/vendetta" agent list 2>/dev/null || true
        echo; echo "@@pids"; ps -axo pid= | tr -d ' '
    fi
    echo; echo "@@end"
}

take() {
    local target file folder program pending
    pending="$(cat "$root/installing" 2>/dev/null || true)"
    if [[ -n "$pending" && "$pending" != "$commit" ]]; then
        echo "a deploy of $pending did not end here: deploy it again, or go back from it (--back $pending)"; exit 1
    fi
    cd "$here"
    [[ -n "$pending" ]] || rm -rf before
    for file in *.tar.gz; do
        grep -qE "^$(sha "$file") [ *]$file\$" SHA256SUMS || { echo "$file is damaged"; exit 1; }
    done
    rm -rf kit programs unpacked; mkdir kit programs unpacked
    tar -xzf vendetta-kit.tar.gz -C kit
    target="$(basename vendetta-core-*.tar.gz .tar.gz)"; target="${target#vendetta-core-}"
    tar -xzf "vendetta-core-$target.tar.gz" -C programs
    tar -xzf "vendetta-plugins-$target.tar.gz" -C unpacked
    for folder in unpacked/*/; do mv "$folder"* programs/; done
    rm -rf unpacked
    grep -qaF "$commit" programs/vendetta || { echo "the worker copied here is not $commit"; exit 1; }
    for program in programs/*; do
        [[ -z "$mac" && -e "$bin/${program##*/}" ]] || continue
        ! ldd "$program" 2>&1 | grep 'not found' || { echo "${program##*/} lacks a library"; exit 1; }
    done
    programs/vendetta --version
    [[ -n "$coordinator" ]] || programs/vendetta config check
}
sha() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

keep() {
    local file staging="$here/before.new"
    [[ ! -d "$here/before" ]] || return 0  # an install that did not end: what was there before it
    rm -rf "$staging"; (umask 077; mkdir "$staging"); mkdir "$staging/bin" "$staging/units" "$staging/share"
    for file in "$bin"/vendetta* "$bin/vt" "$bin/.vendetta-commit"; do [[ ! -e "$file" ]] || cp -Pp "$file" "$staging/bin/"; done
    for file in "$units"/vendetta*.service "$agents"/dev.vendetta.*.plist; do [[ ! -e "$file" ]] || cp -Pp "$file" "$staging/units/"; done
    for file in web marketplace/vendetta; do
        [[ ! -d "$share/$file" ]] || { mkdir -p "$staging/share/$file"; cp -Rp "$share/$file/." "$staging/share/$file/"; }
    done
    [[ ! -e "$config/install.toml" ]] || cp -p "$config/install.toml" "$staging/"
    # Never put back by itself, as chats go on: for a version that refuses the newer one's.
    for file in "$state"/vendetta/notifications/messaging-*.json; do
        [[ ! -e "$file" ]] || { mkdir -p "$staging/chats"; cp -p "$file" "$staging/chats/"; }
    done
    mv "$staging" "$here/before"
}

restart_replaced() {
    [[ -z "$mac" ]] || return 0
    systemctl --user daemon-reload
    local unit
    for unit in $(replaced); do systemctl --user restart "$unit"; echo "restarted $unit"; done
}

# The checkout `vendetta plugin install` builds from, at REVISION; none that someone works in.
checkout_at() { # FOLDER REVISION
    [[ -n "$1" && -n "$2" && -e "$1/.git" ]] || return 1
    [[ -z "$(git -C "$1" status --porcelain)" ]] && ! git -C "$1" symbolic-ref -q HEAD >/dev/null || return 1
    git -C "$1" cat-file -e "$2^{commit}" 2>/dev/null || run git -C "$1" fetch -q origin main || return 1
    git -C "$1" checkout -q --detach "$2"
}

install_here() {
    local source name
    keep
    mkdir -p "$root"; echo "$commit" >"$root/installing"
    cd "$here/kit"
    if [[ -n "$coordinator" ]]; then
        for name in ../programs/*; do
            [[ -e "$bin/${name##*/}" ]] || continue
            cp "$name" "$bin/.${name##*/}.new"; mv -f "$bin/.${name##*/}.new" "$bin/${name##*/}"; echo "installed ${name##*/}"
        done
        systemctl --user restart vendetta-coordinator.service
        (. ./install.sh; install_web web)
    else
        source="$(record source)"
        VENDETTA_RELEASE_URL="file://$here" bash ./install.sh --release "main-${commit:0:9}"
        if checkout_at "$source" "$commit"; then
            (. ./install.sh; save_record "$config/install.toml" "$(record plugins)" "$source" "$commit")
        fi
        restart_replaced
    fi
    echo "$commit" >"$bin/.vendetta-commit"
}

back() {
    local file name failed="$here/failed"
    [[ -d "$here/before/bin" ]] || { echo "nothing kept here to go back to"; exit 1; }
    cd "$here/before"; rm -rf "$failed"; mkdir -p "$failed"
    for file in bin/* bin/.vendetta-commit; do
        [[ -e "$file" || -L "$file" ]] || continue
        name="${file##*/}"; cp -Pp "$file" "$bin/.$name.back"; mv -f "$bin/.$name.back" "$bin/$name"
    done
    [[ -e bin/.vendetta-commit ]] || rm -f "$bin/.vendetta-commit"
    for file in "$bin"/vendetta*; do [[ -e "bin/${file##*/}" ]] || mv "$file" "$failed/"; done
    for file in web marketplace/vendetta; do
        [[ -d "share/$file" ]] || continue
        [[ ! -d "$share/$file" ]] || mv "$share/$file" "$failed/$(basename "$file")"
        cp -Rp "share/$file" "$share/$file"
    done
    if [[ -n "$coordinator" ]]; then
        systemctl --user restart vendetta-coordinator.service
    else
        if [[ -e install.toml ]]; then
            cp -p install.toml "$config/install.toml"
            checkout_at "$(record source)" "$(record revision)" || true
        fi
        for name in codex claude omp opencode agy; do
            [[ ! -x "$bin/vendetta-harness-$name" ]] || "$bin/vendetta-harness-$name" install || echo "skipped $name"
        done
        if [[ -n "$mac" ]]; then
            for name in notify schedule; do (. "$here/kit/install.sh"; install_launch_agent "$name"); done
        else
            cp -Pp units/* "$units/"; restart_replaced
        fi
    fi
    rm -rf "$here/before" "$root/installing"
}

# Runs `host.sh NAME COMMIT` outside this session, waits for its end and prints its last lines.
detached() {
    local name="$1" log="$here/$1.log" ended="$here/$1.ended" self="$here/host.sh" limit="$2" waited=0
    rm -f "$ended"; : >"$log"
    if [[ -z "$mac" ]] && systemctl --user show-environment >/dev/null 2>&1; then
        systemd-run --user --collect --quiet --unit="vendetta-deploy-$name-$$" -p KillMode=process \
            -p StandardOutput="append:$log" -p StandardError="append:$log" bash "$self" "$name-now" "$commit"
    else
        nohup bash "$self" "$name-now" "$commit" >"$log" 2>&1 </dev/null &
    fi
    until [[ -e "$ended" ]]; do
        sleep 1; waited=$((waited + 1))
        [[ $waited -lt $limit ]] || { echo "still running after $limit s; its log: $log"; exit 1; }
    done
    tail -n 15 "$log"; exit "$(cat "$ended")"
}
now() { # its end is the last thing written, whole
    trap 'code=$?; echo $code >"$here/$step.tmp"; mv -f "$here/$step.tmp" "$here/${step%-now}.ended"' EXIT
    "$@"
}

case "$step" in
    facts) facts ;;
    take) take ;;
    install) detached install 600 ;;
    install-now) now install_here ;;
    back) detached back 300 ;;
    back-now) now back ;;
    people) detached people 3600 ;;
    people-now) now env CARGO_BUILD_JOBS=4 "$bin/vendetta" people update ;;
    done)
        rm -f "$root/installing"
        # The three newest stay.
        ls -1td "$root"/*/ | tail -n +4 | while read -r folder; do rm -rf "$folder"; done ;;
    *) echo "unknown step $step"; exit 2 ;;
esac
