#!/usr/bin/env bash
# One machine's side of deploy.py, which copies it there: host.sh STEP COMMIT RUN [log].
#   `log`, to take and install: the message logs are kept too
#   facts    what runs there now, for deploy.py to compare; changes nothing
#   look     what a deploy is at here, and the faults its services told of; changes nothing
#   was      the facts from before COMMIT was installed
#   boxes    the sandboxes in containers here: whose, on which image, and what its agents are at; changes nothing
#   take     checks what was copied to ~/.cache/vendetta-deploy/COMMIT and unpacks it beside the install
#   install  keeps what is installed in before/, installs COMMIT, restarts what ran
#   back     puts before/ back
#   done     the commit stays: older copies go
#   people   brings people's workers and sandboxes to the install
#   watch-now, overdue   the machine's own watch: an install that `done` does not end in time goes back
# Each step but the first four holds the machine's one lock. What a deploy is at is in ~/.cache/vendetta-deploy/state:
#   asked    the commit, from its install on, and `by` which RUN of deploy.py: another run's steps refuse (`any`: --back, by hand)
#   was      the commit that ran before
#   ran      the services that ran before, all of which must run after
#   reached  the last step begun or ended; `pid` runs it
#   limit    when the watch goes back, in seconds since 1970, if it is still open
#   open     set from the install until its checks passed or it went back: before/ is what to go back to
#   failed   why going back failed, until it is done again
# install, back and people run in a session and, on Linux, a systemd scope of their own: neither a lost connection,
# deploy.py's end, its pane's nor the worker's restart ends them. So does the watch, by the clock: a sleep counts.
# `repair` beside this file, where the deploy has one, is run on going back, with the services stopped: it makes what
# the commit saved readable for the version before. `repair --try` changes nothing. A step called again waits for the one that runs. bash 3.2, macOS's.
set -euo pipefail
step="$1" commit="${2:-}" run="${3:-}" with_log="${4:-}"
root="$HOME/.cache/vendetta-deploy" here="$HOME/.cache/vendetta-deploy/$commit"
bin="$HOME/.local/bin" config="$HOME/.config/vendetta" share="$HOME/.local/share/vendetta"
state="$HOME/.local/state" units="$HOME/.config/systemd/user" agents="$HOME/Library/LaunchAgents"
coordinator="" worker="" mac=""
[[ "$(uname -s)" != Darwin ]] || mac=1
[[ -n "$mac" ]] || export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
# By their services, up or down: a computer that once was the coordinator still has its files.
if [[ -n "$mac" ]]; then
    ! launchctl print "gui/$(id -u)/dev.vendetta.coordinator" >/dev/null 2>&1 || coordinator=1
    ! launchctl print "gui/$(id -u)/dev.vendetta.notify" >/dev/null 2>&1 || worker=1
else
    ! systemctl --user is-enabled vendetta-coordinator.service >/dev/null 2>&1 || coordinator=1
    ! systemctl --user is-enabled vendetta-notify.service >/dev/null 2>&1 || worker=1
fi
[[ -n "$coordinator" || -n "$worker" ]] || worker=1
export SHELL="${SHELL:-/bin/bash}" GIT_TERMINAL_PROMPT=0

# The worker's own PATH: an install finds the providers with it, and on a Mac writes it into the launchd jobs.
if [[ -n "$mac" ]]; then
    path="$(/usr/bin/plutil -extract EnvironmentVariables.PATH raw -o - "$agents/dev.vendetta.notify.plist" 2>/dev/null)" || path=""
else
    path="$(sed -n 's/^Environment="PATH=\(.*\)"$/\1/p' "$units/vendetta-notify.service" 2>/dev/null | sed 's/%%/%/g' || true)"
fi
export PATH="${path:-$bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH}"

brief() { # COMMAND...: at most 20 s, as a stopped worker answers nothing
    perl -e 'alarm 20; exec @ARGV' "$@"
}

asked="" by="" was="" ran="" reached="" pid="" open="" limit="" failed=""
WATCH=$((${VENDETTA_TEST_DEPLOY_WATCH_MS:-900000} / 1000)) LOOK=$((${VENDETTA_TEST_DEPLOY_LOOK_MS:-2000} / 1000)) REPAIR=$((${VENDETTA_TEST_DEPLOY_REPAIR_MS:-120000} / 1000)) STOP=$((${VENDETTA_TEST_DEPLOY_STOP_MS:-40000} / 1000))
load() { [[ ! -e "$root/state" ]] || . "$root/state"; }
save() {
    local key
    for key in asked by was ran reached pid open limit failed; do printf '%s=%q\n' "$key" "${!key}"; done >"$root/state.new"
    mv -f "$root/state.new" "$root/state"
}

