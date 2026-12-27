#!/usr/bin/env bash

# Sourceable so installation atomicity can be exercised on explicit fixture paths.
install_binary() (
    set -euo pipefail
    local source="$1" destination="$2" temporary
    temporary="$(mktemp -- "${destination}.tmp.XXXXXXXX")" || return $?
    trap 'rm -f -- "$temporary"' EXIT
    install -m 755 -- "$source" "$temporary" || return $?
    if [[ -f "$destination" && ! -L "$destination" ]] && cmp -s -- "$temporary" "$destination"; then
        chmod 755 "$destination" || return $?
        return 0
    fi
    # BSD mv has no -T: a directory there would take the binary inside it.
    if [[ -d "$destination" ]]; then
        printf '%s is a directory\n' "$destination" >&2
        return 1
    fi
    mv -f -- "$temporary" "$destination"
)

# The folder cargo builds release binaries in, as cargo itself says: CARGO_TARGET_DIR and a
# config's `build.target-dir` move it from ./target.
release_dir() (
    set -euo pipefail
    local target
    target="$(cargo metadata --format-version 1 --no-deps --locked \
        | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
    if [[ -z "$target" ]]; then
        printf 'cargo metadata named no target directory\n' >&2
        return 1
    fi
    printf '%s/release\n' "$target"
)

# Every `bin` line of LIST (integrations/binaries.txt) into BIN in order; each from RELEASE
# (target/release by default) unless it names its own. With NAMES (space-separated), only those;
# without, every one but the optional ones. A harness's (`install`) runs its install once placed:
# its hooks and Mod name its binary, so they move before `vendetta` is replaced. One whose
# provider is missing is named in SKIPPED (a file) when set, else said.
install_binaries() (
    set -euo pipefail
    local list="$1" bin="$2" release="${3:-target/release}" names="${4-}" kind name rest flag source run optional
    local skipped="${SKIPPED:-}"
    while read -r kind name rest; do
        [[ "$kind" == bin ]] || continue
        source="$release/$name" run="" optional=""
        for flag in $rest; do
            case "$flag" in
                install) run=1 ;;
                optional) optional=1 ;;
                from=*) source="${flag#from=}" ;;
                *) printf '%s: unknown flag %s\n' "$list" "$flag" >&2; return 1 ;;
            esac
        done
        if [[ $# -ge 4 ]]; then
            [[ " $names " == *" $name "* ]] || continue
        else
            [[ -z "$optional" ]] || continue
        fi
        install_binary "$source" "$bin/$name"
        if [[ -n "$run" ]]; then
            if [[ -n "$skipped" ]]; then
                local output
                if output="$("$bin/$name" install 2>&1)"; then
                    [[ -z "$output" ]] || printf '%s\n' "$output"
                else
                    printf '%s\n' "${name#vendetta-harness-}" >>"$skipped"
                fi
            else
                "$bin/$name" install \
                    || printf 'Skipped `%s install`; rerun it once its provider is installed.\n' "$name" >&2
            fi
        fi
        if [[ "$name" == vendetta ]]; then
            ln -sfn vendetta "$bin/vt"
        fi
    done < <(grep -v '^[[:space:]]*#' -- "$list")
)

# Removes from BIN every `gone` line of LIST: what earlier installs placed and this one no longer has.
remove_gone() (
    set -euo pipefail
    local list="$1" bin="$2" kind name rest
    while read -r kind name rest; do
        [[ "$kind" == gone ]] || continue
        rm -f -- "$bin/$name"
    done <"$list"
)

# Every `unit` line of LIST, a service from integrations/, placed but neither enabled
# nor started (its own command turns it on): on Linux each `.service` into the systemd
# user folder, with the installer's PATH for provider executables, on macOS each
# `.plist` into LaunchAgents, rendered with BINARY and PATH and disabled until enabled.
# An existing one (and its PATH) stays.
install_units() (
    set -euo pipefail
    local list="$1" binary="$2" kind name rest system destination temporary placed=""
    local units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user" agents="$HOME/Library/LaunchAgents"
    system="$(uname -s)"
    xml() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' -e 's/[|\\&]/\\&/g' <<<"$1"; }
    while read -r kind name rest; do
        [[ "$kind" == unit ]] || continue
        case "$system:$name" in
            Darwin:*.plist) destination="$agents/$name" ;;
            Darwin:*) continue ;;
            *:*.service) destination="$units/$name" ;;
            *) continue ;;
        esac
        [[ -e "$destination" ]] && continue
        mkdir -p -- "$(dirname -- "$destination")"
        temporary="$(mktemp -- "${destination}.tmp.XXXXXXXX")"
        if [[ "$name" == *.plist ]]; then
            sed -e "s|@VENDETTA@|$(xml "$binary")|g" -e "s|@PATH@|$(xml "$PATH")|g" \
                "integrations/$name" >"$temporary"
        else
            awk -v line="Environment=\"PATH=${PATH//%/%%}\"" \
                '/^# Provider executables/ { print line; skip = 1; next } skip && /^#/ { next } { skip = 0; print }' \
                "integrations/$name" >"$temporary"
        fi
        chmod 644 "$temporary"
        mv -f -- "$temporary" "$destination"
        placed=1
    done < <(grep -v '^[[:space:]]*#' -- "$list")
    if [[ -n "$placed" && "$system" != Darwin ]] && command -v systemctl >/dev/null 2>&1 \
        && systemctl --user show-environment >/dev/null 2>&1; then
        systemctl --user daemon-reload
    fi
)

# Keep the always-on schedule worker on the newly installed binary. An existing
# unit (and its PATH) is preserved; a new one captures the installer's PATH.
install_schedule_service() (
    set -euo pipefail
    local template="$1" unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    local unit="$unit_dir/vendetta-schedule.service"
    if ! command -v systemctl >/dev/null 2>&1 || ! systemctl --user show-environment >/dev/null 2>&1; then
        printf 'No systemd user manager; start the scheduler with: vendetta schedule start\n'
        return 0
    fi
    if [[ ! -e "$unit" ]]; then
        mkdir -p -- "$unit_dir"
        awk -v line="Environment=\"PATH=${PATH//%/%%}\"" \
            '/^# Provider executables/ { print line; skip = 1; next } skip && /^#/ { next } { skip = 0; print }' \
            "$template" >"$unit"
    fi
    systemctl --user daemon-reload
    systemctl --user enable vendetta-schedule.service >/dev/null
    # Stop a worker started outside the service so the unit can own the lock.
    "$HOME/.local/bin/vendetta" schedule stop >/dev/null || true
    systemctl --user restart vendetta-schedule.service
    printf 'Restarted vendetta-schedule.service on the installed binary.\n'
)

