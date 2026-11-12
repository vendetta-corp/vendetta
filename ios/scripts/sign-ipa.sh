#!/bin/bash
# Sign an unsigned IPA with a distribution certificate and provisioning profile, on Linux or macOS.
# Usage: scripts/sign-ipa.sh unsigned.ipa signed.ipa
# SIGNING_DIR (default ~/.local/share/muxscope-ios/signing) holds adhoc.p12, adhoc.password
# and adhoc.mobileprovision, and optionally display_name, the name under the app's icon.
# The bundle ID, team and push environment come from the profile.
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
openssl smime -inform der -verify -noverify -in "$DIR/adhoc.mobileprovision" -out "$WORK/profile.plist" 2>/dev/null
(cd "$WORK" && unzip -q "$INPUT")
APP=$(echo "$WORK"/Payload/*.app)
cp "$DIR/adhoc.mobileprovision" "$APP/embedded.mobileprovision"
python3 -I - "$WORK/profile.plist" "$APP/Info.plist" "$WORK/entitlements.plist" "$DIR/display_name" <<'EOF'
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
for key in ('aps-environment', 'beta-reports-active'):
    if key in profile:
        entitlements[key] = profile[key]
plistlib.dump(entitlements, open(sys.argv[3], 'wb'))
print(f"Signing as {info['CFBundleIdentifier']} for team {team}")
EOF
rcodesign sign --pem-file "$WORK/identity.pem" --entitlements-xml-file "$WORK/entitlements.plist" "$APP" > "$WORK/sign.log" 2>&1 \
  || { tail -20 "$WORK/sign.log"; exit 1; }
chmod -R u=rwX,go=rX "$WORK/Payload"
rm -f "$OUTPUT"
(cd "$WORK" && zip -qry "$OUTPUT" Payload)
chmod 644 "$OUTPUT"
echo "$OUTPUT"