lock() { # SECONDS: takes the machine's lock, on this shell's file 9, and reads the state
    mkdir -p "$root"; exec 9>>"$root/lock"
    perl -MFcntl=:flock -e 'open(my $l, ">&=", 9) or exit 1; $SIG{ALRM} = sub { exit 1 }; alarm shift; exit !flock($l, LOCK_EX)' "$1" \
        || { load; return 1; }
    load
}
mine() { [[ "$asked" == "$commit" && ("$by" == "$run" || "$run" == any) ]] || { echo "another deploy is at work here: ${asked:0:9}, $reached"; exit 1; }; }

# The only services a deploy may stop or restart, those running, as NAME=PID: their agents go on without them.
# Never a wider name: vendetta-microvm@ ends every agent in its VM.
services() {
    local name pid
    if [[ -n "$mac" ]]; then
        for name in notify schedule coordinator web; do
            pid="$(launchctl print "gui/$(id -u)/dev.vendetta.$name" 2>/dev/null | sed -n 's/^[[:space:]]*pid = //p' | sed -n 1p || true)"
            [[ -z "$pid" ]] || echo "$name=$pid"
        done
    else
        for name in $(systemctl --user list-units --type=service --state=running --plain --no-legend vendetta-notify.service \
            vendetta-schedule.service vendetta-coordinator.service vendetta-web.service 'vendetta-person-notify@*.service' \
            'vendetta-person-schedule@*.service' 2>/dev/null | awk '{ print $1 }'); do
            echo "$name=$(systemctl --user show "$name" -p MainPID --value)"
        done
    fi
}

# The services whose program was replaced under them.
replaced() {
    local service
    [[ -z "$mac" ]] || return 0
    for service in $(services); do
        case "$(readlink "/proc/${service##*=}/exe" 2>/dev/null)" in "$bin"/*deleted*) echo "${service%=*}" ;; esac
    done
}

# Starts what ran before on the programs there now: `all`, or only what is down or runs an old program.
# When both run on one computer, the coordinator starts first so the worker links at once.
bring_up() {
    local name good ordered="" rest=""
    [[ -n "$mac" ]] || systemctl --user daemon-reload
    good=" $(services | sed 's/=.*//' | tr '\n' ' ') "
    [[ "$1" != all ]] || good=""
    for name in $(replaced); do good="${good/ $name / }"; done
    for name in $ran; do
        case "$name" in
            coordinator|vendetta-coordinator.service) ordered="$ordered $name" ;;
            *) rest="$rest $name" ;;
        esac
    done
    for name in $ordered $rest; do
        [[ "$good" != *" $name "* ]] || continue
        # One that kept ending is started again only once that is forgotten.
        [[ -n "$mac" ]] || systemctl --user reset-failed "$name" 2>/dev/null || true
        if [[ -n "$mac" && "$name" == web ]]; then  # a program and plist of its own; stopping unloaded it
            launchctl bootstrap "gui/$(id -u)" "$agents/dev.vendetta.web.plist" 2>/dev/null || true
            launchctl kickstart -k "gui/$(id -u)/dev.vendetta.web"
        elif [[ -n "$mac" ]]; then (. "$here/kit/install.sh"; install_launch_agent "$name"); else systemctl --user restart "$name"; fi \
            && echo "restarted $name" || echo "$name did not start"
    done
}

record() { sed -n "s/^$1 = \"\\(.*\\)\"\$/\\1/p" "$config/install.toml" 2>/dev/null | head -n 1 || true; }

running() {
    local commit
    commit="$(cat "$bin/.vendetta-commit" 2>/dev/null || true)"
    [[ -z "$worker" || -n "$coordinator" || -z "$(record revision)" ]] || commit="$(record revision)"
    echo "$commit"
}

