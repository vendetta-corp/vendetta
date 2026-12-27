---
title: Architecture
description: The worker, its control socket, terminals, plugins, and clients, and which of them talks to which.
---

Vendetta's processes and the sockets between them.

```text
  Claude Code   Codex   omp   OpenCode   Antigravity CLI
       │   found in the process list; each reports state through
       │   its harness plugin's hook, extension, or Mod
       ▼
  ┌────────────────────────────────────────────────────────────┐
  │ Worker, one per user                                       │
  │ agents, history, teams, alerts; the scheduler beside it    │
  └──────────────────────────┬─────────────────────────────────┘
                             │ control socket (Unix, JSON lines)
       ┌──────────────┬──────┴────────┬──────────────────┐
       ▼              ▼               ▼                  ▼
    Chooser        vendetta CLI    Terminal plugins   Other plugins
    vendetta tui   agent, service  tmux, Kitty        harnesses, provisioners,
       │           schedule, …        ▲               hud, speech, diff, …
       │                              │
       └──── terminal sockets ────────┘               Chat plugins
             panes, screens, input                       │
                                                         ├── telegram, discord
                                                         └── app
                                                             WebSocket /v1, loopback
                                                                │
                                                             web client, iPhone app
```

## The worker

One :term[worker] runs per user. `vendetta notify start` starts it, and everything else connects to it.

- It finds agents among your processes and identifies each by boot, PID, and process start time. A terminal pane is only where an agent shows.
- It reads each agent's state through that provider's harness plugin, which declares how its agents are found, launched, and resumed, and installs what runs inside the provider: hooks for Codex and Antigravity CLI, an extension for omp, a plugin for OpenCode, and a Mod for Claude Code. `vendetta install ID` installs one.
- It keeps history, teams, alerts, and project colours. The journals hold states and metadata, never prompts, messages, or tool arguments.
- It starts every enabled plugin, restarts one that exits, and stops them when it stops.
- It makes every check. A caller asks, and the worker decides.

The :term[scheduler], `vendetta schedule`, is a second process per user. It keeps schedules and their state, and asks the worker to start or prompt an agent when one is due.

The worker, the scheduler, and every plugin exit on a panic or a stuck main loop, so their supervisor restarts them.

## The control socket

The worker serves one Unix stream socket per state directory:

```text
$XDG_RUNTIME_DIR/vendetta/control/<hash>.sock
```

It is mode 0600, and a peer must share the worker's user. Each line is one JSON object: a request, a response, or an event.

```json
{"type":"request","id":1,"method":"list_agents","params":{}}
{"type":"response","id":1,"result":{"agents":[]}}
{"type":"event","seq":4,"event":{"kind":"agents"}}
```

What a caller may do depends on who it is, which the worker reads from the kernel's record of the connection, never from a request field:

| Caller | Who that is |
| --- | --- |
| Any client | Any process of yours. It gets the agent tools: list, read, send, interrupt, create, resume, schedules. |
| A supervised plugin | The exact process the worker started. |
| Not an agent | A process of yours that no agent runs, such as a key binding or a script. It also gets reads, colours, and desktop focus. |
| The owner | A process of yours that is not an agent and runs on a terminal you can see, such as the chooser or a shell. A cron job or a detached pane is not. |

Events say what changed, never the new data. A subscriber rereads through the same methods, so every read passes the same checks. [Control protocol](/building/protocol/) lists every method and event.

`vendetta api schema --json` prints the socket's methods as OpenRPC, and `--app` the app protocol as JSON Schema; both are published at [/schema/control.openrpc.json](/schema/control.openrpc.json) and [/schema/app.schema.json](/schema/app.schema.json).

## Terminals

A :term[terminal] plugin gives Vendetta a terminal or multiplexer: it lists panes, reads and types into them, launches in them, and shows them. tmux and Kitty ship as the plugins `terminal-tmux` and `terminal-kitty`.

A terminal plugin also serves a socket of its own:

```text
$XDG_RUNTIME_DIR/vendetta/terminals/<control socket's name>-NAME.sock
```

The worker and the chooser both connect to terminal sockets. The worker launches and types through them; the chooser draws the pane tree and navigates. Terminals are optional: agents in a plain terminal are still listed, and the worker reaches them through their provider's own channel and signals. [Terminal protocol](/building/terminal-protocol/) is the wire contract.

## Plugins

A :term[plugin] is a separate program on the control socket. Each provider's harness, each sandbox runtime, Telegram, Discord, the apps, the HUD, dictation, speech and voice calls, webhooks, the Overview board, Changes, and the Tailscale and GitHub integrations are all plugins. A plugin can:

