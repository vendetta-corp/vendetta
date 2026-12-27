---
title: Security
description: What Vendetta runs and where, every connection it makes and what turns each on, how pairing and approvals work, and what it keeps.
---

What Vendetta does on your host and what leaves it. In short: everything outside a sandbox runs as you on your own host, nothing listens on the network or connects out until you turn it on, and approvals are yours alone.

## What runs where

| What | Runs as | Where |
| --- | --- | --- |
| The worker and the scheduler | You | Your host, one of each per user |
| Plugins (messaging, terminals, HUD, speech, and the rest) | You, with your permissions, unsandboxed | Your host, started and stopped by the worker |
| Your agents on your host | You, with your privileges, unsandboxed | Their own terminals |
| Provider integrations (hooks, the omp extension, Claude's Mod) | Inside each agent | They report status and deliver input through the provider's own APIs |
| Agents in a [sandbox project](/running/sandboxes/) | A user inside its sandbox | Docker, Podman, or a VM, on a private clone |
| A [person](/running/people/)'s Vendetta | Your account | Their own folder; their agents only in sandboxes in your rootless Podman |
| Sandboxes on an [SSH host](/running/sandboxes/#on-another-host) | A user inside the sandbox | The host's Docker or Podman, driven from your worker over SSH |
| A [coordinator](/running/coordinator/) | You, on the host you pick | Its own config and state, beside or apart from a worker |
| [Hosts](/running/hosts/) in a VM | Your user, rootless | Your libvirt session or Cloud Hypervisor, disks in the VM folder |

Enable only plugins you trust: a plugin can ask the worker to act, and the worker makes every check, but the plugin's own process has your permissions.

A project's `vendetta.toml` can declare agents and schedules. Nothing in it runs until you trust that project.

## What listens

By default nothing listens on the network. The app endpoint, webhooks, the coordinator, and the voice call provider bind to loopback and refuse any other address; you decide what to put in front of them. Only plugins you name in `[plugins.tailscale] public` are published on the internet. [Publish the apps privately](/running/publish/#what-listens-where) has the table.

## Outbound connections

With a new install's config, Vendetta itself connects to nothing. Each row below is off until you turn it on.

| Connects to | Sends | Turned on by |
| --- | --- | --- |
| Telegram's Bot API | What your topics show: replies, progress, questions, media | `[plugins.telegram]` |
| Discord | The same, for your channels | `[plugins.discord]` |
| Apple's push service | Notice titles, and up to 150 characters of each message unless `preview = false`; Live Activity contents | `[plugins.app.apns]` |
| A browser's push service | The same notices, encrypted for that browser | A browser turning on Push notifications in its Settings; `[plugins.app.web_push] enabled = false` turns it off for all |
| Your ntfy server | The provider, the event, and your label; the title and the start of the reply only when `[notifications]` opts in. Never prompts or paths. | `[plugins.ntfy] url` |
| ElevenLabs, ChatGPT, or the endpoint you name | Your voice recordings, for transcription | `[plugins.speech.transcription] provider` set to `elevenlabs`, `chatgpt`, or `codex-lb`. `command` stays local. |
| ElevenLabs | The text of replies you listen to | `[plugins.speech.narration] provider = "elevenlabs"`. `command` stays local. |
| The rewrite model's provider | Each reply you listen to, through that provider's CLI | `[plugins.app.narration.rewrite]` |
| Anthropic's API | Model requests from Claude in your sandboxes and people's, with your login added by the proxy | `[plugins.claude-proxy]` |
| The git hosts you list | Clone, fetch, and push from sandboxes, with your token added by the proxy | `[plugins.git-proxy.hosts."HOST"]` |
| GitHub | Sign-in, your repository list, and git through your token | `[plugins.github]`, then Connect |
| The forges you list | Your projects' issues and pull requests, with your token | `[plugins.forges]` and its `hosts` |
| Your password manager | Reads and saves in the vaults you gave it, for the commands and plugins you allowed | `[plugins.proton-pass]` |
| ElevenLabs, for voice calls | Your voice, from the device straight to ElevenLabs, set to keep no audio or transcript. What you say and the agent's context go to the call's model on your Claude login. | `[plugins.app.voice]`, `[plugins.voice-elevenlabs]` |
| Your coordinator | Prompts, replies, and what the apps show, over TLS | `vendetta coordinator join` |
| Your tailnet names | An HTTPS request every 30 seconds to check each name answers; the plugin also runs your local `tailscale` | `[plugins.tailscale]`; `public` publishes a plugin's path with Funnel |
| Your container registry | Pulls the sandbox image | Sandboxes, unless `[sandboxes] registry = ""` |

Also true:

- The iPhone app and the web client connect only to the hosts you pair them with, and a host refuses any web page but the web client's.
- Your providers talk to their own services as they always do, with their own logins. Two things differ: Claude's Mod names a new session started by a Vendetta prompt with a short title from Claude's small model, and Claude inside a sandbox sends no credential and reaches Anthropic only through the proxy.
- A sandbox's network reaches the internet.
- Telegram and Discord chats are not end-to-end encrypted.

Tokens for all of these are named in the config as an environment variable, a command that prints the token, or a [reference to an item in your password manager](/using/secrets/#in-your-config), never written in it. A reference is read only after you confirm the config that names it. Commands run as an argument list with no shell. Vendetta does not log or persist a token; the GitHub token is the exception, kept in your state folder with mode 0600.

## Pairing and devices

- Every connection to the app endpoint needs a paired device's token.
- `vendetta app pair` makes one code. It works once, within 10 minutes; five wrong tries discard it, and ten failures in a minute make every new attempt wait.
- The device's token is shown to it once. The host stores only its SHA-256 digest.
- Up to 16 devices. `vendetta app devices` lists them and `vendetta app revoke ID` disconnects one within seconds.
- Telegram and Discord accept input only from the owner ID in the config.

:::caution
A paired device of yours can start and prompt your agents and answer their approvals, so it reaches whatever they can on this computer. Revoke a lost device at once: `vendetta app devices`, then `vendetta app revoke ID`.
:::

## Approvals

An :term[approval] is a provider asking before it runs a command or edits a file. Vendetta shows it and carries your answer; it never decides.

- **Who can answer.** You, and no one else. Telegram, Discord, other agents, the Master, and schedules never answer an approval.
- **Where.** A Claude Code permission dialog shows as a card in the iPhone and web apps, with the command or edit, why Claude asks, and **Allow once** and **Deny**. You can also answer it on the overview or at the agent's terminal. A subagent's card names the subagent. Other providers' dialogs are answered at the terminal.
- **While one is open**, the agent takes no remote input.

### On your host

Agents Vendetta starts on your host ask before they run commands. Agents you start by hand keep whatever settings you gave them.

What an agent is started with is `[harnesses.PROVIDER]` in the config, its :term[launch arguments]. These arguments turn approvals off for that provider's agents, so check your config for them and remove what you do not want:

| Provider | Starts without approvals when its table has |
| --- | --- |
| Claude Code | `args = ["--dangerously-skip-permissions"]`. It still asks before removals it finds dangerous, unless `env` has `CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS = "1"`; then even `rm -rf ~` runs, and Claude in Chrome acts on any site in any Chrome connected to your account without asking |
| Codex | `args = ["--dangerously-bypass-approvals-and-sandbox"]`, which also turns off Codex's sandbox |
| omp | `args = ["--approval-mode=yolo"]` |
| OpenCode | `env = { OPENCODE_PERMISSION = '"allow"' }` |
| agy | `args = ["--dangerously-skip-permissions"]` |

A running agent takes a change when it next restarts or resumes. See [Managed agents](/using/agents/#launch-arguments).

### In sandboxes

Inside a :term[sandbox], agents run without approvals: the sandbox is the boundary. Claude runs in bypass mode and asks only before removals it finds dangerous. The `args`, `env`, and `command` in your `[harnesses]` never reach a sandbox or a person's agents.

- Every agent in a sandbox runs as the same user and can act as any other agent there.
- The sandbox gets its clone, three volumes, and its proxy sockets. It gets no Docker socket, no runtime directory, no published ports, and none of your files.
- There is no sudo inside.
- Your Claude login and git tokens stay on the host; the proxy adds them to requests and forwards only model requests and git's clone, fetch, and push.
- The host treats everything a sandbox says as untrusted.
- The clone belongs to the sandbox. Do not `cd` into it on the host: a shell prompt that shows git status can run what the sandbox put there.

## Secrets

Agents and plugins reach your password manager only through the worker, and only once a password manager plugin is on. [Secrets](/using/secrets/) is the full page.

- Agents see no vault until you name it in `agent_vaults`. An agent asking for an item in another vault is told it doesn't exist.
- Each read or save waits for your answer on a card, unless an allow entry or a grant covers it. A card nobody answers expires after 10 minutes.
- A value goes to the command or plugin that uses it, in an environment variable, on stdin, or in a private file removed when the command ends. It is never written to an agent's transcript, a chat, a log, or Vendetta's state.
- A change that lets agents do more (a vault, an allow entry, YOLO) waits for `vendetta secret confirm`. A change that lets them do less applies at once.
- The audit records every read, save, request, decision, and revoke, with the program that got the value and never its arguments.
- Approval is what protects a value. A command that has one can still print it in another form, so `[secret]` in its output catches accidents only.
- The Proton Pass plugin's token sits in your keyring, where any program you run can read it and reach the vaults it was granted, outside Vendetta's approvals. Grant it only the vaults Vendetta needs.

## Input goes to one exact process

- An agent is identified by boot, PID, and process start time, never by its pane. A reused PID does not inherit another agent's state.
- Every input is pinned to that process and checked again before it is delivered, so a stale button or an old message cannot reach an agent that replaced it.
- A refused message is never replayed later.
- When Vendetta cannot tell whether a prompt, launch, stop, or deletion happened, it says so and does not repeat it. A schedule whose run failed or is uncertain stays stopped until you look.
- Terminal output, titles, and paths are treated as untrusted data.
- The Master is an ordinary agent with its own shell. It drives other agents through `vendetta agent`, which has no keystroke or approval command.

## What is kept

| Kept | Holds | Never holds |
| --- | --- | --- |
| History journals, seven days | States and metadata | Prompts, messages, tool arguments |
| The message log, `log/` | Claude and omp conversations, also in your sandboxes: messages, replies, thinking, tool calls with what they were given, and pictures, readable by your user alone, until you or auto-delete delete the conversation. With a coordinator, a copy there too, with their session files whole | What tools gave back; the session files on the coordinator hold that |
| Status records | Each live agent's state | Prompts, answers, tool arguments |
| Messaging checkpoints | IDs, cursors, receipts | Credentials, prompts, replies |
| The worker's log | Each message's handling by ID and category | Content |
| Paired devices | Token digests, names | Tokens |
| The secrets audit | Who read, saved, asked, decided, and revoked what, and the program that got a value | Values, a command's arguments |
| Media agents sent, and files you sent to agents | Copies, so marks and history keep working | |
| Changes | Revisions and where each comment was | A comment's text, which stays in the agent's chat |
| Kept dictations | Recordings not yet delivered, for a week at most | |

The apps read conversations from the providers' transcripts, and each paired device keeps its own copy. The speech plugin keeps neither audio nor transcripts; nor do voice calls. Conversations themselves are the providers' files, in the providers' folders. The message log is a copy of Claude's on the computer the agent runs on and on your coordinator, which the apps don't show yet.

Desktop and ntfy alerts leave out conversation titles and reply text unless you opt in with `[notifications] include_title` and `include_reply`.

## Several hosts

An SSH host needs only SSH and Docker or Podman. Your worker uses your SSH agent and known hosts, refuses an unknown or changed SSH key for the host, and never writes to `~/.ssh`. Nothing of your host is mounted there, and your Claude and git logins reach its sandboxes through their link, so no token is ever on the SSH host.

A coordinator links workers you enroll with a single-use code; each holds its own key, and the coordinator keeps only a digest of each worker's token. While workers are linked:

- prompts, replies, and what the apps show pass through the coordinator over TLS. They are not sealed from it, so run it on a host you trust;
- it keeps your projects, their trust, schedules with their prompts, teams, mutes, and paired devices;
- a credential you sync is sealed end to end: only the workers it was given to can open it, and a worker that joins later gets it only once you approve it on one that holds it;
- each worker installs only releases signed by a key it trusts.

## People

- A person's Vendetta never sees your agents, and yours never sees theirs. You never see their chats unless they share one.
- Your own agents run as you, so they can read people's folders. Their agents run in sandboxes and see only their own clone and sockets.
- What they take from you (Claude, git, services) goes through your proxies; your credentials never leave your account.
- A skill or MCP server is shared only when you pick it, and a shared MCP server acts as you: whoever has it can do with it what you can.

## Webhooks

A webhook URL runs a schedule. Each hook has a secret of at least 16 bytes, checked as a bearer token or a signature, and a rate limit. A request body is passed to the agent only when you ask, as untrusted data. See [Webhooks](/using/webhooks/).