facts() {
    local name
    echo "@@system"; uname -sm
    echo "@@commit"; running
    echo "@@state"; (load; echo "$asked $open")
    echo "@@services"; services
    echo "@@coordinator"; echo "$coordinator"
    echo "@@worker"; echo "$worker"
    echo "@@people"; ls -d "$state"/vendetta/people/*/state 2>/dev/null | wc -l || true
    echo "@@replaced"; replaced
    echo "@@differs"  # programs that are not the commit's
    if [[ -n "$commit" && -d "$here/programs" ]]; then
        for name in "$here"/programs/*; do
            [[ ! -e "$bin/${name##*/}" ]] || cmp -s "$name" "$bin/${name##*/}" || echo "${name##*/}"
        done
    fi
    echo "@@link"; brief "$bin/vendetta" coordinator status --json 2>/dev/null || true; echo
    echo "@@plugins"
    if [[ -n "$coordinator" && -z "$mac" ]]; then
        ps -o args= --ppid "$(systemctl --user show vendetta-coordinator.service -p MainPID --value)" 2>/dev/null \
            | sed -n 's|.*/\(vendetta-[a-z-]*\)$|\1=running|p' | sort -u || true
    fi
    if [[ -n "$worker" ]]; then
        brief "$bin/vendetta" notify status 2>/dev/null | grep -oE '[a-z-]+=[a-z]+' | sort -u || true
    fi
    if [[ -n "$coordinator" ]]; then
        echo "@@workers"; brief "$bin/vendetta" coordinator workers --json 2>/dev/null || true; echo
    fi
    if [[ -n "$worker" ]]; then
        echo "@@agents"; brief "$bin/vendetta" agent list 2>/dev/null || true; echo
        echo "@@pids"; ps -axo pid= | tr -d ' '
    fi
    # The web app's own service, at its one port.
    echo; echo "@@web"; ! services | grep -qE '^(web|vendetta-web.service)=' || ! curl -fs -m 5 -o /dev/null http://127.0.0.1:8742/ || echo answers
    echo "@@end"
}

# One line for each sandbox that runs in a container (a VM's is not seen): `person` or `own`, then `new` when its image is
# the one the install here asks for, else `old`, or `local` when it was built here, which names no source. After
# each comes what its agents are, as JSON.
boxes() {
    local tool name names whose from age
    for tool in podman docker; do
        command -v "$tool" >/dev/null || continue
        if ! names="$(brief "$tool" ps --filter label=dev.vendetta.machine --format '{{.Names}}' 2>/dev/null)"; then
            # Without a daemon nothing runs in it; rootless Podman has none, and must answer.
            [[ -n "$mac" || "$tool" == docker ]] || { echo "podman does not answer"; return 1; }
            continue
        fi
        for name in $names; do
            whose="" from=""
            read -r whose from < <(brief "$tool" inspect --format \
                '{{if index .Config.Labels "dev.vendetta.person"}}person{{else}}own{{end}} {{index .Config.Labels "dev.vendetta.sources"}}' "$name" 2>/dev/null) || true
            if [[ -z "$whose" ]]; then age=old  # it is being made anew, or cannot be asked
            elif [[ -z "$from" ]]; then age=local
            elif grep -qaF "$from" "$bin/vendetta"; then age=new; else age=old; fi
            echo "@@box ${whose:-unknown} $age"
            [[ -z "$whose" ]] || brief "$tool" exec "$name" vendetta agent list 2>/dev/null | tr -d '\n' || true
            echo
        done
    done
}

# Vendetta's programs, less `vendetta-`: a plugin's name in a log line is said only when it is one of these.
known="app apps claude-proxy dashboard desktop-alerts dictation dictation-hyprland diff discord forges git-proxy github \
guest harness-agy harness-claude harness-codex harness-omp harness-opencode hud hud-kitty library local-secrets \
master-autostart ntfy personal-hub pictures proton-pass provision-docker provision-github provision-microvm \
provision-podman provision-ssh provision-vm resources scopes shared-logins shortcuts speech tailscale telegram telegram-group \
terminal-kitty terminal-tmux tools tui usage voice-brain voice-elevenlabs web webhooks"