# On macOS, launchd keeps a worker running from login on the installed binary,
# with the installer's PATH for provider executables. The running worker stops
# through its own command first, as systemd's ExecStop does.
install_launch_agent() (
    set -euo pipefail
    local name="$1" agents="$HOME/Library/LaunchAgents" domain
    local label="dev.vendetta.$name"
    local plist="$agents/$label.plist" binary="$HOME/.local/bin/vendetta"
    domain="gui/$(id -u)"
    xml() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' <<<"$1"; }
    mkdir -p -- "$agents"
    cat >"$plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>$label</string>
    <key>ProgramArguments</key>
    <array><string>$(xml "$binary")</string><string>$name</string><string>run</string></array>
    <key>EnvironmentVariables</key>
    <dict><key>PATH</key><string>$(xml "$PATH")</string></dict>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>ThrottleInterval</key><integer>5</integer>
    <!-- Its plugins have 20 s to end. -->
    <key>ExitTimeOut</key><integer>35</integer>
    <!-- Agents and tmux servers the worker started outlive it. -->
    <key>AbandonProcessGroup</key><true/>
</dict>
</plist>
PLIST
    "$binary" "$name" stop >/dev/null 2>&1 || true
    launchctl bootout "$domain/$label" >/dev/null 2>&1 || true
    # bootout returns before the job is gone, which may take its ExitTimeOut; a bootstrap then
    # fails with 5 (Input/output error).
    local tries
    for tries in $(seq 400); do
        launchctl print "$domain/$label" >/dev/null 2>&1 || break
        sleep 0.1
    done
    # `|| exit`: set -e does not count in a caller's && or || list, as host.sh's.
    launchctl bootstrap "$domain" "$plist" || { sleep 1; launchctl bootstrap "$domain" "$plist" || exit 1; }
    printf 'Started %s on the installed binary.\n' "$label"
)

# Whether `folder`, by its real place, is in a git work tree.
in_git_tree() {
    local folder
    folder="$(cd -P -- "$1" 2>/dev/null && pwd -P)" || return 1
    while [[ "$folder" != / ]]; do
        [[ -e "$folder/.git" ]] && return 0
        folder="$(dirname -- "$folder")"
    done
    return 1
}

# Vendetta's own skills come from its library now. Only what is unmistakably Vendetta's
# goes: the links in ~/.claude/skills and ~/.codex/skills named for its skills that point
# at the same names under ~/.agents/skills, and the old skill file in the Mod's
# ~/.claude/skills/vendetta folder; the folder itself goes only with `whole` (uninstall),
# since an install keeps the Mod running until `vendetta install claude` refreshes it.
# Nothing under ~/.agents, and nothing in a git work tree.
remove_old_skills() (
    set -euo pipefail
    local skill link folder
    local claude="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
    for skill in vendetta vendetta-teams vendetta-pages vendetta-alerts; do
        for link in "$claude/skills/$skill" "$HOME/.codex/skills/$skill"; do
            if [[ -L "$link" && "$(readlink -- "$link")" == "$HOME/.agents/skills/$skill" ]] \
                && ! in_git_tree "$(dirname -- "$link")"; then
                rm -f -- "$link"
            fi
        done
    done
    folder="$claude/skills/vendetta"
    if [[ -d "$folder" && ! -L "$folder" ]] && ! in_git_tree "$folder"; then
        if [[ "${1-}" == whole ]] && grep -qx '  "name": "vendetta",' "$folder/.claude-plugin/plugin.json" 2>/dev/null; then
            rm -rf -- "${folder:?}"
        elif grep -qx 'name: vendetta' "$folder/SKILL.md" 2>/dev/null; then
            if [[ "${1-}" == whole ]]; then
                rm -rf -- "${folder:?}"
            else
                rm -f -- "$folder/SKILL.md"
            fi
        fi
    fi
)

# A clicked vendetta:// link opens its agent, unless another handler has the scheme.
install_url_handler() (
    set -euo pipefail
    local binary="$1" desktop=vendetta-open.desktop current
    local applications="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    if ! command -v xdg-mime >/dev/null 2>&1; then
        printf 'xdg-mime not found; vendetta:// links will not open agents.\n'
        return 0
    fi
    current="$(xdg-mime query default x-scheme-handler/vendetta 2>/dev/null || true)"
    if [[ -n "$current" && "$current" != "$desktop" ]]; then
        return 0
    fi
    mkdir -p -- "$applications"
    printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=Vendetta' \
        'Comment=Open the agent a Vendetta link names' "Exec=\"$binary\" open %u" \
        'NoDisplay=true' 'MimeType=x-scheme-handler/vendetta;' >"$applications/$desktop"
    xdg-mime default "$desktop" x-scheme-handler/vendetta
)

