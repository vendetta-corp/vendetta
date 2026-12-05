<p align="center">
  <img src="docs/images/logo.svg" width="98" height="64" alt="Vendetta">
</p>

<h1 align="center">Vendetta</h1>

<p align="center">
  <strong>Remote control for the agents on your computer</strong>
</p>

<p align="center">
  <a href="LICENSE"><img alt="AGPL-3.0 license" src="https://img.shields.io/badge/license-AGPL--3.0-222"></a>
  <img alt="Written in Rust" src="https://img.shields.io/badge/core-Rust-222">
  <img alt="Linux and macOS" src="https://img.shields.io/badge/runs_on-Linux_%7C_macOS-222">
  <img alt="Terminal, web, iPhone, Telegram, Discord" src="https://img.shields.io/badge/clients-terminal_%7C_web_%7C_iPhone_%7C_Telegram_%7C_Discord-222">
</p>

<p align="center">
  <a href="https://vendetta.sh"><strong>Website</strong></a> ·
  <a href="https://vendetta.sh/tour"><strong>Tour, 90 seconds</strong></a> ·
  <a href="https://docs.vendetta.sh"><strong>Docs</strong></a> ·
  <a href="#quickstart"><strong>Quickstart</strong></a> ·
  <a href="#what-you-get"><strong>What you get</strong></a> ·
  <a href="#safety"><strong>Safety</strong></a> ·
  <a href="#faq"><strong>FAQ</strong></a>
</p>

