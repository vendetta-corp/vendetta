#!/usr/bin/env python3
"""A Vendetta plugin that writes a line to a file for each alert."""
import json, os, socket, sys, threading, tomllib

# The worker names its config file; this table is the plugin's own to read.
with open(os.environ["VENDETTA_CONFIG"], "rb") as file:
    settings = tomllib.load(file)["plugins"]["alert-log"]
path = os.path.expanduser(settings["path"])


# The worker holds the other end of stdin. End of file means it is gone.
def exit_with_worker():
    sys.stdin.read()
    os._exit(0)


threading.Thread(target=exit_with_worker, daemon=True).start()

control = socket.socket(socket.AF_UNIX)
control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile(encoding="utf-8")
last_request = 0
events = []  # Events that arrived while waiting for a response.


def read_frame():
    line = stream.readline()
    if not line:
        sys.exit("The worker closed the connection")
    return json.loads(line)


def call(method, params=None):
    global last_request
    last_request += 1
    request = {"type": "request", "id": last_request, "method": method, "params": params or {}}
    control.sendall(json.dumps(request).encode() + b"\n")
    while True:
        frame = read_frame()
        if frame["type"] == "event":
            events.append(frame["event"])
        elif "error" in frame:
            sys.exit(f"{method}: {frame['error']}")
        else:
            return frame.get("result")


def alerts():
    return call("notifications")["notifications"]  # Newest first.


call("hello", {"plugin": "alert-log", "protocol": 1})
call("subscribe", {"topics": ["notifications"]})  # Before the first read, so nothing slips by.
seen = max((alert["id"] for alert in alerts()), default=0)  # Earlier alerts stay unlogged.
call("report_health", {"state": "running"})

while True:
    if not events:
        read_frame()  # Blocks until the next event, which says only that something changed.
    events.clear()
    for alert in reversed(alerts()):
        if alert["id"] > seen:
            seen = alert["id"]
            with open(path, "a") as log:
                print(alert["at_ms"], alert["agent"], alert["event"], file=log)
