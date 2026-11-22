#!/bin/bash
# Xcode's first launch and an iOS simulator runtime, before the tests: a step of its own, so a
# runtime download never eats the Test step's time. Always exits 0; ci.sh says if none is usable.
set -uo pipefail
rm -rf ci-out
source "$(dirname "$0")/ci-lib.sh"
step "simulator"
{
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
} 2>&1 | tee "$OUT/simulator.txt"
rm -f "$OUT/.no-simulators"
exit 0
