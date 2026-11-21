#!/bin/bash
# Builds the unmodified iOS app on Linux against Apple's iOS SDK.
#   scripts/linux-check.sh          VendettaKit, the app, its share and widget extensions, and VendettaTests
#                                   for arm64-apple-ios, linked with the Rust kit into the app and
#                                   its test bundle
#   scripts/linux-check.sh --isim [SELECTOR ...]
#                                   also runs VendettaTests in isim, one test per process,
#                                   six at a time (scripts/isim-tests.py); a SELECTOR such as
#                                   VendettaTests/AppModelTests/testName runs only those
# Needs XCODE_PIECES (the SDK and Swift runtime from Xcode, see docs/dev/apps.md), the
# Swift toolchain matching that Xcode at IOS_SWIFT, LLVM 23's ld64.lld (IOS_LD), and
# rustup's aarch64-apple-ios. Exits 2 when one is missing.
set -uo pipefail
ios=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$ios/.." && pwd)
share=$HOME/.local/share/vendetta-ios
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
# Parallel compile jobs: the build's share of the cores (tests/slot sets CARGO_BUILD_JOBS).
jobs=${CARGO_BUILD_JOBS:-$(nproc)}
# module NAME FLAGS... -- SOURCES...: compiles a module incrementally, one object a source under
# $out/obj/NAME, listed in $out/obj/NAME.objects. A source compiles again only when it, or what
# it depends on in its module or the modules it imports, changed (by content, not time).
module() {
  local name=$1 dir=$out/obj/$1 flags=()
  shift
  while [ "$1" != -- ]; do flags+=("$1"); shift; done
  shift
  mkdir -p "$dir"
  python3 "$ios/scripts/output-file-map.py" "$dir" "$ios" "$@" > "$dir.ofm.new" || return 1
  # An unchanged map keeps its time, so the driver keeps its record of the last build.
  if cmp -s "$dir.ofm.new" "$dir.ofm"; then rm "$dir.ofm.new"; else mv "$dir.ofm.new" "$dir.ofm"; fi
  rm -f "$dir.objects"
  swiftc -module-name "$name" -incremental -enable-incremental-file-hashing -enable-batch-mode -j "$jobs" \
    -output-file-map "$dir.ofm" "${flags[@]}" -c "$@" || return 1
  python3 "$ios/scripts/output-file-map.py" --objects "$dir.ofm" > "$dir.objects"
}
# The objects of modules, for the linker.
objects() { local m; for m in "$@"; do cat "$out/obj/$m.objects"; done; }

step "Rust kit (aarch64-apple-ios)"
if PATH="$HOME/.cargo/bin:$PATH" bash -c '
  rustup target add aarch64-apple-ios > /dev/null &&
  cargo rustc --quiet --manifest-path "$0/Cargo.toml" --locked -p vendetta-kit --lib \
    --crate-type staticlib --features ffi --release --target aarch64-apple-ios' "$root"; then
  kit_lib=${CARGO_TARGET_DIR:-$root/target}/aarch64-apple-ios/release
else
  fail "Rust kit"; kit_lib=
fi

step "VendettaKit"
pkg=$ios/Packages/VendettaKit
mapfile -t kit < <(sources "$pkg/Sources/VendettaKit")
module VendettaKit -parse-as-library -enable-testing \
  -I "$pkg/FFI/include" -emit-module -emit-module-path "$out/VendettaKit.swiftmodule" -- "${kit[@]}" || fail "VendettaKit"

step "ShareQueue"
module ShareQueue -parse-as-library -enable-testing -application-extension \
  -emit-module -emit-module-path "$out/ShareQueue.swiftmodule" -- "$pkg/Sources/ShareQueue/"*.swift || fail "ShareQueue"

step "LiveActivity"
module LiveActivity -parse-as-library -enable-testing -application-extension \
  -emit-module -emit-module-path "$out/LiveActivity.swiftmodule" -- "$pkg/Sources/LiveActivity/"*.swift || fail "LiveActivity"

step "VendettaWidgets (the Live Activities)"
mapfile -t widgets < <(sources "$ios/Widgets")
module VendettaWidgets -parse-as-library -D DEBUG -application-extension -I "$out" -- "${widgets[@]}" \
  || fail "the widget extension"

