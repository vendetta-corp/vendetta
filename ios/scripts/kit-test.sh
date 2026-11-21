#!/bin/sh
# Runs VendettaKit's tests on Linux: builds the Rust kit's Linux library, then
# `swift test` with the Swift at IOS_SWIFT, else ~/.local/share/swift-toolchains/swift-6.4.2,
# else `swift` on PATH. Arguments go to `swift test`, such as `--filter FixtureTests`; tests run
# in parallel processes.
# Exits 2 when no Swift is found.
set -eu
ios=$(cd "$(dirname "$0")/.." && pwd)
toolchains=$HOME/.local/share/swift-toolchains
swift=${IOS_SWIFT:-$toolchains/swift-6.4.2}
if [ -x "$swift/usr/bin/swift" ]; then
  PATH=$swift/usr/bin:$PATH
elif ! command -v swift > /dev/null; then
  echo "kit-test: missing Swift at $swift or on PATH (set IOS_SWIFT)" >&2
  exit 2
fi
# The swift.org build wants the libncurses.so.6 this host may not have.
if [ -d "$toolchains/compat" ]; then
  LD_LIBRARY_PATH=$toolchains/compat${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}
  export LD_LIBRARY_PATH
fi
lib=$("$ios/scripts/kit.sh" linux)
# The default build system starts its linker without LD_LIBRARY_PATH. Tests run in parallel
# processes, the build's share of the cores (tests/slot sets CARGO_BUILD_JOBS); a failing one
# prints its output.
exec swift test --build-system native --package-path "$ios/Packages/VendettaKit" -Xlinker -L"$lib" \
  --parallel --num-workers "${CARGO_BUILD_JOBS:-$(nproc)}" "$@"
