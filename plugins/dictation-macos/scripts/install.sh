#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PACKAGE_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
APP_NAME="Muxscope Dictation.app"
SOURCE_APP="${PACKAGE_DIR}/dist/${APP_NAME}"
INSTALL_ROOT="${MUXSCOPE_DICTATION_INSTALL_ROOT:-${HOME}/Applications}"
DESTINATION_APP="${INSTALL_ROOT}/${APP_NAME}"

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "plugins/dictation-macos/scripts/install.sh must run on macOS" >&2
    exit 2
fi
if [[ ! -d "${SOURCE_APP}" ]]; then
    echo "build the app first with plugins/dictation-macos/scripts/build-app.sh" >&2
    exit 2
fi
if [[ "${INSTALL_ROOT}" == "/" || -z "${INSTALL_ROOT}" ]]; then
    echo "refusing unsafe install root: ${INSTALL_ROOT}" >&2
    exit 2
fi

mkdir -p "${INSTALL_ROOT}"
STAGED_APP="$(mktemp -d "${INSTALL_ROOT}/.muxscope-dictation-install.XXXXXX")"
trap 'rm -rf "${STAGED_APP}"' EXIT
ditto "${SOURCE_APP}" "${STAGED_APP}/${APP_NAME}"
codesign --verify --deep --strict "${STAGED_APP}/${APP_NAME}"

BACKUP_APP=""
if [[ -e "${DESTINATION_APP}" ]]; then
    BACKUP_APP="${INSTALL_ROOT}/Muxscope Dictation.previous.$(date +%Y%m%d%H%M%S).app"
    mv "${DESTINATION_APP}" "${BACKUP_APP}"
fi
if ! mv "${STAGED_APP}/${APP_NAME}" "${DESTINATION_APP}"; then
    if [[ -n "${BACKUP_APP}" && -e "${BACKUP_APP}" ]]; then
        mv "${BACKUP_APP}" "${DESTINATION_APP}"
    fi
    exit 1
fi

echo "Installed ${DESTINATION_APP}"
if [[ -n "${BACKUP_APP}" ]]; then
    echo "Previous installation retained at ${BACKUP_APP}"
fi
