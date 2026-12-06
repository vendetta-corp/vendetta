---
title: Write a plugin
description: Build a working Vendetta plugin in Python that registers, serves a method, adds a page with a button, and reacts to events.
---

A plugin from an empty file to a page in the apps. You need Python 3 and Vendetta installed.

A plugin is a separate program the :term[worker] starts, keeps running, and stops with itself. It talks to Vendetta only through the worker's :term[control socket]: one JSON object per line. Before writing one, check [whether something smaller will do](/building/plugin-reference/#do-you-need-one).

## What it will do

The plugin is called `notes`. It keeps a list of one-line notes in memory.

- Agents, scripts, and you add a note with `vendetta service call notes add`.
- The apps get a Notes entry beside Chats, with a count, that opens a page listing the notes.
- A Clear button on that page empties the list.
- The page's subtitle says how many agents are waiting for you, and follows them as they change.

## The plugin

Save this as `notes.py`:

```python
#!/usr/bin/env python3
"""A Vendetta plugin that keeps notes: a service to add them, a page to read them."""
import json, os, socket, sys, threading

NAME = "notes"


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
            raise RuntimeError(f"{method}: {frame['error']}")
        else:
            return frame.get("result")


notes = []  # (key, text), kept in memory: a restart starts empty.
added = 0
waiting = 0  # Agents with a question or an approval open.


def publish():
    rows = {key: {"kind": "row", "title": text} for key, text in notes}
    call("ui_set_page", {"page": "notes", "title": "Notes", "root": "top", "nodes": {
        "top": {"kind": "stack", "children": ["head", "list"]},
        "head": {"kind": "header", "title": "Notes", "trailing": ["clear"],
                 "subtitle": f"{len(notes)} notes · {waiting} agents waiting"},
        "clear": {"kind": "button", "label": "Clear", "style": "secondary",
                  "confirm": "Remove every note?", "on": {"action": "clear"}},
        "list": {"kind": "list", "empty": "No notes yet", "children": list(rows)},
        **rows}})
    call("ui_set_contributions", {"contributions": [
        {"id": "notes", "slot": "nav", "label": "Notes", "icon": {"symbol": "list"},
         "badge": len(notes), "on": {"page": "notes"}}]})


def count_waiting():
    global waiting
    agents = call("list_agents")["agents"]
    waiting = sum(agent["state"] in ("input", "approval") for agent in agents)


def serve(event):
    global added
    taken = call("service_take", {"call": event["call"]})
    if taken["method"] == "add":
        text = str(taken["args"].get("text", "")).strip()
        if not text or len(text) > 200 or "\n" in text:
            call("service_reply", {"call": event["call"], "error": "text: one line, 1 to 200 characters"})
            return
        added += 1
        notes.append((f"note:{added}", text))
        publish()
    call("service_reply", {"call": event["call"], "result": {"notes": [text for _, text in notes]}})


def act(event):
    taken = call("ui_take", {"call": event["call"]})
    if taken["action"] == "clear":
        notes.clear()
        publish()
    call("ui_reply", {"call": event["call"], "result": {"notice": "Notes cleared"}})


call("hello", {"plugin": NAME, "protocol": 1})
call("subscribe", {"topics": ["agents", "ui_calls", "service_calls"]})  # Before the first read.
call("set_services", {"services": [{"name": NAME, "methods": [
    {"name": "add", "callers": ["any"], "max_args": 4096},
    {"name": "list", "callers": ["any"]}]}]})
count_waiting()
publish()
call("report_health", {"state": "running"})

while True:
    if not events:
        events.append(read_frame()["event"])  # Blocks until the next event.
    event = events.pop(0)
    try:
        if event["kind"] == "service_call" and event["service"] == NAME:
            serve(event)
        elif event["kind"] == "ui_call" and event["plugin"] == NAME:
            act(event)
        elif event["kind"] in ("agents", "resync"):
            count_waiting()
            publish()
    except RuntimeError as error:  # Such as a reply after the caller's deadline.
        print(error, file=sys.stderr)
```

## Try it on a throwaway worker

A worker is named by its state directory, so a second one with its own folders runs beside yours and leaves your setup alone. In a new shell, from the file's folder:

```sh
root=$(mktemp -d)
mkdir -p "$root/config/vendetta" "$root/state" "$root/run"
chmod 700 "$root/state" "$root/run"
cat > "$root/config/vendetta/config.toml" <<EOF
[plugins.notes]
command = ["python3", "$PWD/notes.py"]
EOF
export XDG_CONFIG_HOME="$root/config" XDG_STATE_HOME="$root/state" XDG_RUNTIME_DIR="$root/run"

vendetta notify start
until vendetta notify status | grep -q notes=running; do sleep 0.2; done
vendetta service list
vendetta service call notes add '{"text": "Ship it"}'
vendetta service call notes list
vendetta notify stop
```

