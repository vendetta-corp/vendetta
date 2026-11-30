# Sourced by the CI scripts: ci-out/, its summary, and commands with a deadline.
OUT="$PWD/ci-out"
mkdir -p "$OUT"
step() { echo "== $1" | tee -a "$OUT/summary.txt"; }
# Run a command with a deadline; on expiry show what the toolchain is doing.
bounded() {
  local seconds=$1; shift
  "$@" &
  local pid=$!
  # The watcher's sleep writes nowhere: it may outlive the watcher, and holding a `| tee`
  # pipe open it would make the step wait out the whole limit after the command is done.
  ( sleep "$seconds" > /dev/null 2>&1 < /dev/null & sleeper=$!
    trap 'kill "$sleeper" 2>/dev/null; exit 0' TERM
    wait "$sleeper"
    if kill -0 "$pid" 2>/dev/null; then
      echo "!! timed out after ${seconds}s: $*" | tee -a "$OUT/summary.txt" >&2
      ps -axo pid,ppid,stat,etime,command | grep -i -E "xcode|simctl|simulator|xcrun|swift|launchd_sim" \
        | grep -v grep | cut -c1-220 | head -40 >&2
      pkill -TERM -P "$pid"; kill -TERM "$pid"
    fi ) &
  local watch=$!
  wait "$pid"; local code=$?
  kill "$watch" 2>/dev/null; wait "$watch" 2>/dev/null
  return $code
}

