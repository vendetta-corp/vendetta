#!/bin/bash
# Temporary: repeats the checks under suspicion. Never merged.
set -u
build() {
  cargo build --profile itest --locked --features vendetta/test-hooks,vendetta-provision-ssh/test-hooks,vendetta-dictation/test-hooks,vendetta-dictation-plugin/test-hooks "$@"
}
fake() { cargo build --profile itest --locked -p vendetta-provision-fake; }
repeat() { # repeat N NAME: that check N times, one after another
  for i in $(seq "$1"); do
    echo "::group::$2 $i"
    tests/slot --integration python3 "tests/$2.py" > "/tmp/$2-$i-$BASHPID.log" 2>&1; rc=$?
    tail -c 12000 "/tmp/$2-$i-$BASHPID.log"
    echo "::endgroup::"
    echo "RESULT $2 $i exit $rc"
  done
}
world='test(world::team_relay) + test(world::sandbox_project_file) + test(a_sandbox_projects_trusted_file) + test(the_admin_shares_vaults)'
side() { # side N NAME...: those checks at once, N times each
  build && fake
  n=$1; shift
  for name in "$@"; do repeat "$n" "$name" > "/tmp/side-$name" & done; wait; cat /tmp/side-*
}
case $1 in
  try) repeat 2 agents_docs; exit ;;
  slow) slow=$(python3 -c "import re; t=open('.config/nextest.toml').read(); print(' + '.join(re.findall(r'\(binary_id\(=\S+?\) & test\(=\S+?\)\)', t)))")
    cargo nextest run --locked -p vendetta -p vendetta-agents -p vendetta-app -p vendetta-chat-router -p vendetta-claude-proxy -p vendetta-discord -p vendetta-harness -p vendetta-harness-claude -p vendetta-people -p vendetta-socket-proxy -p vendetta-telegram -p vendetta-tools -p vendetta-transcription -p vendetta-voice -E "$slow" --stress-count 3 --no-fail-fast ;;
  mac)
    mkdir -p /private/tmp/w; export TMPDIR=/private/tmp/w; ulimit -n 10240
    cargo test --locked -p vendetta --no-run || exit 1
    export VENDETTA_WORLD_TRACE=1
    (for i in $(seq 60); do sleep 5; for s in $(find /private/tmp/w /private/tmp -maxdepth 6 -type s -name '*tmux*' 2>/dev/null | sort -u); do
      tmux -S "$s" list-panes -a -F "$s #{pane_id} #{pane_pid} #{pane_current_command} #{pane_dead}" 2>/dev/null; tmux -S "$s" capture-pane -p 2>/dev/null | head -20; done
      ps -axo pid,ppid,stat,comm | grep -i fixture | grep -v grep; echo "== $i"; done) > /tmp/mac-watch.log 2>&1 &
    watch=$!
    cargo test --locked -p vendetta -- --exact world::tests::the_worker_launches_fixture_agents_in_its_tmux_server --nocapture; rc=$?
    kill $watch; echo "=== watch"; head -c 30000 /tmp/mac-watch.log; exit $rc ;;
  quar) cargo test -p vendetta-telegram -p vendetta-chat-router --lib --locked --no-run
    side 5 app_media coordinator_apps claude_slash tmux_control project_file project_file_idle tmux_chats tmux_telegram_lifecycle ;;
  world) cargo nextest run --locked -p vendetta -E "$world + test(world::sandbox_team_updates)" --stress-count 10 --no-fail-fast; a=$?
    NEXTEST_TEST_THREADS=12 cargo nextest run --locked -p vendetta -E "$world + test(world::sandbox_team_updates)" --stress-count 15 --no-fail-fast; exit $((a + $?)) ;;
  ssh) build && fake; python3 tests/fixtures/sandbox_build.py && repeat 5 sandboxes_ssh; for i in 1 2 3; do tests/slot --integration python3 tests/sandboxes.py --runtime podman --people; echo "RESULT people $i exit $?"; done ;;
  claude) side 6 claude_deploy claude_panels voice_brain; for i in 1 2 3; do repeat 3 claude_deploy > "/tmp/set-$i" & done; wait; cat /tmp/set-* ;;
esac
