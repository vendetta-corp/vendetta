#!/bin/bash
# Builds the Rust kit and the shimmed app copy for the Linux simulator, in $S.
# Usage: build.sh [--kit]   (--kit rebuilds the Rust kit first; needed once and after kit changes)
set -uo pipefail
. "$(dirname "$0")/env.sh"
if pgrep -u "$USER" -f "isim-runtime.*$S" > /dev/null; then echo "one of this capture's simulators is running" >&2; exit 1; fi
guard
if [ "${1:-}" = "--kit" ] || [ ! -f "$ISIM_KIT_DIR/libvendetta_kit.a" ]; then
  capped "$TOOLS/isim_kit.sh" "$WT" || exit 1
fi
guard
# As the owner's isim_build.sh, with this capture's scratch patch between the shim and the build.
python3 "$TOOLS/isim_shim.py" "$S/isim-app" || exit 1
python3 "$HERE/scratch_patch.py" "$S/isim-app" || exit 1
(cd "$S/isim-app" && ISIM_SWIFT_TOOLCHAIN=~/.local/share/swift-toolchains/swift-6.2.4 LD_LIBRARY_PATH=~/.local/share/swift-toolchains/compat \
  capped ~/.local/bin/isim build -project Vendetta.xcodeproj -scheme Vendetta 2>&1) | tee "$S/build.out" | grep -E " error|done:"
grep -q "done:" "$S/build.out"
