#!/usr/bin/env python3
"""Store a signing identity or the App Store Connect key as a Forgejo Actions secret.

Usage:
  set-signing-secret.py NAME DIR PREFIX < forgejo-token   ad-hoc identity -> IOS_SIGNING_<NAME>
  set-signing-secret.py appstore DIR < forgejo-token      App Store identity -> IOS_APPSTORE_SIGNING
  set-signing-secret.py asc-key DIR < forgejo-token       API key -> ASC_API_KEY

  An identity's DIR holds adhoc.p12, adhoc.password, and adhoc.mobileprovision (as for
  sign-ipa.sh), and optionally share.mobileprovision (the share extension's), widget.mobileprovision (the
  Live Activities extension's), and display_name. PREFIX is the R2 folder of an ad-hoc identity's install pages, e.g. adhoc.
  The key's DIR holds AuthKey.p8 and key.json ({"key_id": ..., "issuer_id": ...}).
  The Forgejo token (repository admin) is read from stdin; nothing secret is printed.
"""
import base64
import json
import os
import re
import sys
import urllib.error
import urllib.request

REPO = os.environ.get("REPO", "gngeorgiev/muxscope")
API = os.environ.get("FORGEJO_API", "https://git.example.com/api/v1")


def identity(folder):
    read = lambda f: open(os.path.join(folder, f), "rb").read()
    value = {
        "p12": base64.b64encode(read("adhoc.p12")).decode(),
        "password": read("adhoc.password").decode().rstrip("\n"),
        "profile": base64.b64encode(read("adhoc.mobileprovision")).decode(),
    }
    if os.path.exists(os.path.join(folder, "share.mobileprovision")):
        value["share_profile"] = base64.b64encode(read("share.mobileprovision")).decode()
    if os.path.exists(os.path.join(folder, "widget.mobileprovision")):
        value["widget_profile"] = base64.b64encode(read("widget.mobileprovision")).decode()
    if os.path.exists(os.path.join(folder, "display_name")):
        value["display_name"] = read("display_name").decode().strip()
    return value


def main():
    args = sys.argv[1:]
    if sys.stdin.isatty() or not args:
        raise SystemExit(__doc__)
    if args[0] == "appstore" and len(args) == 2:
        secret, value = "IOS_APPSTORE_SIGNING", identity(args[1])
    elif args[0] == "asc-key" and len(args) == 2:
        meta = json.load(open(os.path.join(args[1], "key.json")))
        secret = "ASC_API_KEY"
        value = {"key_id": meta["key_id"], "issuer_id": meta["issuer_id"],
                 "p8": open(os.path.join(args[1], "AuthKey.p8")).read()}
    elif len(args) == 3 and re.fullmatch(r"[A-Za-z0-9_]+", args[0]):
        secret = "IOS_SIGNING_" + args[0].upper()
        value = dict(identity(args[1]), prefix=args[2].strip("/"))
    else:
        raise SystemExit(__doc__)
    req = urllib.request.Request(f"{API}/repos/{REPO}/actions/secrets/{secret}", method="PUT",
                                 data=json.dumps({"data": json.dumps(value)}).encode(),
                                 headers={"Authorization": "token " + sys.stdin.read().strip(),
                                          "Content-Type": "application/json",
                                          "User-Agent": "muxscope-signing-secret"})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            print(f"{secret}: HTTP {r.status}")
    except urllib.error.HTTPError as e:
        raise SystemExit(f"{secret}: HTTP {e.code}")


if __name__ == "__main__":
    main()
