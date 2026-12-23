#!/bin/bash
# Temporary: repeats the checks under suspicion. Never merged.
set -u
build() {
  cargo build --profile itest --locked --features vendetta/test-hooks,vendetta-provision-ssh/test-hooks,vendetta-dictation/test-hooks,vendetta-dictation-plugin/test-hooks "$@"
}
repeat() { # repeat N NAME: that check N times, one after another
  for i in $(seq "$1"); do
    echo "::group::$2 $i"
    python3 "tests/$2.py" > "/tmp/$2-$i.log" 2>&1; rc=$?
    tail -c 12000 "/tmp/$2-$i.log"
    echo "::endgroup::"
    echo "RESULT $2 $i exit $rc"
  done
}
world='test(world::team_relay) + test(world::sandbox_project_file) + test(a_sandbox_projects_trusted_file) + test(the_admin_shares_vaults)'
case $1 in
  world) cargo nextest run --locked -p vendetta -E "$world" --stress-count 12 --no-fail-fast ;;
  load) NEXTEST_TEST_THREADS=16 cargo nextest run --locked -p vendetta -E "$world" --stress-count 12 --no-fail-fast ;;
  claude) build && build -p vendetta-provision-fake; for i in 1 2 3; do repeat 6 claude_deploy > "/tmp/set-$i" & done; wait; cat /tmp/set-* ;;
  ssh*) build && build -p vendetta-provision-fake; repeat 4 sandboxes_ssh ;;
esac