- read agents and react to events;
- serve methods the worker, other plugins, the chooser, and agents call;
- put buttons and pages into the apps and the chooser, as data;
- keep schedules of its own;
- register `vendetta` commands;
- take a role: a harness for one provider, a provisioner that makes sandboxes or hosts (Docker, Podman, SSH, a VM, a micro VM), or a job only one plugin holds at a time.

[Plugins](/running/plugins/) lists the ones that ship. [Write a plugin](/building/write-a-plugin/) builds one, and [Plugin reference](/building/plugin-reference/) covers each kind.

## Clients

Every client goes through the worker, so the terminal, the apps, and the bots follow the same rules.

| Client | Connects to |
| --- | --- |
| The chooser, `vendetta tui` | The control socket, and the terminals' sockets for panes |
| `vendetta agent`, `vendetta schedule`, `vendetta service` | The control socket |
| A Master or manager agent | The control socket, through `vendetta agent` |
| Telegram and Discord | The `telegram` and `discord` plugins, which call those services' bot APIs |
| The web client and the iPhone app | The `app` plugin |

## The app transport

The app plugin serves one WebSocket endpoint, `/v1`, on a loopback address (`127.0.0.1:8743` unless `[plugins.app] listen` says otherwise). The web client is a program of its own, `vendetta-web`, on `127.0.0.1:8742`: it serves the page, which connects to this endpoint from its own address. A browser that opens the endpoint itself is led there.

Nothing listens beyond loopback until you publish the port, with the Tailscale plugin or a reverse proxy of your own. Each device pairs once with a single-use code and then signs in with its token.

The apps hold no logic of their own about agents. The app plugin turns the worker's state into chats, messages, and events, and both apps share one Rust library for what they do with them. [App protocol](/building/app-protocol/) is the contract; [Write a client](/building/write-a-client/) starts one.

## Beyond one worker

- **People.** A person you add gets a Vendetta of their own on your host: their own worker, plugins, chats, and Master, with their agents in sandboxes.
- **Sandboxes.** A sandbox runs a project's agents on a private clone, in a container or a VM, on this host or an SSH host. It links back to the worker over a socket and changes nothing above. See [Sandboxes](/running/sandboxes/).
- **Hosts.** A coordinator, the same binary with its own config and state, links the workers of several hosts: each keeps one connection to it, and it routes calls for another worker's agents, holds the state they share (projects, schedules, teams, leases), and serves the apps for all of them. A worker that loses it keeps serving its own agents. `vendetta host` makes a host as a VM whose worker joins it. See [Coordinator](/running/coordinator/) and [Hosts](/running/hosts/).

## Where the code is

| Path | Holds |
| --- | --- |
| `src/` | The `vendetta` binary: worker, scheduler, coordinator, and CLI |
| `apps/tui` | The chooser |
| `crates/protocol` | Wire types and the blocking client |
| `crates/plugins` | `[plugins.NAME]` tables, the shipped plugins' manifests, and their supervision |
| `crates/harness` | The contract between the worker and a harness, and the SDK each harness plugin implements |
| `crates/terminal`, `crates/tmux` | What a terminal plugin provides, and tmux as one |
| `crates/provision`, `crates/vm` | What a provisioner provides, and what both VM provisioners share |
| `crates/scheduler`, `crates/schedule` | Scheduling, and schedules as clients see them |
| `crates/chat-router`, `crates/link` | Routing between agents and one chat platform; the byte streams between ends |
| `crates/secrets`, `crates/secret-exec` | Secrets from your password manager, and what `vendetta secret exec` runs |
| `crates/forge`, `crates/http` | Issues and pull requests across forges; the strict client for writes |
| `crates/transcription`, `crates/voice`, `crates/dictation`, `crates/media` | Speech to text, reading aloud, dictation, media files |
| `crates/ui-common`, `crates/hyprland-ui` | What the worker, chooser, and plugins draw alike; the Hyprland frontends |
| `crates/app-wire`, `crates/kit` | The app transport's types, and the logic both apps share |
| `plugins/` | One binary per plugin; a harness plugin's `integrations/` holds what runs inside its provider |
| `integrations/` | The agent skills, the Master's launchers and prompts, and service units |
| `web/`, `ios/` | The apps |
| `docs/`, `website/` | User docs, and these sites |
| `tests/` | Integration tests, and `map.toml`, which says which checks a change needs |