[![One conversation on three screens: an agent's question in the terminal, on an iPhone, and in the browser](docs/images/readme/one-conversation.jpg)](https://vendetta.sh/tour)

Vendetta finds the Claude Code, Codex, omp, OpenCode, and Gemini CLI sessions on
your host, whether they run in tmux or a plain terminal, and gives each one a chat on
your phone. Answer its question, approve a command, or start new work from wherever you
are. At your desk, one key shows which agents are working and which are waiting, and
jumps to any of them.

Your agents keep running on your host, in their own terminals, with their own UIs.
Vendetta never replaces them. Add the people you live or work with, and share a project
with them.

The command is `vendetta`, or `vt` for short.

## Use cases

| | |
| --- | --- |
| [Developers](https://vendetta.sh/developers) | Eight agents across four projects. See which one is waiting and answer it from the train. [Guide](https://docs.vendetta.sh/guides/several-agents/) |
| [Founders](https://vendetta.sh/founders) | Give each part of the company a lead agent with a team under it, and get one report on Monday. [Guide](https://docs.vendetta.sh/guides/leads-and-teams/) |
| [Friends](https://vendetta.sh/friends) | Share a project with two friends. Each of you prompts the same agents from your own phone. [Guide](https://docs.vendetta.sh/guides/share-with-a-friend/) |
| [Families](https://vendetta.sh/families) | A grocery list that an agent keeps, on both your phones. [Guide](https://docs.vendetta.sh/guides/family-list/) |
| [Video review](https://vendetta.sh/video) | An agent edits the video. You mark the frame that's wrong from your phone. [Guide](https://docs.vendetta.sh/guides/review-video/) |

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

Each is a harness plugin that ships with Vendetta. Another agent program is one more
plugin: [Writing a harness](https://docs.vendetta.sh/running/plugins/#writing-a-harness).

## What you get

Every feature, with clips: [vendetta.sh/features](https://vendetta.sh/features).

### Agents by what they need from you

Open the overview in the terminal or the apps. Your agents show in lanes: what needs
you, what works, what is ready, and what ended today, with the next scheduled runs and
today's tasks along the bottom. Answer a question or an approval on its card, or press
Enter to go to its pane.

![The overview in the web client: agents in lanes by what they need, with a question answered on its card](docs/images/readme/overview.png)

[The overview](https://docs.vendetta.sh/using/overview/)

### Questions and approvals as cards

When Claude Code, omp, or OpenCode asks you something, the question shows on your phone
as a card with its options. Tap one or type your own answer. It goes to that exact
process. Claude Code's permission prompts arrive the same way: you see the command and
why Claude wants to run it, then choose Allow once or Deny.

<p align="center">
  <img src="docs/images/readme/iphone-screen-iphone.png" width="240" alt="iPhone chat list: projects, agent states, and the question an agent is waiting on">
  <img src="docs/images/readme/iphone-question-buttons.png" width="240" alt="iPhone question card with a recommended option">
  <img src="docs/images/readme/iphone-approval.png" width="240" alt="iPhone approval card with the command, Allow once, and Deny">
</p>

The web client and the iPhone app talk to one private WebSocket that you publish
yourself, for example on your tailnet, and pair each device once. A prompt the agent got
anywhere else shows there too. [The apps](https://docs.vendetta.sh/using/apps/)

### Talk, listen, and mark the frame

Hold the mic and say what you want; the transcript sits under your voice note. Tap
Listen on any reply to hear it read aloud, or use voice mode for a hands-free
conversation. With voice calls set up, you talk an agent's work over in real time, and
the call sends it work only when you say so. When an agent sends a video, a photo, or an audio file, mark the frame,
the region, or the moment that's wrong, with a typed or spoken note, and change a line
of a video's narration to your exact words. Above the message box, a line shows the
command the agent is running and the step it's on.

<p align="center">
  <img src="docs/images/readme/iphone-voice-note.png" width="240" alt="iPhone chat with a voice note and its transcript">
  <img src="docs/images/readme/iphone-marks-video.png" width="240" alt="Marks on a video: a boxed frame and a marked segment, each with a note">
  <img src="docs/images/readme/iphone-working-line.png" width="240" alt="The working line above the message box, with the agent's current step">
</p>

[Voice](https://docs.vendetta.sh/using/voice/) · [Marks](https://docs.vendetta.sh/using/marks/) · [Progress](https://docs.vendetta.sh/using/progress/)

### A chooser in your terminal

Run `vendetta tui` anywhere, or bind a key to it in tmux, such as Alt+s. Your projects are
on the left with how many agents each has waiting, working, ready, and exited, and the
selected project's agents, tabs, and panes beneath them; Enter goes into them. On the
right are activity history, with exited conversations ready to restore, and a preview of
the selected agent's terminal, which you can also type into. Every row has a jump hint
and every key can be rebound.

![The chooser: projects on the left with the selected project's agents beneath them, activity history top right, and a live preview below it](docs/images/readme/chooser.png)

<img align="right" width="300" src="docs/images/readme/chooser-compact.jpg" alt="The chooser in compact mode at phone size: one project's agents with history below">

Below 100 columns it drops to a compact layout that works over SSH from a phone, down to
20×6.

[Keys and details](https://docs.vendetta.sh/using/chooser/)

<br clear="right">

### Agents that lead agents

The Master is an agent you trust to list the others, read their replies, give them work,
and answer their questions, through `vendetta agent`. It has no shell and never answers
an approval. It lives in Chats, the project Vendetta keeps for itself, where every agent
you start without a project goes too, each in a folder of its own. A manager does the
same for one project, with its team beneath it. A project is a repository, with its
checkouts on this host and in your sandboxes in one list; a new agent starts on the place
you pick. A `vendetta.toml` on its default branch declares always-running agents, teams,
and schedules, each on the place its `on` asks for, and nothing in it runs until you trust
it.

![The overview of a company project: a chief of staff, three leads, and their agents](docs/images/readme/teams.png)

[Master and agent control](https://docs.vendetta.sh/using/master/) · [Projects and places](https://docs.vendetta.sh/using/projects/) · [Project file](https://docs.vendetta.sh/running/project-file/)

### People and shared projects

Someone you live or work with can have a Vendetta of their own on your host, with
their own chats and Master, and their agents in sandboxes: `vendetta people add NAME`.
Share a project and you both prompt its agents, each from your own phone. Every message
says who sent it. Stopping and deleting stay with you. One Sharing list, on everyone, a
person, or a project, says what goes with them: your Claude and git logins, voice, and
your skills, MCP servers, and passwords one by one. Their app starts in Simple mode:
their chats by project, and one switch in Settings for the rest.

<p align="center">
  <img src="docs/images/readme/iphone-share-project.png" width="240" alt="Sharing a project with a person from the iPhone app">
  <img src="docs/images/readme/iphone-simple-mode.png" width="240" alt="The chat list in Simple mode">
</p>

[People](https://docs.vendetta.sh/running/people/) · [Simple and Advanced](https://docs.vendetta.sh/using/simple-advanced/) · [Sandboxes](https://docs.vendetta.sh/running/sandboxes/)

### Several hosts

A project's sandbox can run on another host you reach over SSH, which needs only
Docker or Podman. To link hosts that each run Vendetta, set up a coordinator on one
that stays on and join the others with a one-time code: every worker, the apps, and the
bots then list and control the agents of all of them, a new agent picks the host it
runs on, and one `vendetta coordinator rollout` updates them together. Run the Claude
and git proxies beside the coordinator, and no other host needs a login of its own.
When the coordinator is down, each host keeps its agents and the apps connect to one
directly. A joined host can make more hosts as VMs or micro VMs, each joining by itself,
and a sandbox can run in a VM of its own instead of a container.

[Coordinator](https://docs.vendetta.sh/running/coordinator/) · [Hosts as VMs](https://docs.vendetta.sh/running/hosts/) · [Sandboxes on another host](https://docs.vendetta.sh/running/sandboxes/#on-another-host)

### Schedules, webhooks, and changes

Send a prompt on a cron schedule, once at a set time, or when a
[webhook](https://docs.vendetta.sh/using/webhooks/) calls, to a new agent, the same agent each time, or an
existing conversation. Every run is recorded, and a failed one stops until you look.
Committed work shows as a change you read as a diff; mark a line and the agent gets your
comment. [Scheduling](https://docs.vendetta.sh/using/scheduling/) · [Changes](https://docs.vendetta.sh/using/changes/) · [Tasks](https://docs.vendetta.sh/using/tasks/)

![The web client's schedules: a schedule's timing, agent, prompt, and run history](docs/images/readme/schedules.png)

### Telegram and Discord

Each conversation gets its own topic or channel. Replies arrive formatted, with progress
edited into one message, questions as buttons, and photos and voice notes as prompts. An
exited conversation's topic stays, and your next message there restores it. Only the
configured owner can send input. [Messaging](https://docs.vendetta.sh/using/messaging/)

### A desktop HUD, tmux tabs, dictation, and alerts

Cards over your windows list agents, notifications, your to-dos, and anything a program
of yours prints, without ever taking the keyboard. It runs on Hyprland, and the macOS app
draws it there. Tab labels put each agent's status in the tmux status bar, over SSH too.
Press a shortcut and talk, and the words go to the agent in the window you were in.
Agents can sound alerts and timers on your devices, and you hear when one finishes,
asks, or fails, on your desktop or through [ntfy](https://ntfy.sh).

<p align="center">
  <img src="docs/images/readme/hud.png" width="360" alt="The desktop HUD: agents, to-dos, and notification cards">
</p>

![A tmux status bar with agent titles and status icons in its tabs](docs/images/readme/tab-labels.jpg)

[HUD and tabs](https://docs.vendetta.sh/using/hud/) · [Voice and dictation](https://docs.vendetta.sh/using/voice/) · [Notifications](https://docs.vendetta.sh/using/notifications/)

### Pages and apps

Agents answer with a page when it reads better than text: a comparison, a plan with
choices, a checklist or training log you fill in and send back from the chat. Before
writing one, they look in the marketplace for an app, such as the gym log, and fill it
with today's session. Every app in use is on one Apps screen; add other people's sources
or publish your own. [Marketplace](https://docs.vendetta.sh/using/marketplace/)

### Plugins

Telegram and Discord, the HUD, dictation, tmux and Kitty, webhooks, and the overview are
each a separate program that Vendetta starts and keeps running. A plugin of yours uses
the same socket, in any language, and can add a page or a button to the apps.
`vendetta plugin install OWNER/REPO` installs one someone published, after showing you what
it asks for; [vendetta.sh/plugins](https://vendetta.sh/plugins) lists them.
[Write a plugin](https://docs.vendetta.sh/building/write-a-plugin/)

## Is it for you?

**Vendetta fits if** you run several coding agents at once, you want to answer them away
from your desk, and you want it all on your own host.

**It isn't:**

- **A coding agent.** It brings none of its own. You bring the providers and their logins.
- **A hosted service.** There is no account or cloud. What leaves your host is what you
  turn on: a messaging bot, a transcription provider, a push service. A hosted version is
  planned; today you run it yourself.
- **A sandbox for every agent.** Agents on your host run as you, unsandboxed; a sandbox
  project's agents run in its sandbox. See [Safety](#safety).
- **A replacement for your agents' UIs.** Their terminals stay as they are.

## Quickstart

You need Linux or macOS and a [Rust toolchain](https://rustup.rs). tmux is optional, and
the Linux build needs a few [development libraries](https://docs.vendetta.sh/start/install/).

```sh
git clone https://github.com/vendetta-sh/vendetta.git
cd vendetta
bash install.sh
vendetta notify start   # the worker everything talks to
```

`install.sh` installs the binaries into `~/.local/bin` (put that on your `PATH`), with
`vt` as a short name for `vendetta`, and hooks up each provider it finds without touching
your other settings. Restart any agents that are already running.

**Open the chooser** by running `vendetta tui`. To open it with a key in tmux or Kitty,
see [Terminals](https://docs.vendetta.sh/running/terminals/).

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

Scan the QR code in the iPhone app, or open `https://workstation.your-tailnet.ts.net:8743/`
and enter the server and code. The iPhone app is on TestFlight:
[get it from the install page](https://vendetta.sh/install). [Connect](https://docs.vendetta.sh/start/connect/)

**Telegram and Discord** take a bot token and your user ID.
[Set them up](https://docs.vendetta.sh/using/messaging/).

## How it works

```text
  Claude Code   Codex   omp   OpenCode   Gemini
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
  [write your own](https://docs.vendetta.sh/building/write-a-plugin/) in any language.

## Safety

- **Approvals are yours alone.** A Claude Code session's permission dialog shows Allow
  once and Deny in the iPhone and web apps, and you answer it there or at the terminal.
  Claude's own prompts, such as its model switch after a flagged message, come there
  as a question card. Telegram, Discord, agents, the Master, and schedules never
  answer either.
- **Agents Vendetta starts ask for approval.** Each provider uses its own approval
  mode, and Codex's sandbox stays on. Agents in a [sandbox](https://docs.vendetta.sh/running/sandboxes/) run without
  prompts, inside it. To run host agents without asking (YOLO), set
  [their arguments](https://docs.vendetta.sh/using/agents/#launch-arguments). Agents you start by hand keep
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

Everything is at [docs.vendetta.sh](https://docs.vendetta.sh).

| | |
| --- | --- |
| [Start](https://docs.vendetta.sh/start/what-it-is/) | What it is, [install](https://docs.vendetta.sh/start/install/), [connect a phone](https://docs.vendetta.sh/start/connect/), [your first agent](https://docs.vendetta.sh/start/first-agent/) |
| [Guides](https://docs.vendetta.sh/guides/several-agents/) | Several agents from your phone, leads and teams, sharing with a friend, a family list, reviewing a video |
| [Using it](https://docs.vendetta.sh/using/chooser/) | The chooser, overview, apps, [marketplace](https://docs.vendetta.sh/using/marketplace/), voice, marks, schedules, changes, messaging, the HUD |
| [Running it](https://docs.vendetta.sh/running/configuration/) | Configuration, [plugins](https://docs.vendetta.sh/running/plugins/), people, sandboxes, [security](https://docs.vendetta.sh/running/security/), [troubleshooting](https://docs.vendetta.sh/running/troubleshooting/) |
| [Building on it](https://docs.vendetta.sh/building/architecture/) | [Write a plugin](https://docs.vendetta.sh/building/write-a-plugin/), [plugin pages](https://docs.vendetta.sh/building/plugin-ui/), the [plugin](https://docs.vendetta.sh/building/protocol/) and [app](https://docs.vendetta.sh/building/app-protocol/) protocols |

## FAQ

**Do I need tmux?**
No. Agents in any terminal are listed and can be messaged, stopped, and scheduled, and
Claude Code, omp, and OpenCode take prompts natively. tmux adds pane navigation, live
terminal previews, and managed agents, and Codex and Gemini need it for remote
prompts. [Without a terminal](https://docs.vendetta.sh/using/chooser/#without-a-terminal)

**What leaves my host?**
Nothing, until you turn something on. Telegram and Discord see what those chats show, a
transcription provider gets your voice notes, ElevenLabs hears voice calls, and ntfy and
push get alert text. The apps
connect to your own host.

**An agent shows as unknown. Why?**
Its integration isn't loaded. Install it, and restart the agent or trust its hooks.
[Provider integrations](https://docs.vendetta.sh/start/install/#provider-integrations)

**Can I approve a tool call from my phone?**
For Claude Code, yes, in the iPhone or web app: the chat shows a card with the command
or edit and why Claude asks, with Allow once and Deny. Other providers, and a subagent's dialog, you approve at the terminal, which the
chooser can reach over SSH.

**Does a Master agent have to run?**
No. It is optional, and nothing else depends on it.

**What happens if I message an agent while it's working?**
It gets your message as a normal prompt, the same as typing it. Vendetta doesn't interrupt
the turn, and a refused message is never replayed later.

## Contributing

[CONTRIBUTING.md](CONTRIBUTING.md) has the checks, and [AGENTS.md](AGENTS.md) the map and
the rules every change keeps. Report a bug or ask a question in the
[issues](https://github.com/vendetta-sh/vendetta/issues).

## License

[AGPL-3.0](LICENSE). Running a modified Vendetta as a network service means
publishing its source under the same license. For a commercial license without
that requirement, contact the author.