look() {  # asks no worker: one that hangs answers nothing, and its faults are what is looked for
    local told commit names
    commit="$(running)" names="$(services | sed 's/=.*//' | sort | tr '\n' ' ')"
    commit="${commit:0:9}"; echo "runs ${commit:-an unknown commit}: ${names:-nothing}"
    load
    if [[ -n "$failed" ]]; then echo "going back from the deploy of ${asked:0:9} FAILED: $failed. Again: deploy.py --back ${asked:0:9}"
    elif [[ -n "$open" ]]; then echo "the deploy of ${asked:0:9} is STILL OPEN ($reached): it goes back by itself at $(perl -MPOSIX -e 'print strftime("%H:%M", localtime shift)' "$limit") unless it is deployed again"
    else echo "no deploy is open${asked:+; the last, ${asked:0:9}: $reached}"; fi
    [[ -z "$mac" ]] || return 0  # launchd keeps no log of them
    # By the unit's name in the system's journal: `--user` shows nothing where that journal is not kept apart.
    told="$(brief journalctl _SYSTEMD_USER_UNIT=vendetta-coordinator.service + _SYSTEMD_USER_UNIT=vendetta-notify.service \
        --since '-30 min' --no-pager -o cat 2>/dev/null)" || echo "its journal could not be read: whether there are faults is unknown"
    # A line may hold a chat's title or an error's text: only words listed here are said, and how often.
    known="$known" perl -ne '
        BEGIN { $known = join "|", split " ", $ENV{known} }
        next unless /error|fail|could|can.?.?t |cannot|panic|refuse|unavailable|unreachable|incompatible|invalid|message log|not resumed/i;
        my ($who) = /^(Not resumed|Owner|Coordinator(?: link| handover| proxies)?|Plugin (?:$known)(?= exited)|vendetta-(?:$known)(?=:)|app (?:messaging|connection)|An? (?:exited )?chat\x27s history|Conversation history|Agent prompts|messaging_delivery|Error)\b/;
        my ($why) = /(message log|panic|incompatible|secrets_locked|coordinator_unreachable|unreachable|unavailable|refused?|invalid|could not (?:be read|be reached|reconcile|start)|couldn\x27t start|failed|error)/i;
        $why = "failed" if ($who // "") =~ /^(Not resumed|Owner)$/;  # their lines hold a title
        $told{($who // "another line") . ": " . lc($why // "a fault")}++;
        END { my @told = sort { $told{$b} <=> $told{$a} || $a cmp $b } keys %told; print "  $told{$_} $_\n" for splice @told, 0, 15 }
    ' <<<"$told"
}

take() {
    local target file folder program need
    if [[ -n "$open" && "$asked" != "$commit" ]]; then
        echo "a deploy of $asked did not end here: deploy it again, or go back from it (--back ${asked:0:9})"; exit 1
    fi
    [[ -z "$with_log" || -z "$(logs)" ]] || command -v sqlite3 >/dev/null || { echo "sqlite3 is not installed: the message log cannot be kept"; exit 1; }
    cd "$here"
    rm -f taken
    if [[ -n "$open" ]]; then  # it is being looked after again
        limit=$(($(date +%s) + WATCH)) by="$run" reached=take pid=$$; save
    fi
    for file in *.tar.gz; do
        grep -qE "^$(sha "$file") [ *]$file\$" SHA256SUMS || { echo "$file is damaged"; exit 1; }
    done
    rm -rf kit.new programs unpacked; mkdir kit.new programs unpacked
    tar -xzf vendetta-kit.tar.gz -C kit.new
    rm -rf kit; mv kit.new kit  # going back needs one
    target="$(basename vendetta-core-*.tar.gz .tar.gz)"; target="${target#vendetta-core-}"
    tar -xzf "vendetta-core-$target.tar.gz" -C programs
    tar -xzf "vendetta-plugins-$target.tar.gz" -C unpacked
    for folder in unpacked/*/; do mv "$folder"* programs/; done
    rm -rf unpacked
    # install.sh unpacks the archives once more and copies each program; the rest is small.
    need=$(($(du -sk programs | cut -f1) * 3 + 200000))
    while read -r file; do need=$((need + $(du -k "$file" | cut -f1))); done < <(logs)
    [[ "$(df -Pk "$HOME" | awk 'NR == 2 { print $4 }')" -gt "$need" ]] || { echo "the disk is too full: an install needs $((need / 1000)) MB"; exit 1; }
    grep -qaF "$commit" programs/vendetta || { echo "the worker copied here is not $commit"; exit 1; }
    for program in programs/*; do
        [[ -z "$mac" && -e "$bin/${program##*/}" ]] || continue
        ! ldd "$program" 2>&1 | grep 'not found' || { echo "${program##*/} lacks a library"; exit 1; }
    done
    [[ ! -s repair ]] || ./repair --try || { echo "the repair for going back does not run here"; exit 1; }
    programs/vendetta --version
    [[ -z "$worker" && -z "$coordinator" ]] || programs/vendetta config check
    # Before anything changes, as the install would read it.
    [[ -z "$worker" || ( -n "$coordinator" && ! -e "$config/install.toml" ) ]] || (. kit/install.sh; record_value "$config/install.toml" plugins >/dev/null) || exit 1
    echo "$run" >taken  # the state is the install's to write: until then the deploy before it can go back
}
sha() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

# The worker's message log and people's.
logs() { ls -d "$state"/vendetta/log/log.db "$state"/vendetta/people/*/state/vendetta/log/log.db 2>/dev/null || true; }
flat() { local name="${1#"$state/vendetta/"}"; printf '%s' "${name//\//_}"; }  # its name in before/chats

keep() {
    local file staging="$here/before.new"
    [[ ! -d "$here/before" ]] || return 0  # an install that did not end: what was there before it
    rm -rf "$staging"; (umask 077; mkdir "$staging"); mkdir "$staging/bin" "$staging/units" "$staging/share" "$staging/chats"
    facts >"$staging/facts"
    # Installed programs are replaced by renaming, never written to: a link keeps one, and takes no room.
    for file in "$bin"/vendetta* "$bin/vt" "$bin/.vendetta-commit"; do
        [[ -e "$file" ]] || continue
        if [[ -L "$file" ]]; then cp -Pp "$file" "$staging/bin/"; else ln "$file" "$staging/bin/" 2>/dev/null || cp -p "$file" "$staging/bin/"; fi
    done
    for file in "$units"/vendetta*.service "$agents"/dev.vendetta.*.plist; do [[ ! -e "$file" ]] || cp -Pp "$file" "$staging/units/"; done
    file=marketplace/vendetta
    [[ ! -d "$share/$file" ]] || { mkdir -p "$staging/share/$file"; cp -Rp "$share/$file/." "$staging/share/$file/"; }
    [[ ! -e "$config/install.toml" ]] || cp -p "$config/install.toml" "$staging/"
    # Never put back by itself, as chats go on: for a version that refuses the newer one's.
    for file in "$state"/{vendetta,vendetta-coordinator/plugins/vendetta,vendetta/people/*/state/vendetta}/notifications/{messaging-*,app-topics}.json; do
        [[ ! -e "$file" ]] || cp -p "$file" "$staging/chats/$(flat "$file")"
    done
    was="$(sed -n '/^@@commit/{n;p;}' "$staging/facts")" ran="$(services | sed 's/=.*//' | tr '\n' ' ')"
    mv "$staging" "$here/before"
}

# Stops one service and nothing else: tmux makes its panes part of the service its server was started in, and
# a plain stop would end them with it.
stop_service() { # NAME
    if [[ -n "$mac" ]]; then launchctl bootout "gui/$(id -u)/dev.vendetta.$1"
    else systemctl --user stop --job-mode=ignore-dependencies "$1"; fi
}

# Copies the message logs with SQLite's own backup. A worker locks its log for as long as it runs, so the
# services stop first; the install starts them again.
keep_logs() {
    local file name
    [[ -n "$(logs)" ]] || return 0
    for name in $ran; do
        case "$name" in web|vendetta-web.service) continue ;; esac  # it holds no log
        stop_service "$name"
    done
    logs | while read -r file; do
        name="$here/before/chats/$(flat "$file")"
        [[ ! -e "$name" ]] || continue  # of an install that did not end
        sqlite3 "$file" '.timeout 20000' ".backup '$name.new'" </dev/null; mv "$name.new" "$name"; echo "kept $file"
    done
}

