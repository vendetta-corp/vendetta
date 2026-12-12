# Plugins

A plugin is a separate program that the [worker](notifications.md) starts, keeps
running, and stops with itself. It can be written in any language. It reaches
Vendetta only through the worker's private control socket, where it reads what
agents are doing and asks the worker to act. The worker makes every check, so a
plugin can ask but never decide.

## Plugins that ship with Vendetta

| Plugin | What it does | Turn it on with | Guide |
|---|---|---|---|
| `telegram` | A Telegram topic for each conversation | `[plugins.telegram]` | [Messaging](messaging.md) |
| `discord` | A Discord channel for each conversation, with status cards | `[plugins.discord]` | [Messaging](messaging.md) |
| `app` | The endpoint the iPhone and web apps connect to | `[plugins.app]` | [Apps](apps.md) |
| `hud` | Cards over every window: agents, tasks, alerts, and your own sections. Hyprland, or macOS with the Vendetta app | `[plugins.hud]` | [Desktop HUD](hud.md#desktop-hud) |
| `hud-kitty` | A panel in the corner of your Kitty terminal on Hyprland | `[plugins.hud-kitty]`, then `vendetta-hud-kitty start` | [Kitty HUD](hud.md#kitty-hud-hyprland) |
| `terminal-tmux` | tmux as a terminal: chooser, panes, launches, shortcuts, and [tab labels](hud.md#agent-titles-in-tmux-tabs) | `[plugins.terminal-tmux]` | [Terminals](terminals.md#tmux) |
| `terminal-kitty` | Kitty as a terminal: chooser, panes, launches, shortcuts | `[plugins.terminal-kitty]` | [Terminals](terminals.md#kitty) |
| `shortcuts` | Desktop-wide keys on Hyprland and macOS, for actions Vendetta and its plugins offer by name; brings windows forward for the worker (`focus_window`) | `[plugins.shortcuts]` and its `keys` | [Anywhere on the desktop](terminals.md#anywhere-on-the-desktop) |
| `speech` | Speech to text for voice notes and dictation, and the voice the apps read replies in | `[plugins.speech]`, with its `transcription` and `narration` tables | [Voice](voice.md#transcription) |
| `voice-elevenlabs` | Hears and speaks in [voice calls](voice.md#voice-calls), through an ElevenLabs Speech Engine on your account | `[plugins.voice-elevenlabs]`, named in `[plugins.app.voice] provider` | [Voice calls](voice.md#voice-calls) |
| `voice-brain` | Decides what a voice call says and sends the agent, with a model on your Claude login | `[plugins.voice-brain]`, named in `[plugins.app.voice] brain` | [Voice calls](voice.md#voice-calls) |
| `dictation` | Push-to-talk into the focused agent or window | `[plugins.dictation]`, with keys for its actions in `[plugins.shortcuts]` | [Dictation](voice.md#dictation) |
| `desktop-alerts` | Alerts as desktop notifications: `notify-send` on Linux, Notification Center on macOS | `[plugins.desktop-alerts]` | [Notifications](notifications.md#desktop-alerts) |
| `ntfy` | Alerts on your phone through an [ntfy](https://ntfy.sh) topic | `[plugins.ntfy] url` | [Notifications](notifications.md#ntfy) |
| `scopes` | Linux: each agent in its own systemd user scope with CPU, IO, task, and memory limits, stopped with whatever the agent left running once it exits | `[plugins.scopes]` | [Agent scopes](#agent-scopes) |
| `webhooks` | URLs that run a schedule when a service calls them | `[plugins.webhooks]` and its `hooks` | [Webhooks](webhooks.md) |
| `claude-proxy` | Your Claude login for sandbox projects, yours and people's, through Unix sockets of their own, never a copy | `[plugins.claude-proxy]` | [Claude proxy](#claude-proxy), [sandboxes](sandboxes.md#your-claude-login) |
| `tools` | The skills and MCP tools you share, with sandbox projects, yours and people's: each gets one MCP server, its gateway, listing the tools you picked for it | `[plugins.tools]` | [Skills and MCP tools you share](#skills-and-mcp-tools-you-share) |
| `git-proxy` | Your git login for the hosts you list, for sandbox projects, yours and people's, through a socket of their own, never a copy | `[plugins.git-proxy]` and its `hosts` | [Git proxy](#git-proxy), [sandboxes](sandboxes.md#your-git-login) |
| `github` | Your own GitHub account, connected from Settings → Connections (or `vendetta providers connect github`): your repositories for new projects, and github.com git for you and your sandboxes from your token | `[plugins.github] client_id` | [GitHub](#github), [providers](plugin-authoring.md#providers) |
| `personal-hub` | Your [Personal Hub](tasks.md) tasks for the chooser, apps, and HUD as the [`tasks` service](protocol.md#tasks), and its reminders and captures as the Master's schedules | `[plugins.personal-hub]` with your `vault` | [Tasks](tasks.md), [protocol](protocol.md#personal-hub) |
| `dashboard` | The apps' Overview: lanes of agents by what they need, filters, notices, and what comes up, as a [plugin page](plugin-authoring.md#pages-in-the-apps) | `[plugins.dashboard]` | [Overview](overview.md#in-the-apps) |
| `pictures` | A picture for each conversation, live or in the history, which the apps show in its row and chat where you set none; drawn once per conversation and kept by the worker | `[plugins.pictures]`, in the example config | [Roles](#roles) |
| `resources` | The apps' Resources page: CPU, memory, disks, network, agents, and sandboxes of this host and every worker linked to your coordinator, with a live figure in the sidebar and a Hosts row and warnings on the Overview | `[plugins.resources]` | [Resources](#resources) |
| `apps` | The marketplace: apps agents use instead of writing a page, their sources, and the Apps screen | `[plugins.apps]` | [Marketplace](marketplace.md) |
| `diff` | Changes: each agent's committed work on its branches, by revision, with merged state, commit links, and the owner's line comments, as [plugin pages](plugin-authoring.md#pages-in-the-apps) | `[plugins.diff]` | [Changes](changes.md) |
| `forges` | Issues and pull requests from GitHub, GitLab, and Forgejo for your projects' repositories, beside the Overview: filter, copy a link, send one to an agent, or start an agent on it | `[plugins.forges]` and its `hosts` | [Forges](#forges) |
| `tailscale` | Your app endpoint and each person's on the tailnet: by port, and at its own name (`vendetta.TAILNET`, `vendetta-ana.TAILNET`) | `[plugins.tailscale]` | [Tailscale](#tailscale) |
| `proton-pass` | Your Proton Pass vaults for [secrets](protocol.md#secrets) (`pass://VAULT/ITEM`), through `pass-cli` with a token of its own | `[plugins.proton-pass]` | [Proton Pass](#proton-pass) |
| `harness-omp` | omp's agents: launched, resumed, and changed to another model live, their transcripts read, their questions, images, and reports answered through the extension `vendetta install omp` puts in `~/.omp/agent/extensions` | On when installed and `omp` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-omp]` table, whatever `PATH` holds; `[plugins.harness-omp] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-opencode` | OpenCode's agents: launched and resumed, their questions and images answered through the plugin `vendetta install opencode` puts in its config folder | On when installed and `opencode` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-opencode]` table, whatever `PATH` holds; `[plugins.harness-opencode] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-agy` | Antigravity CLI's agents and their state, from the hooks of the plugin `vendetta install agy` puts in `~/.gemini/config/plugins/vendetta/` | On when installed and `agy` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-agy]` table, whatever `PATH` holds; `[plugins.harness-agy] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-claude` | Claude Code's agents: their transcripts, usage and limits, launches, and the Mod `vendetta install claude` puts in Claude's folder, whose helper is this plugin's binary; in sandboxes, it reloads sessions for what the admin shares (`claude-shared`) | On when installed and `claude` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-claude]` table, whatever `PATH` holds; `[plugins.harness-claude] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-codex` | Codex's agents, their state from their rollouts and the hooks `vendetta install codex` adds, their conversations, usage, and launches | On when installed and `codex` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-codex]` table, whatever `PATH` holds; `[plugins.harness-codex] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |

`install.sh` builds the core (the harnesses, `desktop-alerts`, `scopes`, `diff`, `apps`,
and `resources`) and the groups you pick ([Install](install.md#choose-plugins)), and puts
them beside `vendetta`. A plugin whose binary is not installed does not run, and its
table stays. Add or remove a group later:

```sh
vendetta plugin install discord     # built from your checkout, at Vendetta's commit
vendetta plugin remove discord      # its binaries and data go; its settings stay
```

Removing a group leaves what it needs (`dictation` keeps `speech`), and is refused while
an installed group needs it: remove `voice-calls` before `app`. The core stays.

Settings → Plugins in the apps lists them too, each with Install or Remove. On Linux,
`hud` installs only when GTK 4.20 and gtk4-layer-shell 1.3 or newer are installed.

Two more programs in `plugins/` belong to dictation, and the worker does not supervise
them: `vendetta-dictation-hyprland`, which the dictation plugin starts for each
session, and [the macOS app](../plugins/dictation-macos/README.md), which you start
yourself. Nor does it supervise the provisioners `vendetta-provision-docker`,
`-podman`, `-ssh`, `-vm`, and `-microvm`, which make [sandboxes](sandboxes.md) for `[sandboxes]
runtime` and [hosts](hosts.md), and which Vendetta runs once per call ([Writing a provisioner](plugin-authoring.md#writing-a-provisioner)).

Provider integrations, such as hooks, the omp extension, and Claude's Mod, are a
different thing: they run inside an agent to report its status. See
[Install](install.md#provider-integrations).

### Agent scopes

```toml
[plugins.scopes]
# cpu_weight = 50       # 1–10000; the desktop's apps have 100
# io_weight = 50
# tasks_max = 4096      # processes and threads
# memory_high = "20%"   # of the host's memory, or bytes such as "8G", or "infinity"
# memory_max = "30%"    # the kernel kills inside the scope past this
```

On Linux with systemd's user manager, each agent the worker lists, started by
Vendetta or by you, moves with what it has started so far into its own scope,
`vendetta-agent-*.scope`, within a couple of seconds of starting, in the slice it ran in
(`app.slice` when it ran in none). What
it starts later stays there, so one runaway agent or test hits its own limits rather
than the host's. Once the agent exits its scope stops, ending whatever it left
running, `setsid` daemons included. The command an agent runs is unchanged. Without
systemd's user manager, and on macOS, the plugin logs that once and does nothing.

### Resources

```toml
[plugins.resources]
```

The apps get a **Resources** entry beside Overview (key `F` on the web) showing the
busiest host's CPU, in the warning colour while one needs attention. Its page has a
row per host: CPU, memory, and disk gauges, opening to memory and swap, each disk
(`/`, `/home`, and where Docker or Podman keep their storage), 15 minutes of CPU, memory,
and network, each core, the busiest agents and processes, and its sandboxes. Agents show
by their [scopes](#agent-scopes), so turn those on too. With a
[coordinator](coordinator.md), every linked worker's host is listed; one without the
plugin reads "Resources off", and one that left the fleet "Unreachable since" the time it
went. A host warns when a disk has under 30 GiB free, memory is over 90% used, or the
5-minute load passes its core count; the Overview shows the warnings and a Hosts row.
macOS hosts list their sandboxes only for now.

### Claude proxy

```toml
[plugins.claude-proxy]
# credentials = "~/.claude/.credentials.json"  # read by the plugin alone, never written
# claude = "~/.local/bin/claude"               # runs one short `claude -p` near expiry; default: on PATH, else this
# upstream = "https://api.anthropic.com"       # the API it forwards to; http:// only to loopback
```

Each sandbox project with Claude on its [Sharing list](people.md#sharing) (your own
always) gets `claude.sock` in a folder of its own ([sandboxes](sandboxes.md#your-claude-login)).
`vendetta claude-proxy status` shows the login and each target.

### Git proxy

```toml
# Your git login for a host, for every sandbox project with Git (your own always).
[plugins.git-proxy.hosts."git.example.dev"]
username = "you"
token = { command = ["/home/you/bin/forge-token"] }  # prints the token; or { env = "NAME" }, { secret = "pass://..." }
env = { PROTON_PASS_AGENT_REASON = "Vendetta git proxy" }  # set for the command only
push = true                                    # false: clone and fetch only
```

The token command runs as you, in the plugin, on the first git request; its output is
kept in memory only, never written or logged, and its stderr is dropped. It runs with
the plugin's environment, each `env` variable over it, and, when neither names one, your
session bus (`DBUS_SESSION_BUS_ADDRESS`, `XDG_RUNTIME_DIR`), which a password manager
needs: set its settings (for Proton Pass, `PROTON_PASS_KEY_PROVIDER` and
`PROTON_PASS_LINUX_KEYRING`) in `env`. A command that fails is not run again for 30
seconds; git sees `502` and the plugin's log says the login is unavailable. A token the host
refuses (`401`) is loaded again once it is 5 minutes old; git sees `403` until then.
Change the command to change the token; the plugin restarts with it.

Each target (a sandbox project, yours or a person's) gets `git.sock` and a `gitconfig` in a
folder of its own: the sandbox sees the `gitconfig` at `/run/vendetta-git`, and its link
serves `git.sock` at `/run/vendetta-link/git`. The `gitconfig` sends each listed host's `https://`,
`ssh://git@`, and `git@HOST:` remotes to `http://vendetta-git/HOST/` through `git.sock`
as a SOCKS5 proxy (`socks5h://localhost/PATH`). The plugin accepts only that, only
git's clone, fetch, and push requests (`info/refs`, `git-upload-pack`,
`git-receive-pack`) for `OWNER/REPO` on a listed host. It drops the client's
credentials, cookies, and framing, adds `Authorization: Basic` with your username and
token, and streams to `https://HOST`. It answers itself with `403` for anything else
(the host's API, Git LFS, a push to a host with `push = false`), and keeps the host's
cookies and challenges from the client. Each target has at most 8 git connections, a
person 24, and the plugin 64. Each request is logged with its target, host, repo, status,
and size, never a header or body. `vendetta git-proxy status` shows the hosts and each
target's requests. It runs without the Claude proxy, and the Claude proxy without it.
See [sandboxes](sandboxes.md#your-git-login) and [people](people.md#git).

### Skills and MCP tools you share

The tools plugin reads your Claude Code skills (`~/.claude/skills`, `~/.agents/skills`,
and enabled plugins') and MCP servers (`~/.claude.json`'s user scope and enabled plugins')
and shares the ones you pick, one by one, on [Sharing](people.md#sharing) lists: Everyone, a
person, or a project, in the apps or with `vendetta share TARGET --skill NAME` (`--mcp NAME`
for every tool of a server, `--tool SERVER/TOOL` for one). Nothing is shared until you pick
it. It runs on each worker, and keeps running when a [coordinator](coordinator.md) runs your
Claude login. `vendetta share host …` picks for the agents your worker starts on its own
host, which take them at their next start.

```toml
[plugins.tools]                        # optional: these are the defaults
# credentials = "~/.claude/.credentials.json"  # your sign-ins to HTTP servers, from your Claude
# claude_dir = "~/.claude"
# agents_dir = "~/.agents"
# claude_json = "~/.claude.json"
# reviewed = ["glab/references/troubleshooting.md:SHA256"]  # a flagged file you checked
# offer = true                         # offer your servers and skills to your other workers
[plugins.tools.upstreams.homelab]      # a server added by hand, such as another MCP gateway
url = "https://gateway.example/mcp"
token = { secret = "pass://Homelab/Gateway" }  # read from your password manager once you confirm it
```

**Settings → MCP gateway** lists your servers with their state and what to do (sign in,
confirm a token), adds one by its URL and the token's item in your password manager (and
removes those added there), shows your other workers' gateways, and who gets what. Each
person's and project's **MCP tools** row on its Sharing list opens its picker: every tool of
every server, grouped by worker and server, with search, an All switch per server (new tools
it adds come too), and a switch per tool.

**Across workers.** Joined to a [coordinator](coordinator.md), each worker's tools reach the
others: `--mcp SERVER@WORKER`, `--tool SERVER@WORKER/TOOL`, and `--skill NAME@WORKER` pick
another worker's (`@coordinator` for the coordinator's own, with `[plugins.tools]` in its
`coordinator.toml`), so one project can take tools from several workers. Its servers run on
that worker, as you, with its sign-ins; yours sees only the tools and their results. While
it is away its tools stay listed and a call says it is offline; a skill keeps its last copy.
On a clash another worker's tool is named `WORKER__SERVER__TOOL`. `offer = false` keeps a
worker's own from the others.


- **Skills** are copied into each target's `shared/plugin`, a Claude plugin its Claude
  loads (`CLAUDE_CODE_PLUGIN_DIRS`), and omp too (`--plugin-dir`, from its next start),
  listed as `shared:NAME`. On a host, Antigravity's Vendetta plugin links the worker's
  own agents' skills and `vendetta` server too. A skill with a file named like
  a credential (`.env`, `*.pem`, `*credentials*`, …), something shaped like a token or a
  private key, a link outside it, or more than 32 MiB or 4,000 files is never shared; the
  picker says which file. A flagged file you checked is cleared by its path and its
  content's SHA-256 in `reviewed`; any change flags it again.
- **MCP tools** reach each target through one MCP server, `vendetta`, its gateway, which
  lists only the tools picked for it: every tool of a server picked whole, those it adds
  later too, and each tool picked alone. A tool keeps its name; where two picked tools share
  one, the newer is prefixed with its server (`SERVER__TOOL`), and a name once given stays
  while the tool does, so nothing is renamed under a running conversation. Servers run on
  your side, as you: a stdio server is started for each conversation's first call to it
  with its command and environment, an HTTP one reached with its `headers` (or what its
  `headersHelper` prints within 30 seconds: run once for all connections starting meanwhile,
  and after a failure not again for 15 seconds, doubling with each failure up to 5 minutes). A server that won't start shows as unavailable ("Couldn't start") in
  your picker, why in the tools plugin's log only; its tools stay listed as last listed, a
  call is told "NAME couldn't start on YOUR side", and it starts for them once it can. The
  target's Claude runs `vendetta mcp-bridge SOCKET`, its tools named
  `mcp__plugin_shared_vendetta__TOOL`. The definition never leaves the plugin. Resources and
  prompts are not shared, only tools. A server
  you signed in to in your Claude (`/mcp`) is reached with your sign-in: the plugin sends your
  token, renews it when it expires, and saves the new one where your Claude keeps it, so your
  own Claude stays signed in; it never leaves the plugin. Until you sign in, or when renewing
  fails, your picker says "Needs sign-in on your side" and their Claude is told it couldn't
  start on YOUR side; sign in again in your Claude and it starts for them. The old SSE
  transport can't be shared. **A shared
  server acts as you**: whoever you share it with can do with it what you can.
- Your changes reach everyone at once, with no restart: a new skill or server shows in the
  picker; an edited skill is copied again and each idle session reloads its plugins, and the
  model of a running session is told of skills that came or went before its next prompt; a
  tool that comes, changes, or goes reaches running conversations at once, the gateway
  telling Claude to list its tools again; a changed server is started again at the next
  call; a removed one goes, and once it has been gone a minute it is unpicked everywhere,
  so adding it back shares it with no one until you pick it again. A running conversation
  gets its first shared tool, or loses its last, once reloaded,
  which happens on its own: `/reload-plugins --force` runs in each session that predates it, once idle, never one
  working, asking, or awaiting approval, and their chat quietly says "Reloaded to pick up new tools
  from YOU". Their next message in it is not cached. A session it cannot reach (no Mod
  connection, or the reload is refused or never confirmed) gets "Restart this conversation
  to use the new tools from YOU" in its chat instead, once.
- A project's own skill or server of the same name wins, a person's and yours: the shared
  one is left out there, and the picker says where.

### Tailscale

```toml
[plugins.tailscale]
# admin = "vendetta-workstation"       # your name; default vendetta-HOST; "" serves you by port only
# prefix = "vendetta-workstation-"     # each person's: svc:vendetta-workstation-ana; "" serves them by port only
# coordinator = "vendetta-coordinator"  # serve this host's coordinator too; "" by port only
# tailscale = ["tailscale"]     # run as its operator: sudo tailscale set --operator=$USER, once
# curl = "curl"                 # checks a name answers
# public = ["voice-elevenlabs"] # plugins whose paths it publishes on the internet
```

The plugin serves your app endpoint (the port of whichever plugin serves
[`endpoint`](protocol.md#methods-the-worker-asks-for): the app plugin's
`[plugins.app] listen`) and each
[person](people.md)'s on its port (`tailscale serve --https=PORT`) and, on a tagged
machine, as a [Tailscale Service](https://tailscale.com/kb/1552/tailscale-services) at
its own name, port 443 (`tailscale serve --service=svc:NAME`). With `coordinator` set and a
`coordinator.toml` on this host, it serves the [coordinator](coordinator.md#set-up-a-coordinator)'s
`listen` port the same way, and its app's port as NAME`-app` (`vendetta-coordinator-app`). Every 30 seconds it checks
that each name answers with an HTTPS request from this host. A Service name belongs to
the whole tailnet, so the default names carry this host's tailnet name (HOST in
`HOST.tailnet.ts.net`): `vendetta-workstation` and `vendetta-workstation-ana` on `workstation`.

A new name answers only once a tailnet admin has defined its Service and approved this
machine as its host. Until then the address in use stays the port's, and
People in the apps and `vendetta people list` show "Address not live yet", and Fix
says what to do:

- Define each name, once: in the admin console's
  [Services](https://login.tailscale.com/admin/services), Advertise, then Define a
  Service, with its name (`vendetta-workstation`, `vendetta-workstation-ana`, …) and the endpoint `tcp:443`. A
  host's advertisement shows for approval only once its Service is defined.
- Approve this machine as each name's host there, or add the snippet they show to the
  tailnet policy, once for every current name: its `autoApprovers` approve this
  machine's tag as their host, and its grant lets the tailnet's members reach them.

```json
"autoApprovers": {
  "services": {
    "svc:vendetta-workstation": ["tag:server"],
    "svc:vendetta-workstation-ana": ["tag:server"]
  }
},
"grants": [
  {"src": ["autogroup:member"], "dst": ["svc:vendetta-workstation", "svc:vendetta-workstation-ana"], "ip": ["tcp:443"]}
]
```

The plugin sends these steps and the snippet with its report; a plugin of your own that
exposes sends its own (`note`, `fix_steps`, [protocol](protocol.md#tailscale)).

The host must be a tagged machine (`tailscale up --advertise-tags=…`): Services are
hosted only by tagged nodes, and the plugin serves names only there. People who reach
this host through a node share, not as members of the tailnet, may not reach its
Services: their devices keep the port address.

Once a name answers, the worker makes it the address in use, kept in its state (yours in
your state folder, each person's in theirs), never in a config. New pairing codes, QR
links, page links, and web addresses use the name from then on; messaging reads it when
it starts and when pairing (`app_address`), and a person's worker restarts to take it.
The port entry stays, so devices paired at it keep working. A name that misses three
checks in a row, at least five seconds apart, goes back to the port. Only an address that is a target's own port or
name address moves; a `public_url` you set to anything else stays in use.

The plugin changes only what it serves for a target (`tailscale/owned.json` in the state
directory), takes over an existing port entry that already proxies to the target, and
never touches another entry. When a person goes, so do their port and their name. An
untagged machine, or a failing `tailscale`, leaves names off with the reason, and the
ports work as before. Vendetta itself never runs `tailscale`: without the plugin,
nothing serves a person's endpoint beyond this host, and `people add` says so.

#### Public paths

A plugin named in `public` may ask for a path on the internet
([`expose_public`](protocol.md#tailscale)), such as `voice-elevenlabs`'s `/voice`, where
ElevenLabs calls it. The plugin publishes it with Funnel on port 8443
(`tailscale funnel --bg --https=8443 --set-path /voice http://127.0.0.1:8749/voice`)
while the asking plugin runs, and removes it when it stops. Funnel publishes the whole
port, so it never publishes a path while port 8443 serves anything it didn't add.
With `coordinator` set and `webhooks` in `public`, it publishes the coordinator's own
[webhooks](webhooks.md#on-a-coordinator) at `/hooks` the same way.
Funnel needs the `funnel` node attribute; until the tailnet policy has it, the target
says so, with the snippet to add:

```json
"nodeAttrs": [
  {"target": ["tag:server"], "attr": ["funnel"]}
]
```

### GitHub

```toml
[plugins.github]
client_id = "Ov23li..."   # your GitHub OAuth App's client ID: public, no secret
# host = "github.com"     # or a GitHub Enterprise Server's host name
```

Make the OAuth App once at github.com/settings/developers → **New OAuth App** (any
homepage; the callback is unused, such as `http://127.0.0.1/`), then tick **Enable Device
Flow**. `people add` and `update` give people the same `client_id` while the plugin runs
(it declares it as a setting people take); each person connects their own account.

Connect from Settings → Connections, or `vendetta providers connect github`, which prints
GitHub's code and address. The token, with scope `repo`, stays in your state folder
(`github/account.json`, 0600) and the plugin's memory: never in a log, a sandbox, or anyone else's
Vendetta. While connected, `https://github.com/`, `ssh://git@github.com/`, and
`git@github.com:` remotes go through your token for your git and your sandboxes' (the
worker includes the plugin's `gitconfig`), New project lists your repositories, the [forges](#forges)
plugin lists your github.com issues and pull requests with it, and a new
sandbox's clone of a github.com repo keeps it as `origin`. Disconnect forgets the token
here; GitHub keeps the grant until you revoke it at github.com/settings/applications.
With `host` set, the same holds for that server: its web and git at `https://HOST`, its API
at `https://HOST/api/v3`, and the OAuth App made there.

### Proton Pass

```toml
[plugins.proton-pass]
# pass_cli = "~/.local/bin/pass-cli"   # default: pass-cli on PATH, else this
# keyring = { application = "vendetta", credential = "proton-pass" }  # its token's attributes in your keyring
```

The plugin serves the worker your Proton Pass vaults as `secrets-pass`, so references are
`pass://VAULT/ITEM[/FIELD]` ([protocol](protocol.md#secrets)). It runs
[pass-cli](https://protonpass.github.io/pass-cli/) with a token of its own, read from your
GNOME keyring, in its own session under `~/.local/state/vendetta/proton-pass`; your own
pass-cli session is never touched. It needs that keyring over D-Bus, so it is Linux-only:
on macOS each call fails saying so. It runs on demand: a secret call starts it and waits
for it, and it stops after 10 minutes without one; meanwhile the Secrets page shows what it
said last.

Make the token once, from a pass-cli you are signed in to, and store it without showing it:

```sh
pass-cli agent create vendetta --expiration 1y --vault Agents | jq -r .token \
  | secret-tool store --label "Vendetta Proton Pass" application vendetta credential proton-pass
pass-cli agent access grant vendetta --vault-name Agents --role editor   # a vault agents save to
```

`--vault` gives it a vault to read (repeat it for more, or grant one later with `pass-cli
agent access grant`); saving needs `editor`. Grant it only the vaults Vendetta needs: any
program you run, agents included, can read the token from your keyring and reach those
vaults itself, outside Vendetta's approvals and audit. An agent token has Proton Pass log
each read and save with the reason Vendetta gives; a personal access token (`pass-cli pat
create`, then `pass-cli pat access grant`) works too, without that log. Before it expires, run
`pass-cli agent renew vendetta --expiration 1y --output json | jq -r .token` into the same
`secret-tool store`; the plugin signs in with the new one when its session next ends.

- Before work it checks that the login keyring is unlocked and that its session holds
  (`pass-cli info`). When pass-cli says the session ended (they last two hours), it signs
  in again with the keyring's token, in a new session folder, the token in pass-cli's
  environment, never its arguments. It never logs out, signs in any other way, or keeps
  pass-cli's key anywhere but the keyring over D-Bus. pass-cli keys its keyring entry by
  session folder, so your own sessions keep theirs. One risk remains: when pass-cli finds
  one of the plugin's sessions unusable it clears that session's entry and also the old
  shared `cli-local-key` entry, which only a session not opened since pass-cli moved to
  per-session entries still reads.
- Every reveal reads the value from pass-cli, after checking the keyring and the session,
  so Proton Pass logs each one. Values pass through pipes only, are kept in no file, and
  are zeroed in the plugin's memory once answered; vault and item lists are kept for five
  minutes.
- A locked keyring is `secrets_locked`; no token in the keyring, or one Proton Pass refuses,
  is `secrets_signed_out`. pass-cli's own output is never shown or logged.
- Search matches item titles. A name that matches two vaults or items is refused; use the
  id `vendetta secret search` prints. A field's name goes to pass-cli as given; a field the
  item lacks is `secrets_no_field` when it is read, not when it is requested.
- A save makes a login item: `password` is its password, any other field a hidden field,
  and the note is set after, in pass-cli's arguments, where any program of yours can see
  it: keep notes free of secrets.

### Forges

```toml
[plugins.forges]

[[plugins.forges.hosts]]
kind = "github"                # github.com, through the github plugin's connection

[[plugins.forges.hosts]]
kind = "forgejo"               # or "gitlab" (host defaults to gitlab.com)
host = "git.example.dev"
token = { command = ["/home/you/bin/forge-token"] }  # or { env = "NAME" }
# token = { secret = "pass://Vault/Forgejo token" }      # from your password manager
# repos = ["me/notes"]         # besides those your projects' folders name
```

The Issues page lists the open issues and pull requests, and those closed in the last 30
days, of every repository a project's folder has as a git remote on a listed host. Filter
by project, kind, state, and what is assigned to you or opened by you; search. An item
opens with New agent (in its project, its link in the first message), Send to agent,
Copy link, and Open. Repositories are read every 5 minutes and on Refresh; an unchanged one
costs no rate limit. Tokens stay in the plugin's memory. `fake = true` shows sample items
without any host.

## Turning one on

Each plugin is a table in `~/.config/vendetta/config.toml`:

```toml
[plugins.terminal-tmux]   # enough for a plugin that ships with Vendetta

[plugins.alert-log]
command = ["/home/you/bin/alert-log", "--verbose"]  # argv, not a shell line
enabled = true            # the default; false keeps the table but does not run it
path = "~/alerts.log"     # every other key belongs to the plugin
```

Names start with a lowercase letter and hold lowercase letters, digits, and hyphens, up
to 64 characters. `command` is required for a plugin Vendetta does not ship.

More keys are the plugin's manifest, which the core reads before it runs it. Set them
only for a plugin Vendetta does not ship; Vendetta sets its own plugins':

```toml
[plugins.alert-log]
command = ["/home/you/bin/alert-log"]
host_only = true          # works on this host's terminals or desktop, or serves you alone:
                          # a person's Vendetta (docs/people.md) refuses to run it
delivers_alerts = true    # it calls deliver_notifications: `vendetta notify test` fails
                          # while it is enabled and not running
exposes = true            # a role, below
proxies = true            # a role, below
shares_tools = true       # a role, below
proxies_git = true        # a role, below
serves_apps = true        # a role, below
draws_pictures = true     # a role, below
live_keys = true          # it reads its [plugins.NAME.keys] again itself when they change:
                          # a change to them alone does not restart it
harness = true            # it serves a harness (below, "Writing a harness")
```

`[[plugins.NAME.commands]]` is manifest too: the `vendetta` commands it registers
([below](#commands)).

### Commands

A plugin can add commands to `vendetta`: `vendetta NAME ARGS...` runs it, in place of
`vendetta`, with the same terminal, stdin, stdout, and stderr, and exits with its code.
Declare each in its table:

```toml
[plugins.notes]
command = ["/home/you/bin/notes"]

[[plugins.notes.commands]]
name = "notes"                 # vendetta notes ...
description = "Your notes"     # one line, for vendetta --help
args = ["cli"]                 # after the plugin's command; default none
```

`vendetta notes add milk` runs `/home/you/bin/notes cli add milk`, after any
`--config`, `--socket`, and `--client` given to `vendetta` ahead of the name.
`vendetta notes --help` is the plugin's help. Commands come from the config on disk, so
they work while the worker is stopped, and only an enabled plugin's. `vendetta --help`
lists them under their own heading. A name `vendetta` has built in, or one two plugins
claim, registers nothing; `vendetta config check` and the worker's log say so.

Vendetta's own: `vendetta tui` (with `popup` and `check`), the chooser, on unless `[plugins.tui] enabled = false`,
`vendetta app` (`pair`, `devices`, `revoke`, `recovery`) while `[plugins.app]` is on,
`vendetta telegram recovery`, `vendetta discord recovery`, `vendetta claude-proxy status`, and
`vendetta git-proxy status` while theirs are on, `vendetta diff` ([changes](changes.md)) while
`[plugins.diff]` is on, and `vendetta apps` ([marketplace](marketplace.md)) while `[plugins.apps]` is on.

### Roles

A role lets one plugin take over a job Vendetta's own plugin does, such as exposing your
app through Cloudflare Tunnel or Caddy in place of Tailscale. At most one enabled plugin
holds each role, so turn Vendetta's off (`enabled = false`) when yours takes it.

| Key | Vendetta's | The plugin may call |
|---|---|---|
| `exposes` | `tailscale` | `expose_targets`, `expose_report`; it subscribes to `expose` ([protocol](protocol.md#tailscale)) |
| `proxies` | `claude-proxy` | `proxy_targets`, `proxy_report`; it subscribes to `proxy` ([protocol](protocol.md#claude-proxy)) |
| `shares_tools` | `tools` | `tools_targets`, `tools_report`, `share_items_report`, `share_clash_names`, `share_clashes_report`; it subscribes to `proxy` ([protocol](protocol.md#shared-skills-and-mcp-tools)) |
| `proxies_git` | `git-proxy` | `git_targets`, `git_report`; it subscribes to `proxy` ([protocol](protocol.md#git-proxy)) |
| `draws_pictures` | `pictures` | `picture_targets`, `picture_report`; it subscribes to `agents` and `history` ([protocol](protocol.md#pictures)). While no enabled plugin holds it, rows show their status dot alone |
| `serves_apps` | `app` | Nothing new. A [person](people.md)'s Vendetta sets its table's `listen` and `public_url`, and pairs their devices by running its command with `--config FILE pair --json`, which prints `{"code", "qr", "web_url", "expires_ms"}` and works while the worker is stopped |

`approves_secrets` is Vendetta's alone, held by `app`, `telegram`, and `discord`: they may
call the owner's secrets methods (`secret_requests`, `secret_decide`, and the others
[Secrets](protocol.md#secrets) lists) for a paired device, and delete a conversation the
owner keeps. No table grants it.

### Leases

On a worker that joined a [coordinator](coordinator.md), a plugin that must run once for
all your workers runs only on the worker that holds its lease. Vendetta's `telegram`
and `discord` (job `chat:NAME:OWNER_ID`), `forges`, and `personal-hub` have one. Your
own plugin takes `lease` in its table:

```toml
[plugins.pager]
command = ["pager"]
lease = "chat"        # chat (needs owner_id), personal-hub, or forges
owner_id = "me"
```

Elsewhere the plugin reads `standby` and is not started; it starts when its worker gets
the lease and stops when it loses it. `chat` and `forges` keep running while the
coordinator is unreachable; `personal-hub` stops within a minute. Without a
`[coordinator]` table, `lease` is ignored and the plugin runs as any other.

Before a write the lease guards, such as telling an outside service what ran, a
leased plugin asks its worker `lease_fence {}`: it is refused `lease_stale` once its
worker no longer holds the job ([protocol](protocol.md#leases)). The schedules it keeps
run on the worker that holds its lease.

The worker applies a saved config by itself: it starts a plugin turned on, stops one
turned off, and restarts one whose table changed
([Configuration](configuration.md#configuration)). Check the plugin's state:

```sh
vendetta notify status
```

| State | Meaning |
|---|---|
| `starting` | It has not reported yet. |
| `running` | It reported that it is ready. |
| `unavailable` | It exited and is waiting to restart, could not start, or reported this itself. |
| `standby` | Another worker holds its [lease](#leases), or it runs on demand and nothing has asked for it. |

`harness-codex`, `harness-omp`, `harness-opencode`, and `harness-agy` run on demand: one
starts when the worker first calls its harness (a launch, a transcript, a session list) or
finds one of its agents running, and stops after 10 minutes with neither. The first call
waits while it starts; once the worker is stopping, a call fails at once instead.

A plugin's stderr goes to the worker's log,
`~/.local/state/vendetta/notifications/worker.log`, which each `notify start` empties,
or to the journal under a service manager.

Plugins run on your host as you, unsandboxed, with your permissions. Enable only programs you
trust. To install one someone published, see [Installing one](#installing-one).

A plugin runs as long as the worker does, so what it does on a timer adds up. Writing one:
[Performance](plugin-authoring.md#performance) says how to keep it cheap; the
Resources page lists the busiest processes.

## Installing one

`vendetta plugin` installs a plugin someone published in a Git repository:

```sh
vendetta plugin search alerts                 # the public index, vendetta.sh/plugins.json
vendetta plugin install me/notes              # github.com/me/notes
vendetta plugin install git.example.com/me/tools/plugins/notes   # a forge, a folder in the repository
vendetta plugin install https://git.example.com/me/tools.git//plugins/notes --ref v1.2
```

It fetches the repository, reads its [manifest](plugin-authoring.md#publishing-a-plugin), and shows what
the plugin asks for: the command it runs, its build or download, its roles, the services
it serves, where it adds to the apps, the secrets it asks for, and the `vendetta` commands
it adds. Once you confirm, it builds the plugin (or downloads the prebuilt file for this
host and checks its sha256) under `~/.local/share/vendetta/plugins/NAME/`, and adds
`[plugins.NAME]` to your config, off. Turn it on with `vendetta plugin enable NAME`, or set
`enabled = true` in its table, whose other keys are the plugin's settings. The keys its
manifest lists in `shared` are those a coordinator may set for every worker
([shared settings](coordinator.md#shared-settings)).

| Command | Does |
|---|---|
| `vendetta plugin list` | Installed plugins: version, on or off, commit, source |
| `vendetta plugin update [NAME]` | Fetches each again and, for a new commit, shows what changed in what it asks for; installs once you confirm. Your settings and on or off stay. `--check` only lists new commits |
| `vendetta plugin enable NAME`, `disable NAME` | Turns it on or off |
| `vendetta plugin remove NAME` | Removes its table and its folder |

Nothing updates without your say. Install and update ask at the terminal; `--yes` answers
for you. In the apps, Settings → Plugins (advanced mode) lists what you installed, with a
switch, Update, and Remove, and the index's plugins to review and install; each shows what it
asks for before anything is built. Only you decide there: a plugin an agent adds can't.

A plugin runs on your host as you, unsandboxed, with your permissions, and its build runs as you too.
Install only those you trust.

### Installing where it is turned on

A plugin your config turns on (`enabled = true`, your own or [shared](coordinator.md#installing-plugins-on-every-worker))
that this host lacks is installed from its `source`:

```toml
[plugins.notes]
enabled = true
source = "me/notes"   # a repository, as `vendetta plugin install` takes it
# commit = "…"        # install exactly this commit (all 40 hex digits), not the newest
```

Without a `source`, a plugin comes from the [index](https://vendetta.sh/plugins)'s entry of
its name (`"index"`), and Vendetta's own are built from the checkout Vendetta was installed
from (`"shipped"`).
Vendetta fetches it, builds nothing, and shows it in Settings → Plugins as **Waiting for you**
with what it asks for; **Install** there installs it, and it starts. One it can't install on
this host says why, with **Retry**; a change to its table tries again. Turning it off stops
it; it stays installed until you remove it.
