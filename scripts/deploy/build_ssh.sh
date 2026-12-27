#!/usr/bin/env bash
# Builds and stages binaries for an SSH host.
# Cross-builds locally with cargo-zigbuild when TARGET is set, or builds remotely over SSH.
# Usage: build_ssh.sh WORKTREE SSH_DEST TARGET GLIBC REMOTE_STAGE_DIR REMOTE_BIN_DIR PACKAGES_CSV
set -euo pipefail
. "$(dirname "$(readlink -f "$0")")/remote.sh"

worktree="${1:?}"
ssh_dest="${2:?}"
target="${3:-}"
glibc="${4:-}"
remote_stage="${5:?}"
remote_bin="${6:?}"
packages_csv="${7:?}"

IFS=',' read -r -a packages <<< "$packages_csv"
cd "$worktree"

export VENDETTA_REVISION="$(git rev-parse HEAD)"
export VENDETTA_IMAGE_SOURCES="$(sh integrations/sandbox/sources.sh)"

if [ -n "$target" ]; then
    zig_target="$target${glibc:+.$glibc}"
    pkg_args=()
    for p in "${packages[@]}"; do
        pkg_args+=(-p "$p")
    done
    # shellcheck source=../../install.sh
    source ./install.sh
    web_to_pack "${packages[@]}"
    tests/slot cargo zigbuild --release --locked --target "$zig_target" "${pkg_args[@]}" 2>&1 | tail -5
    out="$worktree/target/$target/release"
    if [ -f "$out/vendetta" ]; then
        grep -qaF "${VENDETTA_IMAGE_SOURCES:0:16}" "$out/vendetta" || {
            echo "FAIL [build_ssh]: $out/vendetta missing embedded sources hash" >&2
            exit 1
        }
        echo "ssh-build vendetta has sources"
    fi
    bins=()
    for p in "${packages[@]}"; do
        b="${p%-plugin}"
        [ -f "$out/$b" ] && bins+=("$out/$b")
    done
    ssh "${ssh_options[@]}" "$ssh_dest" "mkdir -p $remote_stage"
    rsync -e "ssh ${ssh_options[*]}" -z --checksum "${bins[@]}" "$ssh_dest:$remote_stage/"
    bin_names=$(printf '%s ' "${bins[@]##*/}")
    ssh "${ssh_options[@]}" "$ssh_dest" "cd $remote_stage && for b in $bin_names; do rm -f $remote_bin/.\$b.new; cmp -s \$b $remote_bin/\$b || { cp -f \$b $remote_bin/.\$b.new && echo staged remote \$b; }; done"
else
    [[ " ${packages[*]} " != *" vendetta-web "* ]] || { echo "FAIL [build_ssh]: vendetta-web holds the web client, built here: give this host a target" >&2; exit 1; }
    # Remote native build over SSH using git archive (tar xmf resets mtime so cargo rebuilds cleanly).
    pkg_args=""
    for p in "${packages[@]}"; do
        pkg_args="$pkg_args -p $p"
    done
    git archive HEAD | ssh "${ssh_options[@]}" "$ssh_dest" "rm -rf $remote_stage && mkdir -p $remote_stage && tar xmf - -C $remote_stage"
    ssh "${ssh_options[@]}" "$ssh_dest" "cd $remote_stage && VENDETTA_REVISION=$VENDETTA_REVISION VENDETTA_IMAGE_SOURCES=$VENDETTA_IMAGE_SOURCES cargo build --release --locked $pkg_args"
    ssh "${ssh_options[@]}" "$ssh_dest" "cd $remote_stage/target/release && for b in *; do [ -x \"\$b\" ] && [ -f \"\$b\" ] || continue; rm -f $remote_bin/.\$b.new; cmp -s \$b $remote_bin/\$b || { cp -f \$b $remote_bin/.\$b.new && echo staged remote \$b; }; done"
fi

echo "ssh-build-done"