# The checkout `vendetta plugin install` builds from, at REVISION; none that someone works in.
checkout_at() { # FOLDER REVISION
    [[ -n "$1" && -n "$2" && -e "$1/.git" ]] || return 1
    [[ -z "$(git -C "$1" status --porcelain)" ]] && ! git -C "$1" symbolic-ref -q HEAD >/dev/null || return 1
    git -C "$1" cat-file -e "$2^{commit}" 2>/dev/null || brief git -C "$1" fetch -q origin main || return 1
    git -C "$1" checkout -q --detach "$2"
}

install_here() {
    local source name
    # Before anything changes: with no before/ yet, going back has nothing to do.
    open=1 limit=$(($(date +%s) + WATCH)) failed=""; save
    start_watch || { echo "the watch that goes back did not start"; open=""; save; exit 1; }
    keep; save
    # Cut short from here on, what ran runs again, whether or not deploy.py is there to go back; `back` does it itself.
    trap 'bring_up needed 9>&- || true' EXIT
    trap 'trap - EXIT; exit 143' TERM
    [[ -z "$with_log" ]] || keep_logs
    cd "$here/kit"
    if [[ -n "$worker" && ( -z "$coordinator" || -e "$config/install.toml" ) ]]; then
        source="$(record source)"
        VENDETTA_RELEASE_URL="file://$here" bash ./install.sh --release "main-${commit:0:9}"
        # GitHub has no such release: plugins are built from the checkout, which must be at the commit.
        [[ -e "$source/.git" ]] || source="$here/kit"
        [[ ! -e "$source/.git" ]] || checkout_at "$source" "$commit" || echo "vendetta plugin install needs a clean checkout at ${commit:0:9}, which $source is not"
        (. ./install.sh; save_record "$config/install.toml" "$(record plugins)" "$source" "$commit")
        if [[ -n "$coordinator" ]]; then
            for name in vendetta-app vendetta-ntfy vendetta-claude-proxy vendetta-git-proxy vendetta-tools vendetta-library vendetta-local-secrets vendetta-webhooks vendetta-web; do
                [[ -e "$bin/$name" && -e "../programs/$name" ]] || continue
                cp "../programs/$name" "$bin/.$name.new"; mv -f "$bin/.$name.new" "$bin/$name"; echo "installed $name"
            done
            [[ -n "$mac" ]] || cp integrations/vendetta-coordinator.service "$units/"
            bring_up all
        else
            bring_up needed
        fi
    else
        for name in ../programs/*; do
            [[ -e "$bin/${name##*/}" ]] || continue
            cp "$name" "$bin/.${name##*/}.new"; mv -f "$bin/.${name##*/}.new" "$bin/${name##*/}"; echo "installed ${name##*/}"
        done
        if [[ -z "$mac" ]]; then
            cp integrations/vendetta-coordinator.service "$units/"  # bring_up has it read
            if [[ -n "$worker" ]]; then
                [[ ! -e integrations/vendetta-notify.service ]] || cp integrations/vendetta-notify.service "$units/"
                [[ ! -e integrations/vendetta-schedule.service ]] || cp integrations/vendetta-schedule.service "$units/"
            fi
        fi
        bring_up all
    fi
    echo "$commit" >"$bin/.vendetta-commit.new"; mv -f "$bin/.vendetta-commit.new" "$bin/.vendetta-commit"  # before/ links the old one
    trap - EXIT TERM
}