# What building the web client from SOURCE (web/) lacks, one per line: nothing when it builds.
web_missing() (
    set -uo pipefail
    local source="$1" want have
    command -v bun >/dev/null 2>&1 || printf 'Bun: https://bun.sh\n'
    want="$(sed -n 's/^wasm-bindgen = { version = "=\([^"]*\)".*/\1/p' "$source/../crates/kit/Cargo.toml" 2>/dev/null)"
    have=""
    # Any wasm-bindgen of that version on PATH or in cargo's bin folder, as web/scripts/kit.sh picks it.
    local dir version
    while IFS= read -r dir; do
        [[ -x "$dir/wasm-bindgen" ]] || continue
        version="$("$dir/wasm-bindgen" --version 2>/dev/null | cut -d' ' -f2)"
        if [[ -n "$version" && ( -z "$want" || "$version" == "$want" ) ]]; then
            have="$version"
            break
        fi
    done < <(tr : '\n' <<<"$PATH"; printf '%s\n' "${CARGO_HOME:-$HOME/.cargo}/bin")
    if [[ -z "$have" ]]; then
        printf 'wasm-bindgen %s: cargo install wasm-bindgen-cli --version %s --locked\n' "${want:-}" "${want:-}"
    fi
    # The compiler that builds says so, a rustup's or the system's: both may be here.
    local rustc="${RUSTC:-rustc}" sysroot toolchains
    sysroot="$("$rustc" --print sysroot 2>/dev/null)" || sysroot=""
    if [[ ! -d "$sysroot/lib/rustlib/wasm32-unknown-unknown" ]]; then
        # Both resolved, as rustc gives it: ~/.rustup may be a link. A toolchain linked into
        # rustup resolves elsewhere, and takes no targets from it.
        toolchains="$(cd -P "${RUSTUP_HOME:-$HOME/.rustup}/toolchains" 2>/dev/null && pwd)" || toolchains=""
        if [[ -n "$toolchains" && "$sysroot" == "$toolchains"/* ]] && command -v rustup >/dev/null; then
            printf 'the wasm32 target: rustup target add --toolchain %s wasm32-unknown-unknown\n' "${sysroot##*/}"
        else
            printf 'the wasm32-unknown-unknown target of %s: from where that Rust came, or use one from https://rustup.rs\n' \
                "$(command -v "$rustc" || printf rustc)"
        fi
    fi
)

# Build the web client and swap it into the folder the app endpoint serves.
# Without its tools it is skipped, said in NOTES (a file) when set; the native app and
# Telegram still work.
install_web() (
    set -euo pipefail
    local source="$1" destination="${XDG_DATA_HOME:-$HOME/.local/share}/vendetta/web" staging missing
    # A release kit holds the client built; a checkout builds it.
    if [[ -f "$source/package.json" ]]; then
    missing="$(web_missing "$source")"
    if [[ -n "$missing" ]]; then
        if [[ -n "${NOTES:-}" ]]; then
            printf 'The web client was not built. Install, then rerun install.sh:\n%s\n' \
                "$(sed 's/^/  - /' <<<"$missing")" >>"$NOTES"
        else
            printf 'Skipping the web client; it needs:\n%s\n' "$(sed 's/^/  - /' <<<"$missing")"
        fi
        return 0
    fi
    build_web "$source"
    fi
    mkdir -p -- "$(dirname -- "$destination")"
    staging="$(mktemp -d -- "${destination}.tmp.XXXXXXXX")"
    trap 'rm -rf -- "$staging"' EXIT
    cp -R -- "$source/dist/." "$staging/"
    chmod -R u=rwX,go=rX "$staging"
    # Each rename's target is gone first, so mv never moves into a directory.
    rm -rf -- "${destination}.old"
    if [[ -d "$destination" ]]; then
        mv -- "$destination" "${destination}.old"
        mv -- "$staging" "$destination"
        rm -rf -- "${destination}.old"
    else
        mv -- "$staging" "$destination"
    fi
)

build_web() (
    cd -- "$1" && bun install --frozen-lockfile --ignore-scripts >/dev/null && bun run build >/dev/null
)

# Before a cargo build of PACKAGES: with vendetta-web among them, builds the web client in this
# checkout and names it for crates/web/build.rs to pack.
web_to_pack() {
    [[ " $* " == *" vendetta-web "* ]] || return 0
    local missing
    missing="$(web_missing web)"
    if [[ -n "$missing" ]]; then
        printf 'vendetta-web holds the web client, which needs:\n%s\n' "$(sed 's/^/  - /' <<<"$missing")" >&2
        return 1
    fi
    build_web web || return 1
    export VENDETTA_WEB_DIST="$PWD/web/dist"
}

# The official apps (docs/marketplace.md) beside the web client; the owner's own,
# in `marketplace/local`, stay.
install_marketplace() (
    set -euo pipefail
    local source="$1" destination="${XDG_DATA_HOME:-$HOME/.local/share}/vendetta/marketplace/vendetta" staging
    mkdir -p -- "$(dirname -- "$destination")"
    staging="$(mktemp -d -- "${destination}.tmp.XXXXXXXX")"
    trap 'rm -rf -- "$staging"' EXIT
    cp -R -- "$source/." "$staging/"
    chmod -R u=rwX,go=rX "$staging"
    rm -rf -- "${destination}.old"
    if [[ -d "$destination" ]]; then
        mv -- "$destination" "${destination}.old"
        mv -- "$staging" "$destination"
        rm -rf -- "${destination}.old"
    else
        mv -- "$staging" "$destination"
    fi
)

# The groups of LIST (integrations/plugins.txt), one per line: NAME DEFAULT LABEL.
plugin_groups() {
    awk '$1 == "group" { name = $2; mode = $3; $1 = $2 = $3 = ""; sub(/^ +/, ""); print name, mode, $0 }' "$1"
}

# The lines under GROUP in LIST: `needs`, `bin`, and `data`.
group_lines() {
    awk -v group="$2" '$1 == "group" { inside = ($2 == group); next } inside && NF && $1 !~ /^#/' "$1"
}

# The group of LIST named NAME, or holding plugin NAME (`vendetta-NAME`, or that binary);
# nothing when none.
group_of() {
    awk -v name="$2" '$1 == "group" { group = $2; if (group == name) { print group; exit } }
        $1 == "bin" && ($2 == name || $2 == "vendetta-" name) { print group; exit }' "$1"
}

# Whether a `when=` condition of LIST holds here.
condition_holds() {
    case "$1" in
        layer-shell)
            [[ "$(uname -s)" != Darwin ]] || return 1
            if [[ -n "${VENDETTA_RELEASE:-}" ]]; then
                release_layer_shell
            else
                pkg-config --exists gtk4 gtk4-layer-shell-0 2>/dev/null
            fi
            ;;
        hud) [[ "$(uname -s)" == Darwin ]] || condition_holds layer-shell ;;
        *) return 1 ;;
    esac
}

# Whether this Linux runs a release's HUD, built on Fedora 43: GTK 4.20, gtk4-layer-shell
# 1.3, and glibc 2.42, or newer. Keep in step with `release_layer_shell` in
# src/plugins/install/first_party.rs.
release_layer_shell() {
    local gtk shell libc
    gtk="$(library_version libgtk-4.so.1)" && shell="$(library_version libgtk4-layer-shell.so.0)" \
        || return 1
    libc="$(getconf GNU_LIBC_VERSION 2>/dev/null)" || return 1
    # libgtk-4.so.1.2000.4 is GTK 4.20.4.
    version_at_least "${gtk#1.}" 2000 && version_at_least "$shell" 1.3 \
        && version_at_least "${libc#glibc }" 2.42
}

# The version a shared library's file names, as libgtk4-layer-shell.so.0 -> .so.1.3.0 gives 1.3.0.
library_version() {
    local folder path
    for folder in /usr/lib64 "/usr/lib/$(uname -m)-linux-gnu" /usr/lib /lib64 "/lib/$(uname -m)-linux-gnu"; do
        [[ -e "$folder/$1" ]] || continue
        path="$(readlink -f -- "$folder/$1")"
        printf '%s\n' "${path##*.so.}"
        return 0
    done
    return 1
}

