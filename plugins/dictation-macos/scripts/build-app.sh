#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PACKAGE_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPOSITORY_DIR="$(cd "${PACKAGE_DIR}/../.." && pwd)"
DIST_DIR="${PACKAGE_DIR}/dist"
APP_NAME="Muxscope Dictation.app"
APP_PATH="${DIST_DIR}/${APP_NAME}"
ENTITLEMENTS="${PACKAGE_DIR}/Resources/MuxscopeDictation.entitlements"
HELPER="muxscope-dictation"
BUILD_ARCH="${MUXSCOPE_DICTATION_BUILD_ARCH:-$(uname -m)}"
LOCAL_CODESIGN_IDENTITY="${MUXSCOPE_DICTATION_LOCAL_CODESIGN_IDENTITY:-Muxscope Dictation Local Code Signing}"

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "plugins/dictation-macos/scripts/build-app.sh must run on macOS" >&2
    exit 2
fi

case "${BUILD_ARCH}" in
    arm64)
        RUST_TARGET="aarch64-apple-darwin"
        ;;
    x86_64)
        RUST_TARGET="x86_64-apple-darwin"
        ;;
    *)
        echo "unsupported MUXSCOPE_DICTATION_BUILD_ARCH: ${BUILD_ARCH}" >&2
        exit 2
        ;;
esac

STAGING_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/muxscope-dictation-app.XXXXXX")"
trap 'rm -rf "${STAGING_ROOT}"' EXIT
STAGED_APP="${STAGING_ROOT}/${APP_NAME}"

cd "${REPOSITORY_DIR}"
cargo build \
    --release \
    --locked \
    --target "${RUST_TARGET}" \
    -p muxscope-dictation-plugin

swift build \
    --package-path "${PACKAGE_DIR}" \
    --configuration release \
    --arch "${BUILD_ARCH}"
SWIFT_BIN_DIR="$(
    swift build \
        --package-path "${PACKAGE_DIR}" \
        --configuration release \
        --arch "${BUILD_ARCH}" \
        --show-bin-path
)"
RUST_BIN_DIR="${CARGO_TARGET_DIR:-${REPOSITORY_DIR}/target}/${RUST_TARGET}/release"

mkdir -p \
    "${STAGED_APP}/Contents/MacOS" \
    "${STAGED_APP}/Contents/Helpers" \
    "${STAGED_APP}/Contents/Resources"
install -m 755 \
    "${SWIFT_BIN_DIR}/muxscope-dictation-macos" \
    "${STAGED_APP}/Contents/MacOS/muxscope-dictation-macos"
install -m 755 \
    "${RUST_BIN_DIR}/${HELPER}" \
    "${STAGED_APP}/Contents/Helpers/${HELPER}"
install -m 644 \
    "${PACKAGE_DIR}/Resources/Info.plist" \
    "${STAGED_APP}/Contents/Info.plist"

plutil -lint "${STAGED_APP}/Contents/Info.plist"
plutil -lint "${ENTITLEMENTS}"

if [[ -z "${CODESIGN_IDENTITY+x}" ]]; then
    if security find-identity -v -p codesigning 2>/dev/null \
        | grep -Fq "\"${LOCAL_CODESIGN_IDENTITY}\""; then
        CODESIGN_IDENTITY="${LOCAL_CODESIGN_IDENTITY}"
    else
        CODESIGN_IDENTITY="-"
    fi
fi

if [[ "${CODESIGN_IDENTITY}" == "-" || "${CODESIGN_IDENTITY}" == "${LOCAL_CODESIGN_IDENTITY}" ]]; then
    DEFAULT_CODESIGN_TIMESTAMP="none"
else
    DEFAULT_CODESIGN_TIMESTAMP="auto"
fi
CODESIGN_TIMESTAMP="${CODESIGN_TIMESTAMP:-${DEFAULT_CODESIGN_TIMESTAMP}}"
case "${CODESIGN_TIMESTAMP}" in
    auto | none)
        ;;
    *)
        echo "unsupported CODESIGN_TIMESTAMP: ${CODESIGN_TIMESTAMP} (expected auto or none)" >&2
        exit 2
        ;;
esac

if [[ "${CODESIGN_IDENTITY}" == "-" ]]; then
    SIGN_OPTIONS=(--force --sign - --timestamp=none)
else
    SIGN_OPTIONS=(--force --sign "${CODESIGN_IDENTITY}" --options runtime)
    if [[ "${CODESIGN_TIMESTAMP}" == "auto" ]]; then
        SIGN_OPTIONS+=(--timestamp)
    else
        SIGN_OPTIONS+=(--timestamp=none)
    fi
fi
echo "Signing ${APP_NAME} with ${CODESIGN_IDENTITY} (timestamp: ${CODESIGN_TIMESTAMP})"
codesign \
    "${SIGN_OPTIONS[@]}" \
    --entitlements "${ENTITLEMENTS}" \
    "${STAGED_APP}/Contents/Helpers/${HELPER}"
codesign \
    "${SIGN_OPTIONS[@]}" \
    --entitlements "${ENTITLEMENTS}" \
    "${STAGED_APP}"
codesign --verify --deep --strict "${STAGED_APP}"

mkdir -p "${DIST_DIR}"
if [[ -e "${APP_PATH}" ]]; then
    rm -rf "${APP_PATH}"
fi
mv "${STAGED_APP}" "${APP_PATH}"
echo "Built ${APP_PATH}"
