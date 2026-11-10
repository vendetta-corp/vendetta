#!/usr/bin/env python3
"""Publish a signed IPA as an over-the-air install page on R2 (ipa.gngeorgiev.dev).

Usage: publish-ota.py SIGNED.ipa PREFIX
  Uploads PREFIX/<version>/<build>/<sha256>.{ipa,plist,html}, PREFIX being the identity's
  folder, such as adhoc/dev.gngeorgiev.muxscope,
  checks each through the public URL, and prints the install page's URL last.

Credentials come from the environment: R2_ACCESS_KEY_ID and R2_SECRET_ACCESS_KEY, an R2
API token's S3 key pair that can write the bucket. Keys are content-addressed and written
with If-None-Match, so a key already there is never overwritten.
"""
import datetime
import hashlib
import hmac
import os
import plistlib
import sys
import urllib.error
import urllib.parse
import urllib.request
import zipfile

ACCOUNT = "263cc969cab9502c13d0b787b23829d2"
BUCKET = "gngeorgiev-ipa"
ENDPOINT = f"https://{ACCOUNT}.r2.cloudflarestorage.com"
PUBLIC = "https://ipa.gngeorgiev.dev"
APP = "dev.gngeorgiev.muxscope"
ICON = f"{PUBLIC}/icons/{APP}/327017d2906a5c46d9fe1f18f5d4440fe0073ed79b82793d2b376797a8de4256.png"
CACHE = "public, max-age=31536000, immutable"
AGENT = "muxscope-ios-ci"


def info_plist(ipa):
    with zipfile.ZipFile(ipa) as z:
        name = next(n for n in z.namelist() if n.count("/") == 2 and n.startswith("Payload/")
                    and n.endswith(".app/Info.plist"))
        return plistlib.loads(z.read(name))


def files(ipa, base, version, build):
    """The IPA, its manifest, and the install page, each named by its SHA-256."""
    data = open(ipa, "rb").read()
    info = info_plist(ipa)
    h = hashlib.sha256(data).hexdigest()
    out = {f"{h}.ipa": (data, "application/octet-stream")}
    manifest = plistlib.dumps({"items": [{
        "assets": [{"kind": "software-package", "url": f"{base}{h}.ipa"},
                   {"kind": "display-image", "url": ICON},
                   {"kind": "full-size-image", "url": ICON}],
        "metadata": {"bundle-identifier": info["CFBundleIdentifier"], "bundle-version": version,
                     "kind": "software", "title": "Muxscope"}}]})
    mh = hashlib.sha256(manifest).hexdigest()
    out[f"{mh}.plist"] = (manifest, "text/xml")
    link = "itms-services://?action=download-manifest&amp;url=" + base + f"{mh}.plist"
    html = f'''<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Install Muxscope</title><meta name="color-scheme" content="light dark">
<style>body{{font:17px -apple-system,system-ui;margin:0;padding:48px 16px;text-align:center}}img{{width:96px;border-radius:22px}}
a{{display:inline-block;margin-top:24px;padding:14px 28px;border-radius:12px;background:#0a84ff;color:#fff;text-decoration:none;font-weight:600}}p{{opacity:.7}}</style>
<img src="{ICON}" alt=""><h1>Muxscope {version} ({build})</h1><a href="{link}">Install</a><p>Open this page in Safari on your iPhone.</p>'''.encode()
    page = f"{hashlib.sha256(html).hexdigest()}.html"
    out[page] = (html, "text/html; charset=utf-8")
    return out, page


def _sign(key, msg):
    return hmac.new(key, msg.encode(), hashlib.sha256).digest()


def s3(method, key, body=b"", headers=None, query=""):
    """One SigV4-signed request to the bucket; returns (status, body)."""
    access, secret = os.environ["R2_ACCESS_KEY_ID"], os.environ["R2_SECRET_ACCESS_KEY"]
    now = datetime.datetime.now(datetime.timezone.utc)
    stamp, day = now.strftime("%Y%m%dT%H%M%SZ"), now.strftime("%Y%m%d")
    path = "/" + BUCKET + ("/" + urllib.parse.quote(key, safe="/-_.~") if key else "")
    headers = {k.lower(): v for k, v in (headers or {}).items()}
    headers.update({"host": urllib.parse.urlparse(ENDPOINT).netloc, "x-amz-date": stamp,
                    "x-amz-content-sha256": hashlib.sha256(body).hexdigest()})
    names = sorted(headers)
    canonical = "\n".join([method, path, query, "".join(f"{k}:{headers[k].strip()}\n" for k in names),
                           ";".join(names), headers["x-amz-content-sha256"]])
    scope = f"{day}/auto/s3/aws4_request"
    to_sign = "\n".join(["AWS4-HMAC-SHA256", stamp, scope, hashlib.sha256(canonical.encode()).hexdigest()])
    k = _sign(_sign(_sign(_sign(("AWS4" + secret).encode(), day), "auto"), "s3"), "aws4_request")
    signature = hmac.new(k, to_sign.encode(), hashlib.sha256).hexdigest()
    headers["authorization"] = (f"AWS4-HMAC-SHA256 Credential={access}/{scope}, "
                                f"SignedHeaders={';'.join(names)}, Signature={signature}")
    headers["user-agent"] = AGENT
    url = ENDPOINT + path + ("?" + query if query else "")
    req = urllib.request.Request(url, data=body if method in ("PUT", "POST") else None,
                                 method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=300) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()


def put(key, data, content_type):
    status, _ = s3("PUT", key, data, {"content-type": content_type, "cache-control": CACHE,
                                      "if-none-match": "*"})
    if status == 412:
        return "exists"
    if status != 200:
        raise SystemExit(f"upload of {key} failed: HTTP {status}")
    return "uploaded"


def public(key):
    req = urllib.request.Request(f"{PUBLIC}/{key}", headers={"User-Agent": AGENT})
    with urllib.request.urlopen(req, timeout=300) as r:
        return r.read()


def main():
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    ipa, prefix = sys.argv[1], sys.argv[2].strip("/")
    info = info_plist(ipa)
    version, build = info["CFBundleShortVersionString"], info["CFBundleVersion"]
    folder = f"{prefix}/{version}/{build}"
    out, page = files(ipa, f"{PUBLIC}/{folder}/", version, build)
    for name, (data, content_type) in out.items():
        print(f"{put(f'{folder}/{name}', data, content_type)} {folder}/{name}")
    for name, (data, _) in out.items():
        body = public(f"{folder}/{name}")  # Cloudflare rewrites HTML on the way out; it need only load.
        if not name.endswith(".html") and hashlib.sha256(body).hexdigest() != hashlib.sha256(data).hexdigest():
            raise SystemExit(f"{folder}/{name} does not match what was uploaded")
    print(f"verified {len(out)} files")
    print(f"{PUBLIC}/{folder}/{page}")


if __name__ == "__main__":
    main()