step "VendettaShare (the share extension)"
mapfile -t appex < <(sources "$ios/Share")
# Xcode refuses to archive an extension built without APPLICATION_EXTENSION_API_ONLY.
grep -q 'APPLICATION_EXTENSION_API_ONLY = NO' "$ios/Vendetta.xcodeproj/project.pbxproj" \
  && fail "an extension target sets APPLICATION_EXTENSION_API_ONLY = NO; Xcode refuses it"
module VendettaShare -parse-as-library -D DEBUG -application-extension -I "$out" -- "${appex[@]}" \
  || fail "the share extension"

step "Vendetta (the app)"
mapfile -t app < <(sources "$ios/App/Sources")
module Vendetta -parse-as-library -enable-testing -D DEBUG \
  -I "$out" -I "$pkg/FFI/include" -emit-module -emit-module-path "$out/Vendetta.swiftmodule" -- "${app[@]}" \
  || fail "the app"

step "VendettaTests"
mapfile -t tests < <(sources "$ios/App/Tests")
module VendettaTests -parse-as-library -D DEBUG \
  -I "$out" -I "$pkg/FFI/include" -F "$platform/Library/Frameworks" -I "$platform/usr/lib" -- "${tests[@]}" \
  || fail "VendettaTests"

step "link"
if [ $status = 0 ] && [ -n "$kit_lib" ]; then
  clang_rt=$(ls -d "$runtime"/clang/*/lib/darwin | head -1)/libclang_rt.ios.a
  link() {
    # Private frameworks the SDK's modules name are absent from its stubs: harmless.
    "$ld" -arch arm64 -platform_version ios 17.0 "$sdk_version" -syslibroot "$sdk" "$@" \
      -L "$runtime/swift/iphoneos" -L "$sdk/usr/lib/swift" -lSystem -lobjc "$clang_rt" 2>&1 \
      | grep -v 'auto-linked framework not found'
    return "${PIPESTATUS[0]}"
  }
  link -execute -dead_strip -o "$out/Vendetta" $(objects Vendetta VendettaKit ShareQueue LiveActivity) \
    "$kit_lib/libvendetta_kit.a" -rpath /usr/lib/swift -rpath @executable_path/Frameworks || fail "linking the app"
  # An app extension starts in NSExtensionMain, as Xcode links it.
  link -execute -dead_strip -e _NSExtensionMain -o "$out/VendettaShare" $(objects VendettaShare ShareQueue) \
    -framework Foundation -rpath /usr/lib/swift -rpath @executable_path/../../Frameworks || fail "linking the share extension"
  # A widget extension's @main WidgetBundle is its entry point.
  link -execute -dead_strip -o "$out/VendettaWidgets" $(objects VendettaWidgets LiveActivity) \
    -rpath /usr/lib/swift -rpath @executable_path/../../Frameworks || fail "linking the widget extension"
  link -bundle -bundle_loader "$out/Vendetta" -o "$out/VendettaTests" $(objects VendettaTests) \
    -F "$platform/Library/Frameworks" -framework XCTest -L "$platform/usr/lib" -lXCTestSwiftSupport \
    || fail "linking VendettaTests"
else
  echo "skipped: an earlier step failed"
fi

if [ "${1:-}" = --isim ]; then
  step "VendettaTests in isim"
  tools=$share/tools
  [ -x "$HOME/.local/bin/isim" ] && [ -e "$tools/isim_shim.py" ] || missing "isim and $tools"
  kitdir=$("$tools/isim_kit.sh" "$root") || fail "isim kit"
  # The shim rewrites what it patches each time: shimmed into a copy of its own, only what
  # changed reaches the app's folder, so isim's build skips the modules whose sources did not.
  ISIM_SRC=$ios ISIM_KIT_DIR=$kitdir python3 "$tools/isim_shim.py" "$out/isim-shim" || fail "isim shim"
  # The app counts what each test runs, for choosing tests by what a change touches (isim-impact.py).
  python3 "$ios/scripts/isim-coverage-shim.py" "$out/isim-shim" || fail "isim shim"
  rsync -r --links --perms --checksum --delete --exclude /build --exclude /.build "$out/isim-shim/" "$out/isim-app/" \
    || fail "isim shim"
  # One test per process, each capped at 8 GB, several at once: isim keeps every AppModel's memory until its process ends.
  ISIM_COVERAGE=1 python3 "$ios/scripts/isim-tests.py" "$out/isim-app" "${@:2}" \
    || fail "isim tests"
fi

[ $status = 0 ] && echo "linux-check: passed" || echo "linux-check: FAILED"
exit $status