# Whether dotted version $1 is $2 or newer.
version_at_least() {
    [[ "$1" =~ ^[0-9]+(\.[0-9]+)*$ ]] && [[ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | head -n1)" == "$2" ]]
}

# Whether a `detect` group is found here: tmux on PATH, or the installer running inside Kitty.
detected() {
    case "$1" in
        tmux) command -v tmux >/dev/null 2>&1 ;;
        kitty) [[ -n "${KITTY_WINDOW_ID:-}" || "${TERM:-}" == xterm-kitty ]] ;;
        *) return 1 ;;
    esac
}

# The groups asked for by default, comma-separated: `on` ones, and `detect` ones found here.
default_plugins() {
    local name default label chosen=()
    while read -r name default label; do
        case "$default" in
            on) chosen+=("$name") ;;
            detect) detected "$name" && chosen+=("$name") ;;
        esac
    done < <(plugin_groups "$1")
    (IFS=,; printf '%s\n' "${chosen[*]}")
}

# The groups with a binary in BIN already, comma-separated: what an install made before it
# saved its choice.
present_plugins() {
    local list="$1" bin="$2" name default label kind entry chosen=()
    while read -r name default label; do
        [[ "$default" == always ]] && continue
        while read -r kind entry _; do
            if [[ "$kind" == bin && -e "$bin/$entry" ]]; then
                chosen+=("$name")
                break
            fi
        done < <(group_lines "$list" "$name")
    done < <(plugin_groups "$list")
    (IFS=,; printf '%s\n' "${chosen[*]-}")
}

# Every group but the core, comma-separated.
all_plugins() {
    local name default label chosen=()
    while read -r name default label; do
        [[ "$default" == always ]] || chosen+=("$name")
    done < <(plugin_groups "$1")
    (IFS=,; printf '%s\n' "${chosen[*]}")
}

# CHOSEN (comma-separated groups or plugin names) as groups in LIST's order, with every group
# one of them needs added, each said on stderr. An unknown name fails.
resolve_plugins() (
    set -euo pipefail
    # ${list[@]+...}: macOS's bash 3.2 calls an empty list unset.
    local list="$1" chosen=() word group name default label kind needed added=1
    IFS=, read -r -a words <<<"${2// /}"
    for word in ${words[@]+"${words[@]}"}; do
        [[ -z "$word" || "$word" == core || "$word" == none ]] && continue
        group="$(group_of "$list" "$word")"
        if [[ -z "$group" ]]; then
            printf 'No plugin %s; there are: %s\n' "$word" "$(all_plugins "$list" | sed 's/,/, /g')" >&2
            return 1
        fi
        [[ " ${chosen[*]-} " == *" $group "* ]] || chosen+=("$group")
    done
    while [[ -n "$added" ]]; do
        added=""
        for group in ${chosen[@]+"${chosen[@]}"}; do
            while read -r kind needed _; do
                [[ "$kind" == needs ]] || continue
                if [[ " ${chosen[*]} " != *" $needed "* ]]; then
                    chosen+=("$needed")
                    added=1
                    printf 'Adding %s: %s needs it.\n' "$needed" "$group" >&2
                fi
            done < <(group_lines "$list" "$group")
        done
    done
    local ordered=()
    while read -r name default label; do
        [[ " ${chosen[*]-} " == *" $name "* ]] && ordered+=("$name")
    done < <(plugin_groups "$list")
    (IFS=,; printf '%s\n' "${ordered[*]-}")
)

# Asks which groups to build, starting from CHOSEN (comma-separated); prints the choice. The
# list goes to stderr; Enter accepts it.
pick_plugins() (
    set -euo pipefail
    local list="$1" names=() labels=() needs=() on=() name default label kind needed index answer word found
    while read -r name default label; do
        [[ "$default" == always ]] && continue
        names+=("$name") labels+=("$label")
        needed=""
        while read -r kind word _; do
            [[ "$kind" == needs ]] && needed+="${needed:+, }$word"
        done < <(group_lines "$list" "$name")
        needs+=("$needed")
        if [[ ",$2," == *",$name,"* ]]; then on+=(1); else on+=(""); fi
    done < <(plugin_groups "$list")
    while true; do
        printf '\nPlugins to install:\n' >&2
        for index in "${!names[@]}"; do
            printf '  %2d [%s] %-13s %s%s\n' "$((index + 1))" "${on[index]:+x}${on[index]:- }" "${names[index]}" \
                "${labels[index]}" "${needs[index]:+ (adds ${needs[index]})}" >&2
        done
        printf 'Enter installs these. Type numbers or names to switch them, or all, none: ' >&2
        IFS= read -r answer || answer=""
        [[ -z "${answer// /}" ]] && break
        for word in ${answer//,/ }; do
            found=""
            for index in "${!names[@]}"; do
                if [[ "$word" == all ]]; then
                    on[index]=1 found=1
                elif [[ "$word" == none ]]; then
                    on[index]="" found=1
                elif [[ "$word" == "$((index + 1))" || "$word" == "${names[index]}" ]]; then
                    if [[ -n "${on[index]}" ]]; then on[index]=""; else on[index]=1; fi
                    found=1
                fi
            done
            [[ -n "$found" ]] || printf 'No plugin %s\n' "$word" >&2
        done
    done
    local chosen=()
    for index in "${!names[@]}"; do
        [[ -n "${on[index]}" ]] && chosen+=("${names[index]}")
    done
    (IFS=,; printf '%s\n' "${chosen[*]-}")
)

# What GROUPS (comma-separated, the core always) put on this host, one per line: `bin NAME
# PACKAGE` for each binary whose condition holds, `skip GROUP NAME` for one whose does not,
# and `data PATH`.
# Its loops read what has ended: a Mac's bash 3.2 loses a line it prints while a child ends.
plugin_entries() {
    local list="$1" name default label kind entry rest package condition word
    while read -r name default label; do
        [[ "$default" == always || ",$2," == *",$name,"* ]] || continue
        while read -r kind entry rest; do
            case "$kind" in
                bin)
                    package="$entry" condition=""
                    for word in $rest; do
                        case "$word" in
                            when=*) condition="${word#when=}" ;;
                            *) package="$word" ;;
                        esac
                    done
                    if [[ -z "$condition" ]] || condition_holds "$condition"; then
                        printf 'bin %s %s\n' "$entry" "$package"
                    else
                        printf 'skip %s %s\n' "$name" "$entry"
                    fi
                    ;;
                data) printf 'data %s\n' "$entry" ;;
            esac
        done <<<"$(group_lines "$list" "$name")"
    done <<<"$(plugin_groups "$list")"
}

