---
title: What Vendetta is
description: What Vendetta does, who it suits, what it needs, and what it leaves alone.
---

Vendetta is remote control for the coding agents running on your own computer. This
page says what it does and whether it fits you; to try it, go to [Install](/start/install/).

::still{slug=screen-browser}

## What it does

Vendetta finds the Claude Code, Codex, omp, OpenCode, and Antigravity CLI sessions on
your host, in tmux or in any other terminal. It shows which are working and which
wait for you, and gives each one a chat you can reach from:

- the :term[chooser], a screen in your terminal (`vendetta tui`);
- the :term[web client], in any browser you pair;
- the iPhone app, from TestFlight;
- Telegram and Discord, through a bot of your own.

A :term[question] an agent asks arrives as buttons. A Claude Code permission dialog
arrives as a card with the command and **Allow once** and **Deny**. A prompt you send
from one screen shows on the others: the agent keeps running on the host, and every
screen reads the same conversation.

You can also restore ended conversations, run prompts on a
[schedule](/using/scheduling/), put a [manager](/using/master/) over a team of agents,
and [add people](/running/people/), who each get a Vendetta of their own on your
host.

Agents can run on more than one host. A project's
[sandbox](/running/sandboxes/), a container or a VM, runs on this host or on another one reached over SSH,
and a [coordinator](/running/coordinator/) links the Vendetta on each of your hosts,
so every screen lists all their agents and a new agent picks where it runs.

Agents can use passwords and tokens from your password manager when you allow it: an
agent asks, you answer on a card, and the value goes to the command that needs it and
nowhere the agent can read ([Secrets](/using/secrets/)). The
[forges plugin](/running/plugins/#forges) lists your projects' issues and pull requests
from GitHub, GitLab, and Forgejo beside the overview, and starts an agent on one.

## Who it is for

One person, the :term[admin], installs and runs it: someone comfortable with a shell, on
a Linux or macOS computer that stays on, who runs several agents at once and wants to
answer them away from the desk.

People the admin adds need only a phone or a browser. See
[You've been invited](/guides/invited/).

## What it needs

| For | You need |
| --- | --- |
| Running it | Linux, or macOS 13 or newer, and a stable Rust toolchain to build it |
| Agents | At least one :term[provider] you already use, installed and logged in |
| Managed agents, pane navigation, live previews | tmux 3.3 or newer (optional) |
| The web client | Bun at install time |
| A phone or another computer | A private way to reach your host, such as a :term[tailnet] |
| People and sandbox projects | Docker or Podman, or for a [VM sandbox](/running/sandboxes/#in-a-vm) a writable `/dev/kvm` and `passt`; people's projects always run in rootless Podman |

Questions arrive as buttons from Claude Code, omp, and OpenCode. Vendetta starts and
resumes Claude Code, Codex, omp, and OpenCode; Antigravity CLI is listed when you
start it. [Requirements and platforms](/running/requirements/) has the full list
for each feature, platform, and provider.

## What it doesn't do

- **It brings no agent of its own.** You bring the providers and their logins.
- **It is not a hosted service.** There is no account or cloud. What leaves your
  host is what you turn on: a messaging bot, a transcription provider, a push service.
- **It does not sandbox agents on your host.** They run as you, with your privileges.
  To fence a project's agents in, make it a [sandbox project](/running/sandboxes/): its
  agents run in its sandbox.
- **It does not replace your agents' own screens.** Their terminals stay as they are.
  Quit Vendetta and they keep running.

## What stays with you

- **Approvals.** Agents Vendetta starts on your host ask before they run commands.
  Agents in a sandbox project don't ask; the sandbox is the boundary. Only you
  answer an :term[approval]: at the terminal, or for Claude Code in the iPhone and web
  apps. [Security](/running/security/#approvals) says how to change this per provider.
- **Your passwords.** Agents see no vault until you name it, and each read waits for
  your answer unless you allowed it beforehand. [Secrets](/using/secrets/) has the
  grants and the audit.
- **The network.** The app port listens on loopback until you publish it, and every
  connection needs a paired device.
- **Your conversations.** Vendetta's history keeps states and metadata, never prompts,
  messages, or tool arguments.

Next: [Install](/start/install/), then [Your first agent](/start/first-agent/).
