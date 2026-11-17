---
title: FAQ
description: Short answers to what people ask before and after installing Vendetta.
---

This page answers the questions that come up most, for anyone deciding whether Vendetta fits or working out why something behaves as it does.

## Do I need tmux?

No. Agents in any terminal are listed and can be messaged, stopped, and scheduled, and Claude Code, omp, and OpenCode take prompts natively.

tmux adds pane navigation, live terminal previews, and managed agents. Codex, Gemini CLI, and Aider need it for remote prompts. See [Without a host](/using/chooser/#without-a-host).

## What leaves my machine?

Nothing, until you turn something on.

| You turn on | What it sees |
| --- | --- |
| Telegram or Discord | What those chats show. Bot chats are not end-to-end encrypted. |
| A transcription provider | Your voice notes |
| ntfy or push | Alert text |

The web client and the iPhone app connect to your own machine. The app port listens on loopback until you publish it, and every connection needs a paired device.

## Which agents does it work with?

Claude Code 2.1.296 or newer, Codex, omp, OpenCode, Gemini CLI, and Aider 0.86.2. What each one gets differs:

| Provider | Replies in chat | Questions as buttons | Start and resume |
| --- | --- | --- | --- |
| Claude Code | From its transcript | Yes | Yes |
| Codex | From its transcript | No | Yes |
| omp | From its transcript | Yes | Yes |
| OpenCode | Terminal snapshot | Yes | Yes |
| Gemini CLI | Terminal snapshot | No | Listed when you start it |
| Aider | Terminal snapshot | No | Listed when you start it |

Vendetta brings no agent of its own. You bring the providers and their logins.

## Can I approve a tool call from my phone?

For Claude Code, yes, in the iPhone app or the web client. The chat shows a card with the command or edit and why Claude asks, with Allow once and Deny.

Other providers' dialogs, and a Claude subagent's, you approve at the terminal, which the chooser can reach over SSH. Telegram, Discord, agents, the Master, and schedules never answer an approval.

## Do agents that Vendetta starts ask before running tools?

Not by default. An agent Vendetta starts runs with its provider's tools auto-approved, and Codex also runs without its sandbox. Use that only in projects you trust, or [change the launch arguments](/using/agents/#launch-arguments).

Agents you start by hand keep their own settings.

## Is it a sandbox?

No. Agents run as you, with your permissions, and so do plugins. A [project machine](/running/machines/) runs a project's agents in a Docker or Podman container on a private clone, and there the container is the boundary.

## Is there an iPhone app?

Yes. [The iPhone app](/running/iphone-app/) says how to get it and how to build it yourself on a Mac. The web client works in any phone's browser and needs no install.

## Does it run on macOS?

Yes, on macOS 13 or newer, installed the same way as on Linux. See [Install](/start/install/#macos).

## Do the people I add need their own provider account?

Each person can sign in to Claude with their own account inside their machines, and connects their own GitHub from Settings → Connections.

As the admin you can serve their Claude from your login instead, per person. A consumer Claude subscription is for one person, so read [People](/running/people/) before you do.

## What happens if I message an agent while it's working?

It gets your message as a normal prompt, the same as typing it in its terminal. Vendetta doesn't interrupt the turn, and a refused message is never replayed later.

In the apps you can also queue a message for after the agent's turn.

## Does a Master have to run?

No. The Master is optional, and nothing else depends on it.

## An agent shows as unknown. Why?

Its integration isn't loaded. Install it, then restart the agent or trust its hooks. See [Provider integrations](/start/install/#provider-integrations).

## What does Vendetta store about my conversations?

Its history journals hold states and metadata, never prompts, messages, or tool arguments.

Chat history in the apps is read from each agent's own transcript. The messaging plugin holds messages in memory only, and keeps private copies of the photos, videos, and audio a chat shows.

## A schedule failed. Will it run again by itself?

No. A failed or uncertain run stops the schedule until you check it. The same rule holds everywhere: if a prompt, a launch, or a deletion may or may not have happened, Vendetta says so and leaves it. See [Scheduling](/using/scheduling/).

## Can I add my own features?

Yes. A plugin is a separate program on the worker's socket, in any language. It can react to agents, serve methods, and add pages and buttons to the apps. See [Write a plugin](/building/write-a-plugin/).

## What licence is it under?

AGPL-3.0, with a commercial licence available from the author. See [Licence](/reference/licence/).
