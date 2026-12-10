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
runs only that. A test that crashes runs once more, its first log kept as `.log.crash`: isim's
runtime now and then segfaults one that passes. Both builds are incremental: the arm64 one keeps an object a source under
`target/ios-linux/obj`, and isim's runs through `scripts/isim-incremental.py`, which gives isim's
build swiftc's incremental driver. `tests/run.py --tier real --changed` (isim is never in the gate) runs only the VendettaTests that ran
what changed, or the build alone: isim's build of the app counts what runs
(`scripts/isim-coverage.c`) and each passing test's functions are recorded by the lines of the
source they ran (`scripts/isim-impact.py`, kept in the shared git folder's `vendetta-isim-impact`
for every worktree). A change to anything else the tests depend on (VendettaKit, the kit, the
project, test helpers outside a test function) runs them all. It needs, on this host:
- `~/.local/share/vendetta-ios/xcode/current`: the iPhoneOS SDK, the iPhoneOS platform's XCTest,
  and Xcode's `usr/lib/swift` and `usr/lib/clang`, as the Mac runner's Xcode has them
  (`XCODE_PIECES` names another). Never commit them.
- The swift.org Linux toolchain of the Swift that Xcode ships (`IOS_SWIFT`; Xcode 27.2 is Swift
  6.4.2), LLVM 23's `ld64.lld` (`IOS_LD`), and rustup's `aarch64-apple-ios`.
- For `--isim`: isim and `~/.local/share/vendetta-ios/tools` (`isim_shim.py`, `isim_kit.sh`).

`tests/slot` runs iOS checks up to `VENDETTA_IOS_SLOTS` (3) at once across checkouts and one at a
time per checkout, whose checks share its `target/ios-linux` (or `LINUX_CHECK_OUT`): the build,
device data, and results. Between checkouts isim shares nothing but the impact records, written
whole by rename; each isim process keeps its own device data, control FIFO, and web engine socket,
under its scope's memory cap.

What a screen shows for a state is a VendettaTests test on the model it draws from (an `AppModel` on
`MockServer`, the mock's knobs set as statics or with `setenv`; `AppModelTests`), never a scenario:
they run in seconds where a scenario takes minutes and fails under load. Logic a view decides
inline moves to a type the test can call (`ComposerButtons`). The scenarios keep what only the
running app shows: `scripts/isim-smoke.sh` (the real tier: launch, a chat sent, a dialog answered,
a plugin page, the fleet's fallback) and, nightly, the web engine's pages and screens drawn whole.

The `scripts/isim-*.sh` scenarios drive the app on its own mock: `--build` builds it as `--isim`
does and into the same folder (`scripts/isim-build.sh`), and every case starts at once, each its
own isim process with its own device data. isim's frames and the in-app mock share the main
thread, so a step that needs the mock's answer waits for the screen (`drive`, `until_has`,
`until_says` in `scripts/isim-scenario.sh`) rather than a fixed `wait`, which a busy host outruns.
`MUX_LONG_CHAT=N` gives the mock a running chat, `t-long`, of N messages, its agent's replies long
Markdown (`MUX_LONG_ITEMS` list items each, 8; 0 for short ones), all but the newest 20 held as older pages: for how a
long chat draws. isim lays out few of them in reasonable time; keep N and the items small there.
`MUX_ARRIVALS=TOPIC` makes a chat busy, as the Master is: a message every `MUX_ARRIVALS_MS` (1500),
by turns the owner's from elsewhere and the agent's.

Pages (`WKWebView`) draw in isim only with its web engine, `isim-webkit`, which isim's releases
do not ship: build it from isim's `isim/runtime/isim-webkit.c` at the installed release's tag
against the host's WebKitGTK 6.0 and `gtk4-broadwayd` (`cc -O2 -std=gnu11 $(pkg-config --cflags
webkitgtk-6.0 gtk4) isim-webkit.c -o isim-webkit $(pkg-config --libs webkitgtk-6.0 gtk4)`) and
put it at `~/.local/lib/isim/helpers/isim-webkit-VERSION` (the isim release's), which
`isim-tests.py` and the scenarios use, or name another in `ISIM_WEBKIT_HELPER`. Without it a page
is a placeholder, and a test that needs the engine skips with its reason (`VENDETTA_ISIM_NO_WEB_ENGINE`). `isim-apps.sh` and
`isim-previews.sh` then wait on the engine's log (`ISIM_WEBKIT_DEBUG`) for a page to finish, and
count isim's synthetic taps in a page as gestures (`MUX_SYNTHETIC_TAPS`, DEBUG only). isim's
engine draws pages light whatever the app's mode, lays a web view out at its scaled size, and is
slow to answer a page (seconds); an iPhone's is none of these.

The script differs from Xcode in two ways: iOS 27's `@State` macro has only a macOS plugin, so it
compiles against a copy of SwiftUICore without that macro (State the property wrapper), and asset
catalogs, Info.plist, signing, and the UI tests are not built.
