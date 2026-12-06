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
| `github` | Your own GitHub account, connected from Settings → Connections (or `vendetta providers connect github`): your repositories for new projects, and github.com git for you and your sandboxes from your token | `[plugins.github] client_id` | [GitHub](#github), [providers](#providers) |
| `personal-hub` | Your [Personal Hub](tasks.md) tasks for the chooser, apps, and HUD as the [`tasks` service](protocol.md#tasks), and its reminders and captures as the Master's schedules | `[plugins.personal-hub]` with your `vault` | [Tasks](tasks.md), [protocol](protocol.md#personal-hub) |
| `dashboard` | The apps' Overview: lanes of agents by what they need, filters, notices, and what comes up, as a [plugin page](#pages-in-the-apps) | `[plugins.dashboard]` | [Overview](overview.md#in-the-apps) |
| `resources` | The apps' Resources page: CPU, memory, disks, network, agents, and sandboxes of this host and every worker linked to your coordinator, with a live figure in the sidebar and a Hosts row and warnings on the Overview | `[plugins.resources]` | [Resources](#resources) |
| `apps` | The marketplace: apps agents use instead of writing a page, their sources, and the Apps screen | `[plugins.apps]` | [Marketplace](marketplace.md) |
| `diff` | Changes: each agent's committed work on its branches, by revision, with merged state, commit links, and the owner's line comments, as [plugin pages](#pages-in-the-apps) | `[plugins.diff]` | [Changes](changes.md) |
| `forges` | Issues and pull requests from GitHub, GitLab, and Forgejo for your projects' repositories, beside the Overview: filter, copy a link, send one to an agent, or start an agent on it | `[plugins.forges]` and its `hosts` | [Forges](#forges) |
| `tailscale` | Your app endpoint and each person's on the tailnet: by port, and at its own name (`vendetta.TAILNET`, `vendetta-ana.TAILNET`) | `[plugins.tailscale]` | [Tailscale](#tailscale) |
| `proton-pass` | Your Proton Pass vaults for [secrets](protocol.md#secrets) (`pass://VAULT/ITEM`), through `pass-cli` with a token of its own | `[plugins.proton-pass]` | [Proton Pass](#proton-pass) |
| `harness-omp` | omp's agents: launched, resumed, and changed to another model live, their transcripts read, their questions, images, and reports answered through the extension `vendetta install omp` puts in `~/.omp/agent/extensions` | On when installed and `omp` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-omp]` table, whatever `PATH` holds; `[plugins.harness-omp] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-opencode` | OpenCode's agents: launched and resumed, their questions and images answered through the plugin `vendetta install opencode` puts in its config folder | On when installed and `opencode` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-opencode]` table, whatever `PATH` holds; `[plugins.harness-opencode] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-gemini` | Gemini CLI's agents and their state, from the hooks `vendetta install gemini` adds to its settings | On when installed and `gemini` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-gemini]` table, whatever `PATH` holds; `[plugins.harness-gemini] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-claude` | Claude Code's agents: their transcripts, usage and limits, launches, and the Mod `vendetta install claude` puts in Claude's folder, whose helper is this plugin's binary; in sandboxes, it reloads sessions for what the admin shares (`claude-shared`) | On when installed and `claude` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-claude]` table, whatever `PATH` holds; `[plugins.harness-claude] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |
| `harness-codex` | Codex's agents, their state from their rollouts and the hooks `vendetta install codex` adds, their conversations, usage, and launches | On when installed and `codex` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-codex]` table, whatever `PATH` holds; `[plugins.harness-codex] enabled = false` turns it off | [Provider integrations](install.md#provider-integrations) |

`./install.sh` puts them beside `vendetta`. On Linux, `hud` is built only when GTK 4
and gtk4-layer-shell are installed.

Two more programs in `plugins/` belong to dictation, and the worker does not supervise
them: `vendetta-dictation-hyprland`, which the dictation plugin starts for each
session, and [the macOS app](../plugins/dictation-macos/README.md), which you start
yourself. Nor does it supervise `vendetta-provision-docker`,
`vendetta-provision-podman`, and `vendetta-provision-ssh`, which make [sandboxes](sandboxes.md) for `[sandboxes]
runtime` and which Vendetta runs once per call ([Writing a provisioner](#writing-a-provisioner)).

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
# claude = "~/.local/bin/claude"               # runs `claude auth status` near expiry; default: on PATH, else this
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
token = { command = ["/home/you/bin/forge-token"] }  # prints the token; or { env = "NAME" }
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
  loads (`CLAUDE_CODE_PLUGIN_DIRS`), listed as `shared:NAME`. A skill with a file named like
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
on macOS each call fails saying so.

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
# token = { secret = "pass://Vault/Forgejo token" }      # once the worker reads secrets (not yet)
# repos = ["me/notes"]         # besides those your projects' folders name
```

The Issues page lists the open issues and pull requests, and those closed in the last 30
days, of every repository a project's folder has as a git remote on a listed host. Filter
by project, kind, state, and what is assigned to you or opened by you; search. An item
opens with New agent (in its project, its link in the first message), Send to agent,
Copy link, and Open. Repositories are read every 5 minutes and on Refresh; an unchanged one
costs no rate limit. Tokens stay in the plugin's memory. `fake = true` shows sample items
without any host.

### Providers

A plugin can be a **provider**: something a person connects (an account, a key) which
then serves the rest of Vendetta. It shows itself with [plugin UI](dev/plugin-ui.md): a
`connections` contribution whose page holds a `provider` node (status, a connect flow, its
actions), and a `new_project` contribution for a project source; devices and `vendetta
providers` act on them with `ui_call`, which the plugin reads with `ui_take` and answers
with `ui_reply`. A provider that serves a git host declares it with `set_providers`
(`git_host`), serves git on sockets in the folders `provider_targets` names, and the worker
includes them. See [protocol](protocol.md#providers); the GitHub plugin is one.

### Services

A plugin can **serve** methods the rest of Vendetta calls: the worker, other plugins, the
chooser, and agents. It declares them with `set_services`, naming who may call each
(`plugin`, `owner`, `master`, `any`; the worker always may), a deadline, and size bounds;
the worker checks every caller and carries each call as a `service_call` event the plugin
reads with `service_take` and answers with `service_reply`. A call is never resent. A
method that declares `remote: ["host"]` or `["admin"]` also takes calls from a sandbox's
host or the admin's worker (`service_call` with `at`, [protocol](protocol.md#calls-across-workers)). A
plugin that serves something may also raise its change event (`raise_event`) and keep
schedules of its own under its name (`schedule_upsert`, `schedule_remove`). See
[protocol](protocol.md#services); `tests/services.py` runs a scripted one.

Serving the [`tasks` service](protocol.md#tasks) (`projection`, `task_mutate`, and the
`tasks` event) makes a plugin the task source every client shows.

### Pages in the apps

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
host_only = true          # works on this host's terminals or desktop, or serves you alone:
                          # a person's Vendetta (docs/people.md) refuses to run it
delivers_alerts = true    # it calls deliver_notifications: `vendetta notify test` fails
                          # while it is enabled and not running
exposes = true            # a role, below
proxies = true            # a role, below
proxies_git = true        # a role, below
serves_apps = true        # a role, below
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

Vendetta's own: `vendetta tui`, the chooser, on unless `[plugins.tui] enabled = false`,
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
| `standby` | Another worker holds its [lease](#leases). |

A plugin's stderr goes to the worker's log,
`~/.local/state/vendetta/notifications/worker.log`, which each `notify start` empties,
or to the journal under a service manager.

Plugins run on your host as you, unsandboxed, with your permissions. Enable only programs you
trust. To install one someone published, see [Installing one](#installing-one).

## Installing one

`vendetta plugin` installs a plugin someone published in a Git repository:

```sh
vendetta plugin search alerts                 # the public index, vendetta.sh/plugins.json
vendetta plugin install me/notes              # github.com/me/notes
vendetta plugin install git.example.com/me/tools/plugins/notes   # a forge, a folder in the repository
vendetta plugin install https://git.example.com/me/tools.git//plugins/notes --ref v1.2
```

It fetches the repository, reads its [manifest](#publishing-a-plugin), and shows what
the plugin asks for: the command it runs, its build or download, its roles, the services
it serves, where it adds to the apps, the secrets it asks for, and the `vendetta` commands
it adds. Once you confirm, it builds the plugin (or downloads the prebuilt file for this
host and checks its sha256) under `~/.local/share/vendetta/plugins/NAME/`, and adds
`[plugins.NAME]` to your config, off. Turn it on with `vendetta plugin enable NAME`, or set
`enabled = true` in its table, whose other keys are the plugin's settings.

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

## Do you need a plugin?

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
- **Leave decisions to the person.** No method answers a provider's permission dialog.
  `close_agent` and `delete_history` act at once, so show what they will do and get
  confirmation first.
- **Keep what agents say private.** Alerts and transcripts hold your agents' words. Keep
  them out of logs and files unless that is the plugin's job, as the example does by
  writing only who and what.

## Writing one in Rust

`vendetta-protocol` has the client and the wire types, and `vendetta-ui-common` adds
the rest of what a plugin's main loop needs. They are not on crates.io, so depend on a
checkout:

```toml
[dependencies]
anyhow = "1"
vendetta-protocol = { path = "../vendetta/crates/protocol" }
vendetta-ui-common = { path = "../vendetta/crates/ui-common" }
```

```rust
use anyhow::{Result, ensure};
use vendetta_protocol::{Heartbeat, State, exit_on_panic};
use vendetta_ui_common::plugin::{Feed, terminating, watch_termination};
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

For other methods, `vendetta_protocol::Client` has `call`, `call_timeout`, `subscribe`,
and `next_event`, and `uncertain(&error)` tells you when a request must not be repeated.
`vendetta_ui_common::plugin::load_config` parses the config file the worker named.
[plugins/terminal-tmux](../plugins/terminal-tmux/src/main.rs) is the smallest real plugin to read.

## Publishing a plugin

Put a `vendetta-plugin.toml` beside the plugin, at the repository's root or in a folder:

```toml
name = "alert-log"                  # its [plugins.NAME]; lowercase letters, digits, hyphens
version = "0.1.0"
description = "Writes a line to a file for each alert"
command = ["python3", "./alert-log.py"]   # ./ is the plugin's folder once installed

# What it asks for, shown before anyone installs it. All optional.
roles = []                          # exposes, proxies, proxies_git, shares_tools, serves_apps
host_only = false                   # the manifest keys of "Turning one on"
delivers_alerts = false
live_keys = false
harness = false
# lease = "forges"
services = []                       # services it serves
slots = []                          # nav, chat_menu, settings, connections, new_project, people
secrets = []                        # in words: "A Forgejo token with repo access"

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

A platform is `OS-ARCH`: `linux-x86_64`, `linux-aarch64`, `macos-aarch64`. A host
with no download of its own runs the build; a plugin with neither, such as a script, runs
as it is. Unknown keys are refused, as is a `config` key the core reads.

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
| `unavailable` | It exited. The worker's log says why. |
| The connection closes with no response | A malformed frame, a field the protocol does not have, or an unknown `subscribe` topic. |
| `vendetta` refuses the config | A bad plugin name, an empty `command`, no `command` for a plugin Vendetta does not ship, a manifest key on one it does, two enabled plugins with the same role, or a `host_only` plugin in a person's config. |

## Adding one to Vendetta

- Put the crate in `plugins/<name>`, with a binary named `vendetta-<name>`. Add it to
  `default-members` in `Cargo.toml` unless it needs system libraries.
- Add the name and its manifest to `SHIPPED` in `crates/plugins/src/lib.rs`, so that it needs no
  `command`.
- Install the binary from `install.sh`.
- Have its config reject unknown keys while accepting `command` and `enabled` (and, for
  one Vendetta does not ship, its manifest keys), as
  [the tmux plugin's](../plugins/terminal-tmux/src/main.rs) does.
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
process before it accepts. Rust harnesses implement `Plugin` in
[crates/harness](../crates/harness/src/plugin.rs) and make `main` call `run`, which serves
it and declares it with no argument; `hook` records one observer hook event read on
standard input, `install` installs its hooks and extension files (`vendetta install ID`
runs it for plugin `harness-ID`), and `declare` prints its declaration. Their tests run `conformance::run` over their fixtures, and read their transcripts as the worker does, in process and over a socket, through `testing` (`both_ways!`; `support!` writes a harness's whole test support module). A harness whose
agents' status is their transcript declares `transcript_status` and
`open_transcript_prefix` and gives `status_records`: the worker sends it each agent's
open transcript (`watch`), whole set each time and again after a restart, and the harness
writes the agent's status from the transcript's tail at once, then as it grows. A harness
that declares `completes` gives `complete_command`: the command that answers one prompt
headless and prints the answer as plain text as it is written; narration runs it. One
that declares `talks` gives `talk_command`: a voice call's model process, warm for the
call, that reads turns and writes text and ends as JSON lines (`wire::TalkCommand`); the
voice brain runs it. One
that declares `master` gives `master_command`, its Master launcher (`install::master_command`
writes it and passes the arguments, and the worker's configured program as
`VENDETTA_HARNESS_PROGRAM`, a JSON argv the launcher runs in place of its own name;
`complete_command`'s and `talk_command`'s requests carry it as `program` the same way).
A harness whose sub-agents leave records of their own gives `subagents`: those its
session runs now, read with each progress read (Codex reads its spawned agents' rollouts).
An extension on the interactive bridge lists them live with its `subagents` option instead.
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
   efforts); then only the methods its capabilities promise: launch and resume
   arguments, and for transcripts the record methods and `usage()`.
3. `main` calls `vendetta_harness::run(&Name)`: it serves the socket, declares the
   harness, keeps its heartbeat, exits on a panic, and answers `hook`, `install`, and
   `declare`.
4. Its integration files (hook settings, an extension, a launcher) live in the plugin;
   `install` writes them with `install_extension_file` or merges its hooks, and
   `vendetta install NAME` runs it.
5. To ship it, add `("harness-NAME", HARNESS)` to `SHIPPED` in `crates/plugins/src/lib.rs` and its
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
{"ok":{"text":"...","width":80,"height":24,"cursor_x":0,"cursor_y":0,"cursor_visible":true}}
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

It finishes within `deadline_ms`; past it, the core kills its process group. Its stderr
goes to the caller's. Nothing is retried.

| Method | Params | Answer |
|---|---|---|
| `setup` | `person` | `null`: what the runtime needs once per project, such as Podman's restart unit (never for a person) |
| `image_user` | | `{uid, gid}`, the image's user inside |
| `describe` | | `{os, arch, no_binds?, vm?}`: what its sandboxes run, in Go's names (`linux`, `amd64`, `arm64`); an SSH host answers for itself. A VM runtime adds `no_binds: true` (its `spec.binds` stay empty and the core copies in what it would bind, as for an SSH host, keeping this host's image) and `vm: {available, reason?}` |
| `containers` | `names` | `{NAME: {status, image, labels}}` for those that exist; `status` is `running`, `stopped`, or `busy` |
| `stats` | `running`, `sized` | `{NAME: {cpu?, memory?, memory_limit?, disk?}}`: each running one's CPU in cores busy and memory and its limit in bytes, and each sized one's writable layer in bytes; one it cannot read is left out |
| `create` | `spec` | `null`: makes and starts the container `spec` describes |
| `start`, `stop` | `name` | `null` |
| `remove` | `name`, `force` | `null` |
| `volume_create` | `name`, `labels` | `null` |
| `volume` | `name` | `{labels}`, or `null` when there is none |
| `volume_remove` | `name` | `null` |
| `image` | `reference` | `{id}`, or `null` when there is none |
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
and make `main` call `vendetta_provision::run`. [plugins/provision-docker](../plugins/provision-docker/src/lib.rs)
is Docker and Podman both, here or over SSH (`ssh.rs`); `provision-podman` is its rootless
mode and `provision-ssh` an SSH host's runtime. A sandbox on an SSH host gets no `binds`: the core copies
in what a local one mounts (`exec_command` as root, a tar on stdin) and moves the image
with `save_command` into the host's `load_command`, each layer the host's `images` already
list sent as an empty file of its name, which both runtimes' `load` take from their own.

## Writing a host provisioner

A host provisioner makes whole hosts: a VM with a worker on it that joins your
[coordinator](coordinator.md). It is the same program as a sandbox provisioner, answering
`vendetta-provision-NAME host REQUEST` with the same framing (one JSON request as the
argument, one answer on stdout, `deadline_ms`, nothing retried). A provisioner that makes
no hosts answers `{"error":"not_supported: …"}`.

```json
{"method":"stop","params":{"name":"lab"},"deadline_ms":30000}
```

| Method | Params | Answer |
|---|---|---|
| `describe` | | `{kinds, support: {available, reason?}, max_cpus, max_memory, budget: {used, total, free}}` |
| `hosts` | | `{NAME: {status, cpus, memory, disk, disk_used, image, enrolled}}`, bytes; `status` as `containers` says it |
| `create` | `spec` | `null`: its disks, its seed, and the VM, started |
| `start`, `stop` | `name` | `null` |
| `update` | `name`, `image` | `null`: a new OS disk from `image`, the host's home disk kept |
| `destroy` | `name` | `null`: the VM and all its disks |
| `exec_command` | `name`, `user`, `command`, `terminal` | `{argv}`: a command inside, `root` unless `user` names another |
| `build_command` | `tag`, `context`, `args` | `{argv}`: builds the image a host boots, as the sandbox call's `build_command` builds a sandbox's |

A `spec` is `name` (also the hostname), `image`, `cpus`, `memory`, `disk`, `config` (the
worker's `config.toml`, written inside before its first start), and `enroll`: `url`,
`code`, `worker_name`, and `tags`, which the host's first boot passes to `vendetta
coordinator join` and then deletes. The code is single use; it goes on a disk only the VM
reads, never in an argv, an environment, or a log. Each call carries `[vms]` as
`settings`. A host's image is otherwise handled through the same program's sandbox calls
(`image`, `image_tag`, `pull_command`, `image_remove`): only its build differs.

Rust provisioners implement `Provisioner::host` beside `call`; [crates/provision](../crates/provision/src/host.rs)
holds the wire types.

