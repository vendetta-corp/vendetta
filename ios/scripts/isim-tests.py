#!/usr/bin/env python3
"""VendettaTests in isim, one test per process, several at once.

isim's runtime keeps what each AppModel allocates (1-1.5 GB) until its process ends, so the
whole suite in one process outgrows any sane memory cap. This builds the shimmed app and its
test bundle once with `isim test` (isim-incremental.py), then starts the built host app once per
test, as `isim test` does, each under `systemd-run --user --scope -p MemoryMax=8G` with fresh
device data, ISIM_TEST_JOBS (default 6) at a time, the longest by their last run first, and
ends with a summary. A test starts only while the host has ISIM_TEST_MIN_FREE (default 8G)
of memory available, or when it would run alone.

  isim-tests.py APP_DIR [--skip CLASS ...] [--build-only | --no-build] [SELECTOR ...]

APP_DIR is a shimmed copy of ios/ (isim_shim.py). A SELECTOR is VendettaTests/Class or
VendettaTests/Class/testName; with none, every test in App/Tests runs. --skip leaves a class
out. Exits 1 when a test fails, crashes, or runs past ISIM_TEST_TIMEOUT (default 600 s);
results land in APP_DIR/../isim-results, one log a test, and each test's time and peak memory
in APP_DIR/../isim-times.json.
"""
import argparse
import html
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time

BUNDLE = "VendettaTests"
HERE = os.path.dirname(os.path.abspath(__file__))
ISIM = os.path.expanduser("~/.local/bin/isim")
BIN = os.path.dirname(os.path.realpath(ISIM))
RUNTIME = os.path.join(BIN, "isim-runtime")
SDK = os.environ.get("ISIM_SDK") or os.path.normpath(os.path.join(BIN, "..", "sdk"))
SWIFT = os.path.expanduser("~/.local/share/swift-toolchains")
CAP = os.environ.get("ISIM_MEMORY_MAX", "8G")
# isim's web engine, which its releases do not ship (docs/dev/apps-ios-checks.md): ISIM_WEBKIT_HELPER,
# else the one built for this isim release beside its installs; none, and tests needing it skip.
WEBKIT = os.environ.get("ISIM_WEBKIT_HELPER") or os.path.join(
    os.path.dirname(os.path.dirname(BIN)), "helpers", f"isim-webkit-{os.path.basename(os.path.dirname(BIN))}")
WEBKIT = WEBKIT if os.access(WEBKIT, os.X_OK) else None
JOBS = int(os.environ.get("ISIM_TEST_JOBS", "6"))


def size(text):
    """Bytes of a size such as 8G or 512M."""
    units = {"K": 1 << 10, "M": 1 << 20, "G": 1 << 30, "T": 1 << 40}
    return int(float(text[:-1]) * units[text[-1].upper()]) if text[-1].upper() in units else int(text)


MIN_FREE = size(os.environ.get("ISIM_TEST_MIN_FREE", "8G"))


def available():
    with open("/proc/meminfo") as f:
        for line in f:
            if line.startswith("MemAvailable:"):
                return int(line.split()[1]) * 1024
    return 1 << 62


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


# Runs the test in its scope and keeps the scope's peak memory: cgroup v2's memory.peak.
PEAK = 'cg=$(sed -n "s/^0:://p" /proc/self/cgroup); "${@:2}"; rc=$?; cat "/sys/fs/cgroup$cg/memory.peak" > "$1" 2>/dev/null; exit $rc'


