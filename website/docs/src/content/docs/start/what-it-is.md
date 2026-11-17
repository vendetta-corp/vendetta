---
title: What Vendetta is
description: What Vendetta does, who it suits, what it needs, and what it leaves alone.
---

Vendetta is remote control for the coding agents running on your own computer. This
page says what it does and whether it fits you; to try it, go to [Install](/start/install/).

## What it does

Vendetta finds the Claude Code, Codex, omp, OpenCode, Gemini CLI, and Aider sessions on
your machine, in tmux or in any other terminal. It shows which are working and which
wait for you, and gives each one a chat you can reach from:

- the **chooser**, a screen in your terminal (`vendetta tui`);
- the **web client**, in any browser you pair;
- the **iPhone app**, on TestFlight;
- **Telegram** and **Discord**, through a bot of your own.

A question an agent asks arrives as buttons. A Claude Code permission dialog arrives as
a card with the command and **Allow once** and **Deny**. A prompt you send from one
screen shows on the others, because the agent keeps running on the computer and every
screen reads the same conversation.

From there you can restore ended conversations, run prompts on a
[schedule](/using/scheduling/), put a [manager](/using/master/) over a team of agents,
and [add people](/running/people/) who get a Vendetta of their own on your computer.

## Who it is for

One person installs and runs it: someone comfortable with a shell, on a Linux or macOS
computer that stays on. That person usually runs several agents at once and wants to
answer them away from the desk.

People that person adds need only a phone or a browser. See
[You've been invited](/guides/invited/).

## What it needs

| For | You need |
| --- | --- |
| Running it | Linux, or macOS 13 or newer, and a stable Rust toolchain to build it |
| Agents | At least one provider you already use, installed and logged in |
| Managed agents, pane navigation, live previews | tmux 3.3 or newer (optional) |
| The web client | Bun at install time |
| A phone or another computer | A private way to reach your machine, such as a tailnet |
| People and container projects | Docker or Podman; people's projects always run in rootless Podman |

What each provider reports:

| Provider | Live state from | Replies in chat | Questions as buttons | Start and resume |
| --- | --- | --- | --- | --- |
| Claude Code 2.1.296+ | Native Mod | From its transcript | Yes | Yes |
| Codex | Hooks, or its rollout files | From its transcript | No | Yes |
| omp | Extension | From its transcript | Yes | Yes |
| OpenCode | Plugin | Terminal snapshot | Yes | Yes |
| Gemini CLI | Hooks | Terminal snapshot | No | Listed when you start it |
| Aider 0.86.2 | The `vendetta-aider` launcher | Terminal snapshot | No | Listed when you start it |

On macOS, omp and OpenCode agents report no state yet.

## What it doesn't do

- **It brings no agent of its own.** You bring the providers and their logins.
- **It is not a hosted service.** There is no account or cloud. What leaves your
  machine is what you turn on: a messaging bot, a transcription provider, a push service.
- **It is not a sandbox.** Agents on the host run with your privileges. A
  [container project](/running/machines/) is the way to fence a project's agents in.
- **It does not replace your agents' own screens.** Their terminals stay as they are.
  Quit Vendetta and they keep running.

## What stays with you

- **Approvals.** Agents on the host ask before they run tools, unless you change their
  [launch arguments](/using/agents/). Only you answer: at the terminal, or for Claude
  Code in the iPhone and web apps. Telegram, Discord, other agents, the Master, and
  schedules never answer an approval. Agents in a container project don't ask; the
  container is the boundary.
- **The network.** The app port listens on loopback until you publish it, and every
  connection needs a paired device.
- **Your conversations.** Vendetta's history keeps states and metadata, never prompts,
  messages, or tool arguments.

Next: [Install](/start/install/), then [Your first agent](/start/first-agent/).
