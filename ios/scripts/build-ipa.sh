#!/bin/bash
# Build an unsigned IPA for on-device signing (Feather, AltStore).
# Usage: scripts/build-ipa.sh /absolute/path/Vendetta.ipa [build-number]
# KIT_BUILT=1 takes the kit's XCFramework as built; IPA_DERIVED_DATA keeps Xcode's build there;
# IPA_LOG keeps Xcode's log there.
set -euo pipefail
OUTPUT=${1:?usage: build-ipa.sh /absolute/path/Vendetta.ipa [build-number]}
case "$OUTPUT" in /*) ;; *) echo "IPA output must be an absolute path" >&2; exit 2 ;; esac
BUILD=${2:-}
cd "$(dirname "$0")/.."
# The shared Rust kit, which VendettaKit links as an XCFramework.
[ "${KIT_BUILT:-}" = 1 ] || PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH" scripts/kit.sh apple
WORK=$(mktemp -d)
trap '[ -z "${IPA_LOG:-}" ] || cp "$WORK/archive.log" "$IPA_LOG" 2>/dev/null; rm -rf "$WORK"' EXIT
DERIVED=${IPA_DERIVED_DATA:-$WORK/DerivedData}
if ! xcodebuild archive -project Vendetta.xcodeproj -scheme Vendetta -configuration Release \
  -destination generic/platform=iOS -archivePath "$WORK/Vendetta.xcarchive" \
  -derivedDataPath "$DERIVED" \
  CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO CODE_SIGN_IDENTITY="" \
  ${BUILD:+CURRENT_PROJECT_VERSION=$BUILD MARKETING_VERSION=$(cat VERSION).$BUILD} > "$WORK/archive.log" 2>&1; then
  grep -E "error:|\*\* " "$WORK/archive.log" | tail -40 || true
  tail -40 "$WORK/archive.log"
  exit 1
fi
mkdir "$WORK/Payload"
cp -R "$WORK/Vendetta.xcarchive/Products/Applications/Vendetta.app" "$WORK/Payload/"
mkdir -p "$(dirname "$OUTPUT")"
rm -f "$OUTPUT"
(cd "$WORK" && /usr/bin/zip -qry "$OUTPUT" Payload)
echo "built $OUTPUT"
