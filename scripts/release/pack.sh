#!/usr/bin/env bash
# Packs a release's archives into OUT, from a build of every plugin group
# (.github/workflows/build.yml):
#   scripts/release/pack.sh binaries OUT TARGET RELEASE_DIR
#       vendetta-core-TARGET.tar.gz, the core's binaries RELEASE_DIR holds, and
#       vendetta-plugins-TARGET.tar.gz, a folder for each other group with its binaries there.
#       Fails when a program is missing; only Linux has the Hyprland one.
#   scripts/release/pack.sh packages [K/N]
#       `-p PACKAGE` for each package of every group that builds on this host, for cargo; with K/N the
#       Kth of N parts of them. Most of a build is linking each program: parts are built side by side.
#   scripts/release/pack.sh kit OUT
#       vendetta-kit.tar.gz: install.sh and what it reads, and the web client built (web/dist).
set -euo pipefail
cd "$(dirname -- "${BASH_SOURCE[0]}")/../.."
# shellcheck source=../../install.sh
source ./install.sh

binaries() {
    local out="$1" target="$2" release="$3" name mode label kind entry rest files plugins missing=""
    mkdir -p -- "$out"
    plugins="$(mktemp -d)"
    while read -r name mode label; do
        files=()
        while read -r kind entry rest; do
            [[ "$kind" == bin && "$rest" != *from=* && "$rest" != "-"* ]] || continue
            if [[ -f "$release/$entry" ]]; then
                files+=("$entry")
            elif [[ "$entry $target" != vendetta-dictation-hyprland\ *-apple-darwin ]]; then
                missing+=" $entry"
            fi
        done < <(group_lines integrations/plugins.txt "$name")
        [[ ${#files[@]} -gt 0 ]] || continue
        if [[ "$mode" == always ]]; then
            tar -czf "$out/vendetta-$name-$target.tar.gz" -C "$release" "${files[@]}"
        else
            mkdir -p -- "$plugins/$name"
            cp -p -- "${files[@]/#/$release/}" "$plugins/$name/"
        fi
        printf 'packed %s: %s\n' "$name" "${files[*]}"
    done < <(plugin_groups integrations/plugins.txt)
    [[ -n "$missing" ]] || tar -czf "$out/vendetta-plugins-$target.tar.gz" -C "$plugins" .
    rm -rf -- "$plugins"
    [[ -z "$missing" ]] || { printf 'Not built for %s:%s\n' "$target" "$missing" >&2; return 1; }
}

packages() {
    local all kind name package weight at least seen=" " part="${1:-1/1}" loads=()
    all="$(plugin_groups integrations/plugins.txt | awk '{ print $1 }' | paste -sd, -)"
    while read -r kind name package; do
        [[ "$kind" == bin && "$package" != - && "$seen" != *" $package "* ]] || continue
        seen+="$package "
        # Each to the part with the least so far, by how long it links beside the others.
        case "$package" in vendetta) weight=22 ;; vendetta-tui) weight=5 ;; vendetta-app) weight=4 ;; vendetta-discord | vendetta-telegram) weight=3 ;; *) weight=1 ;; esac
        least=1
        for ((at = 1; at <= ${part#*/}; at++)); do
            [[ "${loads[at]:-0}" -ge "${loads[least]:-0}" ]] || least=$at
        done
        loads[least]=$((${loads[least]:-0} + weight))
        [[ "$least" -eq "${part%/*}" ]] || continue
        printf -- '-p %s ' "$package"
    done <<<"$(plugin_entries integrations/plugins.txt "$all")"
    printf '\n'
}

kit() {
    local out="$1"
    [[ -f web/dist/index.html ]] || { printf 'Build the web client first: cd web && bun run build\n' >&2; return 1; }
    mkdir -p -- "$out"
    tar -czf "$out/vendetta-kit.tar.gz" install.sh config.example.toml LICENSE integrations marketplace web/dist
    printf 'packed the kit\n'
}

case "${1:-}" in
    binaries) shift; binaries "$@" ;;
    packages) shift; packages "$@" ;;
    kit) shift; kit "$@" ;;
    *) sed -n '2,12p' "$0" >&2; exit 2 ;;
esac
