#!/bin/bash
# /tmp/bs/edits.sh WORKTREE PROFILE OUT.tsv FILE...  — one-line edit in each FILE, time the rebuild, revert.
# PROFILE: itest | tests | clippy | dev
set -u
export LC_ALL=C
wt=$1 prof=$2 out=$3; shift 3
cd "$wt"
case $prof in
  itest) cmd="cargo build --profile itest --locked" ;;
  dev) cmd="cargo build --locked" ;;
  tests) cmd="cargo nextest run --workspace --locked --no-run" ;;
  clippy) cmd="cargo clippy --workspace --all-targets --locked -- -D warnings -A clippy::items_after_test_module" ;;
esac
waitload() { while awk '{exit !($1>=16)}' /proc/loadavg; do sleep 20; done; }
$cmd >/dev/null 2>&1  # warm
n=0
for f in "$@"; do
  for rep in $(seq ${REPS:-2}); do
    n=$((n+1))
    printf '\n#[allow(dead_code)]\nfn bs_probe_%s_%s() -> u32 { %s }\n' "$prof" "$n" "$RANDOM" >> "$f"
    waitload
    l=$(cut -d' ' -f1 /proc/loadavg)
    s=$(date +%s.%N); $cmd >/tmp/bs/last.log 2>&1; rc=$?; e=$(date +%s.%N)
    fin=$(grep -o 'target(s) in [0-9.ms ]*' /tmp/bs/last.log | tail -1 | sed 's/target(s) in //')
    printf '%s\t%s\t%d\t%.1f\t%s\t%s\t%s\n' "$prof" "$f" "$rep" "$(awk "BEGIN{print $e-$s}")" "$fin" "$rc" "$l" | tee -a "$out"
  done
done
git -C "$wt" checkout -- "$@"
$cmd >/dev/null 2>&1  # leave target matching the checkout
