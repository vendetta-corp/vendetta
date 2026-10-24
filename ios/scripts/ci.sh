#!/bin/bash
# Package, unit, and UI tests on an iOS simulator; outputs land in ci-out/.
set -uo pipefail
OUT="$PWD/ci-out"
rm -rf "$OUT" && mkdir -p "$OUT"
status=0
step() { echo "== $1" | tee -a "$OUT/summary.txt"; }

step "toolchain"
{ sw_vers; xcodebuild -version; xcrun simctl list runtimes; } > "$OUT/toolchain.txt" 2>&1
cat "$OUT/toolchain.txt"

step "MuxscopeKit tests"
if swift test --package-path Packages/MuxscopeKit > "$OUT/kit.log" 2>&1; then
  echo "kit: passed" | tee -a "$OUT/summary.txt"
else
  echo "kit: FAILED" | tee -a "$OUT/summary.txt"; status=1
fi
tail -5 "$OUT/kit.log"

UDID=$(xcrun simctl list devices available -j | /usr/bin/python3 -c '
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
  echo "no iPhone simulator available" | tee -a "$OUT/summary.txt"; exit 1
fi
echo "simulator: $UDID" | tee -a "$OUT/summary.txt"
xcrun simctl boot "$UDID" 2>/dev/null || true
xcrun simctl bootstatus "$UDID" -b > /dev/null 2>&1 || true

step "xcodebuild test"
FORMAT=cat
command -v xcbeautify > /dev/null && FORMAT="xcbeautify --disable-colored-output"
xcodebuild test -project Muxscope.xcodeproj -scheme Muxscope \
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
APP=$(find "$PWD/DerivedData" -path '*Debug-iphonesimulator/Muxscope.app' -maxdepth 6 | head -1)
if [ -n "$APP" ]; then
  xcrun simctl install "$UDID" "$APP"
  for style in dark light; do
    xcrun simctl ui "$UDID" appearance "$style"
    xcrun simctl terminate "$UDID" dev.gngeorgiev.muxscope 2>/dev/null || true
    xcrun simctl launch "$UDID" dev.gngeorgiev.muxscope -UITestScenario paired > /dev/null
    sleep 4
    xcrun simctl io "$UDID" screenshot "$OUT/screens/app-$style.png" > /dev/null 2>&1 || true
  done
  xcrun simctl ui "$UDID" appearance light
fi
rm -rf "$OUT/tests.xcresult"
exit $status
