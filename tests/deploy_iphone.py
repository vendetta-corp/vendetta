#!/usr/bin/env python3
"""scripts/deploy/iphone.py whole, with stand-ins for gh, ssh, sign-ipa.sh and Apple. No network, no key."""

import hashlib
import json
import os
import plistlib
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
XCODE = "2730"  # as the app names the one of ios-app.yml
NEW, GONE, FORK = "b" * 40, "c" * 40, "d" * 40
GH = """#!/usr/bin/env python3
import json, os, shutil, sys
t = os.environ["T"]; path = sys.argv[-1]; runs = json.load(open(t + "/runs.json"))
if sys.argv[1:3] == ["workflow", "run"]:
    commit = path.removeprefix("commit="); open(t + "/asked", "a").write(commit + "\\n")
    runs.insert(0, {"id": len(runs) + 1, "display_title": "ios-app " + commit, "status": "in_progress", "conclusion": None, "html_url": "url"})
    json.dump(runs, open(t + "/runs.json", "w"))
elif sys.argv[1:3] == ["run", "download"]: shutil.copytree(t + "/built", sys.argv[-1], dirs_exist_ok=True)
elif "/ios-app.yml/runs" in path: print(json.dumps({"workflow_runs": runs}))
elif "head_sha=" in path:
    assert "event=push&branch=main" in path
    print(json.dumps({"workflow_runs": [] if "head_sha=dddd" in path else [{"path": ".github/workflows/after-merge.yml", "status": "completed", "conclusion": "success"}]}))
elif path.endswith("/jobs"): print(json.dumps({"jobs": [{"id": 7, "steps": [] if os.path.exists(t + "/no mac") else [{}]}]}))
elif path.endswith("/check-runs/7/annotations"): print(json.dumps([{"message": open(t + "/no mac").read()}]))
elif "/artifacts" in path: print(json.dumps({"artifacts": [{"expired": os.path.exists(t + "/expired")}]}))
elif "/actions/runs/" in path:
    run = next(run for run in runs if run["id"] == int(path.split("/")[-1]))
    run |= {"status": "completed", "conclusion": open(t + "/ends").read(), "html_url": "url"}
    json.dump(runs, open(t + "/runs.json", "w")); print(json.dumps(run))
elif "/contents/ios/VERSION" in path: print("1.1")
elif "/commits/" in path: print(json.dumps({"sha": path[-40:]}))
"""
# The signing machine: a home of its own.
SSH = """#!/bin/bash
export HOME="$T/signer" TMPDIR="$T/signer/tmp"; cd; exec bash -c "$2"
"""
SIGN = """#!/bin/bash
echo "signing"; [ "$(cat "$SIGNING_DIR/adhoc.password")" = p12 ] && cp "$1" "$2"
"""
UPLOAD = """import os, shutil, sys
assert os.environ["ASC_KEY_ID"] == "id" and os.environ["ASC_ISSUER_ID"] == "issuer" and open(os.environ["ASC_KEY_FILE"]).read() == "p8"
if sys.argv[1] == "--next": assert sys.argv[2] == "dev.app"; print(1181)
elif os.path.exists(os.environ["T"] + "/refuses"): sys.exit("error: 90168: Invalid package at /Users/ann/x")
elif os.path.exists(os.environ["T"] + "/hangs"): 
    import time
    while os.path.exists(os.environ["T"] + "/hangs"): time.sleep(0.05)  # sleep-ok: until it is given up
    open(os.environ["T"] + "/ended", "w")
else: assert sys.argv[1].endswith(".ipa"); shutil.copy(sys.argv[1], os.environ["T"] + "/uploaded.ipa"); print("build VALID"); sys.exit(3 if os.path.exists(os.environ["T"] + "/slow") else 0)
"""


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(0o755)


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="vendetta-iphone-") as folder:
        top = Path(folder).resolve()
        for name in ("iphone.py", "deploy.py", "host.sh"):
            write(top / "repo/scripts/deploy" / name, (ROOT / "scripts/deploy" / name).read_text())
        write(top / "repo/.github/workflows/ios-app.yml", (ROOT / ".github/workflows/ios-app.yml").read_text())
        write(top / "repo/ios/scripts/sign-ipa.sh", SIGN)
        write(top / "repo/ios/scripts/testflight-upload.py", UPLOAD)
        write(top / "bin/gh", GH)
        write(top / "bin/ssh", SSH)
        own = top / "signer/own"
        write(own / "signing/adhoc.password", "p12")
        write(own / "key.json", '{"key_id": "id", "issuer_id": "issuer"}')
        write(own / "AuthKey.p8", "p8")
        (top / "signer/tmp").mkdir()
        config = top / "config/vendetta/config.toml"
        write(config, f'[deploy]\nssh_command = "{top}/bin/ssh"\n[deploy.testflight]\nsign_ssh = "signer"\nsigning_dir = "~/own/signing"\n'
                      'asc_key_json = "~/own/key.json"\nasc_key_file = "~/own/AuthKey.p8"\n')
        built = top / "built"
        built.mkdir()
        app = "Payload/Vendetta.app"
        with zipfile.ZipFile(built / "Vendetta.ipa", "w") as ipa:
            for part, bundle in ((app, "dev.app"), (f"{app}/PlugIns/Share.appex", "dev.app.share")):
                ipa.writestr(f"{part}/Info.plist", plistlib.dumps({"CFBundleIdentifier": bundle, "CFBundleVersion": "1", "CFBundleShortVersionString": "1.1.0", "DTXcode": XCODE}))
            ipa.writestr(f"{app}/Kit.bundle/Info.plist", plistlib.dumps({"CFBundleVersion": "7"}))
            program = zipfile.ZipInfo(f"{app}/Vendetta")
            program.external_attr = (stat.S_IFREG | 0o755) << 16
            ipa.writestr(program, "program")
        sums = f"{hashlib.sha256((built / 'Vendetta.ipa').read_bytes()).hexdigest()}  Vendetta.ipa\n"
        (built / "SHA256SUMS").write_text(sums)
        (top / "runs.json").write_text("[]")
        (top / "ends").write_text("success")
        env = {**os.environ, "T": str(top), "PATH": f"{top}/bin:{os.environ['PATH']}", "XDG_CONFIG_HOME": str(top / "config"),
               "VENDETTA_TEST_IPHONE_POLL_MS": "10"}

        def iphone(*args: str, ok: bool = True, left: bool = False) -> str:
            done = subprocess.run([sys.executable, str(top / "repo/scripts/deploy/iphone.py"), *args], env=env, capture_output=True, text=True, timeout=60)
            said = done.stdout + done.stderr
            assert (done.returncode == 0) == ok, said
            assert left or not list((top / "signer/tmp").iterdir()), "something stayed on the signing machine"
            return said

        def asked() -> int:
            return len((top / "asked").read_text().splitlines()) if (top / "asked").exists() else 0

        assert "not asked for yet" in iphone(NEW, "--dry-run") and not asked()
        # The build is asked for, waited for, numbered with its extensions, signed and uploaded.
        out = iphone(NEW)
        assert "build 1181 is in TestFlight" in out and asked() == 1, out
        with zipfile.ZipFile(top / "uploaded.ipa") as ipa:
            for part in (app, f"{app}/PlugIns/Share.appex"):
                info = plistlib.loads(ipa.read(f"{part}/Info.plist"))
                assert (info["CFBundleVersion"], info["CFBundleShortVersionString"]) == ("1181", "1.1.1181"), info
            assert plistlib.loads(ipa.read(f"{app}/Kit.bundle/Info.plist")) == {"CFBundleVersion": "7"}
            assert ipa.getinfo(f"{app}/Vendetta").external_attr >> 16 == stat.S_IFREG | 0o755
        # One that is there, or under way, is taken; one no longer kept is built again.
        iphone(NEW)
        runs = json.loads((top / "runs.json").read_text())
        (top / "runs.json").write_text(json.dumps([{**runs[0], "status": "queued", "conclusion": None}]))
        assert "builds the app: url" in iphone(NEW) and asked() == 1
        (top / "expired").touch()
        iphone(NEW)
        assert asked() == 2
        (top / "expired").unlink()
        # What is damaged, refused or not built is no upload, and the reason is said.
        (top / "uploaded.ipa").unlink()
        (built / "SHA256SUMS").write_text(sums.replace(sums[:4], "0000"))
        assert "does not match" in iphone(NEW, ok=False)
        (built / "SHA256SUMS").write_text(sums)
        (top / "refuses").touch()
        out = iphone(NEW, ok=False)
        assert "90168: Invalid package at ~" in out and "is in TestFlight" not in out, out
        (top / "refuses").unlink()
        # Nor is one built with another Xcode than the workflow takes now: nothing is signed.
        workflow = top / "repo/.github/workflows/ios-app.yml"
        text = workflow.read_text()
        workflow.write_text(text.replace("XCODE: '", "XCODE: '9"))
        out = iphone(NEW, ok=False)
        assert "built with Xcode 2730, not 9" in out and "gh run delete 2" in out and "1181" not in out, out
        workflow.write_text(text)
        # A commit of a fork, or one without a green check on main is never built.
        assert "ddddddddd is not green on main: after-merge.yml: did not run" in iphone(FORK, ok=False) and asked() == 2
        # Uploaded, but Apple is not done with it: no failure, as another run would upload it again.
        (top / "slow").touch()
        out = iphone(NEW)
        assert "build 1181 is uploaded; Apple still processes it" in out, out
        (top / "slow").unlink()
        (top / "uploaded.ipa").unlink()
        # No answer: neither the machine's address nor the keys' paths are said, and that it may be uploaded is.
        (top / "hangs").touch()
        env["VENDETTA_TEST_IPHONE_UPLOAD_MS"] = "1500"
        out = iphone(NEW, ok=False, left=True)
        assert "upload: no answer in 1.5 s; whether it was uploaded is unknown" in out, out
        assert "Traceback" not in out and "own/" not in out and "signer" not in out, out
        del env["VENDETTA_TEST_IPHONE_UPLOAD_MS"]
        (top / "hangs").unlink()
        until = time.monotonic() + 30
        while not (top / "ended").exists() or list((top / "signer/tmp").glob("*/Vendetta-signed.ipa")):
            assert time.monotonic() < until, "waited 30 s"
            for work in (top / "signer/tmp").glob("*") if (top / "ended").exists() else ():
                shutil.rmtree(work, ignore_errors=True)  # its shell may have ended with the stand-in for ssh
            time.sleep(0.05)  # sleep-ok: looks again
        (top / "ends").write_text("cancelled")
        assert "the build is cancelled: url" in iphone(GONE, ok=False)
        (top / "no mac").write_text("The job was not acquired by Runner of type hosted even after multiple attempts")
        assert "GitHub had no Mac free and gave up" in iphone(GONE, ok=False)
        config.write_text(config.read_text().replace("signing_dir", "other"))
        assert "has no signing_dir" in iphone(NEW, ok=False)
        assert not (top / "uploaded.ipa").exists()
    print("deploy_iphone: ok")


if __name__ == "__main__":
    main()
