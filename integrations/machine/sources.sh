#!/bin/sh
# Prints the hash of what the machine image is built from at HEAD: the git ids
# of these paths. install.sh and CI (.forgejo/workflows/machine-image.yml, whose
# `paths` list them too) compute it the same way; a pulled image is this
# install's when the hashes match.
set -eu
cd "$(dirname "$0")/../.."
for path in src crates plugins/host-tmux plugins/diff plugins/apps integrations fixtures config.example.toml \
    Cargo.toml Cargo.lock .dockerignore; do
    printf '%s %s\n' "$path" "$(git rev-parse "HEAD:$path")"
done | sha256sum | cut -c1-64
