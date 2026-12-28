---
title: FAQ
description: Short answers to what people ask before and after installing Vendetta.
---

## Do I need tmux?

No. Agents in any terminal are listed and can be messaged, stopped, and scheduled, and Claude Code, omp, and OpenCode take prompts natively.

tmux adds pane navigation, live terminal previews, and :term[managed agents]{id=managed-agent}. Codex and Antigravity CLI need tmux or Kitty for remote prompts. See [Without a terminal](/using/chooser/#without-a-terminal).

## What leaves my host?

Nothing, until you turn something on.

| You turn on | What it sees |
| --- | --- |
| Telegram or Discord | What those chats show. Bot chats are not end-to-end encrypted. |
| A transcription provider | Your voice notes |
| ntfy or push | Alert text |
| A password manager plugin | Reads from your vaults, for the commands you allow ([Secrets](/using/secrets/)) |
| The forges plugin | Your projects' issues and pull requests, read from the hosts you list |
| Voice calls | Your voice goes from the device to ElevenLabs, and what you say to the call's model on your Claude login. ElevenLabs calls back at a path the Tailscale plugin publishes on the internet with Funnel. |
| A coordinator | Prompts, replies, and what the apps show, between your hosts over TLS |

The web client and the iPhone app connect to your own host. The app port listens on loopback until you publish it, and every connection needs a paired device. [Security](/running/security/#outbound-connections) lists every connection and what turns it on.

## Which agents does it work with?

Claude Code 2.1.336 or newer, Codex, omp, OpenCode, and Antigravity CLI. What each one gets differs: questions arrive as buttons from Claude Code, omp, OpenCode, and Antigravity CLI, and Codex and Antigravity CLI take prompts through a terminal. [Providers](/running/requirements/#providers) has the table.

Vendetta brings no agent of its own. You bring the providers and their logins.

## Can I approve a tool call from my phone?

For Claude Code, yes, in the iPhone app or the web client. The chat shows a card with the command or edit and why Claude asks, with Allow once and Deny. A :term[subagent]'s has its own card.

Other providers' dialogs you approve at the terminal, which the chooser can reach over SSH. Telegram, Discord, agents, the Master, and schedules never answer an approval.

## Do agents that Vendetta starts ask before running tools?

On your host, yes: an agent Vendetta starts asks before it runs a command. In a sandbox project it doesn't ask, and the sandbox is the boundary.

Agents you start by hand keep their own settings. To change what Vendetta's agents start with, see [Approvals](/running/security/#approvals).

## Can an agent use a password or a token?

Yes, once you turn it on and name the vaults agents may see. An agent asks with
`vendetta secret exec`; a card in its chat, its Telegram topic or Discord channel, and
the chooser names the item, its reason, and its command, and you choose This session,
Once, Project, Always, or Deny. The value goes to that command and is replaced with
`[secret]` in what it prints. Vendetta ships a plugin for Proton Pass.
[Secrets](/using/secrets/) has the limits: a command that holds a value can still leak
it if the agent wants it to.

## Are agents sandboxed?

Agents on your host run as you, unsandboxed, with your permissions, and so do plugins. A [sandbox project](/running/sandboxes/)'s agents run in its sandbox, a container or a VM on a private clone, and the sandbox is the boundary.

## Can it run agents on more than one host?

Yes, two ways. A project's [sandbox](/running/sandboxes/#on-another-host) can run on an SSH host that has Docker or Podman, which your worker drives over SSH. Or run Vendetta on each host and link them with a [coordinator](/running/coordinator/): every worker and the apps then list and control the agents of all of them, and a new agent picks the host it runs on. [Projects](/using/projects/#where-agents-run) compares the two.

## Is there an iPhone app?

Yes, on TestFlight. [The iPhone app](/running/iphone-app/) says how to get it, how to build it yourself on a Mac, and what push notifications need. The [web client](/running/publish/#the-web-app) works in any phone's browser, with nothing to install on the phone.

## Does it run on macOS?

Yes, on macOS 13 or newer, installed the same way as on Linux. See [Install](/start/install/#macos).

## Do the people I add need their own provider account?

Not unless you say so. A person's agents use your Claude login through the Claude proxy by default, and count against your plan's limits. A consumer Claude subscription is for one person, so read [Sharing](/running/people/#sharing) first.

To have a person sign in with their own account, turn Claude off for them (`vendetta share NAME --claude --off`); each project then uses its own login (`vendetta person NAME sandbox login PROJECT`). To connect a person's own GitHub, run `vendetta person NAME providers connect github` and send them the address and code it prints.

## What happens if I message an agent while it's working?

It gets your message as a normal prompt, the same as typing it in its terminal. Vendetta doesn't interrupt the turn, and a refused message is never replayed later.

In the apps you can also queue a message for after the agent's turn.

## Can I talk to an agent?

Yes. Voice notes are transcribed and sent as prompts. With voice calls set up, voice mode in the apps starts a call: you talk, a model on your Claude login relays to the agent and tells you how the work goes. See [Voice](/using/voice/#voice-calls).

## Does a Master have to run?

No. The Master is optional, and nothing else depends on it.

## An agent shows as unknown. Why?

Its integration isn't loaded. Run `vendetta install ID` (`claude`, `codex`, `omp`, `opencode`, or `agy`), then restart the agent or trust its hooks. See [Troubleshooting](/running/troubleshooting/#an-agent-shows-as-unknown).

## What does Vendetta store about my conversations?

Its history journals hold states and metadata, never prompts, messages, or tool arguments.

Chat history in the apps is read from each agent's own transcript. Vendetta keeps private copies of the photos, videos, and audio a chat shows. Voice calls keep nothing said.

## A schedule failed. Will it run again by itself?

No. A failed or uncertain run stops the schedule until you check it. The same rule holds everywhere: when Vendetta can't tell whether a prompt, a launch, or a deletion happened, it says so and never repeats it. See [A nightly job with run history](/guides/nightly-job/#clear-a-failed-run).

## Can I add my own features?

Yes. A plugin is a separate program on the worker's socket, in any language. It can react to agents, serve methods, and add pages and buttons to the apps. See [Write a plugin](/building/write-a-plugin/).

## What licence is it under?

AGPL-3.0, with a commercial licence available from the author. See [Licence](/reference/licence/).
