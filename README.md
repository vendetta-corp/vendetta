<p align="center">
  <img src="docs/images/logo.svg" width="98" height="64" alt="Vendetta">
</p>

<h1 align="center">Vendetta</h1>

<p align="center">
  <strong>See every coding agent you run. Answer the one that needs you, from anywhere.</strong>
</p>

<p align="center">
  <a href="LICENSE"><img alt="AGPL-3.0 license" src="https://img.shields.io/badge/license-AGPL--3.0-222"></a>
  <img alt="Written in Rust" src="https://img.shields.io/badge/core-Rust-222">
  <img alt="Linux and macOS" src="https://img.shields.io/badge/runs_on-Linux_%7C_macOS-222">
  <img alt="Terminal, web, iPhone, Telegram, Discord" src="https://img.shields.io/badge/clients-terminal_%7C_web_%7C_iPhone_%7C_Telegram_%7C_Discord-222">
</p>

<p align="center">
  <a href="#quickstart"><strong>Quickstart</strong></a> ·
  <a href="#what-you-get"><strong>What you get</strong></a> ·
  <a href="#how-it-works"><strong>How it works</strong></a> ·
  <a href="#safety"><strong>Safety</strong></a> ·
  <a href="#documentation"><strong>Docs</strong></a> ·
  <a href="#faq"><strong>FAQ</strong></a>
</p>

![The overview dashboard in the web client: agents in lanes by what they need, with questions and approvals answered on their cards](docs/images/web-dashboard.png)

Vendetta finds the Claude Code, Codex, omp, OpenCode, Gemini CLI, and Aider sessions on
your machine, whether they run in tmux or a plain terminal. It shows which are working
and which are waiting, and jumps to any of them with one key. From there you can restore
ended conversations, schedule prompts, and take the whole thing with you: every agent
is also a chat in a browser, on your iPhone, or in Telegram and Discord.

Your agents keep running on your machine, in their own terminals, with their own UIs.
Vendetta never replaces them.

The command is `vendetta`, or `vt` for short.

## Why

| Without Vendetta | With Vendetta |
| --- | --- |
| You cycle through panes looking for the agent that stopped to ask something. | One key shows every agent's state, and one more jumps to it. |
| An agent sits on a question for an hour because you stepped away. | The question reaches your phone as buttons, and your answer goes to that exact process. |
| Agents start other agents, and you lose track of what came from where. | The overview draws each project as a frame, with a line from every agent to the ones it launched. |
| Resuming means digging up session IDs and the right directory. | Ended conversations stay listed, and Enter restores the exact one in a new pane. |
| Cron pipes prompts into panes and hopes. | Schedules record every run, and a failed or uncertain one stops until you check it. |

## Works with

