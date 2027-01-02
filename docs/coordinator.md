# Coordinator

A **coordinator** links your workers: one per host, each running its own agents.
Each worker joins once with a single-use code and then stays linked, relinking on its
own after a restart or a dropped connection. A worker that has joined no coordinator
works exactly as it does without one.

A coordinator enrolls and lists workers, and updates them together. While a worker is
linked, everything that reads it sees the whole fleet: the chooser, `vendetta agent`,
the apps, Telegram, and Discord list every linked worker's agents, history, sandboxes,
and projects beside its own, and can prompt, answer, stop, or rename another worker's
agent. A worker that can't be reached drops out of the others' lists, and keeps serving
its own. Apps pair with the coordinator itself ([below](#pair-the-apps-with-it)). Every agent
row, chat header, and the chooser's preview names the worker an agent runs on, and its
sandbox (`arch`, `arch · sandbox home`), and search finds agents by it; without a
coordinator only sandboxes are named. In the apps each chat also shows its worker's
[icon](#worker-icons).

Each worker is a [place](projects.md#where-agents-run) for your projects, except the coordinator's own
computer until you [let agents start there](#agents-on-the-coordinators-computer). To run
sandboxes on another host without a Vendetta of its own there, use an
[SSH host](sandboxes.md#on-another-host) instead. A joined worker can also make
[hosts](hosts.md) as VMs, each a worker that joins by itself.

## Set up a coordinator

Pick an always-on host you trust; it can also run agents. Prompts, replies, and
what the apps show pass through it between workers and to your devices, over TLS but not
sealed from it. [Synced credentials](#synced-credentials) are the exception: it cannot
open them. With the [proxies](#claude-and-git-from-the-coordinator) on it, it also holds
your Claude and git logins. `install.sh` places the
coordinator's service there (a systemd user unit, or the launchd agent
`dev.vendetta.coordinator` on macOS) but leaves it off.

- **Install** Vendetta there ([Install](install.md)).
- **Set it up**: write its config and start it:

  ```sh
  vendetta coordinator setup --public-url https://vendetta-coordinator.TAILNET.ts.net
  ```

  `setup` writes `~/.config/vendetta/coordinator.toml` with `listen` (`--listen`,
  default `127.0.0.1:8760`), `public_url`, and `master_worker` (`--master-worker NAME`)
  when given, and enables and starts the coordinator's service. Where a worker already
  runs or starts at login, it also writes `agents = true`, so they [go on starting there](#agents-on-the-coordinators-computer).
  It refuses to replace an existing `coordinator.toml` without `--force`. Without a user service
  manager it starts nothing; run `vendetta coordinator run` yourself.
- **Expose it** over the tailnet, with the [Tailscale plugin](plugins.md#tailscale):

  ```toml
  # ~/.config/vendetta/coordinator.toml
  [plugins.tailscale]
  coordinator = "vendetta-coordinator"   # its Service name; "" serves it by port only
  ```

  The plugin serves the coordinator's `listen` port at `https://NODE.TAILNET.ts.net:8760`
  at once, and at `https://vendetta-coordinator.TAILNET.ts.net` once you approve the
  name. Its app, once [turned on](#pair-the-apps-with-it), is served the same way, at
  `vendetta-coordinator-app`. Or put your own TLS proxy in front of `listen`.
- **Add workers**: `vendetta coordinator invite` here, then
  `vendetta coordinator join URL CODE` on the worker ([Add a worker](#add-a-worker)).
- **Pair apps** with the coordinator: `vendetta coordinator pair` here
  ([Pair the apps with it](#pair-the-apps-with-it)); they see every worker.
- **Check**: `vendetta coordinator workers` lists each worker `linked`, and
  `vendetta coordinator status` on a worker says `linked`; apps and clients
  read the same from `list_workers`.

To undo it, run `vendetta coordinator leave` on each worker, then stop the service:
`systemctl --user disable --now vendetta-coordinator.service`, or on macOS
`launchctl bootout gui/$(id -u)/dev.vendetta.coordinator` and
`launchctl disable gui/$(id -u)/dev.vendetta.coordinator`.

## Add a worker

On the coordinator:

```sh
vendetta coordinator invite            # or: invite desk, to name the worker
```

It prints a code that works once, for 10 minutes. On the worker:

```sh
vendetta coordinator join https://coordinator.example.ts.net CODE
```

`CODE` may be `-` to read it from stdin, keeping it off the command line. `join` takes `--name` (the host name by default; not `host`, which is each worker's own
place, nor `auto`, no `/` or `~`, and no other worker's name in any case) and `--tag` (the
`[worker] tags` by default). It makes the worker's keys in `~/.local/state/vendetta/coordinator/`, saves
its id and token in `enrollment.json` there, and adds this to its config:

```toml
# ~/.config/vendetta/config.toml
[coordinator]
url = "https://coordinator.example.ts.net"
```

A worker with no config yet gets the default one `install.sh` writes, with that table
added. The running worker links within a few seconds; no restart is needed.

## Pair the apps with it

Turn on the coordinator's own app in `coordinator.toml`, as on a worker:

```toml
# ~/.config/vendetta/coordinator.toml
[plugins.app]
listen = "127.0.0.1:8743"
public_url = "wss://coordinator.example.ts.net:8743/v1"
```

Copy the push settings of the worker's app too (`[plugins.app.apns]`, `[plugins.app.web_push]`):
while a worker is linked, the coordinator's app pushes for it.

It starts once a first worker links. Devices already paired with a worker carry over:
the coordinator takes each linked worker's, with their push tokens, and pushes to them;
they need no new pairing and keep connecting to their worker. A [host](hosts.md) one of your
workers made is left out: pair a device with the coordinator to get pushes for its agents. On a first start the
coordinator's app also takes the Master's worker's web push key, so browsers subscribed
there still get pushes from it. A browser subscribed on another worker, with that
worker's own key, gets its pushes from that worker, which alone can sign them. Pair a
new device with the coordinator:

```sh
vendetta coordinator pair
vendetta coordinator devices           # the paired devices, as JSON
vendetta coordinator revoke ID         # here and on every worker
```

The device sees every worker's agents, and gets each push once, from the coordinator.
Every worker but such a host gets the coordinator's devices beside its own, so you can also choose
a worker in the app, as while the coordinator is down: give each worker's
`[plugins.app]` its `public_url`, which the snapshot names unless the
coordinator finds nothing serving there. To publish it on every worker that has Tailscale, turn on the
[Tailscale plugin](plugins.md#tailscale) for all of them:

```toml
# coordinator.toml
[[shared]]
settings.plugins.tailscale.enabled = true
```

A worker that lacks the plugin [installs it](#installing-plugins-on-every-worker) once you
confirm, and so does each one that joins later. A worker never loses a
device of its own this way; only `vendetta coordinator revoke` removes one everywhere.

An app connects to the host it was paired with; the [chooser](chooser.md#chats) to
the coordinator, or to the one you pick. Paired with the coordinator, it shows
every worker's chats live. It stays there until you choose another computer, in the
[iPhone app](apps.md#which-computer-the-iphone-app-is-on) or the [web app](apps.md#web-app).
Paired with one worker, it stays there and shows that worker alone: its agents, those in
its sandboxes and of the people on it, its projects, timers, alerts and approvals. Agents
start only there. Chats of other workers' agents kept there are hidden, not deleted. On the
coordinator, a chat whose worker can't be reached stays listed, marked
unreachable, and read-only: you can open and read it, pin, mute, and mark it read. When that worker's
Vendetta is older than the coordinator's, the chat says that it needs the update.
While a worker is linked, its own app and ntfy stay quiet, but for those browsers; once
it is not, they push again. `[plugins.ntfy]` on the coordinator delivers every
worker's alerts the same way, and what came due while the coordinator restarted once it is back.

## Worker icons

Each chat shows its worker's icon on its row and in its header; hover it on the web, or
long-press it on iOS, for the worker's name. A worker on macOS shows the Apple logo, any
other the Linux one.

## See and remove workers

```sh
vendetta coordinator workers           # name, id, linked, needs update or unreachable, version, build
vendetta coordinator remove desk       # on the coordinator: refuse its token and drop its chats
vendetta coordinator leave             # on the worker: revoke its token and work alone
```

A worker on another commit than the coordinator reads `outdated`; a build from a checkout with
changes has no commit, so its build is compared instead, and that differs on every platform.

`leave` removes `[coordinator]`, `shared.toml`, and the enrollment, keeping the rest of the
config; pass `--keep-settings` to copy the shared settings in force into `config.toml` first
(keeping your own values and comments, without unconfirmed settings or `[[placement]]`). When
the coordinator can't be reached, the worker still leaves, and `leave` tells you to run
`remove` on the coordinator, unless the worker joins again.

`remove` is for a computer you no longer use here: its chats go from every other app, a chat with
an unread reply once you read it, one with messages in its queue once you remove them. Its agents and conversations stay on it. A worker that left keeps
its chats in the apps.

`remove` also confirms the chats you deleted while that worker was off: the coordinator's copies of
them go too.

A worker that joins again, after `leave` or `remove`, is the same worker: the coordinator
knows it by its identity key and gives it back its id and name, so the apps' chats of its
agents are its own again, never doubled. While it is gone, its agents are not listed. Its agents and people are also out of their
[group chats](groups.md), and stay out until you add them again.

A worker a [host](hosts.md) runs is marked as made by its parent worker: that worker
alone can invite it and remove it, and `vendetta host destroy` does both.

A worker's link reads `linked`, `linking`, `unreachable`, or `off` (no coordinator) in
`vendetta coordinator status` on that worker (`--json` for the whole
`coordinator_status`), with its URL and id, the Master's worker, and the leases it holds. A worker that stops answering for 30 seconds reads `unreachable`
on the coordinator.

## Claude and git from the coordinator

Run the Claude proxy and the git proxy beside the coordinator, on the host that has
your logins, and every worker uses them: no worker needs a Claude or git login of its
own, and only the coordinator's host refreshes the Claude login. The skills and MCP
servers you share are one [library](skills-and-tools.md) on the coordinator, which every worker
and its agents use.
Add the proxies to `coordinator.toml` as on a worker
([Your Claude login](sandboxes.md#your-claude-login), [git proxy](plugins.md#git-proxy)), then restart the
coordinator (`systemctl --user restart vendetta-coordinator.service`):

```toml
# ~/.config/vendetta/coordinator.toml
[plugins.claude-proxy]              # your Claude login, ~/.claude/.credentials.json

[plugins.git-proxy.hosts."git.example.dev"]
username = "you"
token = { command = ["/home/you/bin/forge-token"] }  # prints the token
```

At its next link each worker serves them in `~/.local/state/vendetta/coordinator/proxies/`:
`claude.sock`, `git.sock`, and a `gitconfig` naming it. Each connection is carried over
the worker's link to the coordinator's proxy, which adds the token there. A joined
worker runs no git proxy of its own. Its Claude proxy runs for targets that take its own
login ([below](#where-each-claude-login-comes-from)) and as the
[reserve](#when-the-coordinator-does-not-answer).

- **Agents started on a worker** run Claude in its socket mode on `claude.sock`
  (`ANTHROPIC_UNIX_SOCKET`, with a placeholder token), and git to the proxy's hosts
  through the `gitconfig`, included for that agent alone. Agents running already keep what
  they started with; start them again to switch.
- **A worker's sandboxes and its people's sandboxes** reach the coordinator's proxies at the
  sockets they always used (`/run/vendetta-link/claude/claude.sock`,
  `/run/vendetta-link/git/git.sock`), with no recreate. Each gets what that worker's
  sharing gives it: a person with Git off gets no git socket. The skills and MCP tools
  you share with them come from that worker's own tools plugin, which keeps running.
- **While the coordinator is down**, Claude goes on with the worker's own login
  ([reserve](#when-the-coordinator-does-not-answer)), and a new git connection ends at once;
  the sockets stay, and connections go through again once the worker relinks.

`vendetta coordinator status` on a worker says `proxies    Claude, git (git.example.dev)
from the coordinator`, and `vendetta claude-proxy status` and `vendetta git-proxy status`
show the logins and this worker's targets. Leaving the coordinator takes the
sockets away; the worker's own proxies start again if its config has them, and agents
started after that use its own login.

### Where each Claude login comes from

Each target can take its Claude login from the worker it runs under or from the
coordinator: the worker's own agents, each sandbox project, each person, and
Everyone. The worker's default is `[claude] login` in its config:

```toml
# ~/.config/vendetta/config.toml
[claude]
login = "auto"  # the coordinator's while joined to one that runs it, else this worker's;
                # for this worker's own agents, also this worker's where the coordinator has none
                # "own": always this worker's; "coordinator": always the coordinator's
```

Choose per target with `vendetta share TARGET --claude-login own|coordinator|default`. A project takes its own
choice, else its person's, else Everyone's, else the default; your own projects and agents
take only their own. A worker can serve some targets itself and send the rest to the
coordinator: while any target takes its own login, its Claude proxy keeps running, for
those targets alone. A worker's agents on its own login use that host's `claude` login
directly. Only this worker or the coordinator can be a source, so one place refreshes each
login, and nothing is copied into sandboxes: they reach a login only through a proxy.

omp agents on the host take the host's source too. On the coordinator's login, omp's
Anthropic models go through the same proxy, whatever omp's own `/login` holds, and its
usage meter shows that login's usage, never using or refreshing omp's own, and its Anthropic model list is that login's, so newer models show. On the coordinator's Codex login, omp's Codex (`openai-codex`) models, usage, and model list go through the coordinator's Codex proxy the same way, and on its Google login, its Antigravity (`google-antigravity`) models, usage, and model list go through the coordinator's Antigravity proxy; its other providers are untouched. On this worker's own login, omp uses its own `/login`, as
before. This needs Vendetta's omp extension (`vendetta install omp`).

Codex agents on the host follow the host's source as well. On the coordinator's login, the
coordinator's Claude proxy also serves its Codex login (`~/.codex/auth.json` there): the
worker starts Codex with a placeholder token and base URLs on a loopback port that only
its own agents' placeholder opens, and each request goes over the link to the
coordinator, which adds the real token. Codex's model, compaction, model list, and usage
calls go through; nothing else does. Only the coordinator refreshes that login (it runs
`codex app-server` near expiry). On this worker's own login, Codex uses its own login, as
before. Sandboxes don't run Codex yet.

Antigravity (`agy`) agents follow it the same way. The coordinator's proxy serves its
Google login, read from the keyring where `agy` keeps it, else from
`~/.gemini/antigravity-cli/antigravity-oauth-token`. On a worker using the coordinator's
login, Vendetta puts a placeholder in that token file and starts `agy` with its Cloud Code
URL on the same loopback port. A worker whose token file already holds a login of its own
keeps it, and its `agy` keeps using it. agy's sign-in, model list, quota, and model calls
go through; nothing else does. Only the coordinator refreshes the login (its `agy`
refreshes it near expiry). While agy takes this worker's own Google login by default, and
for any `agy` started on it, the placeholder is removed and `agy` signs in as before.

### Each harness's logins

Each harness uses some of these logins: Claude Claude's, Codex Codex's, Antigravity Google's,
and omp Claude's and Codex's. Each follows the host's source unless its harness's
config names another. With `login = "auto"`, a login the coordinator says it doesn't have, such
as Codex where nobody signed in to it there, is this worker's own until someone signs in there.
A source you name is never swapped:

```toml
# ~/.config/vendetta/config.toml
[harnesses.omp]
logins = { claude = "own", codex = "coordinator" }  # own or coordinator, by claude, codex, google
```

A login a harness doesn't use is a config error. A new agent starts on one login: New agent in
the apps offers them ("Claude on desk", "Codex on the coordinator", "omp's own
login"), and `vendetta agent create --login codex=coordinator` does the same (`--login codex`
takes Codex from its configured source, or its other where a [placement rule](configuration.md#placement) denies that). `[harnesses.ID] login = "codex"` sets the default,
else the first the harness runs on; the harness's other logins stay routed as configured.
The coordinator's is offered only while joined to a coordinator that serves it and has that
login, or where your config names it. A resume keeps the
agent's logins.

To change a running agent's login, pick another under **Login** in its details in the apps, press
`l` in **Usage & context** in the chooser, or run `vendetta agent restart KEY --login
claude=coordinator`. The agent restarts and its conversation goes on; later restarts, resumes and
moves keep the login. The Master's changes the same way. An agent in a sandbox or of a project file
keeps the login it was given.

The agent's details show them (`vendetta agent info`). Sandbox projects' agents take what
Sharing grants their sandbox.

People and sandbox projects get the Codex and Google logins only when you
[share them](people.md#sharing) (`vendetta share TARGET --codex --agy`), from the same
source as their Claude login; sharing Claude doesn't include them.

While this worker is not joined, or the coordinator runs no Claude proxy, a target that
takes the coordinator's login gets an error from Claude saying which, and Claude retries;
targets on this worker's login keep working. `vendetta claude-proxy status` shows the
default, both sides' logins, the reserve, and each target with where its login comes from.

### When the coordinator does not answer

Each worker's own Claude login is the reserve for the coordinator's. When the coordinator
has not taken a request for a second and a half, the worker serves it with its own login
through the same socket, and the next ones at once, until the coordinator answers again.
Running agents, sandboxes, and people's sandboxes go on without a restart. A request the
coordinator had already taken is never sent again: it ends after up to a minute if the
coordinator does not come back, and Claude retries it.

There is nothing to set up where you have signed in to Claude: Vendetta uses the login in
`~/.claude/.credentials.json` or, on a Mac, the login keychain, and has Claude renew it as
it expires, also while nothing uses it. The Resources page shows each computer's
**Claude reserve**, as does `vendetta claude-proxy status`:

| Reserve | What to do |
|---|---|
| Ready, In use | Nothing. |
| Missing, Expired | On that computer, run `claude`, then `/login`. Until then Claude there waits 30 seconds for the coordinator, then says so and retries. |
| Off | Remove `enabled = false` from `[plugins.claude-proxy]` in that worker's config. |

The reserve serves those who may use your Claude login today. A target you gave
`--claude-login coordinator` by name keeps to that login alone. Codex and Antigravity have no reserve.

Without proxies on the coordinator, each worker's agents use that worker's own `claude`
and login (run `claude` there once and `/login`), and its sandboxes use its own Claude
proxy, which can take a [synced](#synced-credentials) `claude` credential.

## Synced credentials

A credential stays on the host where you set it up, and the coordinator never sees
it. To give every worker the same one, sync it, its value on stdin and never shown:

```sh
vendetta secret sync add claude < token-file
vendetta secret sync list              # who holds each, and who waits for your approval
vendetta secret sync approve claude lab   # on a worker that holds it, for one joined later
vendetta secret sync forget claude
```

The coordinator stores it sealed end to end: only the workers it was given to can open
it. A worker that joins later gets it once you approve it on a worker that holds it. A
removed worker gets no later version, but what it already had is not rotated: change
the credential at its source if that matters. A worker that joins another coordinator
uses that coordinator's credentials only, never what it kept from the last one.

Syncing `claude` shares your Claude login with every worker's Claude proxy, so sandboxes
everywhere use it. Claude agents started directly on a worker do not: they use that
worker's own login. To keep your logins off the other hosts altogether, run the
proxies [on the coordinator](#claude-and-git-from-the-coordinator) instead.

```sh
vendetta secret sync add claude < ~/.claude/.credentials.json
```

Only the access token and its expiry are synced, never Claude's refresh token. One
worker that has your login refreshes it, and every other worker takes the new token from
it: no worker's proxy needs a login of its own. Without this, each worker's Claude proxy
uses only that worker's login.

A worker a [host](hosts.md) runs is never given a synced credential: an approval for it is
refused (`provisioned_host`). It uses the coordinator's proxies instead.

On each worker a synced credential is `synced://synced/NAME`, read like any password
manager's item: agents and sandboxes take it with `vendetta secret exec`, under the same
grants and approvals, never as a file.

### A plugin's key on every computer

A plugin that [runs once](#jobs-that-run-once) can move to another computer only if that one
can read its keys. Sync the key, and name it in the plugin's table, best in
[shared settings](#shared-settings):

```sh
vendetta secret sync add telegram < token-file
```

```toml
[plugins.telegram]
token = { secret = "synced://synced/telegram" }
```

Confirm it with `vendetta secret confirm` where it asks. A computer joined later needs
`vendetta secret sync approve telegram NAME`, run on one that holds the key. After you sync a
new value, a running plugin takes it when it next reads the key, at the latest when it
restarts.

`env` and `command` keys, and `local://` and `pass://` references, work only on a computer that
has the variable, program, or item. `vendetta plugin list` says which key a computer can't
read.

## Projects

A [project](projects.md) is one record for every worker: the coordinator keeps the
records, and each worker keeps a copy in `~/.local/state/vendetta/projects.json`. Each
checkout is named by its worker: on worker `b`, its own checkout is on `host`, worker
`a`'s on place `a`, and `a`'s sandboxes' on `a/SANDBOX`. So the place picker on any worker
offers every linked worker's places, a launch can name one
(`vendetta agent create --place a`), and a project file's
`on = { place = "a" }` places an agent on worker `a`.

One worker runs a project file's agents: the Master's worker when it has a checkout,
else the first by name among those that do, never one on a host another worker made. It starts them on whichever worker their
`on` picks, and keeps them there. Which agent is which conversation is kept with the
project, so when another worker comes to run the file (the Master moved, say), it takes
over the running agents instead of starting them again. Every worker's apps and chooser list
the file, and trusting it, approving what it adds, and starting its agents work from any of them.

Trust is the coordinator's too: trusting a project file on one worker trusts it on all.
While the coordinator is down, a renamed project or new trust is refused
(`coordinator_unreachable`), declared agents keep running, and a worker records the new
projects and checkouts it sees, to send once it is back.

### Auto

`vendetta agent create --place auto` leaves the computer to the coordinator, which picks your
workers in turn, whichever worker, app, or project asks, and goes on where it was after a restart.
The answer's `place` names the one picked.

- **Who takes a turn:** every worker that is linked and up to date, on whose host the harness is
  installed, signed in, and allowed by the [placement rules](#placement-rules). Without
  `--provider` that is the role's harness, else the default of the worker you ask. One without the
  project clones it first; a project with no remote stays with the workers that have it,
  and while none is known to, each is asked. Hosts
  that workers made, their sandboxes, and runs never take one, nor does the coordinator's own computer
  unless [agents may start there](#agents-on-the-coordinators-computer).
- **Signed in** is known of Claude Code and Codex. Another harness counts as signed in.
- **Another rule:** a plugin of yours can pick instead
  ([Pick the computer yourself](plugins.md#pick-the-computer-yourself)).
- **Picked once:** when the worker says it can't (the harness is missing or signed out, or its
  git login can't read the repository), the next one is asked. When its answer is lost, no other
  is, since the agent may already run there.
- With `--cwd` or `--placement terminal`, without a coordinator, or while it can't be reached,
  Auto is this computer. So it is for an agent on a host another worker made, and in an app
  connected to one worker.

Without `--place auto`, an agent's own `create` stays on its worker, and a schedule keeps its
place. No worker, host or sandbox can be named `auto`. While one has the name from before, `auto`
is refused as a place: a worker joins again under another name, a sandbox is made again.

## Schedules

The coordinator keeps the schedules of all your workers (`schedules.json` in its
state); `vendetta schedule list` and the apps on any worker show them all. Each runs on
one worker:

- a project schedule's `--place NAME` names a worker, `NAME/SANDBOX` one of its
  sandboxes; `host` or a sandbox, the worker you made it on; none, the Master's;
- the Personal Hub's reminders run where the Personal Hub does;
- a project file's schedules, on the worker that has the file;
- one by folder (`--cwd`), on the worker where you made it;
- one to a chat that [moved](agents.md#on-another-computer), where the chat is.

```sh
vendetta schedule add --id review --cron '30 9 * * 1-5' \
  --project git:git.example.dev/team/api --place studio \
  --new --provider claude --prompt 'Review this project without changing files.'
```

`run-now` runs it on its worker. While the coordinator is down, each worker still
runs its own schedules, and the coordinator hears what ran once it is back; adding,
changing, or removing one waits for it. Each worker keeps the history of the runs it
made. `history`, the chooser, and the apps show those of every linked worker, and name
each that did not answer. A schedule that prompts the Master is run from another worker
by you alone, and its runs there are shown only to you. Joining, a worker's schedules
become the coordinator's; leaving, it keeps those it ran.

## Teams and mutes

While a worker is joined, the coordinator holds every team and mute, so a manager on one
host can lead members on another: a member it starts there (`vendetta agent create --place
WORKER`, or `WORKER/SANDBOX`; `vendetta agent options` lists the places) joins its team,
muted, as that worker starts it, and runs with the team's model and effort;
`vendetta agent team` lists them all; and their finished turns, questions, and approvals
reach it as team updates. A mute made on any worker counts on every worker, as do the
owner's manual agent order and pins. So does the Manager updates setting
(`vendetta agent team-updates`, [notifications](notifications.md)) and each manager's own.

Each worker keeps the coordinator's copy, so teams and mutes still show while the
coordinator is down. Changes wait for it: muting, assigning, or releasing then fails with
`coordinator_unreachable`. On its first link, a worker adds the teams and mutes it held
alone to the coordinator's. One that leaves keeps its last copy as its own.

A team managed on one worker changes only there: the coordinator refuses another worker's
change that drops it or its members on other workers (`shared_refused`). A team managed on a
[host](hosts.md) one of them made, all of your own workers change. Each worker logs
every team and mute it drops on its own and why, as when an agent's process ended before
its provider named a conversation, and every copy from the coordinator that drops one.

## The Master

One worker runs the Master: `master_worker` in `coordinator.toml`, by name, else the
first worker enrolled. The coordinator tells every worker which one when it links and
whenever that changes, and each keeps it in `~/.local/state/vendetta/coordinator/master.json`.
The other workers start no Master, not even while the coordinator is down. Starting
the Master from any worker's apps or chooser starts it on its worker, and every worker's
apps list it as the Master; a worker's command feed goes to it.

A worker whose [placement rules](#placement-rules) deny its Master's harness on its host,
with the logins that harness takes there, is skipped: the Master goes to the first enrolled
worker that allows it. A worker a [host](hosts.md) runs is never chosen as the Master or
asked for the coordinator's plugins (if `master_worker` names one, it is skipped in favor
of the first allowed owner worker, or none when no other worker is enrolled). So is the coordinator's
own computer until [agents may start there](#agents-on-the-coordinators-computer).

To move it, set `master_worker` to another worker's name; the coordinator rereads its
config within seconds, and the new worker starts a Master when asked. A Master still
running on the old worker is left alone, marked `master_moved` in its listing: stop it
yourself when you no longer need it. A worker that has left its coordinator runs its
own Master again.

## Jobs that run once

A plugin that [runs once](plugins.md#plugins-that-run-once), such as Telegram, Discord, forges, or
the Personal Hub, runs on one computer at a time: the one the coordinator granted its job.
Every computer that may run one needs its [keys](#a-plugins-key-on-every-computer).
`vendetta coordinator workers --json` and `coordinator_status` show who holds what; on the others
the plugin reads `standby`.

Which computer gets it:

- Only one that is linked, has the plugin turned on, and can run it: its program is there, the
  settings it needs are set, and it did not fail to start three times in a row. A worker a
  [host](hosts.md) runs never gets one.
- Only one the [placement rules](configuration.md#placement) allow. With a `plugins` rule, the
  order of its `on` list is the preference.
- Without a rule, or between equals: the computer that has it keeps it; else the Master's, else the
  first enrolled.

The job moves back to a computer earlier in the list once that one has been ready for 3 minutes
without a break. A rule that no longer allows the holder stops the plugin there. The old computer
always stops the plugin before the new one starts it.

- A computer that stops answering keeps its jobs for a minute; then another takes them.
- While the coordinator is down, they keep running where they are as long as that computer has
  internet ([When the coordinator is down](#when-the-coordinator-is-down)).
- A restarted coordinator waits a minute before it gives a job to a new computer.
- While `coordinator.toml` turns `webhooks` on, the coordinator runs it and no worker does.

What a plugin needs to go on where it stood moves with its job:

| Plugin | Goes along |
|---|---|
| Telegram, Discord | Its chats, topics, and where each poll and reply stood |
| Telegram group | Where its poll stood and the turns under way |
| Personal Hub | Its reminders and what became of them |

Downloaded media, forge caches, and other plugins' files stay where they are. The copy
is kept while the plugin runs, so after a sudden loss of power the last second or so may
be missing.

The coordinator keeps the grants in `leases.json` and the plugins' files in
`plugin-state/` in its state.

## Shared settings

Settings for your workers go in `coordinator.toml`, each `[[shared]]` entry a
`settings` table in `config.toml`'s own shape:

```toml
# coordinator.toml
[[shared]]                                    # every worker
settings.auto_delete.enabled = true
settings.harnesses.claude.models = ["opus", "sonnet"]

[[shared]]
on = { os = "macos" }                         # worker, os, or tag, as placement's
settings.launch.terminal = "kitty"

[[shared]]
on = { worker = "mac" }                       # one computer's programs and address
settings.harnesses.claude.command = ["/opt/homebrew/bin/claude"]
settings.plugins.app.public_url = "wss://mac.example.ts.net:8743/v1"
settings.plugins.git-proxy.hosts."git.example.dev".token = { command = ["/usr/local/bin/forge-token"] }

[[shared]]
settings.harnesses.claude.args = ["--dangerously-skip-permissions"]
settings.harnesses.claude.env.CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS = "1"
```

Entries apply in order; a later matching entry wins per key. Each worker gets those that match
it when it links and whenever the file or its tags change, and writes them to
`~/.config/vendetta/shared.toml`. It keeps that file while the coordinator is down and
deletes it when it leaves (unless `leave --keep-settings` copies the settings in force into
`config.toml` first). Edits to `shared.toml` are overwritten. A [host](hosts.md) a worker
made matches by the tags it joined with.

A worker's own `config.toml` wins over a shared value: tables merge key by key, and a list is
replaced whole. `vendetta config set KEY VALUE` there overrides it, `vendetta config unset KEY`
takes the shared one again, and `vendetta config show` says where each value comes from. To
change a value for every worker, edit `coordinator.toml`.

Every setting of `config.toml` falls into one of three kinds (the Shared column of
[Configuration keys](configuration-keys.md)):

- **At once** (`yes`): plain preferences, applied as soon as the coordinator sends them. For a
  plugin, `enabled`, `secret_approvals`, `source`, `commit`, and the keys it marks `x-shared`
  (or `shared` in an installed plugin's manifest).
- **Confirmed** (`confirm`): every other key — programs, paths, sockets, addresses, devices,
  harness `args` and `env`, and any unlisted key. They wait for your confirmation on that
  worker before they enter `shared.toml` or take effect ([below](#confirmed-shared-settings)).
- **Local** (blank): `[coordinator]`, `[updates]`, `[worker]`, and `[person]` stay in each
  worker's own `config.toml`. `[[placement]]` is its own enforced entry in `coordinator.toml`:
  a joined worker takes it instead of its own.

A shared plugin setting doesn't turn the plugin on: on a worker without its table it stays off
unless the coordinator also shares `enabled = true`.

A credential is never written in the shared layer by value: use a secret reference
(`pass://…`, `local://…`, `synced://…`), an `{ env = "VAR" }` name, or a `{ command = [...] }`
program (which waits for confirmation like all else). `vendetta config check` on the
coordinator refuses any credential by value, URL user info, or local table; a worker ignores
one and logs the key, never the value. A worker also leaves out, and logs, a value it can't
take, such as a default harness not installed there, also when its own `config.toml` changes
after the layer arrived; the rest applies. A plugin does the same with a shared value its own
rules refuse, such as a key tmux doesn't have, a key the worker's own config gives another
action, or `voice.provider` without `voice.brain`: it runs with the others and names the one it
left out in the worker's log, while `config show` still lists it. A plugin you installed checks
its own ([Write a plugin](plugin-authoring.md)).

### Confirmed shared settings

Changed confirmed keys wait for you on each worker, removals too; until then it goes on with
the last values you confirmed there, and nothing unconfirmed is written to `shared.toml` or
seen by any plugin. The worker asks by itself: a card under **Needs you** in the Vendetta app,
and among the chooser's **secret requests** on any of your workers, shows every key that
changes with its full old and new value. Workers with the very same change share one card,
which names them, and one confirm serves them all; one that can't be reached then, or comes
back with another value, asks again on its own. The card stays until you decide or the change
is taken back, and a newer change replaces it. Denied, the same change doesn't ask again:
`vendetta owner confirm` in a terminal on that worker still does, and `vendetta owner status`
lists what waits. Without the app, each worker tells you once while it runs, in Telegram and
Discord too, and you confirm in the chooser or a terminal. Agents can never confirm.

A worker whose record of what you confirmed is lost or damaged applies no confirmed shared
settings until you confirm them again, and its card says so.

For a harness's `args` and `env` ([Launch arguments](agents.md#launch-arguments)), a worker's
own `args` replace the shared list whole (so `args = []` drops it), and `env` merges by
variable. Both are passed as written, so a credential, a reference, or a known provider key
prefix is refused: set it in that worker's own `config.toml`. An agent already running takes
a change at its next restart.

| Whose agents | Take shared settings |
|---|---|
| Your joined workers', the Master included | at-once keys right away; confirmed keys once you confirm them there |
| A [host a worker made](hosts.md)'s, a VM or a run | once you confirm them there: they are your agents. A later entry whose `on` names the host or its tag, with `args = []`, keeps them asking |
| Your sandboxes' | no: they [run without asking](sandboxes.md) as it is |
| [People](people.md)'s on your computer | no: their workers and sandboxes take no shared settings |

## Installing plugins on every worker

Turn a plugin on for every worker with a shared `enabled`, and each worker that lacks it
fetches it from its `source` ([Plugins](plugins.md#installing-where-it-is-turned-on)) and
waits for you. The coordinator holds one entry for them, which you review and confirm from any
of your workers:

```sh
vendetta plugin fleet list          # what waits for you or failed somewhere
vendetta plugin fleet confirm 4     # install entry 4 on every worker that turns it on
vendetta plugin fleet retry 5       # have each worker that failed entry 5 try again
```

`list` shows each entry's plugin, source, commit, what it asks for, and what each worker
will do or why it can't ("mac: failed: no macOS build"); `--json` prints the entries. A
source is shown without a login in its URL, and a shared one can't have any: a private plugin's
login goes in each worker's own `[plugins.NAME] source` or its git credentials.
`confirm` shows the same and asks at the terminal (`--yes` answers for you); run by an agent, it
puts the same lines on a card in its chat and installs only if you allow it there. It installs the
plugin on each of those workers, and on any worker that joins or turns it on later, without
asking again: the coordinator pins its `source` and `commit` in the untargeted `[[shared]]`,
so every worker installs that commit. A new commit, another source, or new asks get a new
entry, which needs a new confirm. When every worker that turns it on has it already, nothing
asks. A worker that has the plugin from another source keeps that copy ("pi: keeps its own
copy from you/notes"), and one whose `[plugins.NAME] command` runs a program of your own is
never installed over. Vendetta's own plugins take one confirm each, every worker building at
its own version.

Only you confirm or retry, from a terminal you can see: agents and plugins can't. A worker
keeps the confirmations it heard, so it installs under them while the coordinator is down.
Turning a plugin off stops it; it stays installed.

## When the coordinator is down

Agents keep running on their workers. An app connected to the coordinator says it can't be
reached, keeps showing what it had, and keeps trying. It offers the workers with an address, and
moves to one only when you choose it, with the same pairing
([iPhone](apps.md#which-computer-the-iphone-app-is-on), [web](apps.md#web-app)).

Everything else keeps working on each worker:

- Each worker still lists its own agents and runs its own schedules; the coordinator hears
  what ran once it is back.
- A worker that starts while the coordinator can't be reached holds messages that waited there, and
  scheduled runs that go on with a chat, for a minute: the chat may live on another worker by now.
- Plugins that run once for everyone keep running or stop by whether their computer has
  internet, as below.
- Teams, mutes, schedules, and projects still show from each worker's copy. Changing
  them, a project's name, or its trust needs the coordinator; teams, mutes, and projects
  refuse with `coordinator_unreachable` until it is back.
- [Group chats](groups.md#when-a-computer-is-away) are kept on the coordinator: what you write in one waits
  in the app until it is back.
- No worker starts a Master that is not already its own ([The Master](#the-master)).

A computer that runs plugins which run once for everyone, and can't reach the coordinator,
looks for the internet at once and then every 10 seconds:

- With internet, it goes on running them.
- Without internet, it stops them before a minute is over.
- A computer that starts while it can't reach the coordinator starts none of them.
- A coordinator that answers and refuses the computer (you removed it, or their versions don't
  fit) is not out of reach: the internet counts for nothing, and they stop within the minute.

If the computer has internet and only its way to the coordinator is broken, another may take
over its plugins. Two then run the same one for a short time, until the link is back. The one
that takes over goes on from [what the coordinator last got](#jobs-that-run-once): nothing saved
meanwhile reaches it.

To look for the internet it opens a connection to port 443 of the public resolvers 1.1.1.1
(Cloudflare), 8.8.8.8 (Google) and 9.9.9.9 (Quad9), at their IPv4 and IPv6 addresses, and
closes it. It sends nothing over it.

## Update every host

On the host where you build (`install.sh` from a clean checkout), publish its
install to the coordinator:

```sh
vendetta release publish                # signs it with this worker's key and uploads it
```

Each other worker installs only releases signed by a key it trusts: its own, and those
in its config. On each, add the publisher's key, from `vendetta release key` there:

```toml
# ~/.config/vendetta/config.toml
[updates]
release_keys = ["KEY"]
```

Publish once per platform (`x86_64-linux`, `aarch64-macos`) a worker of yours runs.
Then, on the coordinator:

```sh
vendetta coordinator releases           # the uploaded releases, newest first
vendetta coordinator rollout REVISION   # update everything to it
vendetta coordinator rollout            # how the last rollout went
```

A rollout needs every worker of yours linked. The [hosts](hosts.md) workers made have no
part in it, linked or not, and never hold it up: `vendetta coordinator rollout` lists them
under `Left out`, and once it is done, the `vendetta host update` for each. A run is not
updated: it ends with its agents. If the release changes the link protocol, the list says
which of them cannot be reached until updated; this shows once the coordinator runs the
release. `vendetta coordinator workers` lists a computer that missed an update as
`needs update`: its agents are reached again once it is updated. The coordinator installs the release on itself
first and restarts on it. Then every worker of yours fetches it, installs it, and restarts its
scheduler and worker on it ([Releases](https://docs.vendetta.sh/running/upgrade/#releases) says how), all at once.
A worker is healthy once it reports so and relinks as the new build. If any is not
healthy within its time, every one goes back to what it ran: the coordinator first,
then each worker that took the release. Agents keep running throughout. Once healthy,
each worker moves its sandboxes onto the new image as
[`sandbox update-all`](sandboxes.md#updates) does; `vendetta coordinator rollout` shows
how that went (`sandboxes done`, or why not), which never rolls an update back, and
`vendetta coordinator workers --json` marks a sandbox still on the old image `outdated`.
The coordinator keeps the two newest releases of each platform.

## The coordinator's config

The coordinator is the same `vendetta` binary, with its own config and state, so it can
share a host with a worker:

```toml
# ~/.config/vendetta/coordinator.toml
[coordinator]
listen = "127.0.0.1:8760"     # loopback only
# public_url = "https://coordinator.example.ts.net"
```

```sh
vendetta coordinator run
```

`listen` takes loopback addresses only. To reach the coordinator from other
hosts, put TLS in front of it, with the Tailscale plugin's `coordinator` target
([above](#set-up-a-coordinator)), `tailscale serve --https=443 http://127.0.0.1:8760`, or your own reverse proxy.
Workers then join with the `https://` URL.

`coordinator.toml` takes these, and refuses any other top-level section
([Webhooks](webhooks.md#on-a-coordinator) on a coordinator). The coordinator runs the
plugins named here: add `[plugins.NAME]` and it starts, without a restart. The same table in this
computer's `config.toml` wins over it. To add a plugin program the coordinator's computer does not
have yet (such as `vendetta-speech`), install it once — `vendetta plugin install speech`
where `install.toml` is kept, or `install -m 755 ~/.local/share/vendetta/deploy/programs/vendetta-speech ~/.local/bin/`
on a deployed coordinator — and every later deploy keeps it up to date:

<!-- generated: config-tables coordinator.toml -->
| Key or table | What it sets | Guide |
| --- | --- | --- |
| `[coordinator]` | The coordinator itself: where it listens and how workers reach it. | [The coordinator's config](coordinator.md#the-coordinators-config) |
| `[features]` | Parts that can be turned off. | [Group chats](groups.md#turn-groups-off) |
| `[[placement]]` | The placement rules every joined worker takes instead of its own. | [Placement rules](coordinator.md#placement-rules) |
| `[plugins.NAME]` | Plugins on the coordinator's computer: the eight the coordinator's process serves itself (`app`, `ntfy`, `claude-proxy`, `git-proxy`, `tools`, `local-secrets`, `webhooks`, `places`), and every other plugin, which runs on the worker of the coordinator's computer. | [Plugins](plugins.md) |
| `[[shared]]` | Settings joined workers take under their own config: each entry's `settings` where its `on` selects, a later entry winning per key. | [Shared settings](coordinator.md#shared-settings) |
<!-- /generated -->

A token in these tables can be a password manager reference,
`token = { secret = "pass://Vendetta/ntfy" }`. The coordinator runs the providers
`coordinator.toml` turns on (`[plugins.local-secrets]`, `local://VAULT/ITEM`, which start with it
and need no worker) and reads their references itself, so a restart with no worker linked
still reads them. While `local-secrets` starts, a `local://` read waits for it, then fails; the Master's
worker never answers one. Any other scheme (`pass://`) is read by the Master's worker, else the next linked
one. You confirm every reference on that worker, whoever reads it: `vendetta secret confirm` there lists
it as `coordinator-NAME · PATH` and confirms it, and an agent there that runs
`vendetta secret confirm` shows it on a card in its chat. The
coordinator remembers that a reference was confirmed (hashes only, in
`secrets-confirmed.json`) until its plugin stops naming it. Agents never reach a
coordinator's `local://`.

<!-- generated: config-keys coordinator.toml [coordinator] -->
| Key | Type | Default | What it sets |
| --- | --- | --- | --- |
| `[coordinator]` | table |  | The coordinator itself: where it listens and how workers reach it. |
| `[coordinator] agents` | boolean | `false` | Whether agents may start on the coordinator's own computer. |
| `[coordinator] listen` | string | `"127.0.0.1:8760"` | Where workers dial, a loopback address: TLS comes from `tailscale serve` or a reverse proxy. |
| `[coordinator] master_worker` | string |  | The worker that runs the Master, by name; the first enrolled when unset. |
| `[coordinator] public_url` | string |  | The URL workers join with, as they reach it. |
| `[coordinator] updates` | string | `"notify"` | `auto` starts a rollout when a release arrives; `notify` waits for you. |
<!-- /generated -->

Each of your computers copies its message log here, so your chats outlive it: conversations
with Claude, omp and Antigravity, with their pictures, readable by the coordinator's user alone. Their session files are
copied too, whole: Claude's transcript, its subagents, large tool outputs, the task list, its plans, uploaded files, and the
versions `/rewind` goes back to; omp's transcript, its subagents, large tool outputs, and pictures; Antigravity's transcript, its plans,
pictures, its entry in the list of conversations, and the database `agy` resumes from. They hold
everything tools gave back. The database changes in place, so it is sent again whole: a minute after the last
step, or once `agy` ends, some 0.7 MB for a usual chat. One over 128 MB is not copied, and its chat can't move. They stay when the agent's program has cleaned up its own. A computer sends them at 500 KB a second at most, so the first copy may take hours. What hooks saved of the environment is not copied. The memory Claude
keeps of a project is copied once for all its chats there: a file it removed goes from the copy too, and the rest goes with
the last of those chats. A copy stays until you
delete the chat. A chat you delete while its computer is off stays until the computer is back and
confirms it; then the computer's own history and the copies all go. Until then the chat says which
computer it waits for, and **Take back** keeps it. If the computer keeps it, as its
agent is at work, the chat was used or started again since you deleted it, or you keep the chat there, nothing is
deleted, and an alert tells you why. Anything said to it is use (by you, a schedule, another agent, or
Vendetta going on after a usage limit); approving a tool without words is not. The files of Claude, omp and Antigravity are never touched. You are alerted once when a
computer or the coordinator has less than 20 GB of disk left, or a tenth of a smaller disk. Below 4 GB the
coordinator takes no more session files, and below 2 GB no messages either, until there is room; the
computers keep everything and catch up then.
Only your own app reads the messages. The session files are given only to another of your own computers, for a chat to go on there. Chats in your own sandboxes are copied as well. Other people's chats and those of hosts your workers made are not copied.
About once an hour each computer checks that its chats are whole in its log, in the copy here and in its app.
What stays missing for over 30 minutes is one alert, and its worker's log names the chats.

State is in `~/.local/state/vendetta-coordinator`: `workers.json` keeps each worker's
name, public keys, and a digest of its token, never the token.

### Agents on the coordinator's computer

No agent starts on the coordinator's own computer unless its config says so:

```toml
# ~/.config/vendetta/coordinator.toml
[coordinator]
agents = true
```

It applies at once. Without it, that computer runs the coordinator's plugins alone: it is not offered as
a host in the apps or the chooser, Auto and the Master pass it over, and a start, a resume, a schedule,
or a chat's move there is refused `harness_denied`, whatever `[[placement]]` allows. Agents already
running there go on, and every worker still lists them. [Resources](plugins.md#resources) and the list of computers
show it either way. [People](people.md) you gave a Vendetta of their own there keep their agents.

The plugins beyond the coordinator's own eight run on a worker of that computer, which the coordinator
joins to itself and starts as a user service (`vendetta-notify` and `vendetta-schedule`, or their launchd
agents) as soon as `coordinator.toml` names one or lets agents start. Without a user service manager,
start it with `vendetta notify start`; the coordinator's log says so. A worker there joined to another
coordinator is left alone, and the log says that too. `vendetta coordinator leave` or `remove` of this
worker brings it back while plugins are still named.

## Placement rules

While a worker is joined, its [placement rules](configuration.md#placement) are the
coordinator's: `[[placement]]` in `coordinator.toml`, the same rules for every worker. A
worker's own `[[placement]]` is ignored then, and `vendetta config check` warns. A worker
keeps the coordinator's rules while the coordinator is down; one that has never received
any applies none. A rule may name a harness only some workers run; it never matches on the
others.
