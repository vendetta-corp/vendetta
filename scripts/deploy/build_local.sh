#!/usr/bin/env bash
# Builds a clean deploy worktree with the exact package set and env that install.sh uses
# (VENDETTA_REVISION and VENDETTA_IMAGE_SOURCES), so install.sh replaces nothing later.
# Usage: build_local.sh WORKTREE
set -euo pipefail

worktree="${1:?usage: build_local.sh WORKTREE}"
cd "$worktree"

if [ -n "$(git status --porcelain)" ]; then
    echo "FAIL [build_local]: worktree is dirty: $worktree" >&2
    git status --short >&2
    exit 1
fi

export VENDETTA_REVISION="$(git rev-parse HEAD)"
export VENDETTA_IMAGE_SOURCES="$(sh integrations/sandbox/sources.sh)"

mapfile -t packages < <(
    bash -c '
        source ./install.sh
        g=integrations/plugins.txt
        c=$(record_value "$(install_record)" plugins) || exit 1
        c=$(resolve_plugins "$g" "$c")
        while read -r k n p; do
            [ "$k" = bin ] && [ "$p" != - ] && echo "$p"
        done < <(plugin_entries "$g" "$c")
    ' | awk '!seen[$0]++'
)
[[ ${#packages[@]} -gt 0 ]] || exit 1

if [ "${#packages[@]}" -le 30 ]; then
    echo "FAIL [build_local]: expected >30 packages from install.sh, got ${#packages[@]}" >&2
    exit 1
fi

args=()
for p in "${packages[@]}"; do
    args+=(-p "$p")
done

# shellcheck source=../../install.sh
source ./install.sh
web_to_pack "${packages[@]}"
tests/slot cargo build --release --locked "${args[@]}"
echo "built $VENDETTA_REVISION sources $VENDETTA_IMAGE_SOURCES"
