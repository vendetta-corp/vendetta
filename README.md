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
</p>

<p align="center">
  <a href="https://vendetta.sh"><strong>Website</strong></a> ·
  <a href="https://vendetta.sh/#features"><strong>Features</strong></a> ·
  <a href="https://docs.vendetta.sh"><strong>Docs</strong></a> ·
  <a href="#install"><strong>Install</strong></a>
</p>

[![One conversation on three screens: an agent's question in the terminal, on an iPhone, and in the browser](docs/images/readme/one-conversation.jpg)](https://vendetta.sh)

Vendetta finds the Claude Code, Codex, omp, OpenCode, and Gemini CLI sessions on your
computer, in tmux or a plain terminal, and gives each one a chat in the iPhone app, the
web client, Telegram, or Discord. Answer a question, approve a command, or start new work
from wherever you are. At your desk, `vendetta tui` shows which agents are working and
which are waiting, and jumps to any of them.

Your agents keep running in their own terminals, with their own UIs. Vendetta has no
account and no cloud: it runs on your computer, and the apps connect to it over your own
network.

## Highlights

- **Questions and approvals on your phone.** An agent's question arrives as buttons, and
  Claude Code's permission prompts as Allow once or Deny. Your answer goes to that exact process.
- **Every agent at a glance.** An overview in lanes by what each agent needs from you,
  and a terminal chooser with a live preview of each pane.
- **Teams.** A Master or a project manager starts agents, gives them work, and reads their replies.
- **Review their work.** Read committed changes as diffs, comment on a line, and mark
  the frame of a video that's wrong.
- **Voice.** Voice notes, replies read aloud, and dictation into the focused agent.
- **Schedules and webhooks.** Every run is recorded, and a failed one waits for you.
- **People and machines.** Share a project with someone on your computer, run agents in
  sandboxes, and link several hosts.
- **Plugins.** Telegram, Discord, the desktop HUD, and terminals are plugins, and you can
  write your own in any language.

Each feature, with screenshots: [vendetta.sh](https://vendetta.sh/#features).

<p align="center">
  <img src="docs/images/readme/iphone-screen-iphone.png" width="240" alt="iPhone chat list: projects, agent states, and the question an agent is waiting on">
  <img src="docs/images/readme/iphone-question-buttons.png" width="240" alt="iPhone question card with a recommended option">
  <img src="docs/images/readme/iphone-approval.png" width="240" alt="iPhone approval card with the command, Allow once, and Deny">
</p>

![The chooser: projects on the left with the selected project's agents beneath them, activity history top right, and a live preview below it](docs/images/readme/chooser.png)

## Works with

| Agent | Live state from | Questions as buttons |
| --- | --- | --- |
| [Claude Code](https://code.claude.com) 2.1.326+ | Native Mod | Yes, and approvals |
| [Codex](https://github.com/openai/codex) | Hooks, or its rollout files | No |
| [omp](https://omp.sh) | Extension | Yes |
| [OpenCode](https://opencode.ai) | Plugin | Yes |
| [Gemini CLI](https://github.com/google-gemini/gemini-cli) | Hooks | No |

Another agent program is one more plugin:
[writing a harness](https://docs.vendetta.sh/building/plugin-reference/#writing-a-harness).

## Install

You need Linux or macOS and a [Rust toolchain](https://rustup.rs). tmux is optional, and
the Linux build needs a few [development libraries](https://docs.vendetta.sh/start/install/).

```sh
git clone https://github.com/vendetta-corp/vendetta
cd vendetta
bash install.sh
vendetta notify start   # the worker everything talks to
vendetta tui            # the chooser
```

`install.sh` asks which plugins to build (the app, Telegram, voice, and your terminal
are picked; `--yes` takes those), puts the binaries in `~/.local/bin`, with `vt` as a
short name for `vendetta`, and hooks up each agent program it finds without touching
your other settings. Restart agents that were already running. Add a plugin later with
`vendetta plugin install NAME`.

Then [connect your phone or browser](https://docs.vendetta.sh/start/connect/) and
[start your first agent](https://docs.vendetta.sh/start/first-agent/). The iPhone app is
on TestFlight: [vendetta.sh/install](https://vendetta.sh/install).

## How it works

```text
  Claude Code   Codex   omp   OpenCode   Gemini
       │          found through /proc, reporting through
       │          their own hooks, extensions, and Mods
       ▼
  ┌──────────────────────────────────────────────────┐
  │ Worker, one per user                             │
  │ agents, history, schedules                       │
  └───┬───────────────────┬───────────────────┬──────┘
      │ private control socket                │
      ▼                   ▼                   ▼
  Chooser            Plugins it supervises    Master
  and overview       app (web, iPhone)        an agent you trust,
  in your terminal   Telegram, Discord        through vendetta agent
                     tmux, Kitty, HUD, dictation
```

Agents are identified by process (boot, PID, and start time), not by pane. Every client
uses the same worker methods, so the terminal, the apps, and the bots follow the same
rules. [Architecture](https://docs.vendetta.sh/building/architecture/)

## Safety

Only you answer approvals: at the terminal, or for Claude Code in the apps. Bots, agents,
the Master, and schedules never do. Input goes to one exact process, nothing listens on
the network until you publish it, and history keeps no conversations. Agents on your
computer run as you; a sandbox project's agents run in its sandbox.
[Security](https://docs.vendetta.sh/running/security/) lists each connection that can
leave your computer.

## Contributing

[CONTRIBUTING.md](CONTRIBUTING.md) has the checks, and [AGENTS.md](AGENTS.md) the map and
the rules every change keeps. Report a bug in [issues](https://github.com/vendetta-corp/vendetta/issues),
and a vulnerability [privately](https://github.com/vendetta-corp/vendetta/security/advisories/new).

## License

[AGPL-3.0](LICENSE). Running a modified Vendetta as a network service means
publishing its source under the same license. For a commercial license without
that requirement, [open an issue](https://github.com/vendetta-corp/vendetta/issues).