stop_services() {
    local name i coord="" others=""
    for name in $(services | sed 's/=.*//'); do
        case "$name" in
            coordinator|vendetta-coordinator.service) coord="$coord $name" ;;
            *) others="$others $name" ;;
        esac
    done
    # Stop worker services before the coordinator so worker plugins end cleanly first.
    if [[ -n "$others" ]]; then
        for name in $others; do
            stop_service "$name" || true &
        done
        wait
    fi
    if [[ -n "$coord" ]]; then
        for name in $coord; do
            stop_service "$name" || true &
        done
        wait
    fi
    for ((i = 0; i < STOP * 10; i++)); do [[ -n "$(services)" ]] || return 0; sleep 0.1; done
    echo "still running: $(services | sed 's/=.*//' | tr '\n' ' ')"; return 1
}

# Runs the deploy's repair, for so long at most: a machine never stays stopped because of it.
repair() {
    [[ -s "$here/repair" ]] || return 0
    perl -e 'alarm shift; exec @ARGV' "$REPAIR" "$here/repair" >"$here/repair.log" 2>&1 && cat "$here/repair.log" && return 0
    cat "$here/repair.log"
    failed="$(sed -n 's/^NOT REPAIRED: //p' "$here/repair.log" | paste -sd ';' -)"
    failed="the repair for the version before failed: ${failed:-it did not end}"
}

# Ends the web app and has it start no more: its program goes.
no_web() {
    if [[ -n "$mac" ]]; then launchctl bootout "gui/$(id -u)/dev.vendetta.web"; launchctl disable "gui/$(id -u)/dev.vendetta.web"
    else systemctl --user disable --now vendetta-web.service; fi 2>/dev/null || true
}

