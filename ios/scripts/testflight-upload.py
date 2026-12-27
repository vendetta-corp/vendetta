#!/usr/bin/env python3
"""Upload a signed IPA to App Store Connect (TestFlight) through its build upload API.

Usage: testflight-upload.py signed.ipa
       testflight-upload.py --next BUNDLE_ID   prints the number its next build needs
  ASC_KEY_ID, ASC_ISSUER_ID: the App Store Connect API key's ID and issuer.
  ASC_KEY_P8: the key itself (PEM), or ASC_KEY_FILE: a path to it.
  ASC_WAIT_SECONDS: how long to wait for Apple's processing (3600).
Needs only Python's standard library and openssl. Nothing is retried: a failed upload
is reported, and Apple refuses the same build number twice. Exits 0 once the build is
processed, 3 when Apple is still processing it at the deadline, and 1 on any failure.
"""
import base64
import json
import os
import plistlib
import subprocess
import sys
import time
import urllib.error
import urllib.request
import zipfile

API = "https://api.appstoreconnect.apple.com"
WAIT = int(os.environ.get("ASC_WAIT_SECONDS", "3600"))


def b64url(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def der_to_raw(sig):
    # ECDSA DER SEQUENCE { INTEGER r, INTEGER s } -> 64-byte r || s for ES256.
    def read(buf, at):
        assert buf[at] == 0x02
        n = buf[at + 1]
        return int.from_bytes(buf[at + 2:at + 2 + n], "big"), at + 2 + n
    at = 2 if sig[1] < 0x80 else 3
    r, at = read(sig, at)
    s, _ = read(sig, at)
    return r.to_bytes(32, "big") + s.to_bytes(32, "big")


class Client:
    def __init__(self, key_id, issuer, key_pem):
        self.key_id, self.issuer, self.key_pem = key_id, issuer, key_pem
        self.token, self.expires = None, 0

    def bearer(self):
        now = int(time.time())
        if now < self.expires - 60:
            return self.token
        head = b64url(json.dumps({"alg": "ES256", "kid": self.key_id, "typ": "JWT"}).encode())
        body = b64url(json.dumps({"iss": self.issuer, "iat": now, "exp": now + 1200,
                                  "aud": "appstoreconnect-v1"}).encode())
        # Through a pipe: the key is never on disk.
        key, end = os.pipe()
        os.write(end, self.key_pem.encode())
        os.close(end)
        with os.fdopen(key):
            sig = subprocess.run(["openssl", "dgst", "-sha256", "-sign", f"/dev/fd/{key}"], pass_fds=(key,),
                                 input=f"{head}.{body}".encode(), capture_output=True, check=True).stdout
        self.token, self.expires = f"{head}.{body}.{b64url(der_to_raw(sig))}", now + 1200
        return self.token

    def call(self, method, path, body=None, retry_5xx=0):
        req = urllib.request.Request(API + path, method=method,
                                     data=json.dumps(body).encode() if body is not None else None)
        req.add_header("Authorization", "Bearer " + self.bearer())
        req.add_header("Content-Type", "application/json")
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                raw = r.read()
                return json.loads(raw) if raw else None
        except urllib.error.HTTPError as e:
            detail = e.read().decode(errors="replace")[:2000]
            if e.code >= 500 and retry_5xx > 0:
                print(f"{method} {path}: HTTP {e.code}; trying again in 20 s")
                time.sleep(20)
                return self.call(method, path, body, retry_5xx - 1)
            raise SystemExit(f"{method} {path}: HTTP {e.code}: {detail}")


def info_plist(ipa):
    with zipfile.ZipFile(ipa) as z:
        name = next(n for n in z.namelist()
                    if n.startswith("Payload/") and n.endswith(".app/Info.plist") and n.count("/") == 2)
        return plistlib.loads(z.read(name))


def app_of(asc, bundle):
    apps = asc.call("GET", f"/v1/apps?filter[bundleId]={bundle}")["data"]
    apps = [a for a in apps if a["attributes"]["bundleId"] == bundle]
    if len(apps) != 1:
        raise SystemExit(f"no App Store Connect app for {bundle}; create it at appstoreconnect.apple.com first")
    return apps[0]["id"]


def main():
    following = len(sys.argv) == 3 and sys.argv[1] == "--next"
    if len(sys.argv) != 2 and not following:
        raise SystemExit(__doc__)
    pem = os.environ.get("ASC_KEY_P8") or open(os.environ["ASC_KEY_FILE"]).read()
    asc = Client(os.environ["ASC_KEY_ID"], os.environ["ASC_ISSUER_ID"], pem)
    if following:
        builds = asc.call("GET", f"/v1/builds?filter[app]={app_of(asc, sys.argv[2])}&sort=-uploadedDate&limit=20")["data"]
        print(max((int(build["attributes"]["version"]) for build in builds), default=0) + 1)
        return
    ipa = sys.argv[1]
    info = info_plist(ipa)
    bundle, version, build = info["CFBundleIdentifier"], info["CFBundleShortVersionString"], info["CFBundleVersion"]

    app = app_of(asc, bundle)

    upload = asc.call("POST", "/v1/buildUploads", {"data": {
        "type": "buildUploads",
        "attributes": {"cfBundleShortVersionString": version, "cfBundleVersion": build, "platform": "IOS"},
        "relationships": {"app": {"data": {"type": "apps", "id": app}}}}})["data"]["id"]
    size = os.path.getsize(ipa)
    file = asc.call("POST", "/v1/buildUploadFiles", {"data": {
        "type": "buildUploadFiles",
        "attributes": {"assetType": "ASSET", "fileName": os.path.basename(ipa), "fileSize": size,
                       "uti": "com.apple.ipa"},
        "relationships": {"buildUpload": {"data": {"type": "buildUploads", "id": upload}}}}})["data"]
    print(f"uploading {bundle} {version} ({build}), {size} bytes, in {len(file['attributes']['uploadOperations'])} parts")

    with open(ipa, "rb") as f:
        whole = f.read()
    for op in file["attributes"]["uploadOperations"]:
        part = whole[op["offset"]:op["offset"] + op["length"]]
        req = urllib.request.Request(op["url"], method=op["method"], data=part)
        for h in op.get("requestHeaders") or []:
            req.add_header(h["name"], h["value"])
        try:
            with urllib.request.urlopen(req, timeout=300) as r:
                r.read()
        except urllib.error.HTTPError as e:
            raise SystemExit(f"part at {op['offset']}: HTTP {e.code}: {e.read()[:500]!r}")

    # Marking the file uploaded is idempotent. Right after the last part Apple often
    # answers HTTP 500 and takes the same request a little later.
    asc.call("PATCH", f"/v1/buildUploadFiles/{file['id']}", {"data": {
        "type": "buildUploadFiles", "id": file["id"],
        "attributes": {"uploaded": True}}}, retry_5xx=6)

    deadline = time.time() + WAIT
    state = None
    # The upload can stay PROCESSING after its build is already VALID, so the build's own
    # state counts too.
    built = None
    while time.time() < deadline:
        attrs = asc.call("GET", f"/v1/buildUploads/{upload}")["data"]["attributes"]
        state = attrs.get("state") or {}
        if state.get("state") != "PROCESSING" and state.get("state") != "AWAITING_UPLOAD":
            break
        builds = asc.call("GET", f"/v1/builds?filter[app]={app}&filter[version]={build}&limit=1")["data"]
        built = builds[0]["attributes"].get("processingState") if builds else None
        if built in ("VALID", "INVALID", "FAILED"):
            break
        time.sleep(15)
    for kind in ("errors", "warnings", "infos"):
        for d in state.get(kind) or []:
            print(f"{kind[:-1]}: {d.get('code')}: {d.get('description')}")
    final = state.get("state")
    print(f"upload {upload}: {final}" + (f", build {built}" if built else ""))
    if final == "COMPLETE" or built == "VALID":
        return
    if final in ("PROCESSING", "AWAITING_UPLOAD") and built not in ("INVALID", "FAILED"):
        print(f"still processing after {WAIT} s")
        raise SystemExit(3)
    raise SystemExit(1)


if __name__ == "__main__":
    main()
