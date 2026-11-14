#!/bin/bash
# Sign an unsigned IPA with a distribution certificate and provisioning profiles, on Linux or macOS.
# Usage: scripts/sign-ipa.sh unsigned.ipa signed.ipa
# SIGNING_DIR (default ~/.local/share/muxscope-ios/signing) holds adhoc.p12, adhoc.password,
# adhoc.mobileprovision (the app's profile), share.mobileprovision (the share extension's, for
# the app's bundle ID plus .share), widget.mobileprovision (the Live Activities extension's, for
# the app's bundle ID plus .widgets), and optionally display_name, the name under the app's icon.
# Without an extension's profile that extension is left out.
# Bundle IDs, team, App Groups, and push environment come from the profiles.
# Requires rcodesign (apple-codesign) and openssl.
set -euo pipefail
INPUT=$(realpath "${1:?usage: sign-ipa.sh unsigned.ipa signed.ipa}")
OUTPUT=${2:?usage: sign-ipa.sh unsigned.ipa signed.ipa}
OUTPUT=$(cd "$(dirname "$OUTPUT")" && pwd)/$(basename "$OUTPUT")
DIR=${SIGNING_DIR:-$HOME/.local/share/muxscope-ios/signing}
umask 077
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
openssl pkcs12 -in "$DIR/adhoc.p12" -passin "file:$DIR/adhoc.password" -nodes -legacy -out "$WORK/identity.pem" 2>/dev/null \
  || openssl pkcs12 -in "$DIR/adhoc.p12" -passin "file:$DIR/adhoc.password" -nodes -out "$WORK/identity.pem"
(cd "$WORK" && unzip -q "$INPUT")
APP=$(echo "$WORK"/Payload/*.app)
SHARE=PlugIns/MuxscopeShare.appex
WIDGETS=PlugIns/MuxscopeWidgets.appex
ARGS=()

# Embeds a bundle's profile, names the bundle as the profile does, and writes its entitlements
# from the profile; SCOPE is rcodesign's path scope for a nested bundle.
sign_bundle() {
  local bundle=$1 profile=$2 scope=$3 plist
  plist=$WORK/entitlements-$(basename "$bundle").plist
  openssl smime -inform der -verify -noverify -in "$profile" -out "$WORK/profile.plist" 2>/dev/null
  cp "$profile" "$bundle/embedded.mobileprovision"
  python3 -I - "$WORK/profile.plist" "$bundle/Info.plist" "$plist" "$DIR/display_name" <<'PY'
import os, plistlib, sys
profile = plistlib.load(open(sys.argv[1], 'rb'))['Entitlements']
app_id = profile['application-identifier']
team = profile['com.apple.developer.team-identifier']
info = plistlib.load(open(sys.argv[2], 'rb'))
info['CFBundleIdentifier'] = app_id.removeprefix(team + '.')
if os.path.exists(sys.argv[4]):
    info['CFBundleDisplayName'] = open(sys.argv[4]).read().strip()
plistlib.dump(info, open(sys.argv[2], 'wb'), fmt=plistlib.FMT_BINARY)
entitlements = {'application-identifier': app_id, 'com.apple.developer.team-identifier': team,
                'get-task-allow': profile.get('get-task-allow', False), 'keychain-access-groups': [app_id]}
for key in ('aps-environment', 'beta-reports-active', 'com.apple.security.application-groups'):
    if key in profile:
        entitlements[key] = profile[key]
plistlib.dump(entitlements, open(sys.argv[3], 'wb'))
print(f"Signing as {info['CFBundleIdentifier']} for team {team}")
PY
  ARGS+=(--entitlements-xml-file "$scope$plist")
}
bundle_id() { python3 -I -c 'import plistlib, sys; print(plistlib.load(open(sys.argv[1], "rb"))["CFBundleIdentifier"])' "$1"; }

sign_bundle "$APP" "$DIR/adhoc.mobileprovision" ""
# Signs extension BUNDLE with PROFILE, checking it is the app's bundle ID plus SUFFIX, or
# leaves it out without that profile.
sign_extension() {
  local bundle=$1 profile=$2 suffix=$3 name=$4
  [ -d "$APP/$bundle" ] || return 0
  if [ -f "$DIR/$profile" ]; then
    sign_bundle "$APP/$bundle" "$DIR/$profile" "$bundle:"
    [ "$(bundle_id "$APP/$bundle/Info.plist")" = "$(bundle_id "$APP/Info.plist")$suffix" ] \
      || { echo "$profile is not for the app's bundle ID plus $suffix"; exit 1; }
  else
    echo "No $profile: leaving the $name out"
    rm -rf "${APP:?}/$bundle"
  fi
}
sign_extension "$SHARE" share.mobileprovision .share "share extension"
sign_extension "$WIDGETS" widget.mobileprovision .widgets "Live Activities extension"
rmdir "$APP/PlugIns" 2> /dev/null || true
rcodesign sign --pem-file "$WORK/identity.pem" "${ARGS[@]}" "$APP" > "$WORK/sign.log" 2>&1 \
  || { tail -20 "$WORK/sign.log"; exit 1; }
chmod -R u=rwX,go=rX "$WORK/Payload"
rm -f "$OUTPUT"
(cd "$WORK" && zip -qry "$OUTPUT" Payload)
chmod 644 "$OUTPUT"
echo "$OUTPUT"
