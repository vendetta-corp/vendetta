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

Vendetta finds the Claude Code, Codex, omp, OpenCode, and Antigravity CLI sessions on your
computer, in tmux or a plain terminal, and gives each one a chat in the iPhone app, the
web app, Telegram, or Discord. Answer a question, approve a command, or start new work
from wherever you are. At your desk, `vendetta tui` shows which agents are working and
which are waiting, and jumps to any of them.

Your agents keep running in their own terminals, with their own UIs. Vendetta has no
account and no cloud: it runs on your computer, and the apps connect to it over your own
network.

## Highlights

- **Questions and approvals on your phone.** An agent's question arrives as buttons, and
  Claude Code's permission prompts as Allow once or Deny, its plans whole. Your answer goes to that exact process.
- **Every agent at a glance.** An overview in lanes by what each agent needs from you,
  and a terminal chooser with a live preview of each pane.
- **Teams.** A Master or a project manager starts agents, gives them work, and reads their replies.
- **Group chats.** Several agents in one chat, from any of your computers, and people you add.
  An agent answers when you name it, and can ask the others.
- **Workflows.** Instructions for each role, kept in a Git repository and installed once
  for every agent they apply to. The `vendetta` workflow turns issues into reviewed pull requests.
- **Review their work.** Read committed changes as diffs, comment on a line, and mark
  the frame of a video that's wrong.
- **Voice.** Voice notes, replies read aloud, and dictation into the focused agent.
- **Schedules and webhooks.** Every run is recorded, and a failed one waits for you.
- **People and machines.** Share a project with someone on your computer, run agents in
  sandboxes, and link several hosts.
- **Plugins.** Overview, Resources, Usage, Telegram, Discord, the desktop HUD, and terminals are plugins, and you can
  write your own in any language.

Each feature, with screenshots: [vendetta.sh](https://vendetta.sh/#features).

<p align="center">
  <img src="docs/images/readme/iphone-screen-iphone.png" width="240" alt="iPhone chat list: projects, agent states, and the question an agent is waiting on">
  <img src="docs/images/readme/iphone-question-buttons.png" width="240" alt="iPhone question card with a recommended option">
  <img src="docs/images/readme/iphone-approval.png" width="240" alt="iPhone approval card with the command, Allow once, and Deny">
</p>

![The chooser: projects on the left with the selected project's agents beneath them, activity history top right, and a live preview below it](docs/images/readme/chooser.png)

## Works with

<table>
  <tr><th></th><th align="left">Agent</th><th align="left">Connects through</th></tr>
  <tr><td><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/readme/agents/claude-dark.svg"><img alt="" src="docs/images/readme/agents/claude-light.svg" width="28" height="28"></picture></td><td>Claude Code</td><td>Its Mod</td></tr>
  <tr><td><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/readme/agents/codex-dark.svg"><img alt="" src="docs/images/readme/agents/codex-light.svg" width="28" height="28"></picture></td><td>Codex</td><td>Hooks</td></tr>
  <tr><td><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/readme/agents/omp-dark.svg"><img alt="" src="docs/images/readme/agents/omp-light.svg" width="28" height="28"></picture></td><td>omp</td><td>Its extension</td></tr>
  <tr><td><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/readme/agents/opencode-dark.svg"><img alt="" src="docs/images/readme/agents/opencode-light.svg" width="28" height="28"></picture></td><td>OpenCode</td><td>Its plugin</td></tr>
  <tr><td><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/readme/agents/agy-dark.svg"><img alt="" src="docs/images/readme/agents/agy-light.svg" width="28" height="28"></picture></td><td>Antigravity CLI</td><td>Hooks</td></tr>
  <tr><td><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/readme/agents/own-dark.svg"><img alt="" src="docs/images/readme/agents/own-light.svg" width="28" height="28"></picture></td><td>Your agent</td><td><a href="https://docs.vendetta.sh/building/plugin-reference/#writing-a-harness">A plugin you write</a></td></tr>
</table>

Versions and what each one supports: [requirements](https://docs.vendetta.sh/running/requirements/).

## Install

On Linux (x86_64, arm64) or a Mac with Apple silicon, install it yourself or have your
agent do it.

**Human:**

```sh
curl -fsSL https://vendetta.sh/install.sh | bash
vendetta tui   # the chooser
```

It downloads the latest release and asks which plugins you want (the app, Telegram,
voice, and your terminal are picked), puts the binaries in `~/.local/bin`, with `vt` as a
short name for `vendetta`, hooks up each agent program it finds without touching your
other settings, then starts the worker everything talks to. Restart agents that were
already running. Add a plugin later with `vendetta plugin install NAME`. To build from
source instead, clone this repository and run `bash install.sh`
([what it needs](https://docs.vendetta.sh/start/install/#from-source)).

**Agent:** paste this into Claude Code, Codex, omp, OpenCode, or Antigravity CLI. It installs
Vendetta, then sets up your config from the docs, asking you before each change, and never
asks for a token in the chat. Restart the agent afterwards so it loads Vendetta.

```text
Install Vendetta on this computer and set it up for me. Vendetta lets me watch and answer my coding agents from my phone. Docs: https://docs.vendetta.sh

Before installing:
- Check this is Linux on x86_64 or arm64, or macOS on Apple silicon, and that Claude Code, Codex, omp, OpenCode, or Antigravity CLI is installed. Tell me if not.
- Show me the plugins (https://docs.vendetta.sh/running/plugins/) and ask which I want. The usual ones are app, telegram, tui, overview, speech, and dictation, plus tmux and kitty when I use them.

Install:
- Run: curl -fsSL https://vendetta.sh/install.sh | bash -s -- --plugins LIST --yes
  with LIST the plugins I picked, comma-separated. It starts the worker, and on Linux runs it at each login.
- Make sure ~/.local/bin is on my PATH, and check with: vendetta status. It says what to run for each thing wrong.

Set it up, asking me before each change:
- Turn plugins on with vendetta plugin enable NAME, which prints the settings one needs first, and change settings with vendetta config set KEY VALUE. https://docs.vendetta.sh/running/configuration/ says what each key does. The worker applies each change by itself.
- To reach it from my phone or browser, follow https://docs.vendetta.sh/start/connect/: publish the app's port privately (for example with Tailscale), set [plugins.app] public_url, then run vendetta app pair and show me the code.
- If I use tmux, ask which key should open the chooser and set it with vendetta config set, under plugins.terminal-tmux.keys.
- For Telegram or Discord, follow https://docs.vendetta.sh/guides/telegram-discord/. Never ask me to paste a token into this chat: point the config at my password manager or an environment variable, or let me write it myself.
- Run vendetta notify test to send me a test alert.

Finish by telling me what you set up, what I still have to do (such as pairing my phone), and which running agents I should restart so they load Vendetta, you included.
```

Then [connect your phone or browser](https://docs.vendetta.sh/start/connect/) and
[start your first agent](https://docs.vendetta.sh/start/first-agent/). The iPhone app is
on TestFlight: [vendetta.sh/install](https://vendetta.sh/install).

## How it works

```text
  Claude Code   Codex   omp   OpenCode   Antigravity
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
  in your terminal   Overview, Resources,     through vendetta agent
                     Usage, Telegram, Discord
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
