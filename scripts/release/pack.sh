#!/usr/bin/env bash
# Packs a release's archives into OUT, from a build of every plugin group
# (.github/workflows/release.yml):
#   scripts/release/pack.sh binaries OUT TARGET RELEASE_DIR
#       vendetta-core-TARGET.tar.gz, the core's binaries RELEASE_DIR holds, and
#       vendetta-plugins-TARGET.tar.gz, a folder for each other group with its binaries there;
#       a group with none built here has no folder.
#   scripts/release/pack.sh packages
#       `-p PACKAGE` for each package of every group that builds on this host, for cargo.
#   scripts/release/pack.sh kit OUT
#       vendetta-kit.tar.gz: install.sh and what it reads, and the web client built (web/dist).
set -euo pipefail
cd "$(dirname -- "${BASH_SOURCE[0]}")/../.."
# shellcheck source=../../install.sh
source ./install.sh

binaries() {
    local out="$1" target="$2" release="$3" name mode label kind entry rest files plugins
    mkdir -p -- "$out"
    plugins="$(mktemp -d)"
    while read -r name mode label; do
        files=()
        while read -r kind entry rest; do
            [[ "$kind" == bin && "$rest" != *from=* && "$rest" != "-"* ]] || continue
            [[ -f "$release/$entry" ]] && files+=("$entry")
        done < <(group_lines integrations/plugins.txt "$name")
        if [[ ${#files[@]} -eq 0 ]]; then
            printf 'skip %s: nothing built for %s\n' "$name" "$target"
            continue
        fi
        if [[ "$mode" == always ]]; then
            tar -czf "$out/vendetta-$name-$target.tar.gz" -C "$release" "${files[@]}"
        else
            mkdir -p -- "$plugins/$name"
            cp -p -- "${files[@]/#/$release/}" "$plugins/$name/"
        fi
        printf 'packed %s: %s\n' "$name" "${files[*]}"
    done < <(plugin_groups integrations/plugins.txt)
    if [[ -n "$(ls -A -- "$plugins")" ]]; then
        tar -czf "$out/vendetta-plugins-$target.tar.gz" -C "$plugins" .
    fi
    rm -rf -- "$plugins"
}

packages() {
    local all kind name package seen=" "
    all="$(plugin_groups integrations/plugins.txt | awk '{ print $1 }' | paste -sd, -)"
    while read -r kind name package; do
        [[ "$kind" == bin && "$package" != - && "$seen" != *" $package "* ]] || continue
        seen+="$package "
        printf -- '-p %s ' "$package"
    done < <(plugin_entries integrations/plugins.txt "$all")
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
    packages) packages ;;
    kit) shift; kit "$@" ;;
    *) sed -n '2,11p' "$0" >&2; exit 2 ;;
esac
