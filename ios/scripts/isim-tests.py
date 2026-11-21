#!/usr/bin/env python3
"""VendettaTests in isim, one test per process.

isim's runtime keeps what each AppModel allocates (1-1.5 GB) until its process ends, so the
whole suite in one process outgrows any sane memory cap. This builds the shimmed app and its
test bundle once with `isim test`, then starts the built host app once per test, as `isim test`
does, each under `systemd-run --user --scope -p MemoryMax=8G` with fresh device data, in
sequence, and ends with a summary.

  isim-tests.py APP_DIR [--skip CLASS ...] [SELECTOR ...]

APP_DIR is a shimmed copy of ios/ (isim_shim.py). A SELECTOR is VendettaTests/Class or
VendettaTests/Class/testName; with none, every test in App/Tests runs. --skip leaves a class
out. Exits 1 when a test fails, crashes, or runs past ISIM_TEST_TIMEOUT (default 600 s);
results land in APP_DIR/../isim-results.
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import time

BUNDLE = "VendettaTests"
HERE = os.path.dirname(os.path.abspath(__file__))
ISIM = os.path.expanduser("~/.local/bin/isim")
BIN = os.path.dirname(os.path.realpath(ISIM))
RUNTIME = os.path.join(BIN, "isim-runtime")
SDK = os.environ.get("ISIM_SDK") or os.path.normpath(os.path.join(BIN, "..", "sdk"))
SWIFT = os.path.expanduser("~/.local/share/swift-toolchains")
CAP = os.environ.get("ISIM_MEMORY_MAX", "8G")


def tests_in(folder):
    """Every Class/test in the test sources, an extension's under its class, in file and source order."""
    files = [os.path.join(folder, n) for n in sorted(os.listdir(folder)) if n.endswith(".swift")]
    classes = set()
    for path in files:
        classes.update(re.findall(r"^\s*(?:@\w+\s+)*(?:final\s+)?class\s+(\w+)\s*:\s*XCTestCase\b", open(path, encoding="utf-8").read(), re.M))
    found = []
    for path in files:
        cls = None
        for line in open(path, encoding="utf-8"):
            m = re.match(r"\s*(?:@\w+\s+)*(?:(?:final\s+)?class|extension)\s+(\w+)\b", line)
            # A helper declared inside a test class leaves the class as it was.
            if m and m.group(1) in classes:
                cls = m.group(1)
                continue
            m = re.match(r"\s*(?:@\w+\s+)*func\s+(test\w*)\s*\(\s*\)", line)
            if m and cls:
                found.append(f"{cls}/{m.group(1)}")
    return found


def build(app_dir, env):
    """Builds the app and its test bundle; a selector no test has runs none of them."""
    # isim's own build, with its Swift modules compiled incrementally (isim-incremental.py).
    cmd = [sys.executable, os.path.join(HERE, "isim-incremental.py"), "-project", "Vendetta.xcodeproj", "-scheme", "Vendetta",
           f"-only-testing:{BUNDLE}/IsimBuildOnly"]
    out = subprocess.run(cmd, cwd=app_dir, env=env, capture_output=True, text=True, errors="replace")
    lines = [l for l in out.stdout.splitlines() + out.stderr.splitlines() if not l.startswith("Fontconfig")]
    errors = [l for l in lines if " error:" in l or "command failed" in l]
    host = os.path.join(app_dir, "build", "Vendetta.app")
    bundle = os.path.join(host, "PlugIns", f"{BUNDLE}.xctest")
    if errors or not os.path.isdir(bundle):
        sys.stdout.write("\n".join(errors[:40] or lines[-40:]) + "\n")
        return None
    return host, bundle


