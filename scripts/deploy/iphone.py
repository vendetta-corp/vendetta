#!/usr/bin/env python3
"""Uploads the iPhone app of one commit to TestFlight (docs/deploy.md):

    scripts/deploy/iphone.py [COMMIT] [--dry-run]

COMMIT is the one deploy.py would take. GitHub builds the app unsigned, when it has not yet. The machine that holds the
App Store files (`[deploy.testflight]` sign_ssh, else this one) says the next build number, signs the app and uploads it:
those files never leave it. Two runs at once would take the same number, which Apple refuses."""

import argparse
import io
import os
import plistlib
import re
import shlex
import sys
import tarfile
import tempfile
import time
import tomllib
import zipfile
from pathlib import Path

import deploy
from deploy import Failed, api, gh, say

SCRIPTS = deploy.ROOT / "ios" / "scripts"
WAIT = 3 * 3600  # a Mac of GitHub's may be long in coming, and builds for up to an hour
POLL = float(os.environ.get("VENDETTA_TEST_IPHONE_POLL_MS") or 30_000) / 1000
# On the signing machine: a folder of its own, gone at the end, with what came on stdin.
THERE = """set -euo pipefail; umask 077
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT; cd "$work"; tar -xf -
export PATH="$HOME/.local/bin:$PATH" SIGNING_DIR="${1/#\\~/$HOME}" ASC_KEY_FILE="${3/#\\~/$HOME}" ASC_WAIT_SECONDS=1800
key="${2/#\\~/$HOME}"
said() { python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' "$key" "$1"; }
ASC_KEY_ID="$(said key_id)" ASC_ISSUER_ID="$(said issuer_id)"; export ASC_KEY_ID ASC_ISSUER_ID
if [ "$4" = next ]; then python3 -I testflight-upload.py --next "$5"; exit; fi
bash sign-ipa.sh Vendetta.ipa Vendetta-signed.ipa >&2
python3 -I testflight-upload.py Vendetta-signed.ipa
"""


def run_of(commit):
    """GitHub's newest build of COMMIT's app that was asked for; none when there is none."""
    runs = api("actions/workflows/ios-app.yml/runs?event=workflow_dispatch&branch=main&per_page=50")["workflow_runs"]
    return next((run for run in runs if run["display_title"] == f"ios-app {commit}"), None)


def kept(commit, run):
    """Whether the app RUN built is still there (5 days)."""
    return any(not artifact["expired"] for artifact in api(f"actions/runs/{run['id']}/artifacts?name=ios-{commit}")["artifacts"])


def built(commit):
    """The run that holds COMMIT's app: one that is there or under way, else a new one."""
    run = run_of(commit)
    if not run or run["status"] == "completed" and (run["conclusion"] != "success" or not kept(commit, run)):
        before = run and run["id"]
        gh("workflow", "run", "ios-app.yml", "--ref", "main", "-f", f"commit={commit}")
        until = time.monotonic() + 120
        while not (run := run_of(commit)) or run["id"] == before:
            if time.monotonic() > until:
                raise Failed("GitHub did not start the build")
            time.sleep(POLL / 6)
    if run["status"] != "completed":
        say("github", f"builds the app: {run['html_url']}")
    until = time.monotonic() + WAIT
    while run["status"] != "completed":
        if time.monotonic() > until:
            raise Failed(f"the build did not end in {WAIT // 3600} h; run this again to go on waiting")
        time.sleep(POLL)
        run = api(f"actions/runs/{run['id']}")
    if run["conclusion"] != "success":
        raise Failed(f"the build is {run['conclusion']}: {run['html_url']}")
    return run["id"]


def numbered(ipa, version, number):
    """IPA's bytes with NUMBER as the build number of the app and its extensions."""
    out = io.BytesIO()
    with zipfile.ZipFile(ipa) as old, zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as new:
        for entry in old.infolist():
            data = old.read(entry)
            if re.fullmatch(r"Payload/[^/]+\.app/((PlugIns|Extensions)/[^/]+\.appex/)?Info\.plist", entry.filename):
                info = plistlib.loads(data)
                info |= {"CFBundleVersion": number, "CFBundleShortVersionString": f"{version}.{number}"}
                data = plistlib.dumps(info, fmt=plistlib.FMT_BINARY)
            new.writestr(entry, data)  # with its mode, and as the link it may be
    return out.getvalue()


def bundle_of(ipa):
    with zipfile.ZipFile(ipa) as old:
        name = next(name for name in old.namelist() if re.fullmatch(r"Payload/[^/]+\.app/Info\.plist", name))
        return plistlib.loads(old.read(name))["CFBundleIdentifier"]


def upload(args):
    config = tomllib.loads(deploy.CONFIG.read_text()).get("deploy", {}) if deploy.CONFIG.exists() else {}
    given = config.get("testflight", {})
    if lacks := [key for key in ("signing_dir", "asc_key_json", "asc_key_file") if not given.get(key)]:
        raise Failed(f"[deploy.testflight] of {deploy.CONFIG} has no {', '.join(lacks)}")
    signer = deploy.Host("signing", given.get("sign_ssh"), config.get("ssh_command", deploy.SSH))

    def there(limit, *words, **files):
        """What the signing machine says when asked for WORDS, given FILES."""
        packed = io.BytesIO()
        with tarfile.open(fileobj=packed, mode="w") as tar:
            for name in ("sign-ipa.sh", "testflight-upload.py"):
                tar.add(SCRIPTS / name, name)
            for name, data in files.items():
                entry = tarfile.TarInfo(f"{name}.ipa")
                entry.size = len(data)
                tar.addfile(entry, io.BytesIO(data))
        done = signer.shell(shlex.join(["bash", "-c", THERE, "iphone", given["signing_dir"], given["asc_key_json"],
                                        given["asc_key_file"], *words]), packed.getvalue(), limit)
        said = done.stdout.decode(errors="replace").strip()
        if done.returncode:
            raise Failed(f"{words[0]}: {(said + chr(10) + deploy.nameless(done.stderr.decode(errors='replace'))).strip()[-1500:]}")
        return said

    commit = api(f"commits/{args.commit}")["sha"] if args.commit else deploy.choose(None)[0]
    version = gh("api", "-H", "Accept: application/vnd.github.raw", f"repos/{{owner}}/{{repo}}/contents/ios/VERSION?ref={commit}").strip()
    if args.dry_run:
        run = run_of(commit)
        state = (run["conclusion"] or run["status"]) if run else "not asked for yet"
        say("github", f"{commit[:9]}, version {version}: the unsigned app is {state}")
        return
    run = built(commit)
    with tempfile.TemporaryDirectory() as folder:
        gh("run", "download", str(run), "-n", f"ios-{commit}", "-D", folder)
        if bad := deploy.damaged(Path(folder)):
            raise Failed(f"{bad} does not match SHA256SUMS")
        ipa = Path(folder) / "Vendetta.ipa"
        number = there(300, "next", bundle_of(ipa))
        if not number.isdigit():
            raise Failed(f"no build number: {number[-300:]}")
        say("signing", f"{commit[:9]} as {version}.{number}")
        say("signing", there(3600, "upload", Vendetta=numbered(ipa, version, number)))
    say("signing", f"build {number} is in TestFlight")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("commit", nargs="?")
    parser.add_argument("--dry-run", action="store_true", help="say which commit, and whether GitHub built its app; change nothing")
    try:
        upload(parser.parse_args())
    except Failed as error:
        sys.exit(f"iphone: {error}")


if __name__ == "__main__":
    main()
