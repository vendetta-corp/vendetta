---
title: Agent skills
description: What an agent can send its owner through Vendetta, and the commands and conventions it uses to do it.
---

What an agent can send its owner beyond a text reply, and how. Agents learn it from four :term[skills]{id=skill} that ship with Vendetta, so a prompt or brief need not repeat it. The pages call the person an agent works for the :term[owner].

## The four skills

| Skill | Teaches an agent |
| --- | --- |
| `vendetta` | What the owner sees, media in replies, questions, messages it receives, follow-ups, changes, links, passwords from the owner's password manager, and the basic `vendetta agent` commands with what they print |
| `vendetta-teams` | Being in or running a team: when to end a turn, team updates, reminders, idle members, deleting members, question and permission lifetimes, finding a conversation, diagnosing a failed send, Claude logins, people, sandboxes, and project files |
| `vendetta-pages` | Ready apps (`vendetta apps list`), and answering with an interactive HTML page |
| `vendetta-alerts` | Alerts, timers, and Live Activities |

`install.sh` puts them in `~/.agents/skills` and links them from `~/.claude/skills` and `~/.codex/skills` when those exist. Claude Code reads the `vendetta` skill from its Mod's folder. Command and configuration references are generated from the code and checked in CI: the [command reference](/running/commands/) and the [configuration reference](/running/configuration-keys/). The Mod and the omp extension add one line pointing at it to each root session's system prompt, never to a teammate's or a task agent's.

An agent in a :term[sandbox project] gets these four skills, written at each start. The admin gives it another with `vendetta share TARGET --skill NAME`, on `everyone`, a person, or one project. See [Sharing](/running/people/#sharing).

The sources are in `integrations/skills/`.

## What reaches the owner

| | App and web client | Telegram and Discord |
| --- | --- | --- |
| Replies, progress, images, questions | Yes | Yes |
| Pages | In the chat, where sending and saving work | The link, which opens the web client |
| Alerts and timers | Sound and countdown | Not shown |
| Live Activities | iPhone lock screen and Dynamic Island | Not shown |

The final reply arrives as a chat message drawn as Markdown. While the agent works, the owner sees its commentary between tool calls, its thinking, and its todo list. Tool output, command output, and files the agent read are not in the chat.

This holds for Claude Code, omp, and Codex, whose transcripts Vendetta reads. Other providers reach the owner as a snapshot of their terminal.

## Media in a reply

In Claude Code, omp, and Codex, a local file linked in the final reply is attached to the chat. Use an absolute path or a `file://` URL:

```markdown
![Dashboard after the fix](/tmp/dashboard.png)
[The new intro](/home/me/site/out/intro.mp4)
[Soft whoosh](/home/me/site/sfx/whoosh-1.wav)
```

| Kind | Formats | Limits |
| --- | --- | --- |
| Images | PNG, JPEG, WebP | 10 per reply, 8 MiB each |
| Videos | MP4, MOV, WebM, MKV, AVI; converted when not H.264 or HEVC with AAC | 10 per reply, 256 MiB each, 1 GiB together |
| Audio | M4A (AAC), MP3, WAV (PCM), FLAC | 20 per reply, 256 MiB each |

- Only the final reply counts. A path inside a code span or block stays text, and a web URL stays a link Vendetta never fetches.
- Vendetta keeps a copy of what was sent, so the agent can rewrite the file while the message keeps showing what the owner first saw.
- Other formats stay links, and so do videos, audio, and subtitle tracks from a sandbox; its images attach. Telegram and Discord get a video's link.
- In Claude Code and omp, images a tool returns to the agent, such as a screenshot it read, reach the chat too.

### Subtitle tracks

A video with a voice-over, captions, or text on screen can carry timed tracks, which the owner reviews cue by cue in the app. Name them after the video and link them beside it:

```text
intro.mp4
intro.narration.srt
intro.onscreen.srt
intro.narration.bg.srt
```

Tracks are UTF-8 SRT or WebVTT with cues in time order, at most 6 per video.

## What else they teach

| Topic | The agent uses | The owner's side |
| --- | --- | --- |
| Questions | Its provider's question tool: Claude Code's `AskUserQuestion`, omp's `ask`, OpenCode's. Approvals stay with the owner. | [Agents](/using/agents/) |
| Progress | Its todo tool, or `vendetta agent plan set "done:Survey" "in_progress:Build" "Test"` | [Progress](/using/progress/) |
| Pages | One self-contained HTML file in `~/.local/state/vendetta/pages/`, checked with `vendetta page check FILE`; `window.vendetta.send` and `vendetta.state` inside the app | [Apps](/using/apps/), [A checklist page](/guides/checklist-page/) |
| Alerts and timers | `vendetta alert "Build finished" --in 5m`, `vendetta timer 25m "Pomodoro done"`; `VENDETTA_AGENT="$(vendetta agent key)"` for a detached script | [Notifications](/using/notifications/) |
| Live Activities | `vendetta live start`, `update`, `end` | [Progress](/using/progress/#on-the-lock-screen) |
| Follow-ups | `vendetta schedule add --at "tomorrow 09:00" --prompt "…"`, targeting its own conversation | [Scheduling](/using/scheduling/) |
| Changes | `vendetta diff open "Retry fix"`, `diff show`, `diff addressed ID 1 2` | [Changes](/using/changes/) |
| Links | `vendetta://conversation/…` and `vendetta://page/…`, copied as `vendetta agent` prints them, never built | [Agents](/using/agents/) |
| Passwords and tokens | `vendetta secret search`, `secret exec`, `secret save --from`; each read waits for the owner | [Secrets](/using/secrets/) |
| Other agents and teams | `vendetta agent create`, `find`, `list`, `send`, `transcript`, `answer`, `adopt`, `release`, `ack`, `delete`; a Vendetta agent for longer work, the harness's subagent for a bounded lookup; exit 1 with `rejected` changed nothing, exit 2 is uncertain | [Master and teams](/using/master/) |
| Plugins' services | `vendetta service list`, `vendetta service call SERVICE METHOD '{…}'` | [Write a plugin](/building/write-a-plugin/) |

`vendetta COMMAND --help` and the [command reference](/running/commands/) have every option, and for `vendetta agent` the JSON each command prints.

## What an agent receives

What the owner sends from the apps reaches the agent as an ordinary prompt, with a few conventions the `vendetta` skill explains:

| From the owner | The agent gets |
| --- | --- |
| A voice note | Its plain transcription |
| A reply to an earlier message | The quoted context, then the new message |
| Photos and files | Images, or private file paths |
| Marks on a photo, video, or audio file | The owner's text, then a `Vendetta marks:` block with each numbered mark and note |
| Marks on a change | A `Vendetta page marks:` block with the file, lines, and note for each |
| A message from a page | The text, after a line naming the page and its file |