def run_one(test, host, bundle, app_dir, results, env, timeout):
    """One test in its own capped process: passed, failed, crashed, or timed out, and its log."""
    name = test.replace("/", ".")
    data = os.path.join(results, "data", name)
    shutil.rmtree(data, ignore_errors=True)
    os.makedirs(data)
    renv = dict(env)
    renv.update({
        "ISIM_DATA": data,
        "ISIM_HEADLESS": "1",
        "ISIM_SRCROOT": app_dir,
        "ISIM_XCTEST_BUNDLE": bundle,
        "ISIM_XCTEST_ONLY": f"{BUNDLE}/{test}",
        "ISIM_XCTEST_SKIP": "",
        "ISIM_XCTEST_JUNIT": os.path.join(results, f"{name}.junit.xml"),
    })
    exe = os.path.join(host, "Vendetta")
    cmd = ["systemd-run", "--user", "--scope", "-q", "-p", f"MemoryMax={CAP}", RUNTIME, "--root", SDK, exe]
    log = os.path.join(results, f"{name}.log")
    start = time.monotonic()
    with open(log, "w") as f:
        try:
            rc = subprocess.run(cmd, env=renv, stdout=f, stderr=subprocess.STDOUT, timeout=timeout).returncode
        except subprocess.TimeoutExpired:
            rc = None
    shutil.rmtree(data, ignore_errors=True)
    took = time.monotonic() - start
    text = open(log, errors="replace").read()
    method = test.split("/")[-1]
    passed = re.search(rf"Test Case .*{method}\]' passed", text)
    failed = re.search(rf"Test Case .*{method}\]' failed", text)
    if rc is None:
        state = "timed out"
    elif failed:
        state = "failed"
    elif passed and rc == 0:
        state = "passed"
    elif "Executed 0 tests" in text:
        state = "not found"
    else:
        state = f"crashed ({rc})"
    return state, took, log


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("app_dir")
    parser.add_argument("--skip", action="append", default=[], help="a test class to leave out")
    parser.add_argument("selectors", nargs="*")
    a = parser.parse_args()
    app_dir = os.path.abspath(a.app_dir)
    results = os.path.join(os.path.dirname(app_dir), "isim-results")
    shutil.rmtree(results, ignore_errors=True)
    os.makedirs(results)
    env = dict(os.environ)
    env.setdefault("ISIM_SWIFT_TOOLCHAIN", os.path.join(SWIFT, "swift-6.2.4"))
    env["LD_LIBRARY_PATH"] = os.path.join(SWIFT, "compat") + (":" + env["LD_LIBRARY_PATH"] if env.get("LD_LIBRARY_PATH") else "")
    env["ISIM_DATA"] = os.path.join(results, "build-data")

    every = tests_in(os.path.join(app_dir, "App", "Tests"))
    chosen = []
    for s in a.selectors or [BUNDLE]:
        parts = s.split("/")
        if parts[0] != BUNDLE or len(parts) > 3:
            sys.exit(f"isim-tests: {s}: selectors are {BUNDLE}, {BUNDLE}/Class, or {BUNDLE}/Class/testName")
        rest = "/".join(parts[1:])
        picked = [t for t in every if not rest or t == rest or t.startswith(rest + "/")]
        if not picked:
            sys.exit(f"isim-tests: no test matches {s}")
        chosen += [t for t in picked if t not in chosen]
    skipped = [t for t in chosen if t.split("/")[0] in a.skip]
    chosen = [t for t in chosen if t not in skipped]

    print(f"isim-tests: building {BUNDLE}", flush=True)
    built = build(app_dir, env)
    if not built:
        print("isim-tests: the build FAILED")
        return 1
    host, bundle = built
    timeout = float(os.environ.get("ISIM_TEST_TIMEOUT", "600"))
    print(f"isim-tests: {len(chosen)} tests, one process each, MemoryMax={CAP}", flush=True)
    outcome = []
    for i, test in enumerate(chosen, 1):
        state, took, log = run_one(test, host, bundle, app_dir, results, env, timeout)
        outcome.append((test, state, log))
        print(f"[{i}/{len(chosen)}] {state:<12} {took:6.1f}s  {BUNDLE}/{test}", flush=True)

    bad = [(t, s, l) for t, s, l in outcome if s != "passed"]
    print(f"\nisim-tests: {len(outcome) - len(bad)} passed, {len(bad)} not" + (f", {len(skipped)} skipped ({', '.join(a.skip)})" if skipped else ""))
    for t, s, l in bad:
        print(f"  {s:<12} {BUNDLE}/{t}  ({l})")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
