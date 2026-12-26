#!/bin/bash
# Builds the Rust kit and this checkout's app, patched for capturing, for the Linux simulator, into $S/build:
#   tests/slot --integration website/media/capture/ios/build.sh
. "$(dirname "$0")/env.sh"
ISIM_PATCH=$HERE/scratch_patch.py exec bash "$REPO/ios/scripts/isim-build.sh"
