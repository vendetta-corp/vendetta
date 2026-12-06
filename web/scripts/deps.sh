#!/bin/sh
# Fails at once when web/'s dependencies are not installed, before any script needs them.
web=$(cd "$(dirname "$0")/.." && pwd)
for bin in tsc vite vitest playwright; do
  if [ ! -x "$web/node_modules/.bin/$bin" ]; then
    echo "web: dependencies are not installed ($bin missing): run \`bun install --frozen-lockfile\` in $web" >&2
    exit 1
  fi
done
