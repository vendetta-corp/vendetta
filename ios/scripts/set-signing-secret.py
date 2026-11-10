#!/usr/bin/env python3
"""Store a signing identity as the Forgejo Actions secret IOS_SIGNING_<NAME>.

Usage: set-signing-secret.py NAME DIR PREFIX < forgejo-token
  DIR holds adhoc.p12, adhoc.password, and adhoc.mobileprovision (as for sign-ipa.sh).
  PREFIX is the R2 folder of this identity's install pages, e.g. adhoc.
  The Forgejo token (repository admin) is read from stdin; nothing secret is printed.
"""
import base64
import json
import os
import re
import sys
import urllib.request

REPO = os.environ.get("REPO", "gngeorgiev/muxscope")
API = os.environ.get("FORGEJO_API", "https://git.example.com/api/v1")


def main():
    if len(sys.argv) != 4 or sys.stdin.isatty():
        raise SystemExit(__doc__)
    name, folder, prefix = sys.argv[1], sys.argv[2], sys.argv[3].strip("/")
    if not re.fullmatch(r"[A-Za-z0-9_]+", name):
        raise SystemExit("NAME takes letters, digits, and underscores")
    read = lambda f: open(os.path.join(folder, f), "rb").read()
    value = json.dumps({
        "p12": base64.b64encode(read("adhoc.p12")).decode(),
        "password": read("adhoc.password").decode().rstrip("\n"),
        "profile": base64.b64encode(read("adhoc.mobileprovision")).decode(),
        "prefix": prefix,
    })
    secret = "IOS_SIGNING_" + name.upper()
    req = urllib.request.Request(f"{API}/repos/{REPO}/actions/secrets/{secret}", method="PUT",
                                 data=json.dumps({"data": value}).encode(),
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