To load an edit, restart the throwaway worker: `vendetta notify stop`, then `vendetta notify start`. The plugin's stderr, a Python traceback included, goes to the worker's log, `$XDG_STATE_HOME/vendetta/notifications/worker.log`. A plugin that exited or could not start shows as `notes=unavailable`; [Plugin reference](/building/plugin-reference/#troubleshooting) lists the causes.

`vendetta notify status` reports `plugins: notes=running`, `service list` shows `notes` with its two methods, and each call prints the plugin's answer:

```json
{
  "notes": [
    "Ship it"
  ]
}
```

An empty `text` exits 1 with the plugin's error, `text: one line, 1 to 200 characters`.

:::caution
A throwaway worker still finds agents you run outside tmux, since it reads your process list. Reading them is harmless. Test anything that sends input against an agent you started for the test.
:::

## Registering

The worker starts the plugin with the `command` from its table, as an argument list with no shell. It passes the socket's path in `VENDETTA_CONTROL_SOCKET`, the config file's path in `VENDETTA_CONFIG`, and a pipe on stdin that stays open while the worker lives.

The first request on a connection is `hello`:

```json
{"type":"request","id":1,"method":"hello","params":{"plugin":"notes","protocol":1}}
{"type":"response","id":1,"result":{"protocol":1,"tmux_socket":"/tmp/tmux-1000/default","version":"0.1.0","build":"…"}}
```

The reply names the worker's version and build. `plugin` is a label. The worker knows the plugin by its process: the PID and start time of the exact program it started. A wrapper script must `exec` the plugin, or the worker supervises the wrapper and refuses the calls only a supervised plugin may make, `report_health` among them.

`report_health {"state": "running"}` tells the worker the plugin is ready. Until then `notify status` shows it as `starting`.

The stdin thread matters. When the worker stops a plugin it closes stdin and sends SIGTERM; if the worker dies, only stdin and the connection close. A plugin that exits on end of file never outlives its worker.

## Serving a method

`set_services` declares what the plugin serves and who may call each method:

```json
{"services": [{"name": "notes", "methods": [
  {"name": "add", "callers": ["any"], "max_args": 4096},
  {"name": "list", "callers": ["any"]}]}]}
```

`callers` is a list of `plugin`, `owner`, `master`, and `any`; the worker checks it against the calling process, and may always call itself. `owner` is you at a terminal you can see, never an agent; [Who may call](/building/protocol/#who-may-call) has the exact rule. `any` includes agents, so an agent can add a note with the same `vendetta service call`.

A call arrives as a `service_call {call, service}` event on the `service_calls` topic. The plugin reads it once with `service_take`, which gives `{call, service, method, args, caller, deadline_ms}`, and answers with `service_reply`, carrying a `result` or an `error`. The default deadline is 10 seconds. A call is never resent.

## Adding a page and a button

Plugins put UI into the apps as data. The apps and the chooser draw it with their own pieces, so the same page works in a browser, on an iPhone, and in a terminal.

`ui_set_contributions` puts an entry in a slot. Here the slot is `nav`, beside Chats, with a `badge` count and an `on` that opens the page:

```json
{"id": "notes", "slot": "nav", "label": "Notes", "icon": {"symbol": "list"},
 "badge": 2, "on": {"page": "notes"}}
```

`ui_set_page` publishes a page: a flat map of keyed nodes and the key of its root. Send the whole page every time. The worker compares it with the last one and sends the apps only what changed, and a node that keeps its key is the same node, which is why each note gets a key that never repeats.

The Clear button's `on` is `{"action": "clear"}`. A press reaches the plugin as a `ui_call {call, plugin}` event on the `ui_calls` topic. `ui_take` gives `{call, page, node, action, args, context, caller}`, with `action` and `args` exactly as the plugin published them, so a device can name a node and nothing more. `ui_reply` answers, here with a `notice` the app shows. `confirm` is a sentence the app asks before it calls.

[Plugin UI](/building/plugin-ui/) lists every slot, layout, and element. Beyond `nav`, a plugin can put a row in the apps' Settings that opens a settings page of switches, give a row its own actions menu, copy text to the clipboard with `{copy}`, and hand New agent or a running agent a `draft` to send. The forges and secrets pages are built from these.

## Reacting to events

`subscribe` takes the topics the plugin wants, once per connection. An event says that something changed and never carries the new data, so the plugin rereads: on `agents` it calls `list_agents` again and republishes.

What keeps this correct:

- Subscribe before the first read, so nothing changes between the read and the subscription.
- Treat `resync` as "events were lost" and reread everything.
- Events can arrive between a request and its response. `call` above queues them for the main loop.

`list_agents` entries carry `state`: `running`, `input` (a question is open), `approval`, `limited` (its usage limit ran out), `idle`, or `unknown`.

To act when an agent finishes, asks, needs approval, or fails, subscribe to `notifications` and call the `notifications` method on each event; it returns the alerts newest first. [Plugin reference](/building/plugin-reference/#write-one) has a plugin that writes each one to a file.

Every plugin sends `"protocol": 1` in `hello`. The worker refuses any other number, and the number changes only when the protocol breaks older plugins.

## Keeping it

Add the table to your own `~/.config/vendetta/config.toml`, with the path to the file. The worker applies a saved config by itself and starts the plugin:

```toml
[plugins.notes]
command = ["python3", "/path/to/notes.py"]
```

Every other key in the table is the plugin's own to read from the file `VENDETTA_CONFIG` names. A plugin runs as you, with your permissions.

## Next

- [Rules for a plugin](/building/plugin-reference/#rules-for-a-plugin): never repeat an uncertain request, start from a baseline, keep handles to their connection, treat agent text as untrusted.
- [Writing one in Rust](/building/plugin-reference/#writing-one-in-rust): the same loop with `vendetta-protocol` and `vendetta-ui-common`.
- [Publishing a plugin](/building/plugin-reference/#publishing-a-plugin), so others install it with `vendetta plugin install`.
- [Plugin UI](/building/plugin-ui/) for every slot and element, and [Control protocol](/building/protocol/) for every method and event.
- Harnesses, terminals, and provisioners: [Plugin reference](/building/plugin-reference/#writing-a-harness).

`plugins/ntfy` is a small shipped plugin to read, and `plugins/dashboard` is a whole page built from the worker's `overview`.
