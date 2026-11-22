# iOS checks

The iOS app's checks on Linux ([Apps](apps.md) holds the area's files and rules).

iOS changes run `ios/scripts/kit-test.sh` on Linux, which builds the kit's Linux library and runs
VendettaKit's `swift test` with the swift.org toolchain in `~/.local/share/swift-toolchains`
(or `IOS_SWIFT`, or `swift` on `PATH`); on a Mac, `ios/scripts/kit.sh apple` first. CI runs the app's tests and builds an unsigned IPA.

App changes (`ios/App`, `ios/Share`, `ios/Widgets`, the kit, the project) also run `ios/scripts/linux-check.sh`, which builds
the unmodified VendettaKit, app, share and widget extensions, and VendettaTests for arm64-apple-ios against Apple's SDK and
links the app, the extensions, and the test bundle; `--isim` then runs VendettaTests in isim
(`scripts/isim-tests.py`): built once, then one test per process under `systemd-run --user --scope
-p MemoryMax=8G`, since isim keeps each AppModel's memory until its process ends, six at a time
(`ISIM_TEST_JOBS`), the longest by their last run first; `--isim VendettaTests/Class/testName`
runs only that. Both builds are incremental: the arm64 one keeps an object a source under
`target/ios-linux/obj`, and isim's runs through `scripts/isim-incremental.py`, which gives isim's
build swiftc's incremental driver. `tests/run.py --changed` runs only the VendettaTests that ran
what changed, or the build alone: isim's build of the app counts what runs
(`scripts/isim-coverage.c`) and each passing test's functions are recorded by the lines of the
source they ran (`scripts/isim-impact.py`, kept in the shared git folder's `vendetta-isim-impact`
for every worktree). A change to anything else the tests depend on (VendettaKit, the kit, the
project, test helpers outside a test function) runs them all. It needs, on this machine:
- `~/.local/share/vendetta-ios/xcode/current`: the iPhoneOS SDK, the iPhoneOS platform's XCTest,
  and Xcode's `usr/lib/swift` and `usr/lib/clang`, as the Mac runner's Xcode has them
  (`XCODE_PIECES` names another). Never commit them.
- The swift.org Linux toolchain of the Swift that Xcode ships (`IOS_SWIFT`; Xcode 27.2 is Swift
  6.4.2), LLVM 23's `ld64.lld` (`IOS_LD`), and rustup's `aarch64-apple-ios`.
- For `--isim`: isim and `~/.local/share/vendetta-ios/tools` (`isim_shim.py`, `isim_kit.sh`).

The `scripts/isim-*.sh` scenarios drive the app on its own mock: `--build` builds it as `--isim`
does and into the same folder (`scripts/isim-build.sh`), and every case starts at once, each its
own isim process with its own device data. isim's frames and the in-app mock share the main
thread, so a step that needs the mock's answer waits for the screen (`drive`, `until_has`,
`until_says` in `scripts/isim-scenario.sh`) rather than a fixed `wait`, which a busy machine outruns.

The script differs from Xcode in two ways: iOS 27's `@State` macro has only a macOS plugin, so it
compiles against a copy of SwiftUICore without that macro (State the property wrapper), and asset
catalogs, Info.plist, signing, and the UI tests are not built.
