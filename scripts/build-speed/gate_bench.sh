#!/bin/bash
# scripts/build-speed/gate_bench.sh [FILE...]: the gate's wall time for a one-line edit to each
# FILE (default: a src/worker file, an agents file, a base file, a protocol file, a web component, a docs page).
# Each edit appends a comment, runs `tests/run.py FILE --run`, then restores the file.
# Prints "seconds exit FILE" per line; logs go to $GATE_BENCH_LOGS (/tmp/gate-bench).
set -u
export LC_ALL=C
root=$(cd "$(dirname "$0")/../.." && pwd)
logs=${GATE_BENCH_LOGS:-/tmp/gate-bench}
mkdir -p "$logs"
[ $# -gt 0 ] || set -- src/worker/alerts.rs crates/agents/src/agents/annotations.rs crates/base/src/listing.rs \
  crates/protocol/src/agent.rs web/src/ui/AlertBanner.tsx docs/dev/hosts.md
for file in "$@"; do
  cp "$root/$file" "$logs/saved"
  case $file in
    *.md) printf '\n<!-- gate bench -->\n' >> "$root/$file" ;;
    *) printf '\n// gate bench\n' >> "$root/$file" ;;
  esac
  start=$(date +%s%N)
  python3 "$root/tests/run.py" "$file" --run > "$logs/$(echo "$file" | tr / _).log" 2>&1
  code=$?
  end=$(date +%s%N)
  cp "$logs/saved" "$root/$file"
  ms=$(( (end - start) / 1000000 ))
  printf '%d.%d %s %s\n' $(( ms / 1000 )) $(( ms % 1000 / 100 )) "$code" "$file"
done
