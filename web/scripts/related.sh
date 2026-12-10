#!/bin/sh
# The gate's unit tests, on at most four workers so several gates fit the host: the Node ones
# (`*.test.ts`) importing the files named (vitest related), or all of them with none, and the
# app-rendering ones (`*.test.tsx`, about 12 s each) only when named themselves; all of those
# run with `bun run test`, at Deploy.
set -eu
dom=
for file in "$@"; do
  case $file in *.test.tsx) dom="$dom $file" ;; esac
done
if [ $# -gt 0 ]; then
  vitest related --run --project unit --passWithNoTests --maxWorkers=4 "$@"
else
  vitest run --project unit --maxWorkers=4
fi
# shellcheck disable=SC2086
[ -z "$dom" ] || exec vitest run --project dom --maxWorkers=4 $dom
