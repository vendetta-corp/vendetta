#!/usr/bin/env python3
"""The Mac's Simulator for the iPhone stills: shots.py plays its scripts here on macOS.

  mac.py build [--kit]     the scratch app (scratch_patch.py without symbol swaps) and its UI tests
  mac.py device            the capture simulator's UDID, made and booted if needed

Each shot runs CaptureTests (added to the scratch app's UI tests) through xcodebuild
test-without-building, on a simulator of its own ("Vendetta Capture", an iPhone 17 Pro), with the
status bar at 9:41 and the theme set through simctl. Everything is written under $S."""
import json, os, re, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
CAPTURE = os.path.dirname(HERE)
S = os.environ.get("S", os.path.expanduser("~/.cache/vendetta-site-ios"))
REPO = os.path.abspath(os.path.join(CAPTURE, "..", "..", "..", ".."))
APP = os.path.join(S, "mac-app")
DERIVED = os.path.join(S, "mac-DerivedData")
DEVICE = "Vendetta Capture"
DEVICE_TYPE = "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"
# Ad hoc signing: an unsigned UI test runner is refused by macOS as damaged.
SIGNING = ["CODE_SIGN_IDENTITY=-", "CODE_SIGN_STYLE=Manual", "DEVELOPMENT_TEAM="]


def sh(*args, **kw):
    return subprocess.run(args, check=True, text=True, **kw)


def device():
    devices = json.loads(sh("xcrun", "simctl", "list", "devices", "available", "-j", capture_output=True).stdout)["devices"]
    found = [(runtime, d) for runtime, items in devices.items() for d in items if d["name"] == DEVICE]
    if found:
        udid, state = found[0][1]["udid"], found[0][1]["state"]
    else:
        runtime = max((r for r in devices if re.search(r"\.iOS-\d+-\d+$", r)), key=lambda r: tuple(map(int, r.rsplit("iOS-", 1)[1].split("-"))))
        udid, state = sh("xcrun", "simctl", "create", DEVICE, DEVICE_TYPE, runtime, capture_output=True).stdout.strip(), "Shutdown"
    if state != "Booted":
        sh("xcrun", "simctl", "boot", udid)
    sh("xcrun", "simctl", "bootstatus", udid, "-b", capture_output=True)
    # US English and region, so the status bar reads 9:41 (the host's region gives 09:41); a reboot applies it.
    locale = subprocess.run(["xcrun", "simctl", "spawn", udid, "defaults", "read", "-g", "AppleLocale"], capture_output=True, text=True).stdout.strip()
    if locale != "en_US":
        sh("xcrun", "simctl", "spawn", udid, "defaults", "write", "-g", "AppleLocale", "-string", "en_US")
        sh("xcrun", "simctl", "spawn", udid, "defaults", "write", "-g", "AppleLanguages", "-array", "en-US")
        sh("xcrun", "simctl", "shutdown", udid)
        sh("xcrun", "simctl", "boot", udid)
    sh("xcrun", "simctl", "bootstatus", udid, "-b", capture_output=True)
    sh("xcrun", "simctl", "status_bar", udid, "override", "--time", "9:41", "--dataNetwork", "wifi", "--wifiMode", "active",
       "--wifiBars", "3", "--cellularMode", "active", "--cellularBars", "4", "--batteryState", "discharging", "--batteryLevel", "100")
    return udid


def build(kit=False):
    ios = os.path.join(REPO, "ios")
    if kit or not os.path.isdir(os.path.join(ios, "Packages/VendettaKit/FFI/VendettaKitFFI.xcframework")):
        sh(os.path.join(ios, "scripts/kit.sh"), "apple", cwd=ios,
           env=dict(os.environ, KIT_TRIPLES="aarch64-apple-ios aarch64-apple-ios-sim"))
    os.makedirs(APP, exist_ok=True)
    sh("rsync", "-a", "--delete", "--exclude", "DerivedData", "--exclude", "build", "--exclude", "ci-out", "--exclude", ".build",
       ios + "/", APP + "/")
    sh(sys.executable, os.path.join(CAPTURE, "scratch_patch.py"), APP, "--no-swaps")
    # Into a file the project already builds, so it needs no new project.
    with open(os.path.join(APP, "App/UITests/VendettaUITests.swift"), "a") as tests, open(os.path.join(HERE, "CaptureTests.swift")) as own:
        tests.write("\n" + own.read())
    log = os.path.join(S, "mac-build.log")
    with open(log, "w") as out:
        code = subprocess.run(["xcodebuild", "build-for-testing", "-project", "Vendetta.xcodeproj", "-scheme", "Vendetta",
                               "-destination", f"id={device()}", "-derivedDataPath", DERIVED, *SIGNING],
                              cwd=APP, stdout=out, stderr=subprocess.STDOUT).returncode
    if code:
        sys.exit(f"build failed; see {log}\n" + "".join(l for l in open(log) if " error:" in l)[-4000:])
    print("built")


def run(script, theme, env):
    """Plays SCRIPT with the app's environment ENV in THEME; returns the run's output."""
    udid = device()
    sh("xcrun", "simctl", "ui", udid, "appearance", theme)
    runner = dict(os.environ, TEST_RUNNER_CAPTURE_SCRIPT=script, TEST_RUNNER_CAPTURE_APP_ENV=json.dumps(env))
    result = subprocess.run(["xcodebuild", "test-without-building", "-project", "Vendetta.xcodeproj", "-scheme", "Vendetta",
                             "-destination", f"id={udid}", "-derivedDataPath", DERIVED,
                             "-only-testing:VendettaUITests/CaptureTests/testCapture", *SIGNING],
                            cwd=APP, env=runner, capture_output=True, text=True)
    out = result.stdout + result.stderr
    if result.returncode:
        steps = [l.strip() for l in out.splitlines() if l.strip().startswith("capture: ")]
        why = [l.split(": error: ", 1)[1] for l in out.splitlines() if "CaptureTests" in l and ": error: " in l]
        out += f"\nFATAL at {steps[-1] if steps else 'launch'}: {why[0][-300:] if why else 'see the xcodebuild output'}"
    return out


if __name__ == "__main__":
    if sys.argv[1:2] == ["build"]:
        build(kit="--kit" in sys.argv)
    elif sys.argv[1:2] == ["device"]:
        print(device())
    else:
        sys.exit(__doc__)