# Can be run again after it was cut short: nothing leaves before/ until it is in its place.
back() {
    local file name
    if [[ -d "$here/before/bin" ]]; then
        cd "$here/before"
        for file in bin/* bin/.vendetta-commit; do
            [[ -e "$file" || -L "$file" ]] || continue
            name="${file##*/}"; rm -f "$bin/.$name.back"
            [[ ! "$file" -ef "$bin/$name" || -L "$file" ]] || continue  # never replaced
            if [[ -L "$file" ]]; then cp -P "$file" "$bin/.$name.back"; else ln "$file" "$bin/.$name.back" 2>/dev/null || cp -p "$file" "$bin/.$name.back"; fi
            mv -f "$bin/.$name.back" "$bin/$name"
        done
        [[ -e bin/.vendetta-commit ]] || rm -f "$bin/.vendetta-commit"
        [[ -e bin/vendetta-web || ! -e "$bin/vendetta-web" ]] || no_web
        for file in "$bin"/vendetta*; do [[ -e "bin/${file##*/}" ]] || rm -f "$file"; done
        file=marketplace/vendetta
        if [[ -d "share/$file" ]]; then
            rm -rf "${share:?}/$file"; mkdir -p "$(dirname "$share/$file")"; mv "share/$file" "$share/$file"
        fi
        [[ -n "$mac" ]] || cp -Pp units/* "$units/" 2>/dev/null || true
        if [[ -n "$worker" ]]; then
            if [[ -e install.toml ]]; then
                cp -p install.toml "$config/install.toml"
                checkout_at "$(record source)" "$(record revision)" || true
            fi
            for name in codex claude omp opencode agy; do
                [[ ! -x "$bin/vendetta-harness-$name" ]] || "$bin/vendetta-harness-$name" install || echo "skipped $name"
            done
        fi
        # All that runs: a person who came since the install has a service too.
        ran="$( (tr ' ' '\n' <<<"$ran"; services | sed 's/=.*//') | sed '/^$/d' | sort -u | tr '\n' ' ')"; save
        # Cut short from here on, they run again.
        trap 'bring_up needed 9>&- || true' EXIT
        trap 'exit 143' TERM
        # Never beside a service that could still write.
        failed=""  # until here --look says why the last try failed
        if stop_services; then repair; else failed="a service did not stop in $STOP s, so nothing was repaired"; fi
        save
        bring_up all
        trap - EXIT TERM
        [[ -z "$failed" ]] || { echo "$failed"; exit 1; }
        for file in bin/*; do cmp -s "$file" "$bin/${file##*/}" || { echo "${file##*/} is not back"; exit 1; }; done
        # At once, as a second run takes bin/ for all there was; chats/ stays.
        mv bin put-back; rm -rf put-back units share install.toml
    else
        echo "nothing was changed here"
    fi
    open="" failed=""
}

# Leaves the watch behind, apart from this shell and from what it runs.
start_watch() {
    local scope=(systemd-run --user --scope --quiet --collect) i
    [[ -z "$mac" ]] || scope=(env)
    rm -f "$here/watch"
    # Closes the lock by itself: bash keeps a copy of what `9>&-` closed.
    perl -MPOSIX -e 'POSIX::close($_) for 3 .. 255; setsid; exec @ARGV' "${scope[@]}" bash "$here/host.sh" \
        watch-now "$commit" "$run" "$with_log" >>"$here/watch.log" 2>&1 </dev/null &
    for ((i = 0; i < 100; i++)); do [[ ! -e "$here/watch" ]] || return 0; sleep 0.1; done
    return 1
}
# Whether the machine must go back by itself: its time is over, or going back was cut short.
due() { [[ "$asked" == "$commit" && -n "$open" && ("$reached" == back || "$(date +%s)" -ge "${limit:-0}") ]]; }
# Whether going back failed TRIES times in vain. A repair that fails is tried once more: each try stops what runs.
enough() { # TRIES
    [[ -e "$root/state" ]] || return 0
    lock 60 || return 1
    if [[ "$1" -ge 5 && -z "$failed" ]] && due; then failed="it failed $1 times; its log: $here/back.log"; save; fi
    exec 9>&-
    [[ "$1" -ge 5 || ("$1" -ge 2 && -n "$failed") ]]
}
watch() {
    local tries=0
    echo $$ >"$here/watch"
    while [[ -e "$root/state" ]]; do
        load
        [[ "$asked" == "$commit" && -n "$open" ]] || return 0
        if due; then
            echo "$(date): going back"
            bash "$here/host.sh" overdue "$commit" any "$with_log" || { tries=$((tries + 1)); ! enough "$tries" || return 1; }
        fi
        sleep "$LOOK"
    done
}

