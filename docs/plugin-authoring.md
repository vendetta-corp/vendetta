# Writing a plugin

A plugin is a program the worker starts, keeps running, and stops with itself; it reaches
Vendetta only through the worker's control socket ([Control protocol](protocol.md)).
[Plugins](plugins.md) covers the ones that ship, turning one on, roles, and installing.

## Do you need one?

Often something smaller will do:

| To | Use |
|---|---|
| Show your own data in the HUD | A [command section](hud-sections.md): a program that prints JSON |
| Support dictation on another desktop | A [dictation frontend](voice.md#other-desktops) |
| Let an agent see and drive other agents | [`vendetta agent`](master.md) |
| Run a prompt later or on a schedule | [`vendetta schedule`](scheduling.md) |
| Run an agent when a service calls a URL | [Webhooks](webhooks.md), which ship with Vendetta |
| Sound an alert on your apps from a script | [`vendetta alert`](apps.md) |

Write a plugin for something that should keep running with the worker and react to
your agents, such as a new chat platform or a status light.

## Where it runs

`runs` in the manifest says how a plugin runs across the owner's computers:

| `runs` | Pick it for | What follows |
|---|---|---|
| `"once"` | One bot, inbox or poller for everyone: two copies would answer twice | The coordinator grants it to one computer, its state goes along, and another computer takes over when that one goes away |
| `"every"` | Something each computer knows about itself | It runs on all of them, and the apps show them together |
| `"local"` (default) | Something that works where it is used | It runs on this computer alone and offers nothing to the others |

[Placement rules](coordinator.md#jobs-that-run-once) choose only computers; they never
change the mode.

## Write one

This plugin writes a line to a file for each alert. It needs Python 3.11 or newer and
nothing else. Save it as `alert-log.py`:

```python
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
```

Try it on a throwaway worker, which leaves your own setup alone. In a new shell, from
the file's folder:

```sh
root=$(mktemp -d)
mkdir -p "$root/config/vendetta" "$root/state" "$root/run"
cat > "$root/config/vendetta/config.toml" <<EOF
[plugins.alert-log]
command = ["python3", "$PWD/alert-log.py"]
path = "$root/alerts.log"
EOF
export XDG_CONFIG_HOME="$root/config" XDG_STATE_HOME="$root/state" XDG_RUNTIME_DIR="$root/run"

vendetta notify start
sleep 2
vendetta notify status   # plugins: alert-log=running
vendetta notify test
sleep 1
cat "$root/alerts.log"   # 1793... Vendetta test
vendetta notify stop
```

To keep it, add the `[plugins.alert-log]` table to your own config. The worker applies
a saved config by itself.

A throwaway worker still lists agents you run outside tmux, since it finds agents among
your processes. Read them if you like, but test anything that sends input against an
agent you started for the test. [tests/plugin_supervision.py](../tests/plugin_supervision.py)
runs this example, and is a starting point for a test of your own.

## What the worker does

- **Starts it** with the `command` argv, and no shell parsing, once for each enabled
  plugin. Write logs to stderr, since `notify start` discards stdout. The working
  directory is whatever the worker's was, so don't rely on it.
- **Gives it** `VENDETTA_CONTROL_SOCKET`, the socket to connect to; `VENDETTA_CONFIG`,
  the config file it loaded; and stdin, a pipe that stays open for as long as the worker
  lives.
- **Trusts it** by pid and start time, as the kernel reports them for the connection.
  The `plugin` name in `hello` is only a label. Only the exact process the worker
  started is *supervised*: a wrapper script must `exec` the plugin, because a child it
  forks is not.
- **Restarts it** when it exits: after 1 second, doubling up to 60, and back to 1 second
  once it has stayed up for a minute.
- **Stops it** by closing stdin and sending SIGTERM, then SIGKILL after 20 seconds. If
  the worker dies no signal comes, only stdin and the connection closing, so exit on
  end of file.

## What a plugin can call

| Caller | Can call |
|---|---|
| Any process of yours | The agent tools (list, read, send, interrupt, create, resume, schedules), questions, progress, history, alerts |
| Supervised plugins and your chooser | The overview, project colours, live terminal screens, schedule snapshots, confirmed deletions, answering approvals |
| Supervised plugins only | The activity feed, health reports, speech to text, dictation reports, deletion requests, webhook runs, their own services and schedules, prompts to an agent in their own name, annotations on agents and notes for their chats; a harness plugin, its harness's declaration |

A plugin that needs to tell an agent something calls `plugin_prompt {id, text, label?}`
with an `id` from its own `list_agents`: the chat shows the prompt as the plugin's,
under `label` (else the plugin's name), never as yours, and the agent reads it as a
prompt like any other. A plugin that marks an agent, such as "reload pending", sets up to 4 keys on its
conversation with `annotate_agents`; they show on its `list_agents` and `list_history`
entries under the plugin's name until the plugin's connection ends. `agent_note` posts one
line in the agent's chat. [Annotations and notes](protocol.md#annotations-and-notes) has
the bounds. A plugin's own command, run by an agent (`vendetta NAME`),
reaches it with `plugin_call`, which says which agent asks.

### Following what agents do

The activity feed lists each agent's finished turn, question, approval, error, and
exit, with its text and where it went: to you, to its managers, or nowhere because
you muted it. An overview, a log, or an automation reads it the same way:

```python
call("subscribe", {"topics": ["activity"]})
seq = call("activity", {"after": 0})["seq"]   # a baseline: what was there is handled
# on each `activity` or `resync` event:
answer = call("activity", {"after": seq})
seq = answer["seq"]
for entry in answer["events"]:                # oldest first
    handle(entry["kind"], entry["conversation_key"], entry["text"], entry["route"])
# answer["lost"]: entries were dropped, or the worker restarted; start over from these
```

The worker keeps the newest 512 entries in memory, and only while a plugin
subscribes; it numbers them from 1 again after a restart. The fields are in
[the protocol](protocol.md#activity).

### Acting on agent starts

A plugin that does something for each agent, such as moving it into a scope, setting
its priority, or keeping a log, subscribes to `agent_lifecycle`. `agent_started` comes
for each agent process the worker launches or finds, and for every one already running
when the plugin subscribes; `agent_exited` once it is gone. Both carry `pid`,
`start_time`, `process_key`, `conversation_key`, `provider`, `cwd`, `project`, and
`terminal`. They tell of a process that has already started: a plugin cannot change what
an agent runs, and a slow or failing plugin never holds up or breaks a launch.

```python
call("subscribe", {"topics": ["agent_lifecycle"]})
# on each event:
if event["kind"] == "agent_started":
    act_on(event["pid"], event["start_time"])   # check the pid still started then
elif event["kind"] == "resync":
    for agent in call("list_agents")["agents"]: ...
```

Being supervised keeps other clients from these methods by accident. It is not a
security boundary, since anything running as you can do what you can.
[The protocol](protocol.md) has every method and event.

## Providers

A plugin can be a **provider**: something a person connects (an account, a key) which
then serves the rest of Vendetta. It shows itself with [plugin UI](dev/plugin-ui.md): a
`connections` contribution whose page holds a `provider` node (status, a connect flow, its
actions), and a `new_project` contribution for a project source; devices and `vendetta
providers` act on them with `ui_call`, which the plugin reads with `ui_take` and answers
with `ui_reply`. A provider that serves a git host declares it with `set_providers`
(`git_host`), serves git on sockets in the folders `provider_targets` names, and the worker
includes them. See [protocol](protocol.md#providers); the GitHub plugin is one.

## Services

A plugin can **serve** methods the rest of Vendetta calls: the worker, other plugins, the
chooser, and agents. It declares them with `set_services`, naming who may call each
(`plugin`, `owner`, `master`, `any`; the worker always may), a deadline, and size bounds;
the worker checks every caller and carries each call as a `service_call` event the plugin
reads with `service_take` and answers with `service_reply`. A call is never resent. A
method that declares `remote: ["host"]` or `["admin"]` also takes calls from a sandbox's
host or the admin's worker (`service_call` with `at`, [protocol](protocol.md#calls-across-workers)). A
plugin that serves something may also raise its change event (`raise_event`) and keep
schedules of its own under its name (`schedule_upsert`, `schedule_remove`). See
[protocol](protocol.md#services).

Serving the [`tasks` service](protocol.md#tasks) (`projection`, `task_mutate`, and the
`tasks` event) makes a plugin the task source every client shows.

## Pages in the apps

A plugin can add buttons and pages to the web and iPhone apps, as data the apps draw
with their own pieces: no HTML or script of the plugin's reaches them. It **contributes**
to a slot, `nav` (beside Chats) or `chat_menu` (a chat's actions menu), with
`ui_set_contributions`, and publishes **pages** of keyed nodes with `ui_set_page`, the
whole page each time: the worker sends the apps only what changed, and a node that keeps
its key moves rather than reappearing. A click opens a page, goes to an app page, sets
the page's filter, or calls the plugin, which reads the call with `ui_take` and answers
with `ui_reply`; the call carries the arguments the plugin published, never the
device's.

```json
{"method": "ui_set_contributions", "params": {"contributions": [
  {"id": "note", "slot": "chat_menu", "label": "Add note", "on": {"action": "note"}}]}}
{"method": "ui_set_page", "params": {"page": "notes", "title": "Notes", "root": "top", "nodes": {
  "top": {"kind": "list", "empty": "No notes yet", "children": ["n1"]},
  "n1": {"kind": "row", "title": "Ship it", "on": {"navigate": {"tasks": {}}}}}}}
```

[Plugin UI](dev/plugin-ui.md) lists the slots, layouts, and elements; [the
protocol](protocol.md#plugin-ui) the methods; `tests/plugin_ui.py` runs a scripted one, and
[plugins/dashboard](../plugins/dashboard/src/page.rs) is the Overview.

## Rules for a plugin

Vendetta's own plugins follow these.

- **Subscribe, then read.** Events say what changed, never the new data. Subscribe
  before your first read and reread on each event; `resync` means events were lost, so
  reread everything.
- **Start from a baseline.** A plugin restarts whenever the worker does. Treat what
  exists when it starts as already handled, and never replay it.
- **Never repeat an uncertain request.** If the connection ends or times out after you
  wrote a request, the worker may have acted, and a retry could send a prompt twice.
  Report it instead. An error response is a definite answer; these are not. The
  exception: a command sent with a `request_id` may be asked again under the same ID,
  which the worker runs at most once (`docs/protocol.md`, "Retried commands").
- **Tie handles to their connection.** An `id` from `list_agents` works only on the
  connection that listed it. To recognize an agent across restarts, use its
  `conversation_key`.
- **Give slow calls their own connection.** A connection answers one request at a time,
  so `wait_for_agent` or a `service_call` to transcribe would hold up everything behind it.
- **Exit instead of hanging.** Put a limit on anything that can block, and exit when
  stuck or when the connection ends, so the worker restarts you.
- **Treat agent text as untrusted.** Transcripts and terminal screens can contain
  anything. Never run them, or render them as markup.
- **Leave decisions to the person.** A permission dialog's answer, a deletion, and the other
  calls that are [the owner's to decide](protocol.md#who-may-call) are refused to your plugin.
  `close_agent` acts at once, so show what it will do and get confirmation first.
- **Keep what agents say private.** Alerts and transcripts hold your agents' words. Keep
  them out of logs and files unless that is the plugin's job, as the example does by
  writing only who and what.

## Performance

A plugin runs for as long as the worker does, beside agents on a host with many processes,
and the phones its pages reach are on battery. Work done on a short timer runs tens of
thousands of times a day.

- **React to events, don't poll.** Subscribe to the worker's topics (`agents`,
  `transcripts`, `history`, `ui_calls`, and the rest in [the protocol](protocol.md)) and act
  on their events. A timer only backs them up:
  seconds or minutes apart, and a quiet tick does a cheap check. Never list agents, read
  history, or publish a page every few hundred milliseconds.
- **Read the shared scan.** On a subscribed connection, listings (`list_agents`,
  `list_history`, `overview`, `idle_agent_status`, `read_agent_*`) read the worker's newest
  scan while it is current, instead of walking every process again; a supervised plugin's
  `list_history` and `idle_agent_status` do so on any of its connections. Read once after an
  event and share the result within your plugin.
- **Ask once per change.** One listing gives every agent: don't call a per-agent method for
  each agent on each tick. Keep what you read until the next event says it changed.
- **Publish pages when they change.** `ui_set_page` sends the whole page, and the worker
  sends the apps only the nodes that changed, so republishing an equal page still costs a
  parse and a compare. Keep node keys stable, round figures that flicker (the Resources
  page moves its badge in 5-point steps, at most once a minute), and build a page nobody
  has open on request (`on_demand`, then `ui_wanted`).
- **Write files only when their content changed.** A state file rewritten on every poll
  wakes whoever watches its folder.
- **Keep every loop bounded.** Give each blocking call a timeout (`Client::call_timeout`),
  beat a `Heartbeat` once per iteration, and let the plugin exit when one stays quiet past
  its limit (status 102): the worker restarts it after 1 s, doubling to 60.
- **Keep JSON you pass along as text.** A parsed `serde_json::Value` costs hundreds of
  bytes per object; Vendetta's page store dropped from 6.66 MB to 0.74 MB by keeping pages
  as text.

`tests/server_bench.py` reports each process in the worker's tree, plugins included: CPU
idle and with agents running, memory, and the programs it launches; the nightly perf check
runs it against Vendetta's own plugins. [PERFORMANCE.md](../PERFORMANCE.md) has
the measured rules behind these.

## Writing one in Rust

`vendetta-protocol` has the wire types, `vendetta-protocol-rt` has the client and
runtime helpers, and `vendetta-plugin-rt` adds the rest of what a plugin's main loop
needs. They are not on crates.io, so depend on a checkout:

```toml
# Cargo.toml
[dependencies]
anyhow = "1"
vendetta-protocol = { path = "../vendetta/crates/protocol" }
vendetta-protocol-rt = { path = "../vendetta/crates/protocol-rt" }
vendetta-plugin-rt = { path = "../vendetta/crates/plugin-rt" }
```

```rust
use anyhow::{Result, ensure};
use vendetta_protocol::State;
use vendetta_protocol_rt::{Heartbeat, exit_on_panic};
use vendetta_plugin_rt::{Feed, terminating, watch_termination};
use std::time::Duration;

fn main() -> Result<()> {
    exit_on_panic();
    watch_termination()?;
    // Connects, subscribes to agent changes, and reports `running`.
    let mut feed = Feed::connect("agent-count")?;
    // Exits the process if the loop stops beating, so the worker restarts it.
    let heartbeat = Heartbeat::new("agent-count", Duration::from_secs(120));
    while !terminating() {
        heartbeat.beat();
        feed.wait(Duration::from_millis(200))?;
        ensure!(!feed.closed(), "The worker closed the connection");
        if feed.dirty() {
            let agents = feed.agents()?;
            let running = agents.iter().filter(|agent| agent.state == State::Running).count();
            eprintln!("{running} of {} agents running", agents.len());
        }
    }
    Ok(())
}
```

For other methods, `vendetta_protocol_rt::Client` has `call`, `call_timeout`, `subscribe`,
and `next_event`, and `uncertain(&error)` tells you when a request must not be repeated.
`vendetta_plugin_rt::plugin_table` reads your `[plugins.NAME]` from the config file the
worker named, with the shared settings applied, and without the keys only the core reads
but `enabled`; a plugin in another language skips those itself.
[plugins/terminal-tmux](../plugins/terminal-tmux/src/main.rs) is the smallest real plugin to read.

## Publishing a plugin

Put a `vendetta-plugin.toml` beside the plugin, at the repository's root or in a folder:

```toml
# vendetta-plugin.toml
name = "alert-log"                  # its [plugins.NAME]; lowercase letters, digits, hyphens
version = "0.1.0"
description = "Writes a line to a file for each alert"
command = ["python3", "./alert-log.py"]   # ./ is the plugin's folder once installed

# What it asks for, shown before anyone installs it. All optional.
roles = []                          # exposes, proxies, proxies_git, shares_tools, serves_apps, draws_pictures
host_only = false                   # the manifest keys of "Turning one on"
delivers_alerts = false
live_keys = false
harness = false
runs = "local"                      # once, every, or local
state = []                          # with runs = "once": files that go along, "seen.json"
services = []                       # services it serves
slots = []                          # nav, chat_menu, connections, new_project, people
secrets = []                        # in words: "A Forgejo token with repo access"
shared = []                         # keys a coordinator may share: "theme", "sync.every"

[[commands]]                        # vendetta commands it adds
name = "alert-log"
description = "Your alert log"
args = ["cli"]

[config]                            # the settings its table starts with
path = "~/vendetta-alerts.log"

[build]                             # run in its folder after you confirm; optional
command = ["cargo", "build", "--release", "--locked"]
# [build.macos]
# command = ["cargo", "build", "--release", "--locked", "--features", "mac"]

[download.linux-x86_64]             # a prebuilt file instead of a build, per platform
url = "https://example.com/alert-log-linux-x86_64"
sha256 = "..."
path = "target/release/alert-log"   # where it goes, as command names it
```

With `runs = "once"`, one computer runs the plugin at a time. Name in `state` the files the next
one needs (at most 16 plain names, 8 MiB each and 16 MiB together) and keep them in the folder
`VENDETTA_PLUGIN_STATE` names, one for each `owner_id` (which must then be a plain name): they are
there before the plugin starts elsewhere. In a JSON file the keys of agents, and the ids of prompts
and secret cards under `waiting`, `secret_cards`, `unseen`, and `active_turns`, are rewritten for
that computer, so keep your own text in a file that isn't JSON or under other names. Any other file
goes as it is. Keep keys and tokens out of them.

A platform is `OS-ARCH`: `linux-x86_64`, `linux-aarch64`, `macos-aarch64`. A host
with no download of its own runs the build; a plugin with neither, such as a script, runs
as it is. Unknown keys are refused, as is a `config` key the core reads.

`shared` names the keys of its table a coordinator may set for every worker
([shared settings](coordinator.md#shared-settings)); a dotted key covers the keys below it.
List preferences only. Never shareable, whatever it lists: `command` and the core's keys,
any key whose name holds `path`, `file`, `dir`, `device`, `monitor`, or `socket`,
`executable`, `binary`, and `vault`; such a manifest is refused. A credential is shared only
as a `pass://` reference. A worker keeps the shared keys of a plugin installed there, and
checks no value: Vendetta doesn't know your plugin's rules. A Rust plugin that reads its table
with `vendetta_plugin_rt::checked_table`, giving it those rules, runs without a shared value
they refuse and logs it. Any other should fall back to its default for a value it can't take,
since one shared value reaches every worker.

[examples/plugins/alert-log](../examples/plugins/alert-log) is a small one: the plugin of
[Write one](#write-one) with its manifest.

To list it in the public index, tag the repository with the topic `vendetta-plugin` and
add an entry to
[website/site/public/plugins.json](../website/site/public/plugins.json): `name`,
`description`, `source` (what `vendetta plugin install` takes), and `tags`.

## Troubleshooting

| What you see | Why |
|---|---|
| Stuck on `starting` | It never called `report_health`, or a wrapper forked it instead of using `exec`. |
| `report_health is only available to supervised plugins` | The process that connected is not the one the worker started: `exec` it, or run it from the worker rather than by hand. |
| `unavailable` | It exited. The worker's log says why. Write its process ID, a new line and the reason to the file `VENDETTA_LAST_ERROR` names before it exits, and an update that fails on it says that reason too, on one line of at most 300 characters. |
| The connection closes with no response | A malformed frame, a field the protocol does not have, or an unknown `subscribe` topic. |
| `vendetta` refuses the config | A bad plugin name, an empty `command`, no `command` for a plugin Vendetta does not ship, a manifest key on one it does, two enabled plugins with the same role, or a `host_only` plugin in a person's config. |

## Adding one to Vendetta

- Put the crate in `plugins/<name>`, with a binary named `vendetta-<name>`. Add it to
  `default-members` in `Cargo.toml` unless it needs system libraries.
- Add the name and its manifest to `SHIPPED` in `crates/plugins/src/manifest.rs`, so that it needs no
  `command`.
- Install the binary from `install.sh`.
- Have its config reject unknown keys while accepting `enabled`, as
  [the tmux plugin's](../plugins/terminal-tmux/src/main.rs) does. The loaders in
  `vendetta_plugin_rt` and `vendetta_chat_router::plugin` leave out the other keys
  only the core reads (`command`, `source`, `commit`, the manifest's, and, but for a chat
  plugin, `secret_approvals`).
- Mark each setting a coordinator may share `#[schemars(extend("x-shared" = true))]`:
  preferences, never what names this host's programs, files, devices, or sockets (the
  never-list above fails its `settings_schema_is_current`). `python3 tests/config_docs.py --write`
  regenerates its schema and `crates/protocol/src/plugin_shared_keys.rs`. Read the table with
  the plugin's own rules in the loader (`checked_table`, `load_config`'s `check`, or the chat
  router's `validate`), so a shared value that breaks one is left out instead of stopping it.
- Test it on owned state, and add it to this page and `config.example.toml`.

## Writing a harness

A harness is an agent program Vendetta observes and launches. A harness plugin, with
`harness = true` in its table, tells the worker how to find its agents and answers the
worker's calls about them: their transcripts, usage, titles, and launch arguments.

It serves a Unix socket at
`$XDG_RUNTIME_DIR/vendetta/harnesses/<control socket's name>-ID.sock`, mode 0600 in a 0700
directory, answering only the worker's process, one JSON line per request and per answer.
Then it calls `set_harness {declaration}` on its control connection
([protocol](protocol.md#harnesses)): the worker reaches its socket as the plugin's own
process before it accepts. It may declare at any time, and the worker keeps it running until
it does; `set_harness` refused, it may exit to be started again, or stay up and call it later. Rust harnesses implement `Plugin` in
[crates/harness](../crates/harness/src/plugin.rs) and make `main` call `run`, which serves
it and declares it with no argument; `hook` records one observer hook event read on
standard input, `install` installs its hooks and extension files (`vendetta install ID`
runs it for plugin `harness-ID`), `uninstall` takes them out again (`vendetta uninstall
ID`), and `declare` prints its declaration. Their tests run `conformance::run` over their fixtures, and read their transcripts as the worker does, in process and over a socket, through `testing` (`both_ways!`; `support!` writes a harness's whole test support module). A harness whose
agents' status is their transcript declares `transcript_status` and
`open_transcript_prefix` and gives `status_records`: the worker sends it each agent's
open transcript (`watch`), whole set each time and again after a restart, and the harness
writes the agent's status from the transcript's tail at once, then as it grows. A harness
without a bridge that keeps the reply under way where it can be read answers `live`, which the
worker calls only while somebody reads along. A harness
whose terminals share a background server that runs their conversations declares it as
`detect.shared_server`, with the variable that names a tool's conversation: it is never
listed as an agent. The worker asks `clients` what each of a server's terminals shows,
giving their titles: when a title or the folder named in `watch` changed, and again right
before it types. One whose title does not settle it, since any program can write a title,
is answered with `look` and asked about again with its `screen`: its cells and, while it
shows, its cursor. One not known
for certain is answered with none, shown with none, and typed nothing. With
`recorded` in `shared_server` the worker never asks: each terminal's own integration records
the conversation it shows, with an empty `session_id` for none, and removes its record of
the one before (until then the newest counts). It writes no journal: the worker keeps that
from the records. It also answers its bridge's
`end`, sent before the last terminal that shows a conversation is stopped, by ending what
that conversation runs on the server. An agent that
started too lately to tell whether it is a client goes in `starting`: until it tells, a
terminal that closes leaves its turn running. A hook under the server records the
conversation as the server's (`HookRecord::shared`), for whichever terminals show it.
A hook that records `background` work gives a shell's `commands`, the processes the harness
runs for it, and the worker leaves a shell that is a server out of what keeps the agent
working; a harness that judges its own sets `serving`.
`prompt` gives a message to a conversation there, makes the request a command stands for,
or answers that only a terminal takes the text, which is then typed. `holds` reads that
terminal's cells and cursor before that, where only `Absent`, an empty prompt, has it
pasted, and again before Enter, where only `InPrompt`, the prompt holding that text alone,
has it sent. `end_turn` ends a
turn there, and with `all` everything the conversation runs, as when its terminal is
stopped.
A harness that declares `completes` gives `complete_command`:
the command that answers one prompt headless and prints the answer as plain text as it is
written; narration runs it. One
that declares `talks` gives `talk_command`: a voice call's model process, warm for the
call, that reads turns and writes text and ends as JSON lines (`wire::TalkCommand`); the
voice brain runs it. One
that declares `master` gives `master_command`, its Master launcher (`install::master_command`
writes it and passes the arguments, and the worker's configured program as
`VENDETTA_HARNESS_PROGRAM`, a JSON argv the launcher runs in place of its own name;
`complete_command`'s and `talk_command`'s requests carry it as `program` the same way).
`models` says what its picker offers an agent started now: the request carries that start's
login environment and arguments, and its program (`wire::ModelsRequest`). It answers at once
with the list it holds. The worker then asks again with `renewed`, for the next ask: a stale
list is renewed first (`listing::Keeper`).
A harness whose sub-agents leave records of their own gives `subagents`: those its
session runs now, read with each progress read (Codex reads its spawned agents' rollouts).
An extension on the interactive bridge lists them live with its `subagents` option instead.
A harness whose records tell what its background jobs are gives `tells_jobs`; `job_words` reads a job's
description and command from the call that started it, by default the input's own `description` and `command`.
A worker's `[harnesses.ID] command` names the program its agents run: the worker
identifies those processes as the harness's, and `detect::own` gives a hook or helper
inside the agent the same rules. Any other
language implements the calls of `Harness` in
[crates/harness](../crates/harness/src/harness.rs);
[the echo harness](../crates/harness/examples/harness-echo.rs) is the smallest.

### Adding a harness

1. Make `plugins/harness-NAME`, a library and a `vendetta-harness-NAME` binary, depending
   on `crates/harness`.
2. `impl Plugin for Name`: `declaration()` says what it is (id, name, icon and its logo
   from the crate's `logo/*.svg`, capabilities, the rules that tell its processes apart,
   efforts, and the one-letter names of its model and effort flags); then only the methods its capabilities promise: launch and resume
   arguments, and for transcripts the record methods and `usage()`.
3. `main` calls `vendetta_harness::run(&Name)`: it serves the socket, declares the
   harness, keeps its heartbeat, exits on a panic, and answers `hook`, `install`, and
   `declare`.
4. Its integration files (hook settings, an extension, a launcher) live in the plugin;
   `install` writes them with `install_extension_file` or merges its hooks, and
   `vendetta install NAME` runs it.
5. To ship it, add `("harness-NAME", HARNESS)` to `SHIPPED` in `crates/plugins/src/manifest.rs` and its
   binary to `install.sh`. Otherwise run it as your own `[plugins.harness-NAME]` table
   with `command` and `harness = true`.
6. Tests: `vendetta_harness::conformance::run` over its fixtures (the `conformance`
   feature), its calls against `served::Served` in process and over a socket, as
   `plugins/harness-codex/src/tests` does, and `tests/map.toml` entries for its live
   tests.

Nothing else changes: the worker, the protocol, messaging, the chooser, and the apps
read the harness from its declaration.

## Writing a terminal plugin

A terminal plugin gives Vendetta a terminal or multiplexer: it lists panes, reads and types into
them, launches in them, and shows them. Name the program `vendetta-terminal-NAME` and put it
beside `vendetta`.

It is a plugin that serves a Unix socket at
`$XDG_RUNTIME_DIR/vendetta/terminals/<control socket's name>-NAME.sock`, mode 0600 in a 0700
directory, with one JSON line per request and per response:

```json
{"method":"screen","params":{"pane":{"server":"NAME:...","target":"s:w.p"},"viewer_tty":null}}
{"ok":{"text":"...","width":80,"height":24,"cursor_x":0,"cursor_y":0,"cursor_visible":true,"title":"..."}}
{"error":"That terminal has closed"}
```

[Terminal protocol](terminal-protocol.md) is the wire contract: identities, types, and every method.
Rust terminal plugins implement `Backend` in [crates/terminal](../crates/terminal/src/lib.rs) and call
`vendetta_terminal::rpc::serve`.

The rules:

- Server identities are `NAME:ADDRESS,PID,START,BOOT`, and a viewport's ID starts with
  `NAME:` too. Vendetta routes on that prefix.
- A location of an ended lifetime is refused, never reinterpreted.
- `input` types only if the pane's root process is still the pinned pid and start time,
  checked where nothing can replace it before the write.
- `current_viewport` and `current_pane` find a process from its ancestry or environment. A
  viewport's `pid` is what places it inside another terminal's window, so a terminal plugin never needs to
  know any other.
- `zoom` shows a pane with its tab zoomed on it, or with every pane laid out and it in
  focus; a viewport's `zoomed` says which its tab shows.
- `shortcut` takes a desktop-wide key pressed while one of its windows has focus, as its
  own key there; `float` runs a command floating over whatever window has focus. Both say
  false when they cannot.
- It binds Vendetta's shortcuts in its terminal from `[plugins.terminal-NAME.keys]`, and binds
  them again when the table changes, without a restart; `vendetta_terminal::keys::Applied`
  notices the change and writes the terminal's file in Vendetta's state directory. Forward
  a key only to a connection to another host or to an open chooser.

## Writing a provisioner

A provisioner makes [sandboxes](sandboxes.md): it creates, starts, stops, and removes
them, says what each is doing, and gives Vendetta the commands that reach inside one.
`[sandboxes] runtime = "NAME"` picks `vendetta-provision-NAME`, found beside `vendetta`
or on `PATH`; `runtime_path` is passed to it as `program`. Vendetta ships `docker` and
`podman`, and `ssh` for sandboxes on an [SSH host](sandboxes.md#on-another-host), each of
whose calls carries the host's `[hosts.NAME]` table as `settings`. With
`vendetta = true` there, `ssh` answers through the host's own Vendetta
(`vendetta sandbox attached …` over SSH): `containers`, `describe`, `stats`, `exec`, and
`exec_command` for its sandboxes, `start` and `stop` as `vendetta sandbox start|stop`,
and every call that makes, changes, or removes something refused.

A provisioner is a program the core runs once per call, never a supervised process,
so `vendetta sandbox` works while the worker is stopped, and a person's sandboxes are
made before their worker exists. The core keeps everything else: the sandbox record,
ownership labels and their checks, mounts and limits, images' tags, the link and its
channels, routing, secrets, and sharing.

`vendetta-provision-NAME call REQUEST` takes one JSON request as its argument and
prints one JSON answer on stdout, then exits:

```json
{"method":"start","params":{"name":"vendetta-groceries"},"program":null,"deadline_ms":30000}
{"ok":null}
{"error":"Starting failed: no such container"}
```

It finishes within `deadline_ms`; past it, the core kills it and every process that
descends from it, whatever its process group; a daemon that detached stays. Its stderr
goes to the caller's. Nothing is retried.

| Method | Params | Answer |
|---|---|---|
| `setup` | `person` | `null`: what the runtime needs once per project, such as Podman's restart unit (never for a person) |
| `image_user` | | `{uid, gid}`, the image's user inside |
| `describe` | | `{os, arch, no_binds?, vm?}`: what its sandboxes run, in Go's names (`linux`, `amd64`, `arm64`); an SSH host answers for itself. A VM runtime adds `no_binds: true` (its `spec.binds` stay empty and the core copies in what it would bind, as for an SSH host, keeping this host's image) and `vm: {available, reason?}` |
| `containers` | `names` | `{NAME: {status, image, labels, lost}}` for those that exist; `status` is `running`, `stopped`, or `busy`; `lost` is true when the runtime says running but this host proved its process gone, `status` then `stopped` |
| `stats` | `running`, `sized` | `{NAME: {cpu?, memory?, memory_limit?, disk?}}`: each running one's CPU in cores busy and memory and its limit in bytes, and each sized one's writable layer in bytes; one it cannot read is left out |
| `prepare` | `image`, `name` | `null`: makes what `create` needs besides the container, such as a VM's base disk, and fails when there is no room for the container `name`, counting an earlier one's as free. The core calls it before it takes that one down |
| `create` | `spec` | `null`: makes and starts the container `spec` describes. What a failed one leaves, the core removes |
| `start`, `stop` | `name` | `null` |
| `remove` | `name`, `force` | `null` |
| `volume_create` | `name`, `labels` | `null` |
| `volume` | `name` | `{labels}`, or `null` only when the runtime says there is none |
| `volume_remove` | `name` | `null` |
| `image` | `reference` | `{id}`, or `null` only when the runtime says there is none |
| `image_label` | `reference`, `label` | the label's value, `""` when unset |
| `image_tag` | `source`, `target` | `null` |
| `image_remove` | `reference` | `null`; refused while a container uses it |
| `images` | | `[{id, tags, layers}]`: every image, its layers' uncompressed digests bottom first |
| `run_once` | `image`, `entrypoint`, `args`, `binds`, `volumes`, `network`, `user` | `{code, stdout, stderr}`: a throwaway container, removed after; as `user` (`root`) when given |
| `exec` | `name`, `user`, `workdir`, `command` | `{code, stdout, stderr}`: a command inside, no terminal; as `user` (`root`) when given |
| `build_command` | `tag`, `context`, `args` | `{argv}`: builds the image, adding the image user's `UID` and `GID` |
| `pull_command` | `reference` | `{argv}` |
| `save_command` | `reference` | `{argv}`: the image as a tar stream on stdout |
| `load_command` | | `{argv}`: loads a tar stream from stdin |
| `exec_command` | `name`, `user`, `workdir`, `command`, `terminal` | `{argv}`: a command inside; with `terminal: {env}`, on a terminal with those variables, and no key detaches it |
| `endpoint` | | `{socket}`: the runtime's Engine API socket on this host, or `null` |

`exec` and `run_once` answer a `code` only for a command that ran to its end: its own.
When the runtime could not run it (no such container, one that is stopped, a lost
connection), the answer is an `error`, whatever its CLI exited with, since the core acts
on what the command said. The shipped provisioners run the command through a shell that
writes a mark and the code as the last line on stderr, and take an answer without the
mark for a failure (`vendetta_provision::ended`).

A `spec` is `name` (also the hostname), `image`, `labels`, `memory`, `cpus`, `pids`,
`volumes` (`[{volume, path}]`), `binds` (`[{source, path, read_only}]`), `env`
(`[[NAME, VALUE]]`), and `workdir`. It restarts unless stopped, gains no privileges, and
publishes no port. The image's user owns what it writes to a bind. Labels and volume
names are the core's; a provisioner stores them and gives them back.

A `*_command` answer is an argv the core runs itself, with its own stdio: a build's
progress reaches the terminal, an `exec_command` with `terminal` is an attach pane or
`vendetta sandbox shell`, and the link is `exec_command` of `vendetta sandbox-report`,
a binary-safe stdio pipe the core reads directly, so nothing sits between the worker
and the sandbox. When `endpoint` names a socket, the core runs the link's command through
it itself (an exec on the Docker Engine API, which Podman serves too) and needs no CLI
process; with none, or if that fails, it runs `exec_command`'s argv. It reads its
sandboxes' containers' states through that socket the same way, each poll, and asks
`containers` only when there is none or it fails. The link also carries every connection to the proxies' sockets (Claude,
git, providers, shared MCP servers), served inside at `/run/vendetta-link`: a sandbox
needs no socket mounted, only that pipe. An attach pane's argv has `name` as one argument and ends one argument
with each `terminal.env` pair, `NAME=VALUE`, by which the core finds the panes that
show a sandbox. A provisioner keeps nothing of its own between calls.

Rust provisioners implement `Provisioner` in [crates/provision](../crates/provision/src/lib.rs)
and make `main` call `vendetta_provision::run`. [crates/provision/src/oci.rs](../crates/provision/src/oci.rs)
is Docker and Podman both, here or over SSH ([ssh.rs](../crates/provision/src/ssh.rs));
[plugins/provision-docker](../plugins/provision-docker/src/main.rs), `provision-podman` (its rootless
mode) and `provision-ssh` (an SSH host's runtime) wrap it. A sandbox on an SSH host gets no `binds`: the core copies
in what a local one mounts (`exec_command` as root, a tar on stdin) and moves the image
with `save_command` into the host's `load_command`, each layer the host's `images` already
list sent as an empty file of its name, which both runtimes' `load` take from their own.

## Writing a host provisioner

A host provisioner makes whole hosts: a VM with a worker on it that joins your
[coordinator](coordinator.md). It is the same program as a sandbox provisioner, answering
`vendetta-provision-NAME host -`: one JSON request on stdin, which holds a new host's code, and
otherwise the same framing (one answer on stdout, `deadline_ms`, nothing retried). A provisioner
that makes no hosts answers `{"error":"not_supported: …"}`.

```json
{"method":"stop","params":{"name":"lab"},"deadline_ms":30000}
```

| Method | Params | Answer |
|---|---|---|
| `describe` | | `{kinds, support: {available, reason?}, max_cpus, max_memory, budget: {used, total, free}}` |
| `hosts` | | `{NAME: {status, cpus, memory, disk, disk_used, image, enrolled}}`, bytes; `status` as `containers` says it |
| `create` | `spec` | `null`: its disks, its seed, and the VM, started |
| `start` | `name`, `host_loopback`? | `null` |
| `stop` | `name` | `null` |
| `update` | `name`, `image` | `null`: a new OS disk from `image`, the host's home disk kept |
| `destroy` | `name` | `null`: the VM and all its disks |
| `exec_command` | `name`, `user`, `command`, `terminal` | `{argv}`: a command inside, `root` unless `user` names another |
| `build_command` | `tag`, `context`, `args` | `{argv}`: builds the image a host boots, as the sandbox call's `build_command` builds a sandbox's |

A `spec` is `name` (also the hostname), `image`, `cpus`, `memory`, `disk`, `config` (the
worker's `config.toml`, written inside before its first start), and `enroll`: `url`,
`code`, `worker_name`, and `tags`, which the host's first boot passes to `vendetta
coordinator join` and then deletes. The code is single use; it goes on a disk only the VM
reads, never in an argv, an environment, or a log. `host_loopback` is true only when that
coordinator listens on this machine's loopback: the VM then reaches this machine's
loopback at `169.254.86.1`; otherwise, as for every sandbox, nowhere. Each call carries `[vms]` as
`settings`. A host's image is otherwise handled through the same program's sandbox calls
(`image`, `image_tag`, `pull_command`, `image_remove`): only its build differs.

### Runs

A kind can instead make runs: machines a service starts, with no image, disks, or sizes, each
gone with the last of its agents. A project's agent starts on one from its places, `KIND` for a
new one and `KIND-NAME` for the one of that name. The kind is NAME, `a-z 0-9`. Such a provisioner
answers `describe`, `check`, `hosts`, `create`, and `destroy`, and `not_supported` to the rest.

| Method | Answer |
|---|---|
| `describe` | `{kinds, run: {name, glyph, svg}}`; `run` is what makes it a run's kind. `name` as people read one ("Acme run"), `glyph` its mark in a terminal, `svg` its mark elsewhere: a static square SVG in one colour, at most 8 KiB, which apps tint. Asked about each minute, so it asks no network. |
| `check` `{repositories}` | `{URL: {available, reason?}}`: which of the clone URLs a run can start of now, `reason` for people, on one line of at most 300 characters. Asked every 10 minutes while the project is listed, and at each launch. It answers for each URL by itself: one whose service is away or not logged in is `available: false` with that `reason`, never an error, which would stand for them all. One it makes no runs of, such as another service's, is left out. A URL is as a checkout's `origin` writes it: HTTPS or SSH, with `.git` or without. |
| `hosts` | `{NAME: {status, reason?}}`: each run this worker started, from its `create` on; one that ended is `stopped` or left out, `reason` why when the service says, for people: the error of a run that ends before its worker links holds it. Asked every 10 seconds for each run being made, until its worker links, and each minute while there is a run whose worker joined. One answer covers every run: ask the service for a list, one request per repository at a service that lists by repository, never one per run, but for the `reason` of one that just failed. An error when any of them does not answer, never the last answer again: a run is ended only while the service answers. One that is `stopped` or left out twice, a minute apart, is `destroy`ed and removed from the coordinator, whatever its worker does. |
| `create` `{spec}` | `{page?}` once the run is asked for: its page at the service, which the error of a run that ends before its worker links names. `spec` is `name`, `repository` (its clone URL, no login in it), `version`?, `commit`?, `config`, and `enroll`, whose `code` lives 10 minutes. The worker makes several at once. After an error the code is ended and `destroy` called, so a run it started all the same is ended too. `url` is this worker's own `[coordinator] url`: refuse one the machine cannot reach, such as a loopback one. |
| `destroy` `{name}` | `null` once the run ended and no machine of it can join any more, one still queued included; also when it had already ended, or was never started. An error is tried again. |

`hosts` and `destroy` name a run by its NAME alone, and two workers may pick one name for theirs at
the same service. Keep the service's own ID of each run `create` starts, by NAME, in a file only its
user reads in a folder of your own (`$XDG_STATE_HOME/vendetta-provision-KIND`), written before
`create` answers. `destroy` ends the run of that ID, never one found by its name. Do not forget a run
the first time the service says it ended: `hosts` lists it `stopped`, and the next `hosts` asks the
service again. Forget it at its `destroy` or, since none comes for a run whose worker left by itself,
some time later.

What the program writes to stderr goes to the worker's log, and its error to people. Neither ever
holds `enroll`'s `code`, nor does the command line of anything it runs, which every user of the
machine can read: hand the code on by stdin or a file only its user reads.

Hand the machine everything it needs as one value, the `spec` as JSON: what a project keeps for its
runs then never changes when the `spec` grows. The machine hides the code and that whole value from
its log before anything prints there.

The machine installs Vendetta `version`, the release of the worker that asks (`v1.2.3`, as
`install.sh --release` takes it). A worker that is no release's build sends none, but the `commit` it was
built from, when it knows one: the machine then installs GitHub's build of that commit
(`scripts/deploy/deploy.py COMMIT --download`). Without one it takes the newest green build of main (the same
without COMMIT), whose worker also links to an older coordinator, and says so in its log.

It writes `config`, clones `repository`, and opens a terminal session in that clone, by which its
worker knows where agents start. Then it joins, the code on stdin:

```sh
vendetta coordinator join URL - --name WORKER_NAME
```

`join` tries a coordinator that does not answer for 45 seconds by itself. When it fails, end the
machine, whatever the reason; never join again.

Start the worker after `join`, never before: it links as it starts. The machine starts it itself, and
keeps it running.

The machine ends once it has had no agent for 10 seconds, or none at all in the first 5 minutes after
it joined. Only its own agents count: `list_agents` on a joined worker lists the fleet's too, and
those have a `worker`. It ends in this order, so that nothing starts on a machine about to go:

1. Stop its worker.
2. `vendetta coordinator leave`, once: it needs no worker, and forgets the coordinator even when that
   does not answer.
3. End the machine.

The worker that made it looks after a leave that did not get through, and a machine that died: a run
whose worker has been unlinked for 10 minutes, and still is a minute later, is `destroy`ed and removed
from the coordinator. So is one that `hosts` says is over, linked or not.

Rust provisioners implement `Provisioner::host` beside `call`; [crates/provision](../crates/provision/src/host.rs)
holds the wire types.
