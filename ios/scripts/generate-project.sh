#!/bin/bash
# Regenerate Muxscope.xcodeproj from project.yml with XcodeGen 2.44.1, natively
# on macOS or in a Swift container elsewhere.
set -euo pipefail
cd "$(dirname "$0")/.."
if command -v xcodegen > /dev/null; then
  exec xcodegen generate --spec project.yml
fi
CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/muxscope-xcodegen"
if [ ! -x "$CACHE/.build/release/xcodegen" ]; then
  rm -rf "$CACHE"
  git clone -q --depth 1 --branch 2.44.1 https://github.com/yonaskolb/XcodeGen.git "$CACHE"
  docker run --rm -v "$CACHE":/src -w /src swift:6.2 swift build -c release --product xcodegen
fi
# Presets resolve relative to the build path, so mount the sources at /src.
docker run --rm -e USER=builder -e LOGNAME=builder -v "$PWD":/work -v "$CACHE":/src -w /work swift:6.2 \
  bash -c "/src/.build/release/xcodegen generate --spec project.yml && chown -R $(id -u):$(id -g) Muxscope.xcodeproj App Share"
