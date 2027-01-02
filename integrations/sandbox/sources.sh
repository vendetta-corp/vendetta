#!/bin/sh
# Prints the hash of what the sandbox image is built from at HEAD: the git ids
# of these paths. install.sh and CI (.github/workflows/sandbox-image.yml, whose
# `paths` list them too) compute it the same way; a pulled image is this
# install's when the hashes match.
set -eu
cd "$(dirname "$0")/../.."
# macOS has shasum, not sha256sum.
if command -v sha256sum >/dev/null 2>&1; then sum=sha256sum; else sum="shasum -a 256"; fi
for path in src crates plugins/terminal-tmux plugins/diff plugins/apps plugins/harness-claude plugins/harness-omp plugins/harness-codex plugins/harness-agy \
    plugins/tools plugins/local-secrets plugins/provision-podman plugins/provision-docker third_party/crossterm \
    integrations workflows/default fixtures config.example.toml docs/schema/config.schema.json \
    Cargo.toml Cargo.lock .dockerignore; do
    printf '%s %s\n' "$path" "$(git rev-parse "HEAD:$path")"
done | $sum | cut -c1-64