| Provider | Live state from | Replies in chat | Questions as buttons | Start and resume |
| --- | --- | --- | --- | --- |
| [Claude Code](https://code.claude.com) 2.1.296+ | Native Mod | From its transcript | Yes | Yes |
| [Codex](https://github.com/openai/codex) | Hooks, or its rollout files | From its transcript | No | Yes |
| [omp](https://omp.sh) | Extension | From its transcript | Yes | Yes |
| [OpenCode](https://opencode.ai) | Plugin | Terminal snapshot | Yes | Yes |
| [Gemini CLI](https://github.com/google-gemini/gemini-cli) | Hooks | Terminal snapshot | No | Listed when you start it |
| [Aider](https://aider.chat) 0.86.2 | The `vendetta-aider` launcher | Terminal snapshot | No | Listed when you start it |

## What you get

### A chooser in your terminal

Press Alt+s in tmux, or run `vendetta tui` anywhere. Your projects are on the left with how
many agents each has waiting, working, ready, and exited, and the selected project's
agents, tabs, and panes beneath them; Enter goes into them. On the right are activity
history, with exited conversations ready to restore, and a preview of the selected
agent's terminal, which you can also type into. The panels can go anywhere, or keep
every project in one tree. Every row has a jump hint and every key can be rebound.

![The chooser: projects on the left with the selected project's agents beneath them, activity history top right, and a live preview below it](docs/images/chooser.png)

<img align="right" width="300" src="docs/images/compact.png" alt="The chooser in compact mode at phone size: one project's agents with history below">

Below 100 columns it drops to a compact layout that works over SSH from a phone, down to
20×6.

[Keys and details](docs/chooser.md)

<br clear="right">

### Everything running, by what it needs from you

Press Alt+w. Your agents show in lanes: what needs you, what works, what is ready, and
what ended today, with the next scheduled runs and today's tasks along the bottom.
Answer a question or an approval on its card, or press Enter to go to its pane. The web
and iPhone apps show the same dashboard.

![The overview dashboard in the web client](docs/images/web-dashboard.png)

[The overview](docs/overview.md)

### Your agents as chats, on the web and iPhone

Each agent is a chat with its live state and replies as they stream. You get questions as
cards, voice notes, the agent's photos, videos, and audio files (mark places and moments on them
with notes the agent gets, typed or spoken, and suggest changes to a video's narration and
on-screen text tracks), read-aloud, a queue for after the agent's turn, your tasks, and your schedules. A prompt the agent got anywhere else shows there too. Agents can
answer with interactive pages that open inside the chat, sound alerts and timers on
your devices, and show what they are doing on the iPhone's lock screen as Live Activities.

![The web client: a transcript of a running agent with its working line and the chat list](docs/images/web-chat.png)

<p align="center">
  <img src="docs/images/ios-list.png" width="240" alt="iPhone chat list with Master, projects, and agent states">
  <img src="docs/images/ios-chat.png" width="240" alt="iPhone chat with an agent's responses and its working bar">
  <img src="docs/images/ios-question.png" width="240" alt="iPhone question card with a recommended option">
</p>

Both talk to one private WebSocket that you publish yourself, for example on your
tailnet, and pair each device once. [The apps](docs/apps.md)

Someone else in the house can have their own, Master included, their agents in
containers: `vendetta instance add NAME`. [People](docs/instances.md)

### Telegram and Discord

Each conversation gets its own topic or channel. Replies arrive formatted, with progress
edited into one message, questions as buttons, and photos and voice notes as prompts. An
exited conversation's topic stays, and your next message there restores it. Only the
configured owner can send input. [Messaging](docs/messaging.md)

### A desktop HUD and agents in your tmux tabs

Cards over your windows list agents, notifications, your to-dos, and anything a program
of yours prints, without ever taking the keyboard. It runs on Hyprland, and the macOS app
draws it there. Tab labels put each agent's status in the tmux status bar, over SSH too.

<p align="center">
  <img src="docs/images/hud.png" width="360" alt="The desktop HUD: agent and notification cards">
</p>

![A tmux status bar with agent titles and status icons in its tabs](docs/images/tabs.png)

[Panels and tabs](docs/hud.md)

### Schedules and tasks

Send a prompt on a cron schedule, once at a set time, or when a [webhook](docs/webhooks.md)
calls, to a new agent, the same agent each time, or an existing conversation, with no
crontab involved. Personal tasks live in the same screens when a plugin serves them,
such as the optional Personal Hub. [Scheduling](docs/scheduling.md) · [Tasks](docs/tasks.md)

![The web client's schedules: a schedule's timing, agent, prompt, and run history](docs/images/web-schedules.png)

### A Master agent

`vendetta agent` lets one trusted agent list the others, read them, assign them work,
answer their questions, start and resume them, and, with `vendetta schedule`, manage
schedules. It has no shell, keystroke, or approval command. Talk to the Master from any
client, by voice too. A **manager** is a Master for one project: select agents in the
chooser, the web client, or the app and start one over them, and they show beneath it.
[Master and agent control](docs/master.md)

### Dictation

Press a shortcut and talk, and the transcript goes to the agent in the window you were
in, or gets pasted where there is none. A dictation that fails is kept to send again.
It ships with a Hyprland frontend and [a macOS app](plugins/dictation-macos/README.md).
[Voice](docs/voice.md)

### Notifications

Alerts when an agent finishes, asks, needs approval, or fails, in the HUD, on your
desktop, or on your phone through [ntfy](https://ntfy.sh).
[Notifications](docs/notifications.md)

### Project machines

Run a project's agents in a Docker or Podman container on a private clone, with every
surface above unchanged. [Machines](docs/machines.md)

## Is it for you?

**Vendetta fits if** you run several coding agents at once, you live in a terminal, you
want to answer them away from your desk, and you want it all on your own machine.

**It isn't:**

- **A coding agent.** It brings none of its own. You bring the providers and their logins.
- **A hosted service.** There is no account or cloud. What leaves your machine is what you
  turn on: a messaging bot, a transcription provider, a push service.
- **A sandbox.** Agents run with your privileges. See [Safety](#safety).
- **A replacement for your agents' UIs.** Their terminals stay as they are, and tool
  approvals stay in them.

## Quickstart

You need Linux or macOS and a [Rust toolchain](https://rustup.rs). tmux is optional, and
the Linux build needs a few [development libraries](docs/install.md).

```sh
git clone https://github.com/vendetta-corp/vendetta.git
cd vendetta
bash install.sh
vendetta notify start   # the worker everything talks to
```

`install.sh` installs the binaries into `~/.local/bin` (put that on your `PATH`), with
`vt` as a short name for `vendetta`, and hooks up each provider it finds without touching
your other settings. Restart any agents that are already running.

**Open the chooser** by running `vendetta tui`, or with Alt+s in tmux, which the worker binds
for you. For the other shortcuts, Kitty, or both together, see [Terminals](docs/terminals.md).

**Connect your phone or browser** by publishing the app port privately and pairing a
device:

```toml
# ~/.config/vendetta/config.toml
[plugins.app]
public_url = "wss://workstation.your-tailnet.ts.net:8743/v1"
```

```sh
vendetta notify stop && vendetta notify start
tailscale serve --bg --https=8743 http://127.0.0.1:8743
vendetta app pair
```

Then open `https://workstation.your-tailnet.ts.net:8743/` and enter the server and code.
`[plugins.tailscale]` serves it for you, and at `https://vendetta.your-tailnet.ts.net/`
once that name is approved ([plugins](docs/plugins.md#tailscale)).
There is no App Store build of the iPhone app yet;
[build it yourself](docs/apps.md#ios-app) on a Mac.

**Telegram and Discord** take a bot token and your user ID.
[Set them up](docs/messaging.md#telegram-setup).

## How it works

```text
  Claude Code   Codex   omp   OpenCode   Gemini   Aider
       │          found through /proc, reporting through
       │          their own hooks, extensions, and Mods
       ▼
  ┌──────────────────────────────────────────────────┐
  │ Worker, one per user                             │
  │ agents, history, schedules, project colours      │
  └───┬───────────────────┬───────────────────┬──────┘
      │ private control socket                │
      ▼                   ▼                   ▼
  Chooser            Plugins it supervises    Master
  and overview       messaging ── Telegram    an agent you trust,
  in your terminal   │            Discord     through vendetta agent
                     │            web, iPhone
                     tmux, Kitty, hud, dictation
```

- Agents are identified by process, not by pane: boot, PID, and start time. A reused PID
  never inherits another agent's state, and a tmux pane is only where an agent shows.
- tmux is optional and stays yours. Managed agents get a pinned **Agents** tab in their
  project, on your normal server, and your own windows are left alone.
- Every client uses the same worker methods, so the terminal, the apps, and the bots
  follow the same rules. Plugins are separate programs on that same socket, so you can
  [write your own](docs/plugins.md) in any language.

## Safety

- **Approvals are yours alone.** A Claude Code session's permission dialog shows Allow
  once and Deny in the iPhone and web apps, and you answer it there or at the terminal.
  Telegram, Discord, agents, the Master, and schedules never answer one.
- **Agents Vendetta starts ask for approval.** Each provider uses its own approval
  mode, and Codex keeps its sandbox. Agents in a [machine](docs/machines.md) run without
  prompts, inside their container. To run host agents without asking (YOLO), set
  [their arguments](docs/agents.md#launch-arguments). Agents you start by hand keep
  their own settings.
- **Nothing uncertain is repeated.** If a prompt, launch, or deletion may or may not have
  happened, Vendetta says so and leaves it. A failed schedule stays stopped until you check.
- **Input goes to one exact process.** Each is pinned and revalidated, so a stale button
  can't reach a replacement agent. Terminal output is treated as untrusted.
- **Nothing listens on the network by default.** The app port is on loopback until you
  publish it, every connection needs a paired device, and only the owner you configure
  can talk to the bots. Bot chats are not end-to-end encrypted.
- **History holds no conversations.** Journals keep states and metadata, never prompts,
  messages, or tool arguments.

## Documentation

| | |
| --- | --- |
| [Install](docs/install.md) | Requirements, provider integrations, upgrading, macOS, tmux setup |
| [The chooser](docs/chooser.md) | Status icons, keys, preview, compact layout, agents outside tmux, history, auto-delete |
| [Overview](docs/overview.md) | The dashboard of lanes, its keys, and the plugins' pages |
| [Managed agents](docs/agents.md) | The Agents tab, launch arguments, the idle timeout |
| [iOS and web apps](docs/apps.md) | Pages, alerts and timers, connecting, the protocol |
| [Telegram and Discord](docs/messaging.md) | Setup, commands, stopping and deleting, uncertain operations |
| [Panels and tabs](docs/hud.md) | Desktop HUD, Kitty HUD, tmux tab labels, [custom sections](docs/hud-sections.md) |
| [Notifications](docs/notifications.md) | HUD, desktop, and ntfy alerts, running the worker |
| [Scheduling](docs/scheduling.md) | Cron and one-time prompts, targets, failures |
| [Project file](docs/project-file.md) | `vendetta.toml`: always-running agents, teams, and schedules per project |
| [Webhooks](docs/webhooks.md) | URLs that run a schedule, their secrets, exposing them |
| [Master and agent control](docs/master.md) | `vendetta agent` and running a Master |
| [Transcription and dictation](docs/voice.md) | Speech providers and desktop dictation |
| [Tasks](docs/tasks.md) | Personal Hub and the task screens |
| [Configuration](docs/configuration.md) | Settings, shortcuts, how status is detected |
| [Plugins](docs/plugins.md) | The plugins that ship, turning one on, writing your own |
| [Plugin protocol](docs/protocol.md) · [App protocol](docs/app-protocol.md) | Building on the worker and the app endpoint |

## FAQ

**Do I need tmux?**
No. Agents in any terminal are listed and can be messaged, stopped, and scheduled, and
Claude Code, omp, and OpenCode take prompts natively. tmux adds pane navigation, live
terminal previews, and managed agents, and Codex, Gemini, and Aider need it for remote
prompts. [Without a host](docs/chooser.md#without-a-host)

**What leaves my machine?**
Nothing, until you turn something on. Telegram and Discord see what those chats show, a
transcription provider gets your voice notes, and ntfy and push get alert text. The apps
connect to your own machine.

**An agent shows as unknown. Why?**
Its integration isn't loaded. Install it, and restart the agent or trust its hooks.
[Provider integrations](docs/install.md#provider-integrations)

**Can I approve a tool call from my phone?**
For Claude Code, yes, in the iPhone or web app: the chat shows a card with the command
or edit and why Claude asks, with Allow once and Deny. Other providers, and a subagent's dialog, you approve at the terminal, which the
chooser can reach over SSH.

**Does a Master agent have to run?**
No. It is optional, and nothing else depends on it.

**What happens if I message an agent while it's working?**
It gets your message as a normal prompt, the same as typing it. Vendetta doesn't interrupt
the turn, and a refused message is never replayed later.

## Development

See [AGENTS.md](AGENTS.md) for the map and the rules every change keeps; it points to each
area's rules and tests. `python3 tests/run.py --changed` lists the checks a change needs.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
bun install --frozen-lockfile --ignore-scripts
bun test tests/omp.test.ts tests/opencode.test.ts
cargo build --profile itest --locked   # what the integration tests run
python3 tests/tmux_smoke.py      # and the other tests/tmux_*.py suites
python3 tests/hostless_control.py # agents in a plain terminal, no tmux server
python3 tests/page_template.py   # the pages skill's starter, in headless Chrome
(cd web && bun install && bun run check && bun run test && bun run e2e)
ios/scripts/kit-test.sh           # VendettaKit on Linux
UPDATE_WIRE=1 cargo test -p vendetta-app-wire wire_types    # regenerate client types
UPDATE_WIRE=1 cargo test -p vendetta-app fixtures     # and fixtures
```

The terminal tests run on isolated tmux servers and state directories with synthetic
model and Bot API endpoints, so they never touch your sessions or agents. For the web
client, `bun mock/server.ts` and `bunx vite` run it against a scripted endpoint;
`MOCK_DEMO=1 MOCK_QUIET=1` gives the demo world in these screenshots.

Integration references: [Codex hooks](https://learn.chatgpt.com/docs/hooks),
[omp extensions](https://github.com/can1357/oh-my-pi/blob/main/docs/extensions.md),
[Claude Code](https://code.claude.com/docs),
[OpenCode plugins](https://opencode.ai/docs/plugins/),
[tmux](https://man.openbsd.org/tmux).

## License

[AGPL-3.0](LICENSE). Running a modified Vendetta as a network service means
publishing its source under the same license. For a commercial license without
that requirement, contact the author.
