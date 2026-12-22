#!/bin/bash
# Shims and builds this checkout's app and VendettaTests for isim, incrementally, into
# target/ios-linux/isim-app (LINUX_CHECK_OUT names another folder for it), and prints that
# folder. linux-check.sh --isim and the isim-*.sh scenarios share the build; isim checks run one
# at a time per host (tests/slot), so one never builds under another's running app.
# Needs isim and ~/.local/share/vendetta-ios/tools (docs/dev/apps.md).
set -uo pipefail
ios=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$ios/.." && pwd)
out=${LINUX_CHECK_OUT:-$root/target/ios-linux}
tools=$HOME/.local/share/vendetta-ios/tools
[ -x "$HOME/.local/bin/isim" ] && [ -e "$tools/isim_shim.py" ] || { echo "isim-build: missing isim and $tools" >&2; exit 2; }
kitdir=$("$tools/isim_kit.sh" "$root") || { echo "isim-build: the isim kit FAILED" >&2; exit 1; }
# The shim rewrites what it patches each time: shimmed into a copy of its own, only what
# changed reaches the app's folder, so isim's build skips the modules whose sources did not.
ISIM_SRC=$ios ISIM_KIT_DIR=$kitdir python3 "$tools/isim_shim.py" "$out/isim-shim" >&2 || exit 1
# The app counts what each test runs, for choosing tests by what a change touches (isim-impact.py).
python3 "$ios/scripts/isim-coverage-shim.py" "$out/isim-shim" || exit 1
# isim's WidgetKit lacks this placement, which only moves the island's words beneath the camera.
sed -i '/\.dynamicIsland(verticalPlacement:/d' "$out/isim-shim/Widgets/VendettaWidgets.swift" || exit 1
# Its Foundation lacks this name.
find "$out/isim-shim/App" -name '*.swift' -exec \
  sed -i 's/NSLocale\.currentLocaleDidChangeNotification/Notification.Name("kCFLocaleCurrentLocaleDidChangeNotification")/' {} + || exit 1
# The website's captures change what isim draws wrong (website/media/capture/ios/scratch_patch.py).
[ -z "${ISIM_PATCH:-}" ] || python3 "$ISIM_PATCH" "$out/isim-shim" >&2 || exit 1
rsync -r --links --perms --checksum --delete --exclude /build --exclude /.build "$out/isim-shim/" "$out/isim-app/" || exit 1
ISIM_COVERAGE=1 python3 "$ios/scripts/isim-tests.py" --build-only "$out/isim-app" >&2 || exit 1
echo "$out/isim-app"
