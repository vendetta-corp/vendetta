#!/bin/bash
# Package, unit, and UI tests on an iOS simulator; outputs land in ci-out/.
set -uo pipefail
status=0
simulators=1
kit_built=0
source "$(dirname "$0")/ci-lib.sh"

step "toolchain"
{
  echo "DEVELOPER_DIR=${DEVELOPER_DIR:-} USER=$(id -un)"
  ls -d /Applications/Xcode*.app 2>&1
  sw_vers
  bounded 30 xcode-select -p
  bounded 60 xcodebuild -version
  # The Simulator step (ci-simulator.sh) did Xcode's first launch and fetched a runtime, each
  # under its own limit; here they are only checked, briefly, so this step keeps its time.
  if ! bounded 120 xcodebuild -checkFirstLaunchStatus || ! bounded 180 xcrun simctl list runtimes | grep '^iOS '; then
    echo "!! no usable iOS simulator: see the Simulator step" | tee -a "$OUT/summary.txt"
    touch "$OUT/.no-simulators"
  fi
} 2>&1 | tee "$OUT/toolchain.txt"
[ -e "$OUT/.no-simulators" ] && simulators=0 && rm "$OUT/.no-simulators"

step "Rust kit"
# The shared Rust kit, as VendettaKit's XCFramework: iOS device, macOS for the kit's tests, and
# the simulator only when the app's tests can run.
triples="aarch64-apple-ios aarch64-apple-darwin"
[ $simulators = 1 ] && triples="$triples aarch64-apple-ios-sim"
if bounded 1200 env KIT_TRIPLES="$triples" PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH" scripts/kit.sh apple > "$OUT/kit-rust.log" 2>&1; then
  echo "rust kit: built" | tee -a "$OUT/summary.txt"; kit_built=1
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
# Xcode's build is kept in build/ between runs (the CI checkout is kept on the Mac). A kit that
# failed above is built again there, never taken from an earlier run.
if bounded 1800 env KIT_BUILT=$kit_built IPA_DERIVED_DATA="$PWD/build/ipa-DerivedData" IPA_LOG="$OUT/archive.log" \
  scripts/build-ipa.sh "$OUT/Vendetta.ipa" "${RUN:+$((RUN + ${BUILD_BASE:-0}))}"; then
  echo "ipa: built $(wc -c < "$OUT/Vendetta.ipa" | tr -d ' ') bytes" | tee -a "$OUT/summary.txt"
  # What Xcode compiled again: a cached build compiles only what changed.
  echo "ipa: $(grep -cE '^(SwiftCompile|CompileSwift) ' "$OUT/archive.log" 2>/dev/null) Swift compiles, $(grep -c '^CompileC ' "$OUT/archive.log" 2>/dev/null) C" | tee -a "$OUT/summary.txt"
else
  echo "ipa: FAILED" | tee -a "$OUT/summary.txt"; status=1
fi

