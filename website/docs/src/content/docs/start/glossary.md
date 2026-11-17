---
title: Words Vendetta uses
description: Every term the product and these docs use, with one or two lines each.
---

Each word below has one meaning everywhere in Vendetta: the terminal, the apps, the
bots, and these pages.

## Agents and their states

**Agent.** One running session of a provider, such as Claude Code or Codex. Vendetta identifies
it by its process, so a terminal pane is only where it shows.

**Provider.** The program an agent runs: Claude Code, Codex, omp, OpenCode, Gemini CLI, or Aider.
You install and log in to each yourself.

**Integration.** The small piece Vendetta installs into a provider (hooks, an extension, Claude's Mod)
so the agent reports its state. Without one, an agent is listed with an unknown state.

**Conversation.** One provider session and its history. It outlives the process: an ended conversation
can be restored.

**Chat.** A conversation as the apps show it: messages, the agent's replies, its state, and
what it asks.

**State.** What an agent needs right now: working, a question, an approval, ready, unknown, or
exited.

**Question.** A choice an agent asks through its own question tool. It reaches you as buttons.
Claude Code, omp, and OpenCode have such a tool.

**Approval.** A provider's permission dialog for a tool call. Only you answer one: at the
terminal, or for Claude Code in the iPhone and web apps with **Allow once** or
**Deny**.

**Managed agent.** An agent Vendetta started, in its project's Agents tab. Agents you start by hand are
listed too and stay where you started them.

**Ephemeral chat.** A chat that is stopped and deleted once it has been idle for a while, 30 minutes by
default.

**Kept.** A conversation marked so auto-delete never removes it.

**Muted.** An agent whose turns, questions, and approvals notify nobody. Its own alerts and
timers still sound. Agents a manager starts begin muted.

## Places you look

**Worker.** The background process everything talks to, one per user. Start it with
`vendetta notify start`.

**Scheduler.** The process that runs schedules at their time. `install.sh` sets it to run at login.

**Chooser.** The screen in your terminal that lists projects and agents and jumps to any of them:
`vendetta tui`, or <kbd>Alt</kbd>+<kbd>S</kbd> in tmux once you bind it.

**Overview.** The dashboard of four lanes: Needs you, Working, Ready, and Ended today. It is in
the chooser (<kbd>w</kbd>), the web client, and the iPhone app.

**Web client.** The browser app, served by your own machine on the app port.

**App endpoint.** The private address your devices connect to. It listens on loopback until you
publish it.

**Pairing.** Connecting one device with a one-time code. Each browser and phone is its own paired
device, and you can revoke any of them.

**Simple and Advanced.** Two levels of the apps. Simple shows chats and little else; Advanced adds the rest.

**HUD.** Cards over your desktop windows that list agents, tasks, and alerts without taking
the keyboard.

**Project.** A group of agents that work in one place, usually a git repository. With tmux, a
project is a tmux session.

**Agents tab.** The pinned tmux window in each project where managed agents run.

**History.** The list of recent activity and exited conversations, kept for seven days.

**Restore.** Bringing back one exact ended conversation: <kbd>Enter</kbd> in the chooser's
history, or a new message in its chat or topic.

## Agents that lead agents

**Master.** One trusted agent that lists, reads, prompts, and answers the others for you through
`vendetta agent`. It is optional, and it never answers an approval.

**Manager.** A Master for part of the work, usually one project: an agent with a team beneath it.

**Team.** The agents a manager leads. Teams nest, and an agent may have several managers.

**Member.** An agent in a team. Its finished turns and questions go to its managers, who tell
you what matters.

**Sub-manager.** A manager that is itself a member of another manager's team.

**Brief.** A manager's or declared agent's first prompt: what it is for and who is in its team.

## Work for later

**Schedule.** A prompt sent on a cron time, once at a set time, or on demand. Each run starts a new
agent, goes to the same agent, or targets one exact conversation.

**Run.** One occurrence of a schedule. Every run is recorded, and a failed or uncertain one
stops its schedule until you check it.

**Webhook.** A URL that runs a schedule when another service calls it.

**Project file.** A `vendetta.toml` at a project's root that declares agents that always run, their
teams, and schedules.

**Declared agent.** An agent a project file names. Vendetta starts it and resumes it whenever it exits.

**Trust.** Your approval of a folder's project file. Nothing in the file runs before it.

**Task.** A personal to-do from a plugin that serves tasks, such as the Personal Hub.

## What agents send you

**Page.** A small HTML page an agent writes as its answer: a checklist, a comparison, a form.
It opens inside the chat, can send your choices back, and keeps its state.

**Pinned page.** A page kept above a chat's messages. A chat holds up to ten.

**Change.** An agent's committed work on one branch, shown with its revisions and diffs so you
can read and comment on it.

**Mark.** A note you attach to a place: a box on a photo, a frame or a segment of a video, a
moment in an audio file, a line of a change. The agent gets your marks numbered.

**Progress.** An agent's own todo list, shown above the message box while it works.

**Alert and timer.** A sound an agent sets off on your devices, now or after a countdown. It is heard
with notifications muted.

**Live Activity.** An agent's status on the iPhone lock screen.

**Voice note.** A recording you send as a prompt. It reaches the agent as its transcript.

**Queue.** Messages you line up for after the agent's current turn.

## People and containers

**Admin.** The person who installed Vendetta and runs it. People are added under the admin's
account.

**Person.** Someone the admin adds. They get a Vendetta of their own on the same computer, with
their own chats and paired devices. The command line calls this an instance.

**Machine.** One container that runs a project's agents on a private clone of the project.

**Container project.** A project whose agents run in a machine. Inside, Claude Code runs without asking for
approvals, and the container is the boundary. Machines run Claude Code only, and a container project has no Master inside it.

**Share.** Giving another person on the same computer a whole container project. They prompt,
answer, and start agents in it; stopping and deleting stay with the sharer.

**Claude proxy.** The plugin that serves the admin's Claude login to machines through a socket, so no
token is ever inside a container.

## The pieces underneath

**Host.** A terminal Vendetta can read, type into, and launch in: tmux or Kitty. Agents outside
every host are still listed.

**Plugin.** A separate program the worker starts and supervises. Messaging, the HUD, dictation,
tmux, and the overview are plugins, and you can write your own in any language.

**Tailnet.** A private network between your own devices, made with Tailscale. It is the documented
way to reach your machine from a phone.