# The programs the core and GROUPS (comma-separated) of LIST run, each once: `PROGRAM
# [MANAGER=PACKAGE ...]`, as their `runs` lines say.
runtime_programs() {
    local list="$1" name default label kind entry rest
    while read -r name default label; do
        [[ "$default" == always || ",$2," == *",$name,"* ]] || continue
        while read -r kind entry rest; do
            [[ "$kind" == runs ]] && printf '%s %s\n' "$entry" "$rest"
        done <<<"$(group_lines "$list" "$name")"
    done <<<"$(plugin_groups "$list")" | awk '!seen[$1]++'
}

# What is wrong with PROGRAM here, if anything: missing, or ffmpeg without its fd protocol.
program_problem() {
    command -v "$1" >/dev/null 2>&1 || { printf 'is not installed\n'; return; }
    if [[ "$1" == ffmpeg ]] && ! ffmpeg -hide_banner -protocols </dev/null 2>/dev/null \
        | awk '/^Input:/ { i = 1; next } /^Output:/ { i = 0 } i && $1 == "fd" { f = 1 } END { exit !f }'; then
        printf 'lacks the fd protocol (ffmpeg 6.0 or newer has it)\n'
    fi
}

# On a Mac whose shell profile has not put Homebrew on PATH (an agent's shell, say), puts it
# there, for what this installs and for the PATH the launchd agents keep.
find_homebrew() {
    local prefix="${HOMEBREW_PREFIX:-/opt/homebrew}"
    if [[ "$(uname -s)" == Darwin && -x "$prefix/bin/brew" ]] && ! command -v brew >/dev/null 2>&1; then
        export PATH="$prefix/bin:$prefix/sbin:$PATH"
    fi
}

# The package manager here, as `runs` lines key packages: apt, pacman, dnf, or brew; nothing
# when there is none, which is no failure: `set -e` would end the install without a word.
package_manager() {
    local program key
    for program in apt-get:apt pacman:pacman dnf:dnf brew:brew; do
        key="${program#*:}" program="${program%%:*}"
        command -v "$program" >/dev/null 2>&1 && { printf '%s\n' "$key"; return; }
    done
    return 0
}

# The command that installs PACKAGES with MANAGER, as one line; with RUN set, the one
# install.sh runs: as root without sudo, apt's index refreshed first, nothing asked.
install_command() {
    local manager="$1" sudo="sudo " run="${RUN:-}"; shift
    [[ -n "$run" && "$(id -u)" == 0 ]] && sudo=""
    case "$manager" in
        apt) printf '%s%sapt-get install -y %s\n' "${run:+${sudo}apt-get update && }" "$sudo" "$*" ;;
        pacman) printf '%spacman -S --needed%s %s\n' "$sudo" "${run:+ --noconfirm}" "$*" ;;
        dnf) printf '%sdnf install -y %s\n' "$sudo" "$*" ;;
        brew) printf 'brew install %s\n' "$*" ;;
        *) printf 'install %s with your package manager\n' "$*" ;;
    esac
}

