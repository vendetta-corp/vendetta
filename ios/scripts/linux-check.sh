#!/bin/bash
# Builds the unmodified iOS app on Linux against Apple's iOS SDK.
#   scripts/linux-check.sh          MuxscopeKit, the app, its share and widget extensions, and MuxscopeTests
#                                   for arm64-apple-ios, linked with the Rust kit into the app and
#                                   its test bundle
#   scripts/linux-check.sh --isim   also runs MuxscopeTests in isim
# Needs XCODE_PIECES (the SDK and Swift runtime from Xcode, see docs/dev/apps.md), the
# Swift toolchain matching that Xcode at IOS_SWIFT, LLVM 23's ld64.lld (IOS_LD), and
# rustup's aarch64-apple-ios. Exits 2 when one is missing.
set -uo pipefail
ios=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$ios/.." && pwd)
share=$HOME/.local/share/muxscope-ios
dev=${XCODE_PIECES:-$share/xcode/current}
swift=${IOS_SWIFT:-$HOME/.local/share/swift-toolchains/swift-6.4.2}
out=${LINUX_CHECK_OUT:-$root/target/ios-linux}
export LD_LIBRARY_PATH=$HOME/.local/share/swift-toolchains/compat${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}

sdk=$dev/Platforms/iPhoneOS.platform/Developer/SDKs/iPhoneOS.sdk
platform=$dev/Platforms/iPhoneOS.platform/Developer
runtime=$dev/Toolchains/XcodeDefault.xctoolchain/usr/lib
missing() { echo "linux-check: missing $1" >&2; exit 2; }
[ -d "$sdk" ] || missing "the iOS SDK at $sdk (set XCODE_PIECES)"
[ -x "$swift/usr/bin/swiftc" ] || missing "Swift at $swift (set IOS_SWIFT)"
[ -x "$HOME/.cargo/bin/rustup" ] || missing "rustup"
ld=${IOS_LD:-ld64.lld}
"$ld" --version 2>/dev/null | grep -qE 'LLD (2[3-9]|[3-9][0-9])' || missing "ld64.lld from LLVM 23 or later (set IOS_LD)"

target=arm64-apple-ios17.0
sdk_version=$(sed -n 's/.*"Version" *: *"\([0-9.]*\)".*/\1/p' "$sdk/SDKSettings.json" | head -1)
mkdir -p "$out"
status=0
step() { printf '== %s\n' "$1"; }
fail() { echo "FAILED: $1"; status=1; }

