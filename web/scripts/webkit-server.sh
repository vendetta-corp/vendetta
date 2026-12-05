#!/bin/sh
# webkit-server.sh PORT VERSION: Playwright's WebKit as a browser server on the host
# network at PORT, in Playwright's image for VERSION (Podman, else Docker), for
# playwright.config.ts's webkit project. Stopping it (TERM) removes the container.
set -u
port=$1 version=$2
rt=${E2E_RUNTIME:-$(command -v podman || command -v docker)}
name=vendetta-e2e-webkit-$port
web=$(cd "$(dirname "$0")/.." && pwd)
# Podman puts a container in a scope of its own under user.slice; under tests/slot it goes in
# vendetta_tests.slice instead, with the slice's cap.
parent=
case "$rt" in *podman) [ -n "${VENDETTA_IN_SLICE:-}" ] && parent=--cgroup-parent=vendetta_tests.slice ;; esac
"$rt" rm -f -t 0 "$name" >/dev/null 2>&1
trap '"$rt" rm -f -t 0 "$name" >/dev/null 2>&1; exit 0' TERM INT HUP
"$rt" run --rm --init --name "$name" --network host --user pwuser $parent \
  -v "$web/node_modules/playwright-core:/pw:ro" "mcr.microsoft.com/playwright:v$version-noble" \
  node /pw/cli.js run-server --port "$port" --host 127.0.0.1 &
wait $!
