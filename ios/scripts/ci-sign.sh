#!/bin/bash
# Sign ci-out/Muxscope.ipa with every signing identity and publish each as an install page.
# Each identity is a secret IOS_SIGNING_<NAME> (see docs/apps.md), passed in SECRETS as the
# workflow's toJSON(secrets). R2_ACCESS_KEY_ID and R2_SECRET_ACCESS_KEY write the bucket.
# TEST_PREFIX, when set, puts every identity's pages under that folder instead.
# Install links are appended to ci-out/summary.txt and the job summary.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="$PWD/ci-out"
IPA="$OUT/Muxscope.ipa"
[ -f "$IPA" ] || { echo "no IPA was built; nothing to sign"; exit 1; }
umask 077
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# rcodesign, pinned by version and checksum, unless one is installed.
if ! command -v rcodesign > /dev/null; then
  RCODESIGN=apple-codesign-0.29.0-macos-universal
  RCODESIGN_SHA256=d98372d5524226ccf9dc0eda03d4e4f5826182dabb2fc3f2bd303ed9113a748d
  curl -sSLf -o "$WORK/rcodesign.tgz" \
    "https://github.com/indygreg/apple-platform-rs/releases/download/apple-codesign%2F0.29.0/$RCODESIGN.tar.gz"
  echo "$RCODESIGN_SHA256  $WORK/rcodesign.tgz" | shasum -a 256 -c - > /dev/null
  tar -xzf "$WORK/rcodesign.tgz" -C "$WORK"
  mkdir "$WORK/bin" && mv "$WORK/$RCODESIGN/rcodesign" "$WORK/bin/"
  export PATH="$WORK/bin:$PATH"
fi

# Unpack each identity into its own directory as sign-ipa.sh expects it.
/usr/bin/python3 -I - "$WORK/identities" <<'EOF'
import base64, json, os, re, sys
root = sys.argv[1]
secrets = json.loads(os.environ.pop("SECRETS", "{}") or "{}")
prefixes = set()
os.mkdir(root)
for key in sorted(secrets):
    if not key.startswith("IOS_SIGNING_"):
        continue
    name = key.removeprefix("IOS_SIGNING_").lower()
    try:
        identity = json.loads(secrets[key])
        p12, profile = base64.b64decode(identity["p12"]), base64.b64decode(identity["profile"])
        password, prefix = identity["password"], identity["prefix"].strip("/")
    except (ValueError, KeyError, TypeError, AttributeError):
        sys.exit(f"{key} is not an identity: a JSON object with p12, password, profile, and prefix")
    if not re.fullmatch(r"[a-z0-9][a-z0-9._/-]*", prefix) or prefix.startswith("icons") or prefix in prefixes:
        sys.exit(f"{key} has an unusable or repeated prefix")
    prefixes.add(prefix)
    d = os.path.join(root, name)
    os.mkdir(d)
    for file, data in (("adhoc.p12", p12), ("adhoc.mobileprovision", profile), ("adhoc.password", (password + "\n").encode())):
        with open(os.path.join(d, file), "wb") as f:
            f.write(data)
    if identity.get("share_profile"):
        with open(os.path.join(d, "share.mobileprovision"), "wb") as f:
            f.write(base64.b64decode(identity["share_profile"]))
    if identity.get("widget_profile"):
        with open(os.path.join(d, "widget.mobileprovision"), "wb") as f:
            f.write(base64.b64decode(identity["widget_profile"]))
    if identity.get("display_name"):
        with open(os.path.join(d, "display_name"), "w") as f:
            f.write(identity["display_name"])
    with open(os.path.join(d, "prefix"), "w") as f:
        f.write(prefix)
if not prefixes:
    sys.exit("no IOS_SIGNING_* identity secrets are set")
EOF

status=0
for dir in "$WORK"/identities/*/; do
  name=$(basename "$dir")
  prefix=$(cat "$dir/prefix")
  [ -n "${TEST_PREFIX:-}" ] && prefix="${TEST_PREFIX%/}/$prefix"
  echo "== signing identity $name"
  if ! SIGNING_DIR="$dir" scripts/sign-ipa.sh "$IPA" "$WORK/$name.ipa"; then
    echo "sign $name: FAILED" | tee -a "$OUT/summary.txt"; status=1; continue
  fi
  if url=$(/usr/bin/python3 -I scripts/publish-ota.py "$WORK/$name.ipa" "$prefix" | tee /dev/stderr | tail -1); then
    echo "install $name: $url" | tee -a "$OUT/summary.txt"
    [ -n "${GITHUB_STEP_SUMMARY:-}" ] && echo "Install ($name): $url" >> "$GITHUB_STEP_SUMMARY"
  else
    echo "publish $name: FAILED" | tee -a "$OUT/summary.txt"; status=1
  fi
done

# TestFlight: IOS_APPSTORE_SIGNING (p12, password, App Store profile) and ASC_API_KEY
# (key_id, issuer_id, p8) sign and upload the same build. Skipped for test runs.
if [ -z "${TEST_PREFIX:-}" ] && /usr/bin/python3 -I - "$WORK/appstore" <<'EOF'
import base64, json, os, sys
secrets = json.loads(os.environ.get("SECRETS", "{}") or "{}")
if not secrets.get("IOS_APPSTORE_SIGNING") or not secrets.get("ASC_API_KEY"):
    sys.exit(1)
identity, key = json.loads(secrets["IOS_APPSTORE_SIGNING"]), json.loads(secrets["ASC_API_KEY"])
d = sys.argv[1]
os.mkdir(d)
for file, data in (("adhoc.p12", base64.b64decode(identity["p12"])),
                   ("adhoc.mobileprovision", base64.b64decode(identity["profile"])),
                   ("adhoc.password", (identity["password"] + "\n").encode()),
                   ("AuthKey.p8", key["p8"].encode())):
    with open(os.path.join(d, file), "wb") as f:
        f.write(data)
if identity.get("share_profile"):
    with open(os.path.join(d, "share.mobileprovision"), "wb") as f:
        f.write(base64.b64decode(identity["share_profile"]))
if identity.get("widget_profile"):
    with open(os.path.join(d, "widget.mobileprovision"), "wb") as f:
        f.write(base64.b64decode(identity["widget_profile"]))
with open(os.path.join(d, "env"), "w") as f:
    f.write(f"ASC_KEY_ID={key['key_id']}\nASC_ISSUER_ID={key['issuer_id']}\n")
EOF
then
  echo "== TestFlight"
  if SIGNING_DIR="$WORK/appstore" scripts/sign-ipa.sh "$IPA" "$WORK/appstore.ipa" \
    && env $(cat "$WORK/appstore/env") ASC_KEY_FILE="$WORK/appstore/AuthKey.p8" \
      /usr/bin/python3 -I scripts/testflight-upload.py "$WORK/appstore.ipa"; then
    echo "testflight: uploaded" | tee -a "$OUT/summary.txt"
  else
    echo "testflight: FAILED" | tee -a "$OUT/summary.txt"; status=1
  fi
fi
exit $status
