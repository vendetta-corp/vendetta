# Sourced by the isim-*.sh scenarios: the built app, its cases run at once, and their checks.
#   scenario NAME [--build]   S (default target/ios-linux, where isim-build.sh builds) and $out
#   run CASE SCRIPT [VAR=VALUE ...]
#                             starts one capped isim process on the app's mock with its own
#                             device data (ISIM_DEVICE picks another device); its output lands in $out/CASE.log
#   cases_done                waits for every case started
#   check CMD... / not CMD...  ok or FAIL, and the exit status
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
failed=0

scenario() {
  local name=$1
  S=${S:-${LINUX_CHECK_OUT:-$repo/target/ios-linux}}
  out=$S/out-$name
  mkdir -p "$out"
  if [ "${2:-}" = --build ]; then
    LINUX_CHECK_OUT=$S bash "$repo/ios/scripts/isim-build.sh" > /dev/null || exit 1
  fi
  [ -d "$S/isim-app/build/Vendetta.app" ] || { echo "no isim build in $S/isim-app: pass --build" >&2; exit 2; }
}

run() {
  local name=$1 script=$2 data=$S/isim-data/$1
  shift 2
  rm -rf "$data"
  mkdir -p "$data"
  # A scope runs in this environment: the app sees the MUX_ variables.
  (cd "$S/isim-app" && env "$@" ISIM_DATA="$data" ISIM_ANIMATIONS="${ISIM_ANIMATIONS:-0}" ISIM_SKIP_LAUNCH_SCREEN=1 \
    MUX_EXTRA="${MUX_EXTRA:-}" systemd-run --user --scope -q ${VENDETTA_IN_SLICE:+--slice=vendetta_tests.slice} \
    -p MemoryMax="${ISIM_MEMORY_MAX:-8G}" timeout "${ISIM_TIMEOUT:-240}" "$HOME/.local/bin/isim" run build/Vendetta.app \
    --headless --device "${ISIM_DEVICE:-iphone17pro}" --script "$script" -UITestScenario paired > "$out/$name.log" 2>&1) &
}

cases_done() { wait; }

check() {
  if "$@"; then echo "ok   $*"; else echo "FAIL $*"; failed=1; fi
}
not() { ! "$@"; }
