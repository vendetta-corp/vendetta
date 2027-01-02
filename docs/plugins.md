# Plugins

A plugin is a separate program that the [worker](notifications.md) starts, keeps
running, and stops with itself. It can be written in any language. It reaches
Vendetta only through the worker's private control socket, where it reads what
agents are doing and asks the worker to act. The worker makes every check, so a
plugin can ask but never decide.

## Plugins that ship with Vendetta

```sh
vendetta plugin                   # pick one: turn it on or off, or set it up
vendetta plugin list              # which are on, what each is doing, and the rest
vendetta plugin enable telegram   # installs it when missing, and asks for what it needs
vendetta plugin disable telegram  # its settings stay
```

Away from a terminal, `enable` installs nothing and asks nothing: it prints the commands to
run first and leaves the plugin off. The table names each plugin's `config.toml` table.

| Plugin | What it does | Its table | Guide |
|---|---|---|---|
| `telegram` | A Telegram topic for each conversation | `[plugins.telegram]` | [Messaging](messaging.md) |
| `telegram-group` | Share a single agent 1:1 in a Telegram group chat (mentions and replies) | `[plugins.telegram-group]` | [Messaging](messaging.md#telegram-group) |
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
| `shared-logins` | Your Claude, Codex, and agy logins, lent to your other computers by the one that runs it | `[plugins.shared-logins]` | [Shared logins](#shared-logins) |
| `tools` | Your skills and MCP servers, given to your agents on every computer and shared with people and sandbox projects | On with no table; `[plugins.tools] enabled = false` turns it off | [Skills and MCP servers](#skills-and-mcp-servers) |
| `library` | The library those are kept in, and the gateway that calls the MCP servers, on one computer | On with no table; `[plugins.library] enabled = false` turns it off | [Skills and MCP servers](#skills-and-mcp-servers) |
| `git-proxy` | Your git login for the hosts you list, for sandbox projects, yours and people's, through a socket of their own, never a copy | `[plugins.git-proxy]` and its `hosts` | [Git proxy](#git-proxy), [sandboxes](sandboxes.md#your-git-login) |
| `github` | Your own GitHub account, connected with `vendetta providers connect github`: github.com git for you and your sandboxes from your token | `[plugins.github] client_id` | [GitHub](#github), [providers](plugin-authoring.md#providers) |
| `personal-hub` | Your [Personal Hub](tasks.md) tasks for the chooser, apps, and HUD as the [`tasks` service](protocol.md#tasks), and its reminders and captures as the Master's schedules | `[plugins.personal-hub]` with your `vault` | [Tasks](tasks.md), [protocol](protocol.md#personal-hub) |
| `dashboard` | The apps' Overview: lanes of agents by what they need, filters, notices, and what comes up, as a [plugin page](plugin-authoring.md#pages-in-the-apps) | `[plugins.dashboard]` | [Overview](overview.md#in-the-apps) |
| `pictures` | A picture for each conversation, live or in the history, which the apps show in its row and chat where you set none; drawn once per conversation and kept by the worker | `[plugins.pictures]`, in the example config | [Roles](#roles) |
| `resources` | The apps' Resources page: CPU, memory, disks, network, agents, and sandboxes of this host and every worker linked to your coordinator, with a live figure in the rail and a Hosts row and warnings on the Overview | `[plugins.resources]` | [Resources](#resources) |
| `usage` | The apps' Usage page: one card per login for Claude, Antigravity, Codex, and omp quotas | `[plugins.usage]` | [Usage](usage.md) |
| `apps` | The marketplace: apps agents use instead of writing a page, their sources, and the Apps screen | `[plugins.apps]` | [Marketplace](marketplace.md) |
| `diff` | Changes: each agent's committed work on its branches, by revision, with merged state, commit links, and the owner's line comments, as [plugin pages](plugin-authoring.md#pages-in-the-apps) | `[plugins.diff]` | [Changes](changes.md) |
| `forges` | Issues and pull requests from GitHub, GitLab, and Forgejo for your projects' repositories, beside the Overview: filter, copy a link, send one to an agent, or start an agent on it | `[plugins.forges]` and its `hosts` | [Forges](#forges) |
| `tailscale` | Your app endpoint and each person's on the tailnet: by port, and at its own name (`vendetta.TAILNET`, `vendetta-ana.TAILNET`) | `[plugins.tailscale]` | [Tailscale](#tailscale) |
| `proton-pass` | Your Proton Pass vaults for [secrets](protocol.md#secrets) (`pass://VAULT/ITEM`), through `pass-cli` with a token of its own | `[plugins.proton-pass]` | [Proton Pass](#proton-pass) |
| `local-secrets` | Tokens and passwords sealed in files on this host, as [secrets](protocol.md#secrets) (`local://VAULT/ITEM`); on a coordinator it holds what the coordinator's plugins keep | On with no table, on a coordinator and on a worker with none; a worker that joined one runs it only with `[plugins.local-secrets]` | [Local secrets](#local-secrets) |
| `harness-omp` | omp's agents: launched, resumed, and changed to another model live, their transcripts read, their questions, images, and reports answered through the extension `vendetta install omp` puts in `~/.omp/agent/extensions` | On when installed and `omp` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-omp]` table or a `[harnesses.omp] command`, whatever `PATH` holds; `[plugins.harness-omp] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-opencode` | OpenCode's agents: launched and resumed, their conversations kept, their questions and images answered through the plugin `vendetta install opencode` puts in its config folder | On when installed and `opencode` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-opencode]` table or a `[harnesses.opencode] command`, whatever `PATH` holds; `[plugins.harness-opencode] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-agy` | Antigravity CLI's agents and their state, from the hooks of the plugin `vendetta install agy` puts in `~/.gemini/config/plugins/vendetta/` | On when installed and `agy` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-agy]` table or a `[harnesses.agy] command`, whatever `PATH` holds; `[plugins.harness-agy] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-claude` | Claude Code's agents: their transcripts, usage and limits, launches, and the Mod `vendetta install claude` puts in Claude's folder, whose helper is this plugin's binary; it registers the folder of skills and tools Vendetta shares and reloads idle sessions when its skills or gateway change (`tools_reload`), in a sandbox too | On when installed and `claude` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-claude]` table or a `[harnesses.claude] command`, whatever `PATH` holds; `[plugins.harness-claude] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-codex` | Codex's agents, their state from their rollouts and the hooks `vendetta install codex` adds, their conversations, usage, and launches | On when installed and `codex` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-codex]` table or a `[harnesses.codex] command`, whatever `PATH` holds; `[plugins.harness-codex] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |

`install.sh` builds the core (the harnesses, `desktop-alerts`, `scopes`, `diff`, `apps`,
`resources`, and `usage`) and the groups you pick ([Install](install.md#choose-plugins)), and puts
them beside `vendetta`. A plugin whose binary is not installed does not run, and its
table stays. Add or remove a group later:

```sh
vendetta plugin install discord     # built from your checkout, at Vendetta's commit
vendetta plugin remove discord      # its binaries and data go; its settings stay
```

Removing a group leaves what it needs (`dictation` keeps `speech`), and is refused while
an installed group needs it: remove `voice-calls` before `app`. The core stays.

On Linux, `hud` installs only when GTK 4.20 and gtk4-layer-shell 1.3 or newer are installed.

Two more programs in `plugins/` belong to dictation, and the worker does not supervise
them: `vendetta-dictation-hyprland`, which the dictation plugin starts for each
session, and [the macOS app](../plugins/dictation-macos/README.md), which you start
yourself. Nor does it supervise the provisioners `vendetta-provision-docker`,
`-podman`, `-ssh`, `-vm`, `-microvm`, and `-github`, which make [sandboxes](sandboxes.md) for
`[sandboxes] runtime` and [hosts](hosts.md), and which Vendetta runs once per call ([Writing a provisioner](plugin-authoring.md#writing-a-provisioner)).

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
plugin reads "Resources off". One that stops answering keeps its last figures and
warnings for 10 minutes, marked "as of" their time, then reads "Unreachable since" the time
it went. A host warns when a disk has under 30 GiB free, memory is over 90% used, or the
5-minute load passes its core count; the Overview shows the warnings and a Hosts row.
On macOS an agent's figures are its process and those it started, with no scopes needed,
and the busiest processes are your user's own.

### Usage

```toml
[plugins.usage]
```

Turns on the **Usage** page in the apps and chooser (key `U` on the web): one card per login
showing Claude, Antigravity, Codex, and omp quota meters with percentages used and reset times.
Refreshes on live events without reading or storing credentials or prompts. See [Usage](usage.md).

### Claude proxy

```toml
[plugins.claude-proxy]
# credentials = "~/.claude/.credentials.json"  # read by the plugin alone, never written; on a Mac the keychain too
# claude = "~/.local/bin/claude"               # runs one short `claude -p` near expiry; default: on PATH, else this
# upstream = "https://api.anthropic.com"       # the API it forwards to; http:// only to loopback
```

Each sandbox project with Claude on its [Sharing list](people.md#sharing) (your own
always) gets `claude.sock` in a folder of its own ([sandboxes](sandboxes.md#your-claude-login)).
`vendetta claude-proxy status` shows the login and each target. On a worker joined to a
coordinator where a computer lends your Claude login it runs without a table, as the
[reserve](coordinator.md#when-the-coordinator-does-not-answer); `enabled = false` turns that off.

### Shared logins

```toml
[plugins.shared-logins]   # the keys of [plugins.claude-proxy]
```

Lends this computer's Claude, Codex, and agy logins to every computer joined to your
coordinator ([how they reach them](coordinator.md#claude-and-git-for-every-computer)). One
computer runs it at a time, among those with the table and a login signed in, and it stops
where there is none. The tokens never leave that computer. It runs beside that computer's
Claude proxy, which keeps serving its own.

### Git proxy

Joined to a coordinator, one computer with hosts set serves the git of all of them
([how](coordinator.md#claude-and-git-for-every-computer)).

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

### Skills and MCP servers

The library plugin keeps your skills and MCP servers in one library, on one computer, and
the tools plugin on each computer gives them to every agent of yours there. What it takes,
and how: [Skills and MCP servers](skills-and-tools.md).

```toml
[plugins.library]                      # optional: on without this table; these are the defaults
# tokens = "local://MCP"                # where `vendetta mcp login` keeps sign-ins; local:// only
```

### Tailscale

```toml
[plugins.tailscale]
# admin = "vendetta-workstation"       # your name; default vendetta-HOST; "" serves you by port only
# prefix = "vendetta-workstation-"     # each person's: svc:vendetta-workstation-ana; "" serves them by port only
# coordinator = "vendetta-coordinator"  # serve this host's coordinator too; "" by port only
# web = "vendetta-web"          # serve this host's vendetta-web too; "" by port only
# tailscale = ["tailscale"]     # the command it runs
# curl = "curl"                 # checks a name answers
# public = ["voice-elevenlabs"] # plugins whose paths it publishes on the internet
```

On Linux, make your user Tailscale's operator once:
`sudo tailscale set --operator=$USER`. On a Mac an administrator's account needs nothing.
The plugin serves your app endpoint (the port of whichever plugin serves
[`endpoint`](protocol.md#methods-the-worker-asks-for): the app plugin's
`[plugins.app] listen`) and each
[person](people.md)'s on its port (`tailscale serve --https=PORT`) and, on a tagged
machine, as a [Tailscale Service](https://tailscale.com/kb/1552/tailscale-services) at
its own name, port 443 (`tailscale serve --service=svc:NAME`). With `coordinator` set and a
`coordinator.toml` on this host, it serves the [coordinator](coordinator.md#set-up-a-coordinator)'s
`listen` port the same way, and its app's port as NAME`-app` (`vendetta-coordinator-app`). With `web` set, it serves
[`vendetta-web`](apps.md#web-app)'s port 8742 too. Every 30 seconds it checks
that each name answers with an HTTPS request from this host. A Service name belongs to
the whole tailnet, so the default names carry this host's tailnet name (HOST in
`HOST.tailnet.ts.net`): `vendetta-workstation` and `vendetta-workstation-ana` on `workstation`.
One name serves one thing: `web` set to a name this machine already uses is refused, in the plugin's log.

A new name answers only once a tailnet admin has defined its Service and approved this
machine as its host. Until then the address in use stays the port's, and
`vendetta people list` says "not live yet". What to do:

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

`vendetta providers connect github` prints GitHub's code and address. The token,
with scope `repo`, stays in your state folder (`github/account.json`, 0600) and the plugin's memory: never in a log, a sandbox, or anyone else's
Vendetta. While connected, `https://github.com/`, `ssh://git@github.com/`, and
`git@github.com:` remotes go through your token for your git and your sandboxes' (the
worker includes the plugin's `gitconfig`), `vendetta providers items github` lists your repositories, the [forges](#forges)
plugin lists your github.com issues and pull requests with it, and a new
sandbox's clone of a github.com repo keeps it as `origin`. `vendetta providers disconnect github` forgets the token
here; GitHub keeps the grant until you revoke it at github.com/settings/applications.
With `host` set, the same holds for that server: its web and git at `https://HOST`, its API
at `https://HOST/api/v3`, and the OAuth App made there.

### Local secrets

```toml
[plugins.local-secrets]                # optional: on without this table
# key = "auto"                   # "file" always keeps the key in a private file
# systemd_creds = "systemd-creds"  # the program, by path or name on PATH; changing it asks for confirmation again
```

The plugin serves `local://VAULT/ITEM[/FIELD]` from sealed files on this host
([Secrets](secrets.md#local-secrets)), with nothing to sign in to. It runs with no table on the
coordinator (before any worker links) and on a worker with no coordinator; a worker that joined one
runs it only with its own `[plugins.local-secrets]` table. `enabled = false` turns it off.

### Proton Pass

```toml
[plugins.proton-pass]
# pass_cli = "~/.local/bin/pass-cli"   # default: pass-cli on PATH, else this; any other program waits for `vendetta secret confirm`
# keyring = { application = "vendetta", credential = "proton-pass" }  # its token's attributes in your keyring; on macOS { service = "vendetta", account = "proton-pass" }
```

The plugin serves the worker your Proton Pass vaults as `secrets-pass`, so references are
`pass://VAULT/ITEM[/FIELD]` ([protocol](protocol.md#secrets)). It runs
[pass-cli](https://protonpass.github.io/pass-cli/) with a token of its own, read from your
GNOME keyring or, on macOS, your login keychain, in its own session under
`~/.local/state/vendetta/proton-pass`; your own pass-cli session is never touched. It runs
on demand: a secret call starts it and waits for it, and it stops after 10 minutes without
one.

Make the token once, from a pass-cli you are signed in to, and store it without showing it:

```sh
pass-cli agent create vendetta --expiration 1y --vault Agents | jq -r .token \
  | secret-tool store --label "Vendetta Proton Pass" application vendetta credential proton-pass
pass-cli agent access grant vendetta --vault-name Agents --role editor   # a vault agents save to
```

On macOS, store it in the login keychain instead, where `keyring` names its `service` and
`account`. Run this in a terminal on the Mac itself: over ssh the keychain refuses it. If only
the storing failed, use the renewal below rather than making another. An item `security` may
not read, such as one made in Keychain Access, stays so when stored over: run `security
delete-generic-password -s vendetta -a proton-pass` first.

```sh
pass-cli agent create vendetta --expiration 1y --vault Agents \
  | jq -r '"add-generic-password -U -s vendetta -a proton-pass -w \"\(.token)\""' | security -i
```

`--vault` gives it a vault to read (repeat it for more, or grant one later with `pass-cli
agent access grant`); saving needs `editor`. Grant it only the vaults Vendetta needs: any
program you run, agents included, can read the token from your keyring and reach those
vaults itself, outside Vendetta's approvals and audit. An agent token has Proton Pass log
each read and save with the reason Vendetta gives; a personal access token (`pass-cli pat
create`, then `pass-cli pat access grant`) works too, without that log. Before it expires, run
`pass-cli agent renew vendetta --expiration 1y --output json | jq -r .token` into the same
`secret-tool store`; the plugin signs in with the new one when its session next ends. On
macOS:

```sh
pass-cli agent renew vendetta --expiration 1y --output json \
  | jq -r '"add-generic-password -U -s vendetta -a proton-pass -w \"\(.token)\""' | security -i
```

- Before work it checks that the login keyring is unlocked and that its session holds
  (`pass-cli info`). When pass-cli says the session ended (they last two hours), it
  signs in again with the keyring's token, in a new session folder, the token in
  pass-cli's environment, never its arguments. It never logs out, signs in any other
  way, or keeps pass-cli's key anywhere but the keyring (over D-Bus on Linux). pass-cli
  keys its keyring entry by session folder, so your own sessions keep theirs. One risk
  remains: when pass-cli finds one of the plugin's sessions unusable it clears that
  session's entry and also the old shared `cli-local-key` entry, which only a session
  not opened since pass-cli moved to per-session entries still reads.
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
runs = "once"             # where it runs in a fleet: "once" (one computer for everyone;
                          # the one that runs it), "every" (every computer, shown as one;
                          # the caller's, the Master's, then join order), or "local"
                          # (default; only where used)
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
| `shares_tools` | `tools` | `tools_targets`, `tools_report`, `share_items_report`; it subscribes to `proxy` ([protocol](protocol.md#shared-skills-and-mcp-tools)) |
| `proxies_git` | `git-proxy` | `git_targets`, `git_report`; it subscribes to `proxy` ([protocol](protocol.md#git-proxy)) |
| `draws_pictures` | `pictures` | `picture_targets`, `picture_report`; it subscribes to `agents` and `history` ([protocol](protocol.md#pictures)). While no enabled plugin holds it, rows show their status dot alone |
| `serves_apps` | `app` | Nothing new. A [person](people.md)'s Vendetta sets its table's `listen`, `public_url`, and your `web_address`, and pairs their devices by running its command with `--config FILE pair --json`, which prints `{"code", "qr", "web_url", "expires_ms"}` and works while the worker is stopped |

`approves_secrets` is Vendetta's alone, held by `app`, `telegram`, and `discord`: they may
call the owner's secrets methods (`secret_requests`, `secret_decide`, and the others
[Secrets](protocol.md#secrets) lists) for a paired device, and make the calls that are
[the owner's to decide](protocol.md#who-may-call), such as a permission dialog's answer or
a deletion. No table grants it.

### Pick the computer yourself

[Auto](coordinator.md#auto) takes your computers in turn. A program of your own can pick
instead, as the plugin `places` in the `config.toml` of one of your computers, which the
coordinator asks; one [runs it](#plugins-that-run-once) at a time. A script that wraps the program
must `exec` it, so that the worker's stop reaches the program.

```toml
[plugins.places]
command = ["python3", "/home/you/bin/fewest-agents.py"]
runs = "once"
```

It serves the method `pick_place` of the service `places`, and is asked at each launch that more than one
computer can take:

```json
{"harness": "claude", "project": {"id": "git:github.com/you/site", "name": "site"},
 "candidates": [{"computer": "laptop", "os": "macos", "tags": [], "agents": 3, "has_project": true},
                {"computer": "desk", "os": "linux", "tags": ["gpu"], "agents": 0, "has_project": false}]}
```

`project` is absent for a chat. The candidates are the computers that Auto would take, the next
in turn first; `agents` is how many agents each lists, which lags a moment behind a start or an
end, and one without `has_project` clones the project first. It answers `{"computer": "desk"}`.
When it names none, names one it was not given, or takes longer than 2 seconds, the next in turn
is taken, and the coordinator's log says why. When the computer it named refuses the launch, it is
asked again without that one. It isn't asked while a computer hasn't told its agents yet, as right
after the coordinator starts, nor for a minute after it took too long three times in a row.

This one picks the computer with the fewest agents:

```python
#!/usr/bin/env python3
"""Starts agents on the computer that has the fewest."""
import json, os, socket, sys, threading


# End of file on stdin means the worker is gone.
def exit_with_worker():
    sys.stdin.read()
    os._exit(0)


threading.Thread(target=exit_with_worker, daemon=True).start()
control = socket.socket(socket.AF_UNIX)
control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile(encoding="utf-8")
calls = []  # Announced and not answered yet.


def read_frame():
    line = stream.readline()
    if not line:
        sys.exit("The worker closed the connection")
    frame = json.loads(line)
    if frame["type"] == "event" and frame["event"]["kind"] == "service_call":
        calls.append(frame["event"]["call"])
    return frame


def ask(method, params):
    control.sendall(json.dumps({"type": "request", "id": 1, "method": method, "params": params}).encode() + b"\n")
    while (frame := read_frame())["type"] != "response":
        pass
    if frame.get("error"):
        print(f"{method}: {frame['error']}", file=sys.stderr)
    return frame.get("result")


ask("hello", {"plugin": "places", "protocol": 1})
ask("subscribe", {"topics": ["service_calls"]})
ask("set_services", {"services": [{"name": "places", "methods": [{"name": "pick_place"}]}]})
while True:
    while not calls:
        read_frame()
    call = calls.pop(0)
    if asked := ask("service_take", {"call": call}):
        fewest = min(asked["args"]["candidates"], key=lambda candidate: candidate["agents"])
        ask("service_reply", {"call": call, "result": {"computer": fewest["computer"]}})
```

### Where it runs

`vendetta plugin list` says how a plugin runs across your computers: `on one computer`,
`on every computer`, or nothing for one that runs where it is used. With a
[coordinator](coordinator.md), a plugin that runs on one computer has a line below it:

```text
runs on desk, next studio
runs nowhere: desk: its key can't be read; studio: a placement rule keeps it off
```

With the coordinator unreachable it says so and shows what this computer holds. `--json`
has the mode as `mode` and the lines as `where`.

### Plugins that run once

On a worker that joined a [coordinator](coordinator.md#jobs-that-run-once), a plugin that runs once
for all your computers runs only on the one the coordinator granted it. Vendetta's `telegram`,
`discord`, `telegram-group`, `forges`, and `personal-hub` are among them. Your own plugin takes
`runs = "once"` in its table:

```toml
[plugins.pager]
command = ["pager"]
runs = "once"
owner_id = "me"       # optional: each owner's runs side by side
state = ["seen.json"] # optional: files that go along to the next computer
```

`state` names files the plugin keeps in the folder `VENDETTA_PLUGIN_STATE` names
([Publishing a plugin](plugin-authoring.md#publishing-a-plugin)).

Elsewhere the plugin reads `standby` and is not started. [Placement rules](configuration.md#placement)
choose the computer. Without a `[coordinator]` table it runs as any other.

Before a write that must not happen twice, such as telling an outside service what ran, the plugin
asks its worker `lease_fence {}`: it is refused `lease_stale` once its computer no longer holds the
job ([protocol](protocol.md#leases)). The schedules it keeps run on the computer that holds it.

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
| `standby` | Another computer [runs it](#plugins-that-run-once), a placement rule keeps it off this one, or it runs on demand and nothing has asked for it. |

`harness-codex`, `harness-omp`, `harness-opencode`, and `harness-agy` run on demand: one
starts when the worker first calls its harness (a launch, a transcript, a session list) or
finds one of its agents running, and stops after 10 minutes with neither. The first call
waits while it starts; once the worker is stopping, a call fails at once instead. One that
has no declaration runs until it declares its harness, and starts again when it exits. One
of Vendetta's own also starts again when it has not declared within a minute, and gets twice as
long each time, up to 16 minutes.

A plugin's stderr goes to the worker's log,
`~/.local/state/vendetta/notifications/worker.log`, which each `notify start` empties,
or to the journal under systemd.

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
| `vendetta plugin list` | Every plugin: on, off, or not installed, and [where it runs](#where-it-runs). `--json` adds an installed one's version, commit, and source |
| `vendetta plugin update [NAME]` | Fetches each again and, for a new commit, shows what changed in what it asks for; installs once you confirm. Your settings and on or off stay. A `source` in `[plugins.NAME]` decides the login it fetches with: one without a login means none. The one the plugin was installed with counts only when your config names no `source`, or one of another repository or folder. `--check` only lists new commits |
| `vendetta plugin enable NAME`, `disable NAME` | Turns any plugin on or off, Vendetta's own too |
| `vendetta plugin remove NAME` | Removes its table and its folder |
| `vendetta plugin fleet list`, `confirm ID`, `retry ID` | A coordinator's [installs on every worker](coordinator.md#installing-plugins-on-every-worker) |

Nothing updates without your say. Install and update ask at the terminal; `--yes` answers
for you.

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
Vendetta fetches it, builds nothing, and waits for you: `vendetta plugin install` with its
source installs it here, and with a coordinator, `vendetta plugin fleet confirm` installs it on
every worker that turns it on. One it can't install on this host says why in `vendetta plugin
fleet list`; a change to its table, or `vendetta plugin fleet retry`, tries again. Turning it
off stops it; it stays installed until you remove it.