def run_one(test, host, bundle, app_dir, results, env, timeout):
    """One test in its own capped process: passed, failed, crashed, or timed out, its log, and its peak memory."""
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
        # What the test ran, from the app's profile counters, on a line of its log (isim-coverage.c).
        "VENDETTA_ISIM_COVERAGE": "1",
    })
    if WEBKIT:
        renv["ISIM_WEBKIT_HELPER"] = WEBKIT
    else:
        renv["VENDETTA_ISIM_NO_WEB_ENGINE"] = "1"
    exe = os.path.join(host, "Vendetta")
    peak_file = os.path.join(results, f"{name}.peak")
    # In the tests slice when tests/slot started this, so its CPU and memory limits hold here too.
    slice_ = ["--slice=vendetta_tests.slice"] if os.environ.get("VENDETTA_IN_SLICE") else []
    cmd = ["systemd-run", "--user", "--scope", "-q", *slice_, "-p", f"MemoryMax={CAP}",
           "bash", "-c", PEAK, "peak", peak_file, RUNTIME, "--root", SDK, exe]
    log = os.path.join(results, f"{name}.log")
    start = time.monotonic()
    with open(log, "w") as f:
        try:
            rc = subprocess.run(cmd, env=renv, stdout=f, stderr=subprocess.STDOUT, timeout=timeout).returncode
        except subprocess.TimeoutExpired:
            rc = None
    shutil.rmtree(data, ignore_errors=True)
    took = time.monotonic() - start
    try:
        peak = int(open(peak_file).read())
        os.remove(peak_file)
    except (OSError, ValueError):
        peak = 0
    text = open(log, errors="replace").read()
    method = test.split("/")[-1]
    passed = re.search(rf"Test Case .*{method}\]' passed", text)
    failed = re.search(rf"Test Case .*{method}\]' failed", text)
    skipped = re.search(rf"Test Case .*{method}\]' skipped", text)
    if rc is None:
        state = "timed out"
    elif failed:
        state = "failed"
    elif skipped and rc == 0:
        # Said, never a pass: XCTSkip's reason stands beside it in the summary.
        # isim writes XCTSkip's reason only to the JUnit file.
        try:
            junit = open(renv["ISIM_XCTEST_JUNIT"], errors="replace").read()
        except OSError:
            junit = ""
        reason = re.search(r'<skipped message="([^"]*)"', junit)
        state = "skipped: " + (html.unescape(reason.group(1)) if reason else "no reason given")
    elif passed and rc == 0:
        state = "passed"
    elif "Executed 0 tests" in text:
        state = "not found"
    else:
        state = f"crashed ({rc})"
    return state, took, log, peak


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("app_dir")
    parser.add_argument("--skip", action="append", default=[], help="a test class to leave out")
    parser.add_argument("--build-only", action="store_true", help="build, run nothing")
    parser.add_argument("--no-build", action="store_true", help="run what isim-build.sh built")
    parser.add_argument("selectors", nargs="*")
    a = parser.parse_args()
    app_dir = os.path.abspath(a.app_dir)
    results = os.path.join(os.path.dirname(app_dir), "isim-results")
    times_file = os.path.join(os.path.dirname(app_dir), "isim-times.json")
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

    if a.no_build:
        host = os.path.join(app_dir, "build", "Vendetta.app")
        bundle = os.path.join(host, "PlugIns", f"{BUNDLE}.xctest")
    else:
        print(f"isim-tests: building {BUNDLE}", flush=True)
        built = build(app_dir, env)
        if not built:
            print("isim-tests: the build FAILED")
            return 1
        host, bundle = built
    if a.build_only:
        return 0
    timeout = float(os.environ.get("ISIM_TEST_TIMEOUT", "600"))
    try:
        with open(times_file) as f:
            times = json.load(f)
    except (OSError, ValueError):
        times = {}
    # Longest first, so the slowest test does not start last; unknown ones count a second.
    queue = sorted(chosen, key=lambda t: -times.get(t, {}).get("seconds", 1.0))
    jobs = max(1, min(JOBS, len(queue)))
    print(f"isim-tests: {len(chosen)} tests, one process each, {jobs} at a time, MemoryMax={CAP}", flush=True)
    outcome = {}
    lock = threading.Condition()
    running = [0]
    started = time.monotonic()

    def worker():
        while True:
            with lock:
                # A new test waits for memory unless it would run alone.
                while queue and running[0] and available() < MIN_FREE:
                    lock.wait(1)
                if not queue:
                    return
                test = queue.pop(0)
                running[0] += 1
            state, took, log, peak = run_one(test, host, bundle, app_dir, results, env, timeout)
            if state.startswith("crashed"):
                # isim's runtime now and then segfaults a test that passes (isim issue 918):
                # a crash runs once more, its first log kept beside it; a test that fails or
                # crashes again is still not passed.
                os.replace(log, log + ".crash")
                again, took, log, peak = run_one(test, host, bundle, app_dir, results, env, timeout)
                state = "passed" if again == "passed" else again
                with lock:
                    print(f"  {state} after a crash: {BUNDLE}/{test}", flush=True)
            with lock:
                running[0] -= 1
                outcome[test] = (state, log)
                if state == "passed":
                    times[test] = {"seconds": round(took, 2), "peak": peak}
                print(f"[{len(outcome)}/{len(chosen)}] {state:<12} {took:6.1f}s {peak / (1 << 30):5.2f}G  {BUNDLE}/{test}", flush=True)
                lock.notify_all()

    threads = [threading.Thread(target=worker) for _ in range(jobs)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    if os.environ.get("ISIM_COVERAGE") == "1":
        # What each passing test ran, for choosing tests by what a change touches.
        subprocess.run([sys.executable, os.path.join(HERE, "isim-impact.py"), "record", app_dir, results])
    with open(times_file + ".new", "w") as f:
        json.dump(times, f, indent=1, sort_keys=True)
    os.replace(times_file + ".new", times_file)

    said = [(t, outcome[t][0]) for t in chosen if outcome[t][0].startswith("skipped")]
    bad = [(t, *outcome[t]) for t in chosen if outcome[t][0] != "passed" and not outcome[t][0].startswith("skipped")]
    print(f"\nisim-tests: {len(outcome) - len(bad) - len(said)} passed, {len(bad)} not, in {time.monotonic() - started:.1f}s"
          + (f", {len(skipped)} skipped ({', '.join(a.skip)})" if skipped else "")
          + (f", {len(said)} skipped by the test" if said else ""))
    for t, s in said:
        print(f"  {BUNDLE}/{t}  {s}")
    for t, s, l in bad:
        print(f"  {s:<12} {BUNDLE}/{t}  ({l})")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