UDID=$([ $simulators = 1 ] && bounded 120 xcrun simctl list devices available -j | /usr/bin/python3 -c '
import json, re, sys
devices = json.load(sys.stdin)["devices"]
best = None
for runtime, items in devices.items():
    # A plain iOS runtime only (SimRuntime.iOS-27-2): a device-specific one (iOS-27-2-iPhone19-4)
    # carries a device of another shape, whose numbers once ranked it first.
    plain = re.search(r"\.iOS-(\d+)-(\d+)$", runtime)
    if not plain:
        continue
    version = tuple(int(x) for x in plain.groups())
    for d in items:
        if d["name"].startswith("iPhone") and d.get("isAvailable"):
            # An ordinary phone the tests are written for: "iPhone 17 Pro" over Max, Air, or others.
            model = re.fullmatch(r"iPhone (\d+) Pro", d["name"])
            key = (version, model is not None, int(model.group(1)) if model else 0, d["name"])
            if best is None or key > best[0]:
                best = (key, d["udid"], d["name"], runtime)
print(best[1] if best else "")
print(f"device: {best[2]} on {best[3]}" if best else "device: none", file=sys.stderr)
' 2>>"$OUT/summary.txt")
if [ -z "$UDID" ]; then
  echo "app tests: FAILED, not run: no iPhone simulator" | tee -a "$OUT/summary.txt"; status=1
else
echo "simulator: $UDID" | tee -a "$OUT/summary.txt"
grep "^device:" "$OUT/summary.txt" | tail -1
bounded 120 xcrun simctl boot "$UDID" 2>/dev/null || true
bounded 300 xcrun simctl bootstatus "$UDID" -b > /dev/null 2>&1 || true

step "xcodebuild test"
# Crash reports newer than this are the run's (collected after the attachments).
touch "$OUT/.tests-started"
FORMAT=cat
command -v xcbeautify > /dev/null && FORMAT="xcbeautify --disable-colored-output"
# Signed ad hoc ("Sign to Run Locally"), no team needed: unsigned, the UI tests' runner keeps
# XCTRunner's Apple signature over contents Xcode changed, which macOS calls damaged and refuses.
# SKIP_TESTS: space-separated Target/Class/test names a caller quarantines (nightly.yml names its issue).
# A failed test runs once more, as tests/run.py reruns a check; both runs are in the summary.
# The suite takes about an hour and a half on the hosted simulator: the rest is for reruns.
skipped=()
for name in ${SKIP_TESTS:-}; do skipped+=("-skip-testing:$name"); done
bounded 6000 xcodebuild test -project Vendetta.xcodeproj -scheme Vendetta ${skipped[@]+"${skipped[@]}"} \
  -retry-tests-on-failure -test-iterations 2 \
  -destination "id=$UDID" -resultBundlePath "$OUT/tests.xcresult" \
  -derivedDataPath "$PWD/DerivedData" CODE_SIGN_IDENTITY=- CODE_SIGN_STYLE=Manual DEVELOPMENT_TEAM= \
  > "$OUT/xcodebuild-raw.log" 2>&1
code=$?
$FORMAT < "$OUT/xcodebuild-raw.log" > "$OUT/xcodebuild.log" 2>/dev/null || cp "$OUT/xcodebuild-raw.log" "$OUT/xcodebuild.log"
# Every failure, each suite's count, and each system alert a UI test met; passing cases are in
# xcodebuild.log on ci-logs.
grep -E "error:|Test Case .* failed|Executed|TEST (SUCCEEDED|FAILED)|\*\* |Invoking UI interruption monitors" "$OUT/xcodebuild-raw.log" > "$OUT/tests-summary.txt"
# What a failing UI test saw on screen (VendettaUITests prints it), for reading the failure.
awk '/^== UI tree at failure/{on=1} on{print} /^== end of UI tree/{on=0}' "$OUT/xcodebuild-raw.log" > "$OUT/ui-trees.txt"
cat "$OUT/tests-summary.txt"
head -3000 "$OUT/ui-trees.txt"
if [ $code -ne 0 ]; then echo "xcodebuild: FAILED ($code)" | tee -a "$OUT/summary.txt"; status=1; else echo "xcodebuild: passed" | tee -a "$OUT/summary.txt"; fi

step "attachments"
mkdir -p "$OUT/screens"
xcrun xcresulttool export attachments --path "$OUT/tests.xcresult" --output-path "$OUT/screens" > /dev/null 2>&1 || true
# Screenshots only, made smaller: UI tests' screen recordings run to hundreds of MB, and the
# logs' push goes through a proxy that refuses a body over 100 MB.
find "$OUT/screens" -type f ! -iname '*.png' ! -iname '*.jpg' ! -iname '*.jpeg' -delete
find "$OUT/screens" -type f \( -iname '*.png' -o -iname '*.jpg' \) -exec sips -Z 1000 {} > /dev/null 2>&1 \;
echo "screens: $(find "$OUT/screens" -type f | wc -l | tr -d ' ') files, $(du -sh "$OUT/screens" | cut -f1)" | tee -a "$OUT/summary.txt"

step "crash reports"
# A test host that dies mid-run (xcodebuild: "Restarting after unexpected exit, crash, or
# test timeout") leaves its stack only here: the simulator's apps report to the Mac's folder.
mkdir -p "$OUT/crashes"
find "$HOME/Library/Logs/DiagnosticReports" -maxdepth 2 -type f \( -name 'Vendetta*.ips' -o -name 'xctest*.ips' -o -name 'VendettaUITests*.ips' \) \
  -newer "$OUT/.tests-started" -exec cp {} "$OUT/crashes/" \; 2>/dev/null || true
echo "crash reports: $(find "$OUT/crashes" -type f | wc -l | tr -d ' ')" | tee -a "$OUT/summary.txt"
for report in "$OUT"/crashes/*.ips; do
  [ -f "$report" ] || continue
  echo "== $(basename "$report")"
  # The frames of the thread that crashed, and the exception, for the step log.
  /usr/bin/python3 - "$report" <<'PY' 2>/dev/null | head -60
import json, sys
text = open(sys.argv[1]).read()
head, _, body = text.partition("\n")
report = json.loads(body)
print(report.get("exception"), report.get("termination", {}).get("indicator"))
images = report.get("usedImages", [])
for thread in report.get("threads", []):
    if not thread.get("triggered"):
        continue
    for frame in thread.get("frames", [])[:40]:
        image = images[frame["imageIndex"]].get("name", "?") if frame.get("imageIndex", -1) < len(images) else "?"
        print(f"  {image} {frame.get('symbol', hex(frame.get('imageOffset', 0)))} {frame.get('sourceFile', '')}:{frame.get('sourceLine', '')}")
PY
done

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