# Puts in place the programs the core and GROUPS (comma-separated) of LIST run, through
# the package manager when there is one; fails naming each still unusable and how to
# install it.
install_runtime() (
    set -uo pipefail
    local list="$1" manager program rest word package problem missing=() packages=() command
    manager="$(package_manager)"
    while read -r program rest; do
        [[ -n "$(program_problem "$program")" ]] || continue
        package="$program"
        for word in $rest; do
            [[ -n "$manager" && "$word" == "$manager="* ]] && package="${word#*=}"
        done
        missing+=("$program") packages+=("$package")
    done < <(runtime_programs "$list" "$2")
    [[ ${#missing[@]} -eq 0 ]] && return 0
    if [[ -n "$manager" ]] && { [[ "$manager" == brew || "$(id -u)" == 0 ]] || command -v sudo >/dev/null 2>&1; }; then
        command="$(RUN=1 install_command "$manager" "${packages[@]}")"
        printf 'Installing what Vendetta runs: %s\n' "$command"
        bash -c "$command" </dev/null || true
    fi
    local unusable=() index
    for index in "${!missing[@]}"; do
        problem="$(program_problem "${missing[index]}")"
        [[ -n "$problem" ]] && unusable+=("  - ${missing[index]} $problem: $(install_command "$manager" "${packages[index]}")")
    done
    [[ ${#unusable[@]} -eq 0 ]] && return 0
    printf 'Vendetta needs these on %s; install them, then run install.sh again:\n' "$(uname -n)" >&2
    printf '%s\n' "${unusable[@]}" >&2
    return 1
)

# Puts the binaries of cargo PACKAGES where install_binaries takes them, and prints that folder:
# built here. A prebuilt release could be fetched here instead.
# The Rust target this host runs, which names a release's archives; fails on a host
# no release is built for.
release_target() {
    case "$(uname -s)/$(uname -m)" in
        Linux/x86_64) printf 'x86_64-unknown-linux-gnu\n' ;;
        Linux/aarch64 | Linux/arm64) printf 'aarch64-unknown-linux-gnu\n' ;;
        Darwin/arm64) printf 'aarch64-apple-darwin\n' ;;
        *)
            printf 'No prebuilt release for %s on %s: install from source (https://docs.vendetta.sh/start/install/)\n' \
                "$(uname -m)" "$(uname -s)" >&2
            return 1
            ;;
    esac
}

# Where release TAG's files are: VENDETTA_RELEASE_URL, else its GitHub release.
release_url() {
    printf '%s\n' "${VENDETTA_RELEASE_URL:-https://github.com/vendetta-corp/vendetta/releases/download/$1}"
}

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum -- "$1" | cut -d' ' -f1
    else
        shasum -a 256 -- "$1" | cut -d' ' -f1
    fi
}

# Downloads the binaries of each GROUP in release TAG for this host into one new folder,
# which it prints: the core from vendetta-core-TARGET.tar.gz, the rest from their folders in
# vendetta-plugins-TARGET.tar.gz (scripts/release/pack.sh), each archive checked against the
# release's SHA256SUMS. A group the release has nothing of for this host is passed over.
download_binaries() (
    set -euo pipefail
    local tag="$1" target url folder group plugins=() unpacked
    shift
    target="$(release_target)"
    url="$(release_url "$tag")"
    folder="$(mktemp -d "${TMPDIR:-/tmp}/vendetta-release.XXXXXXXX")"
    curl -fsSL --retry 3 -o "$folder/SHA256SUMS" "$url/SHA256SUMS"
    for group in "$@"; do
        if [[ "$group" == core ]]; then
            release_archive "$url" "$folder" "vendetta-core-$target.tar.gz" "$folder"
        else
            plugins+=("$group")
        fi
    done
    if [[ ${#plugins[@]} -gt 0 ]]; then
        unpacked="$folder/plugins"
        mkdir -- "$unpacked"
        release_archive "$url" "$folder" "vendetta-plugins-$target.tar.gz" "$unpacked"
        for group in "${plugins[@]}"; do
            [[ -d "$unpacked/$group" ]] || continue
            mv -- "$unpacked/$group"/* "$folder/"
        done
        rm -rf -- "$unpacked"
    fi
    rm -f -- "$folder/SHA256SUMS"
    printf '%s\n' "$folder"
)

# Downloads release archive FILE from URL beside FOLDER's SHA256SUMS, checks it, and unpacks
# it into INTO; one SHA256SUMS does not list is passed over.
release_archive() {
    local url="$1" folder="$2" file="$3" into="$4" want have
    want="$(awk -v file="$file" '$2 == file || $2 == "*" file { print $1 }' "$folder/SHA256SUMS")"
    [[ -n "$want" ]] || return 0
    printf 'Downloading %s\n' "$file" >&2
    curl -fsSL --retry 3 -o "$folder/$file" "$url/$file"
    have="$(sha256_of "$folder/$file")"
    if [[ "$have" != "$want" ]]; then
        printf '%s does not match the release'"'"'s SHA256SUMS\n' "$file" >&2
        return 1
    fi
    tar -xzf "$folder/$file" -C "$into"
    rm -f -- "$folder/$file"
}

obtain_binaries() (
    set -euo pipefail
    local package args=()
    for package in "$@"; do
        args+=(-p "$package")
    done
    web_to_pack "$@"
    cargo build --release --locked "${args[@]}" >&2
    release_dir
)

# Removes from BIN and the data folder what the groups of LIST not in CHOSEN put there; their
# tables stay in the config. Says what it removed.
remove_unchosen() (
    set -euo pipefail
    local list="$1" bin="$2" chosen="$3" data="${XDG_DATA_HOME:-$HOME/.local/share}/vendetta"
    local name default label kind entry removed=()
    while read -r name default label; do
        [[ "$default" == always || ",$chosen," == *",$name,"* ]] && continue
        local gone=""
        while read -r kind entry _; do
            case "$kind" in
                bin) [[ -e "$bin/$entry" ]] && rm -f -- "$bin/$entry" && gone=1 ;;
                data) [[ -e "$data/$entry" ]] && rm -rf -- "${data:?}/$entry" && gone=1 ;;
            esac
        done < <(group_lines "$list" "$name")
        [[ -n "$gone" ]] && removed+=("$name")
    done < <(plugin_groups "$list")
    if [[ ${#removed[@]} -gt 0 ]]; then
        printf 'Removed %s; their settings stay in your config.\n' "$(IFS=,; printf '%s' "${removed[*]}" | sed 's/,/, /g')"
    fi
)

# The file that keeps what an install chose and where it was built from, which a rerun and
# `vendetta plugin install` read.
install_record() {
    printf '%s/vendetta/install.toml\n' "${XDG_CONFIG_HOME:-$HOME/.config}"
}

# KEY's string in the install record FILE; nothing when absent. A line in another form fails: read as
# nothing, `plugins` would remove them all.
record_value() {
    [[ -f "$1" ]] || return 0
    local line
    line="$(grep -E "^[[:space:]]*$2[[:space:]]*=" "$1" | head -n 1)" || true
    [[ -n "$line" ]] || return 0
    if ! grep -qE "^$2 = \"([^\"\\]|\\\\.)*\"\$" <<<"$line"; then
        printf '%s: cannot read "%s". Write it as %s = "...", with nothing after it.\n' "$1" "$line" "$2" >&2
        return 1
    fi
    line="${line#*\"}"
    sed 's/\\"/"/g; s/\\\\/\\/g' <<<"${line%\"}"
}

# Writes the install record FILE: the groups chosen, and the checkout and commit built from,
# or the release kit and its tag.
save_record() (
    set -euo pipefail
    local file="$1" temporary
    quote() { local text="${1//\\/\\\\}"; printf '"%s"' "${text//\"/\\\"}"; }
    mkdir -p -- "$(dirname -- "$file")"
    temporary="$(mktemp -- "$file.tmp.XXXXXXXX")"
    {
        printf '# What install.sh built, which a rerun builds again; `vendetta plugin install` and\n'
        printf '# `remove` change `plugins`, and build from `source` while it is at `revision`.\n'
        printf 'plugins = %s\n' "$(quote "$2")"
        printf 'source = %s\n' "$(quote "$3")"
        [[ -n "${4:-}" ]] && printf 'revision = %s\n' "$(quote "$4")"
        [[ -n "${5:-}" ]] && printf 'release = %s\n' "$(quote "$5")"
        true
    } >"$temporary"
    mv -f -- "$temporary" "$file"
)

# On Linux, offers to run the worker as its systemd user unit, now and at each login: ASK is
# `ask` (at a terminal), `yes`, or `no`. A unit already enabled is left running.
offer_worker_service() (
    set -euo pipefail
    local ask="$1" binary="$HOME/.local/bin/vendetta" answer
    # Without the service, the worker still runs: started here for this session.
    start_now() {
        if "$binary" notify start >/dev/null 2>&1; then
            printf 'Started the worker for this session; after a reboot: vendetta notify start\n'
        else
            printf 'The worker did not start; run: vendetta notify start\n'
        fi
    }
    if ! command -v systemctl >/dev/null 2>&1 || ! systemctl --user show-environment >/dev/null 2>&1; then
        start_now
        return 0
    fi
    if [[ "$(systemctl --user is-enabled vendetta-notify.service 2>/dev/null)" == enabled ]]; then
        printf 'The worker runs as vendetta-notify.service. To run this build: systemctl --user restart vendetta-notify\n'
        return 0
    fi
    if [[ "$ask" == ask ]]; then
        printf 'Start the worker at each login, as vendetta-notify.service? [Y/n] '
        IFS= read -r answer || answer=n
        [[ -z "$answer" || "$answer" == [Yy]* ]] && ask=yes || ask=no
    fi
    if [[ "$ask" != yes ]]; then
        start_now
        return 0
    fi
    # A worker `vendetta notify start` began stops, so the unit can own the lock.
    "$binary" notify stop >/dev/null 2>&1 || true
    systemctl --user daemon-reload
    systemctl --user enable --now vendetta-notify.service >/dev/null
    printf 'Started vendetta-notify.service; it runs at each login.\n'
)

# Deletes the folders whole, the shared library's read-only ones in them too, which rm alone
# can't empty. Files keep their modes: some are hard links to files elsewhere.
remove_whole() {
    local folder
    for folder in "$@"; do
        [[ -d "$folder" && ! -L "$folder" ]] || continue
        find "$folder" -type d -exec chmod u+rwx {} + || true
    done
    # One rm: a folder it can't delete doesn't keep the others.
    rm -rf -- "$@"
}

# Takes out everything an install placed: the providers' integrations, the services, the
# vendetta:// handler, the skills, the binaries, and the web client and apps. Your config,
# chats, and state stay unless PURGE is set. Asks first unless YES is set.
uninstall() (
    set -euo pipefail
    local purge="$1" yes="$2" bin="$HOME/.local/bin" system
    local config="${XDG_CONFIG_HOME:-$HOME/.config}/vendetta"
    local data="${XDG_DATA_HOME:-$HOME/.local/share}/vendetta"
    local state="${XDG_STATE_HOME:-$HOME/.local/state}/vendetta"
    local cache="${XDG_CACHE_HOME:-$HOME/.cache}/vendetta"
    system="$(uname -s)"
    if [[ -z "$yes" ]]; then
        if [[ -n "$purge" ]]; then
            printf 'Remove Vendetta, and delete your config, chats, and state (%s, %s, %s)? [y/N] ' "$config" "$data" "$state"
        else
            printf 'Remove Vendetta? Your config, chats, and state stay. [y/N] '
        fi
        local answer=""
        read -r answer || true
        [[ "$answer" == [yY]* ]] || { printf 'Not removed.\n'; return 1; }
    fi
    # The worker first, so nothing restarts what goes.
    if [[ -x "$bin/vendetta" ]]; then
        "$bin/vendetta" notify stop >/dev/null 2>&1 || true
        "$bin/vendetta" schedule stop >/dev/null 2>&1 || true
    fi
    local name
    if [[ "$system" == Darwin ]]; then
        for name in notify schedule coordinator web auth-broker; do
            launchctl bootout "gui/$(id -u)/dev.vendetta.$name" >/dev/null 2>&1 || true
            rm -f -- "$HOME/Library/LaunchAgents/dev.vendetta.$name.plist"
        done
    else
        local units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user" reload=""
        for name in notify schedule coordinator web auth-broker; do
            if command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
                systemctl --user disable --now "vendetta-$name.service" >/dev/null 2>&1 || true
                reload=1
            fi
            rm -f -- "$units/vendetta-$name.service"
        done
        [[ -z "$reload" ]] || systemctl --user daemon-reload
        local applications="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
        rm -f -- "$applications/vendetta-open.desktop"
    fi
    # Each provider's hooks, extension, or Mod; the provider's own settings stay.
    local id
    for id in claude codex omp opencode agy; do
        [[ -x "$bin/vendetta-harness-$id" ]] || continue
        "$bin/vendetta-harness-$id" uninstall || printf 'Could not remove the %s integration: vendetta-harness-%s uninstall\n' "$id" "$id" >&2
    done
    remove_old_skills whole
    # Every binary an install puts beside vendetta, then vendetta.
    local kind entry rest
    while read -r kind entry rest; do
        [[ "$kind" == bin && "$entry" != vendetta ]] || continue
        rm -f -- "$bin/$entry"
    done <integrations/binaries.txt
    remove_gone integrations/binaries.txt "$bin"
    rm -f -- "$bin/vendetta"
    # The `vt` shortcut, when it is the one install made.
    if [[ -L "$bin/vt" && "$(readlink -- "$bin/vt")" == vendetta ]]; then
        rm -f -- "$bin/vt"
    fi
    # The release kit too, this script's folder when installed from one: bash has it open.
    rm -rf -- "${data:?}/web" "${data:?}/marketplace/vendetta" "${data:?}/kit"
    rm -f -- "$config/install.toml"
    if [[ -n "$purge" ]]; then
        remove_whole "${config:?}" "${data:?}" "${state:?}" "${cache:?}"
        printf 'Removed Vendetta and its config, chats, and state.\n'
    else
        printf 'Removed Vendetta. Your config (%s) and chats and state (%s, %s) stay; bash install.sh --uninstall --purge deletes them.\n' \
            "$config" "$data" "$state"
    fi
    printf 'Agents that were running keep running until you stop them.\n'
)

usage() {
    printf '%s\n' 'Usage: install.sh [--plugins a,b,c | --all] [--yes]' \
        '       install.sh --uninstall [--purge] [--yes]' \
        '  --release TAG   install release TAG'"'"'s archives (what vendetta.sh/install.sh runs)' \
        '  --plugins LIST  install exactly these plugin groups (and what they need)' \
        '  --all           install every plugin group' \
        '  --yes           take the defaults without asking' \
        '  --uninstall     remove Vendetta: services, binaries, and each provider'"'"'s integration' \
        '  --purge         with --uninstall, delete your config, chats, and state too' \
        'At a terminal it asks which plugins to install; a rerun starts from the last choice.'
}

main() {
    set -euo pipefail
    local project_dir config_path plugins="" all="" yes="" asked="" remove="" purge="" tag=""
    while [[ $# -gt 0 ]]; do
        case "$1" in
            --plugins) [[ $# -ge 2 ]] || { usage >&2; return 2; }; plugins="$2" asked=1; shift 2 ;;
            --plugins=*) plugins="${1#--plugins=}" asked=1; shift ;;
            --all) all=1; shift ;;
            --yes|-y) yes=1; shift ;;
            --uninstall) remove=1; shift ;;
            --release) [[ $# -ge 2 ]] || { usage >&2; return 2; }; tag="$2"; shift 2 ;;
            --purge) purge=1; shift ;;
            -h|--help) usage; return 0 ;;
            *) printf 'Unknown option %s\n' "$1" >&2; usage >&2; return 2 ;;
        esac
    done
    project_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
    cd "$project_dir"
    if [[ -n "$purge" && -z "$remove" ]]; then
        printf -- '--purge goes with --uninstall\n' >&2
        return 2
    fi
    if [[ -n "$remove" ]]; then
        uninstall "$purge" "$yes"
        return
    fi
    find_homebrew
    # From a release: its archives in place of a build.
    if [[ -n "$tag" ]]; then
        export VENDETTA_RELEASE="$tag"
        release_target >/dev/null
    fi
    local groups=integrations/plugins.txt bin="$HOME/.local/bin" record
    record="$(install_record)"
    local interactive=""
    [[ -t 0 && -t 1 && -z "$yes" ]] && interactive=1
    # What to install: as asked, else the last choice, else what an earlier install holds and the defaults.
    local chosen
    if [[ -n "$all" ]]; then
        chosen="$(all_plugins "$groups")"
    elif [[ -n "$asked" ]]; then
        chosen="$plugins"
    elif [[ -f "$record" ]] && grep -qE '^[[:space:]]*plugins[[:space:]]*=' "$record"; then
        chosen="$(record_value "$record" plugins)" || return 1
    else
        chosen="$(default_plugins "$groups")"
        if [[ -e "$bin/vendetta" ]]; then
            chosen="$chosen,$(present_plugins "$groups" "$bin")"
        fi
    fi
    chosen="$(resolve_plugins "$groups" "$chosen")"
    if [[ -n "$interactive" && -z "$all" && -z "$asked" ]]; then
        chosen="$(pick_plugins "$groups" "$chosen")"
        chosen="$(resolve_plugins "$groups" "$chosen")"
    fi
    printf 'Installing Vendetta with: %s\n' "$(sed 's/,/, /g' <<<"${chosen:-the core alone}")"
    install_runtime "$groups" "$chosen"
    # The commit this install is and its sandbox image's sources
    # (docs/sandboxes.md): only a clean checkout has them.
    local revision sources head
    head="$(git rev-parse HEAD 2>/dev/null || true)"
    if revision="$head" && [[ -n "$revision" && -z "$(git status --porcelain 2>/dev/null)" ]] \
        && sources="$(sh integrations/sandbox/sources.sh 2>/dev/null)"; then
        export VENDETTA_REVISION="$revision" VENDETTA_IMAGE_SOURCES="$sources"
    else
        unset VENDETTA_REVISION VENDETTA_IMAGE_SOURCES
    fi
    # The checkout's hooks refuse commits and pushes with secrets or private text
    # (docs/dev/dev-hooks.md); a hooks path already set is kept.
    if [[ -n "$head" && -z "$(git config core.hooksPath 2>/dev/null)" ]]; then
        git config core.hooksPath .githooks || true
    fi
    local kind name package packages=() names=() data=() skipped_groups=()
    while read -r kind name package; do
        case "$kind" in
            bin)
                names+=("$name")
                [[ "$package" == - ]] || [[ " ${packages[*]-} " == *" $package "* ]] || packages+=("$package")
                ;;
            skip) skipped_groups+=("$name") ;;
            data) data+=("$name") ;;
        esac
    done < <(plugin_entries "$groups" "$chosen")
    local release
    if [[ -n "$tag" ]]; then
        local wanted
        wanted="$(sed 's/,/ /g' <<<"$chosen")"
        # shellcheck disable=SC2086 # one word per group
        release="$(download_binaries "$tag" core $wanted)"
    else
        release="$(obtain_binaries "${packages[@]}")"
    fi
    local notes skipped
    notes="$(mktemp)" skipped="$(mktemp)"
    # Expanded now: the locals are gone by the time the script exits.
    # shellcheck disable=SC2064
    trap "rm -f -- $(printf '%q %q' "$notes" "$skipped")" EXIT
    export NOTES="$notes" SKIPPED="$skipped"
    mkdir -p "$bin" "${XDG_CONFIG_HOME:-$HOME/.config}/vendetta"
    install_binaries integrations/binaries.txt "$bin" "$release" "${names[*]}"
    install_units integrations/binaries.txt "$bin/vendetta"
    [[ -z "$tag" ]] || rm -rf -- "${release:?}"
    remove_gone integrations/binaries.txt "$bin"
    remove_unchosen "$groups" "$bin" "$chosen"
    if [[ ${#skipped_groups[@]} -gt 0 ]]; then
        printf '%s needs macOS, or Linux with GTK 4.20 and gtk4-layer-shell 1.3 or newer%s.\n' \
            "$(printf '%s\n' "${skipped_groups[@]}" | sort -u | paste -sd, - | sed 's/,/, /g')" \
            "${tag:+, and glibc 2.42 for a release}" >>"$notes"
    fi
    if [[ "$(uname -s)" == Darwin ]]; then
        install_launch_agent notify
        install_launch_agent schedule
    else
        install_schedule_service integrations/vendetta-schedule.service
        install_url_handler "$bin/vendetta"
    fi
    remove_old_skills
    if [[ " ${data[*]-} " == *" web "* ]]; then
        install_web web
    fi
    install_marketplace marketplace
    config_path="${XDG_CONFIG_HOME:-$HOME/.config}/vendetta/config.toml"
    if [ ! -e "$config_path" ]; then
        install -m 644 integrations/config.toml "$config_path"
    fi
    prompt_path="${XDG_CONFIG_HOME:-$HOME/.config}/vendetta/master-prompt.md"
    if [ ! -e "$prompt_path" ]; then
        install -m 644 integrations/master-prompt.md "$prompt_path"
    fi
    # Providers are optional: one that is missing or too old must not stop the rest.
    local integration output
    while read -r integration; do
        # shellcheck disable=SC2086 # "install agy" is a command and its argument.
        if output="$("$bin/vendetta" $integration 2>&1)"; then
            [[ -z "$output" ]] || printf '%s\n' "$output"
        else
            printf '%s\n' "${integration#install }" >>"$skipped"
        fi
    done < <(integrations)
    if [[ -n "$tag" ]]; then
        save_record "$record" "$chosen" "$project_dir" "" "$tag"
    else
        save_record "$record" "$chosen" "$project_dir" "$head"
    fi
    if [[ -s "$skipped" ]]; then
        printf 'Not set up, as each is missing or too old: %s. Once one is installed: vendetta install NAME\n' \
            "$(sort -u "$skipped" | paste -sd, - | sed 's/,/, /g')" >>"$notes"
    fi
    printf '\nInstalled Vendetta with: %s\n' "$(sed 's/,/, /g' <<<"${chosen:-the core alone}")"
    if [[ -s "$notes" ]]; then
        printf '\nNote:\n'
        sed 's/^\([^ ]\)/- \1/' "$notes"
    fi
    printf '\n'
    if [[ "$(uname -s)" != Darwin ]]; then
        local ask=no
        [[ -n "$yes" ]] && ask=yes
        [[ -n "$interactive" ]] && ask=ask
        offer_worker_service "$ask"
    fi
    printf '%s\n' \
        'Add or remove plugins later: vendetta plugin install NAME, vendetta plugin remove NAME.' \
        'Set up your terminal: https://docs.vendetta.sh/running/terminals/' \
        'Connect your phone or browser: https://docs.vendetta.sh/start/connect/' \
        'Install guide: https://docs.vendetta.sh/start/install/'
}

# The vendetta commands that install each provider's integration, one per line.
integrations() {
    printf '%s\n' "install codex" "install omp" "install opencode" "install agy"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