# Runs `host.sh NAME-now` apart from this shell, which holds the lock this shell took, and waits for its end.
apart() { # NAME SECONDS
    local scope=(systemd-run --user --scope --quiet --collect)
    [[ -z "$mac" ]] || scope=(env)
    reached="$1"
    perl -MPOSIX -e 'setsid; exec @ARGV' "${scope[@]}" bash "$here/host.sh" "$1-now" "$commit" "$run" "$with_log" >"$here/$1.log" 2>&1 </dev/null &
    await "$1" "$2"
}
await() { # NAME SECONDS: its end, however it ended, is when the lock is free
    exec 9>&-
    lock "$2" || { echo "still running after $2 s; its log: $here/$1.log"; exit 1; }
    tail -n 40 "$here/$1.log"
    [[ "$reached" == "$1 ended" ]] || exit 1
}
now() { # NAME COMMAND...
    load; reached="$1" pid=$$; save
    "${@:2}" 9>&-  # nothing it starts holds the lock
    reached="$1 ended" pid=""; save
}

echo_end() { local code=$?; echo; echo "@@ended $code"; }  # deploy.py knows a lost connection by its lack
case "$step" in *-now) ;; *) trap echo_end EXIT ;; esac
case "$step" in
    facts) facts ;;
    look) look ;;
    boxes) boxes ;;
    was) cat "$here/before/facts" 2>/dev/null || true ;;
    take) lock 60 || { echo "another deploy is at work here: ${asked:0:9}, $reached"; exit 1; }
        # Going back was cut short: before/ has only the rest of what was there.
        [[ -z "$open" || "$asked" != "$commit" || "$reached" != back ]] || apart back 300
        take 9>&- ;;
    install)
        if ! lock 1; then mine; await install 600
        else
            if [[ -e "$here/taken" && "$(cat "$here/taken")" == "$run" && ( -z "$open" || "$asked" == "$commit" ) ]]; then
                [[ -n "$open" ]] || rm -rf "$here/before"
                asked="$commit" by="$run" reached=take pid=""; save
                rm "$here/taken"
            fi
            mine
            case "$reached" in
                take) apart install 600 ;;
                "install ended") ;;
                *) echo "the install was cut short"; tail -n 15 "$here/install.log"; exit 1 ;;
            esac
        fi ;;
    install-now) now install install_here ;;
    watch-now) watch ;;
    back | overdue)
        # An install that still runs is stopped: its files go back whole, whatever it had done.
        until lock 5; do
            mine
            [[ "$step" == back ]] || due || exit 0  # `done` came, or another deploy.py looks after it
            [[ "$reached" != back ]] || { await back 300; exit 0; }
            kill -TERM -- "-$pid" 2>/dev/null || true
        done
        mine
        [[ "$step" == back ]] || due || exit 0
        if [[ "$reached" != "back ended" ]]; then
            if [[ "$step" == back ]]; then  # by hand too, whoever asked for it may end
                open=1 limit=$(($(date +%s) + WATCH)); save
                start_watch || echo "no watch started"
            fi
            rm -rf "$here"/programs  # room, on a full disk
            [[ "$step" == overdue ]] || rm -rf "$here"/*.tar.gz  # another deploy.py may be copying them
            apart back 300
        fi ;;
    back-now) now back back ;;
    people) if lock 1; then mine; apart people 3600; else mine; await people 3600; fi ;;
    people-now) now people env CARGO_BUILD_JOBS=4 "$bin/vendetta" people update ;;
    done)
        lock 360 || { echo "another step still runs: $reached"; exit 1; }
        mine
        [[ "$reached" == "install ended" ]] || { echo "it did not stay: $reached. No word from the deploy came in time"; exit 1; }
        open=""; save
        # before/ stays, for --back; older deploys' go.
        for folder in "$root"/*/; do [[ "$folder" == "$here/" ]] || rm -rf "$folder"; done
        rm -rf "$here"/programs "$here"/*.tar.gz ;;
    *) echo "unknown step $step"; exit 2 ;;
esac
