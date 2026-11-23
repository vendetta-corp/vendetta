#!/bin/bash
# Package, unit, and UI tests on an iOS simulator; outputs land in ci-out/.
set -uo pipefail
OUT="$PWD/ci-out"
rm -rf "$OUT" && mkdir -p "$OUT"
status=0
simulators=1
step() { echo "== $1" | tee -a "$OUT/summary.txt"; }
# Run a command with a deadline; on expiry show what the toolchain is doing.
bounded() {
  local seconds=$1; shift
  "$@" &
  local pid=$!
  ( sleep "$seconds"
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

step "toolchain"
{
  echo "DEVELOPER_DIR=${DEVELOPER_DIR:-} USER=$(id -un)"
  ls -d /Applications/Xcode*.app 2>&1
  sw_vers
  bounded 30 xcode-select -p
  bounded 60 xcodebuild -version
  # simctl blocks on an authorization prompt until a new Xcode's first launch is done, which
  # needs root. The runner may run that one command through sudo (a sudoers rule for it alone
  # is enough), so it is tried as itself, never gated on sudo for anything else.
  if ! bounded 120 xcodebuild -checkFirstLaunchStatus; then
    if bounded 900 sudo -n /usr/bin/xcodebuild -runFirstLaunch; then
      killall com.apple.CoreSimulator.CoreSimulatorService 2>/dev/null || true
    else
      {
        echo "!! Xcode's first launch is pending, and this runner may not run it. Once, on the Mac:"
        echo "!!   echo '$(id -un) ALL=(root) NOPASSWD: /usr/bin/xcodebuild -runFirstLaunch' | sudo tee /etc/sudoers.d/xcode-first-launch"
        echo "!! (or run sudo xcodebuild -runFirstLaunch there after each Xcode update)"
      } | tee -a "$OUT/summary.txt"
      touch "$OUT/.no-simulators"
    fi
  fi
  if [ ! -e "$OUT/.no-simulators" ]; then
    bounded 180 xcrun simctl list runtimes
    # No iOS runtime installed (a fresh Xcode comes without one): fetch it once.
    if ! bounded 180 xcrun simctl list runtimes | grep -q '^iOS '; then
      echo "no iOS simulator runtime; downloading one" | tee -a "$OUT/summary.txt"
      bounded 2400 xcodebuild -downloadPlatform iOS || echo "!! xcodebuild -downloadPlatform iOS failed" | tee -a "$OUT/summary.txt"
    fi
  fi
} 2>&1 | tee "$OUT/toolchain.txt"
[ -e "$OUT/.no-simulators" ] && simulators=0 && rm "$OUT/.no-simulators"

step "Rust kit"
# The shared Rust kit, as VendettaKit's XCFramework: iOS device, simulator, and macOS.
if bounded 1200 env PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH" scripts/kit.sh apple > "$OUT/kit-rust.log" 2>&1; then
  echo "rust kit: built" | tee -a "$OUT/summary.txt"
else
  echo "rust kit: FAILED" | tee -a "$OUT/summary.txt"; status=1
fi
tail -5 "$OUT/kit-rust.log"

step "VendettaKit tests"
if bounded 900 swift test --package-path Packages/VendettaKit > "$OUT/kit.log" 2>&1; then
  echo "kit: passed" | tee -a "$OUT/summary.txt"
else
  echo "kit: FAILED" | tee -a "$OUT/summary.txt"; status=1
fi
tail -5 "$OUT/kit.log"

# The app is built before the app tests, so slow or failing tests never cost the build its time.
step "unsigned ipa"
if bounded 1800 scripts/build-ipa.sh "$OUT/Vendetta.ipa" "${RUN:+$((RUN + ${BUILD_BASE:-0}))}"; then
  echo "ipa: built $(stat -f %z "$OUT/Vendetta.ipa") bytes" | tee -a "$OUT/summary.txt"
else
  echo "ipa: FAILED" | tee -a "$OUT/summary.txt"; status=1
fi

UDID=$([ $simulators = 1 ] && bounded 120 xcrun simctl list devices available -j | /usr/bin/python3 -c '
import json, sys
devices = json.load(sys.stdin)["devices"]
best = None
for runtime, items in devices.items():
    if "iOS" not in runtime:
        continue
    version = tuple(int(x) for x in runtime.rsplit("iOS-", 1)[-1].split("-") if x.isdigit())
    for d in items:
        if d["name"].startswith("iPhone") and d.get("isAvailable"):
            key = (version, "Pro" in d["name"], d["name"])
            if best is None or key > best[0]:
                best = (key, d["udid"], d["name"], runtime)
print(best[1] if best else "")
print(best[2] if best else "", file=sys.stderr)
' 2>>"$OUT/summary.txt")
if [ -z "$UDID" ]; then
  echo "app tests: FAILED, not run: no iPhone simulator" | tee -a "$OUT/summary.txt"; status=1
else
echo "simulator: $UDID" | tee -a "$OUT/summary.txt"
bounded 120 xcrun simctl boot "$UDID" 2>/dev/null || true
bounded 300 xcrun simctl bootstatus "$UDID" -b > /dev/null 2>&1 || true

step "xcodebuild test"
FORMAT=cat
command -v xcbeautify > /dev/null && FORMAT="xcbeautify --disable-colored-output"
bounded 2400 xcodebuild test -project Vendetta.xcodeproj -scheme Vendetta \
  -destination "id=$UDID" -resultBundlePath "$OUT/tests.xcresult" \
  -derivedDataPath "$PWD/DerivedData" CODE_SIGNING_ALLOWED=NO \
  > "$OUT/xcodebuild-raw.log" 2>&1
code=$?
$FORMAT < "$OUT/xcodebuild-raw.log" > "$OUT/xcodebuild.log" 2>/dev/null || cp "$OUT/xcodebuild-raw.log" "$OUT/xcodebuild.log"
grep -E "error:|Test Case .* (passed|failed)|Executed|TEST (SUCCEEDED|FAILED)|\*\* " "$OUT/xcodebuild-raw.log" | tail -80 > "$OUT/tests-summary.txt"
cat "$OUT/tests-summary.txt"
if [ $code -ne 0 ]; then echo "xcodebuild: FAILED ($code)" | tee -a "$OUT/summary.txt"; status=1; else echo "xcodebuild: passed" | tee -a "$OUT/summary.txt"; fi

step "attachments"
mkdir -p "$OUT/screens"
xcrun xcresulttool export attachments --path "$OUT/tests.xcresult" --output-path "$OUT/screens" > /dev/null 2>&1 || true

step "dark mode screenshots"
APP=$(find "$PWD/DerivedData" -path '*Debug-iphonesimulator/Vendetta.app' -maxdepth 6 | head -1)
if [ -n "$APP" ]; then
  xcrun simctl install "$UDID" "$APP"
  for style in dark light; do
    xcrun simctl ui "$UDID" appearance "$style"
    xcrun simctl terminate "$UDID" dev.gngeorgiev.vendetta 2>/dev/null || true
    xcrun simctl launch "$UDID" dev.gngeorgiev.vendetta -UITestScenario paired > /dev/null
    sleep 4
    xcrun simctl io "$UDID" screenshot "$OUT/screens/app-$style.png" > /dev/null 2>&1 || true
  done
  xcrun simctl ui "$UDID" appearance light
fi
rm -rf "$OUT/tests.xcresult"
fi

exit $status