# iOS 27's SwiftUI declares @State as a macro whose plugin only runs on macOS; State is
# still a property wrapper, so a copy of SwiftUICore without the macro takes its place.
overlay=$out/overlay
if [ ! -e "$overlay/.done" ] || [ "$sdk/SDKSettings.json" -nt "$overlay/.done" ]; then
  mkdir -p "$overlay"
  rm -rf "$overlay/SwiftUICore.framework"
  cp -R "$sdk/System/Library/Frameworks/SwiftUICore.framework" "$overlay/"
  for f in "$overlay"/SwiftUICore.framework/Modules/SwiftUICore.swiftmodule/*.swiftinterface; do
    perl -0pi -e 's/^\@attached\(accessor[^\n]*public macro State(<Value>)?\([^\n]*\n[^\n]*\n\)\n//mg' "$f"
  done
  grep -q 'public macro State\b' "$overlay"/SwiftUICore.framework/Modules/SwiftUICore.swiftmodule/*.swiftinterface \
    && { echo "linux-check: could not take @State's macro out of SwiftUICore" >&2; exit 1; }
  touch "$overlay/.done"
fi

swiftc() {
  "$swift/usr/bin/swiftc" -target "$target" -sdk "$sdk" -F "$overlay" -swift-version 5 -Onone -Xfrontend -enable-cross-import-overlays \
    -resource-dir "$runtime/swift" -module-cache-path "$out/module-cache" "$@"
}
# Swift files under a folder, in a stable order.
sources() { find "$@" -name '*.swift' -print0 | sort -z | xargs -0 printf '%s\n'; }

step "Rust kit (aarch64-apple-ios)"
if PATH="$HOME/.cargo/bin:$PATH" bash -c '
  rustup target add aarch64-apple-ios > /dev/null &&
  cargo rustc --quiet --manifest-path "$0/Cargo.toml" --locked -p muxscope-kit --lib \
    --crate-type staticlib --features ffi --release --target aarch64-apple-ios' "$root"; then
  kit_lib=${CARGO_TARGET_DIR:-$root/target}/aarch64-apple-ios/release
else
  fail "Rust kit"; kit_lib=
fi

step "MuxscopeKit"
pkg=$ios/Packages/MuxscopeKit
mapfile -t kit < <(sources "$pkg/Sources/MuxscopeKit")
swiftc -module-name MuxscopeKit -parse-as-library -wmo -enable-testing \
  -I "$pkg/FFI/include" -emit-module -emit-module-path "$out/MuxscopeKit.swiftmodule" \
  -c -o "$out/MuxscopeKit.o" "${kit[@]}" || fail "MuxscopeKit"

step "ShareQueue"
swiftc -module-name ShareQueue -parse-as-library -wmo -enable-testing -application-extension \
  -emit-module -emit-module-path "$out/ShareQueue.swiftmodule" \
  -c -o "$out/ShareQueue.o" "$pkg/Sources/ShareQueue/"*.swift || fail "ShareQueue"

step "LiveActivity"
swiftc -module-name LiveActivity -parse-as-library -wmo -enable-testing -application-extension \
  -emit-module -emit-module-path "$out/LiveActivity.swiftmodule" \
  -c -o "$out/LiveActivity.o" "$pkg/Sources/LiveActivity/"*.swift || fail "LiveActivity"

step "MuxscopeWidgets (the Live Activities)"
mapfile -t widgets < <(sources "$ios/Widgets")
swiftc -module-name MuxscopeWidgets -parse-as-library -wmo -D DEBUG -application-extension -I "$out" \
  -c -o "$out/MuxscopeWidgets.o" "${widgets[@]}" || fail "the widget extension"

step "MuxscopeShare (the share extension)"
mapfile -t appex < <(sources "$ios/Share")
# Xcode refuses to archive an extension built without APPLICATION_EXTENSION_API_ONLY.
grep -q 'APPLICATION_EXTENSION_API_ONLY = NO' "$ios/Muxscope.xcodeproj/project.pbxproj" \
  && fail "an extension target sets APPLICATION_EXTENSION_API_ONLY = NO; Xcode refuses it"
swiftc -module-name MuxscopeShare -parse-as-library -wmo -D DEBUG -application-extension -I "$out" \
  -c -o "$out/MuxscopeShare.o" "${appex[@]}" || fail "the share extension"

step "Muxscope (the app)"
mapfile -t app < <(sources "$ios/App/Sources")
swiftc -module-name Muxscope -parse-as-library -wmo -enable-testing -D DEBUG \
  -I "$out" -I "$pkg/FFI/include" -emit-module -emit-module-path "$out/Muxscope.swiftmodule" \
  -c -o "$out/Muxscope.o" "${app[@]}" || fail "the app"

step "MuxscopeTests"
mapfile -t tests < <(sources "$ios/App/Tests")
swiftc -module-name MuxscopeTests -parse-as-library -wmo -D DEBUG \
  -I "$out" -I "$pkg/FFI/include" -F "$platform/Library/Frameworks" -I "$platform/usr/lib" \
  -c -o "$out/MuxscopeTests.o" "${tests[@]}" || fail "MuxscopeTests"

step "link"
if [ -e "$out/Muxscope.o" ] && [ -e "$out/MuxscopeKit.o" ] && [ -e "$out/MuxscopeTests.o" ] \
  && [ -e "$out/ShareQueue.o" ] && [ -e "$out/MuxscopeShare.o" ] && [ -e "$out/LiveActivity.o" ] \
  && [ -e "$out/MuxscopeWidgets.o" ] && [ -n "$kit_lib" ]; then
  clang_rt=$(ls -d "$runtime"/clang/*/lib/darwin | head -1)/libclang_rt.ios.a
  link() {
    # Private frameworks the SDK's modules name are absent from its stubs: harmless.
    "$ld" -arch arm64 -platform_version ios 17.0 "$sdk_version" -syslibroot "$sdk" "$@" \
      -L "$runtime/swift/iphoneos" -L "$sdk/usr/lib/swift" -lSystem -lobjc "$clang_rt" 2>&1 \
      | grep -v 'auto-linked framework not found'
    return "${PIPESTATUS[0]}"
  }
  link -execute -dead_strip -o "$out/Muxscope" "$out/Muxscope.o" "$out/MuxscopeKit.o" "$out/ShareQueue.o" \
    "$out/LiveActivity.o" "$kit_lib/libmuxscope_kit.a" -rpath /usr/lib/swift -rpath @executable_path/Frameworks || fail "linking the app"
  # An app extension starts in NSExtensionMain, as Xcode links it.
  link -execute -dead_strip -e _NSExtensionMain -o "$out/MuxscopeShare" "$out/MuxscopeShare.o" "$out/ShareQueue.o" \
    -framework Foundation -rpath /usr/lib/swift -rpath @executable_path/../../Frameworks || fail "linking the share extension"
  # A widget extension's @main WidgetBundle is its entry point.
  link -execute -dead_strip -o "$out/MuxscopeWidgets" "$out/MuxscopeWidgets.o" "$out/LiveActivity.o" \
    -rpath /usr/lib/swift -rpath @executable_path/../../Frameworks || fail "linking the widget extension"
  link -bundle -bundle_loader "$out/Muxscope" -o "$out/MuxscopeTests" "$out/MuxscopeTests.o" \
    -F "$platform/Library/Frameworks" -framework XCTest -L "$platform/usr/lib" -lXCTestSwiftSupport \
    || fail "linking MuxscopeTests"
else
  echo "skipped: an earlier step failed"
fi

if [ "${1:-}" = --isim ]; then
  step "MuxscopeTests in isim"
  # Media playback crashes isim's runtime; these classes run only on a device or Apple's simulator.
  isim_crashes="AudioFileTests EditorPlayerTests MarkedFrameTests VideoCacheTests"
  tools=$share/tools
  [ -x "$HOME/.local/bin/isim" ] && [ -e "$tools/isim_shim.py" ] || missing "isim and $tools"
  kitdir=$("$tools/isim_kit.sh" "$root") || fail "isim kit"
  ISIM_SRC=$ios ISIM_KIT_DIR=$kitdir python3 "$tools/isim_shim.py" "$out/isim-app" || fail "isim shim"
  # The whole suite runs near isim's 900 s default on a busy machine.
  (cd "$out/isim-app" && ISIM_TEST_TIMEOUT=${ISIM_TEST_TIMEOUT:-1800} ISIM_SWIFT_TOOLCHAIN=$HOME/.local/share/swift-toolchains/swift-6.2.4 \
    LD_LIBRARY_PATH=$HOME/.local/share/swift-toolchains/compat "$HOME/.local/bin/isim" test \
    -project Muxscope.xcodeproj -scheme Muxscope -only-testing:MuxscopeTests \
    $(printf -- '-skip-testing:MuxscopeTests/%s ' $isim_crashes)) \
    || fail "isim tests"
fi

[ $status = 0 ] && echo "linux-check: passed" || echo "linux-check: FAILED"
exit $status
