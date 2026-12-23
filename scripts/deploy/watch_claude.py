#!/usr/bin/env python3
"""Sample every live Claude agent's state once a second until the stop file appears or the round
that started it is gone. Prints each change of state, and any sample where an agent reads unknown
or its helper heartbeat is older than 5 s. A restart pauses every helper's heartbeat for a few
seconds, so it exits non-zero only when an agent stays bad for STALE_LIMIT samples in a row (default 15,
about 15 s) or is still bad at the last sample: live status that went stale and stayed so."""

import glob
import json
import os
import subprocess
import sys
import time


def state_dir() -> str:
    xdg = os.environ.get("XDG_STATE_HOME")
    return os.path.join(xdg or os.path.expanduser("~/.local/state"), "vendetta")


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: watch_claude.py STOP_FILE ROUND_PID", file=sys.stderr)
        return 2
    stop, round_pid = sys.argv[1], int(sys.argv[2])
    home = state_dir()
    uid = os.getuid()
    last: dict[int, str] = {}
    bad: list[tuple[str, int, str, int | None]] = []
    limit = int(os.environ.get("STALE_LIMIT", "15"))
    run: dict[int, int] = {}
    worst = 0
    samples = 0
    start = time.time()

    while not os.path.exists(stop) and os.getppid() == round_pid:
        t = time.strftime("%H:%M:%S", time.gmtime())
        try:
            out = subprocess.run(
                ["vendetta", "agent", "list"], capture_output=True, text=True, timeout=10
            ).stdout
            d = json.loads(out)
            agents = d.get("agents", d) if isinstance(d, dict) else d
        except Exception as e:
            print(t, "list failed", str(e)[:80], flush=True)
            time.sleep(1)
            continue

        samples += 1
        now = time.time() * 1000
        seen = set()
        for a in agents:
            if "claude" not in str(a.get("provider")) or not a.get("pid"):
                continue
            pid = a["pid"]
            seen.add(pid)
            beat = None
            for f in (
                glob.glob(f"{home}/claude-native-{pid}-*.json")
                + glob.glob(f"/run/user/{uid}/vendetta/native/*/claude-native-{pid}-*.json")
            ):
                try:
                    with open(f, encoding="utf-8") as fh:
                        age = int((now - json.load(fh).get("heartbeat_ms", 0)) / 1000)
                except Exception:
                    continue
                # A replaced helper's record stays until its successor prunes it: take the newest.
                beat = age if beat is None else min(beat, age)
            state = a["state"]
            if last.get(pid) != state:
                print(t, pid, (a.get("title") or "")[:28], last.get(pid), "->", state, "beat", beat, flush=True)
                last[pid] = state
            if state == "unknown" or beat is None or beat > 5:
                bad.append((t, pid, state, beat))
                run[pid] = run.get(pid, 0) + 1
                worst = max(worst, run[pid])
                print(t, "BAD", pid, state, "beat", beat, flush=True)
            else:
                run[pid] = 0
        for gone in set(run) - seen:
            run[gone] = 0
        time.sleep(1)

    still = sorted(p for p, n in run.items() if n)
    print("samples over", int(time.time() - start), "s; bad samples:", len(bad),
          "; longest stale run:", worst, "; still stale:", still or "none", flush=True)
    if not samples:
        print("no sample could be read", flush=True)
    return 1 if worst >= limit or still or not samples else 0


if __name__ == "__main__":
    sys.exit(main())
