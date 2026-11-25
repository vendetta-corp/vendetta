# Sourced by the isim-*.sh scenarios: the built app, its cases run at once, and their checks.
#   scenario NAME [--build]   S (default target/ios-linux, where isim-build.sh builds) and $out
#   run CASE SCRIPT [VAR=VALUE ...]
#                             starts one capped isim process on the app's mock with its own
#                             device data (ISIM_DEVICE picks another device, ISIM_DARK=1 dark mode);
#                             its output lands in $out/CASE.log
#   drive CASE STEPS [VAR=VALUE ...]
#                             as run, but the case is driven from this shell through isim's
#                             control FIFO: the function STEPS sends commands with `to` and
#                             waits for the screen with `until_has ID`, `until_says TEXT`, or
#                             `wait_for CHECK...` (each up to VENDETTA_TEST_ISIM_WAIT_MS, 120 s),
#                             and `look NAME` dumps the views to $out/NAME.txt
#   cases_done                waits for every case started
#   check CMD... / not CMD...  ok or FAIL, and the exit status
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
failed=0

# isim's web engine (docs/dev/apps-ios-checks.md): ISIM_WEBKIT_HELPER, else the one built for the
# active isim release beside its installs; without one, pages show isim's placeholder.
if [ -z "${ISIM_WEBKIT_HELPER:-}" ]; then
  isim_bin=$(dirname "$(readlink -f "$HOME/.local/bin/isim")")
  helper=$(dirname "$(dirname "$isim_bin")")/helpers/isim-webkit-$(basename "$(dirname "$isim_bin")")
  [ -x "$helper" ] && export ISIM_WEBKIT_HELPER=$helper
fi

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
    --headless --device "${ISIM_DEVICE:-iphone17pro}" ${ISIM_DARK:+--dark} --script "$script" -UITestScenario paired > "$out/$name.log" 2>&1) &
}

drive() {
  local name=$1 steps=$2 data=$S/isim-data/$1
  shift 2
  rm -rf "$data"
  mkdir -p "$data"
  mkfifo "$data/control"
  (cd "$S/isim-app" && env "$@" ISIM_DATA="$data" ISIM_ANIMATIONS="${ISIM_ANIMATIONS:-0}" ISIM_SKIP_LAUNCH_SCREEN=1 \
    MUX_EXTRA="${MUX_EXTRA:-}" systemd-run --user --scope -q ${VENDETTA_IN_SLICE:+--slice=vendetta_tests.slice} \
    -p MemoryMax="${ISIM_MEMORY_MAX:-8G}" timeout "${ISIM_TIMEOUT:-480}" "$HOME/.local/bin/isim" run build/Vendetta.app \
    --headless --device "${ISIM_DEVICE:-iphone17pro}" ${ISIM_DARK:+--dark} --control "$data/control" -UITestScenario paired > "$out/$name.log" 2>&1) &
  (
    exec 3> "$data/control"
    case_name=$name
    "$steps"
    to quit
  ) &
}

# Commands for the driven case, `;` between them; isim runs them in order.
to() { tr ';' '\n' <<< "$*" | sed 's/^ *//' >&3; }

# The views now, in $out/NAME.txt (or a path), once isim wrote them.
look() {
  local file=$1 end=$((SECONDS + ${VENDETTA_TEST_ISIM_WAIT_MS:-120000} / 1000))
  [[ $file == /* ]] || file=$out/$file.txt
  rm -f "$file"
  to "dump views $file"
  until [ -s "$file" ] || [ $SECONDS -ge $end ]; do sleep 0.2; done
}

# Looks until CHECK passes on the views' file (its last argument).
wait_for() {
  local file=$out/.$case_name.views end=$((SECONDS + ${VENDETTA_TEST_ISIM_WAIT_MS:-120000} / 1000))
  while :; do
    look "$file"
    # A dump not written in time is no answer, either way.
    [ -s "$file" ] && "$@" "$file" && return 0
    [ $SECONDS -ge $end ] && { echo "$case_name: still not $*" >&2; return 1; }
  done
}
until_has() { wait_for grep -q "id=$1\b"; }
until_says() { wait_for grep -q "text=.*$1"; }

cases_done() { wait; }

check() {
  if "$@"; then echo "ok   $*"; else echo "FAIL $*"; failed=1; fi
}
not() { ! "$@"; }
