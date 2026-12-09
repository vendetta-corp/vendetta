---
title: Changelog
description: What each Vendetta release contains, newest first.
---

What each release contains. `vendetta --version` names yours; `vendetta release` packs an install as a signed release for other hosts. To upgrade, see [Upgrade](/running/upgrade/).

Vendetta makes no compatibility guarantee between releases: a release may change the config, the protocols, and the state it keeps.

## 0.1.0

The current version.

### Latest changes

- **Antigravity CLI replaces Gemini CLI.** The `harness-agy` plugin finds Antigravity CLI (`agy`) agents, installs its hooks with `vendetta install agy`, and starts, resumes, and prompts them. `harness-gemini` is gone.
- omp's plan limits show in the apps, with the time its usage limit resets.
- Search in the iPhone app is one search over chats, messages, and exited conversations, from the list's field or :kbd[Cmd+K].

It contains:

### Agents

- Finds Claude Code, Codex, omp, OpenCode, and Antigravity CLI sessions from the process list, in tmux or in any terminal, and identifies each by boot, PID, and start time.
- Each provider as a harness plugin, its integration installed with `vendetta install ID`. Live state from its hooks, extension, plugin, or Mod: working, waiting on a question, waiting on an approval, out of usage, ready, or exited.
- Restart onto a newer harness build, resuming the conversation; a first prompt to an agent still starting is held and sent once it takes input.
- Questions as buttons for Claude Code, omp, and OpenCode. Claude Code's permission dialog as a card in the apps, with Allow once and Deny.
- Agents Vendetta starts on your computer ask before they run commands. Agents in a sandbox project don't ask.
- Managed agents in a pinned Agents tab per project, with launch arguments, models, and efforts per provider, and an idle timeout that pauses agents and a message that resumes them.
- History of ended conversations, restored into a new pane or by a message in their chat, at any age while the transcript exists. Muted agents are listed below the rest, under **Muted**.
- Auto-delete for stopped conversations, with a dry run, and ephemeral agents.

### Terminal

- The chooser, `vendetta tui`: projects with counts per state, jump hints, a live preview you can type into, search, filters, multi-select, history, and layouts you arrange. A compact layout below 100 columns, down to 20×6.
- The overview: agents in lanes by what they need, answered on their cards.
- Schedules, tasks, and changes as screens in the chooser.
- tmux and Kitty as terminal hosts, with rebindable keys and agent states in tmux tab labels.
- Desktop-wide shortcuts on Hyprland and macOS.

### Web client and iPhone app

- Every agent as a chat, with replies as they stream, the working line, and the agent's todo list.
- Voice notes, replies read aloud, a hands-free voice mode, and voice calls with an agent through ElevenLabs.
- Photos, videos, and audio from the agent, with marks on places and moments, and suggested changes to a video's narration and on-screen text tracks.
- Pages an agent writes, shown in the chat, which send to the agent and keep their state. Pinned pages.
- Alerts and timers that sound with notifications muted, and Live Activities on the iPhone's lock screen.
- New agents and managers from the phone, a queue for after the agent's turn, schedules, tasks, and settings.
- Simple and Advanced modes.
- Web Push in the browser and push on the iPhone.

### Telegram and Discord

- A topic or channel per conversation, progress edited into one message, questions as buttons, and photos and voice notes as prompts.
- Only the configured owner can send input.

### Master, managers, and teams

- `vendetta agent`: list, read, prompt, answer, start, resume, restart, and rename agents. It never answers an approval.
- A Master agent, and managers that lead teams. Teams nest, and members start muted while their manager relays what matters. An agent started in a team (**New Agent in Team**, `--in-team`) is in it from its start.
- Workflows: instructions by role and team settings, installed from a Git repository (`vendetta workflow`) or reviewed and installed in Settings → Workflows. The `vendetta` workflow runs a project's issues as reviewed pull requests.
- `vendetta.toml`: always-running agents, teams, and schedules declared per project, run only once you trust the folder.

### Schedules and webhooks

- Prompts on a cron schedule, once at a set time, or on demand, to a new agent, the same agent, or one exact conversation.
- A history of 1,000 runs. A failed or uncertain run stops its schedule until you check it.
- Webhooks: URLs that run a schedule when a service calls them, filtered to the forge events you list. A quiet schedule alerts you only when its agent flags the reply.

### People, sandboxes, and hosts

- Sandbox projects: a project's agents in a Docker or Podman container, a VM, or a micro VM, on a private clone, on this computer or one reached over SSH.
- Hosts made as VMs, each with a worker that joins your coordinator (`vendetta host`).
- Projects across checkouts: one project per repository, wherever it is checked out, with a place picker for new agents, a project file read from the pushed default branch, trust per project, and placement by OS, tag, or place.
- A coordinator that links the workers on several computers: one list of agents, projects, schedules, and teams, apps that fall back to a worker while it is down, signed releases (`vendetta release`, `vendetta update`) rolled out to every computer, and credentials synced sealed end to end.
- People: a Vendetta of their own on your computer, with their agents in sandboxes.
- Sharing a whole sandbox project with another person, with each prompt naming who sent it.
- The Claude proxy and git proxy, which serve your logins to sandboxes through sockets without copying them in. omp takes the same shared Claude login, in a sandbox and on a host joined to a coordinator, with that login's models and usage.
- Skills and MCP servers shared one by one.

### Plugins

- These plugins ship: `telegram`, `discord`, `app`, `apps`, `forges`, `github`, `proton-pass`, `hud`, `hud-kitty`, `terminal-tmux`, `terminal-kitty`, `shortcuts`, `speech`, `voice-brain`, `voice-elevenlabs`, `dictation`, `dictation-hyprland`, `ntfy`, `desktop-alerts`, `webhooks`, `claude-proxy`, `git-proxy`, `tools`, `resources`, `scopes`, `personal-hub`, `dashboard`, `diff`, `tui`, `tailscale`, the harnesses `harness-claude`, `harness-codex`, `harness-omp`, `harness-opencode`, and `harness-agy`, and the provisioners `provision-docker`, `provision-podman`, `provision-ssh`, `provision-vm`, and `provision-microvm`.
- Plugins from a Git repository: `vendetta plugin install`, and a public index to search.
- Ready apps for the chat from the marketplace, and passwords from your password manager behind your approval.
- The control protocol, version 1: agent tools, events, services a plugin serves, plugin schedules, and commands a plugin adds to `vendetta`.
- Plugin UI, version 1: contributions to slots and pages of nodes, drawn natively by the web client, the iPhone app, and the chooser.
- Changes: an agent's committed work by revision, with diffs and the owner's line comments.

### Desktop

- A HUD of cards over your windows on Hyprland and macOS, with your own sections from any program that prints JSON, and a Kitty HUD.
- Dictation into the focused agent or window, with a Hyprland frontend and a macOS app.
- Alerts in the HUD, on the desktop, and through ntfy.

### For agents

- Four skills, `vendetta`, `vendetta-teams`, `vendetta-pages`, and `vendetta-alerts`, that tell an agent what reaches its owner, how to send it, and how to run a team.
- Command and configuration references generated from the code.

### Platforms

- Linux (x86_64, arm64) and macOS 13 or newer on Apple silicon, from a signed release (`curl -fsSL https://vendetta.sh/install.sh | bash`) or built from source with `install.sh`.
- Licensed under AGPL-3.0.
