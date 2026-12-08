# Features

Every user-facing feature, from a read of the docs and the code on 2026-11-17. The
site's /features page, the clip list, and the docs' "Using it" pages are built from
this file. "Apps" means the iPhone app and the web client; both have a feature unless a
surface is named.

Tiers: **Lead** gets its own landing section and film beat. **Card** gets a card on the
landing page and a clip. **List** appears on /features and in the docs.

## Lead

| Feature | What it is, exactly | Why it leads |
| --- | --- | --- |
| Agents by what they need | Every agent on the machine, any provider, sorted into Needs you, Working, Ready, Ended today, in the terminal and the apps | The core |
| Questions and approvals as cards | Single or multi-select with a recommended option, steps with a review page, your own answer, a note. Claude Code's permission dialog with the command, the reason, and its own buttons. Answer on the overview card too. | The moment that sells it |
| One conversation on every screen | Terminal, web, and phone show the same agent. A prompt from anywhere shows everywhere. Delivery marks say Waiting, Read, or Not delivered. | Owner's selling point |
| Talk and listen | See "Voice" below | Owner's selling point; rare elsewhere |
| Point at the frame | See "Marks" below | Owner's selling point; nothing like it for video work |
| See what it's doing | See "Progress" below | Owner's selling point |
| Agents that lead agents | Master, managers, nested teams, a project file | The founder story |
| Share a project | Whole project, signed messages, notes between people the agent never sees | The friends and family story |
| Simple and Advanced | See below | Makes sharing with non-technical people believable |
| Plugins | Most of the product is plugins; write your own in any language; pages drawn natively in web, iPhone, and terminal | Owner's selling point |
| Yours | Self-hosted; approvals yours alone; nothing uncertain repeated; input pinned to one exact process; history holds no conversations | Trust |

### Voice

- **Voice notes.** Hold the mic and release to send; slide left to cancel, slide up to
  lock and keep talking hands-free. Up to 15 minutes by default. The transcript shows
  under the waveform. A note that fails is kept on the device with Retry.
- **Listen.** Any reply read aloud, in the server's voice or the device's own. It starts
  after the first piece and skips code, tables, and thinking. A player bar with pause,
  15 seconds back and forward, and speeds up to 2×. An optional small model can rewrite
  a reply for listening first.
- **Voice mode.** A hands-free conversation: it sends when you pause, reads the reply,
  and listens again. When the agent asks something it says "The agent needs you on
  screen". It keeps going while you look at another chat. **Talk to Master** starts it
  with the Master.
- **Voice in Telegram and Discord.** Voice notes are transcribed and the transcript is
  echoed back.
- **Dictation at the desk.** A key, talk, and the words go to the agent in the focused
  window, or are pasted where there is none. A second key sends to the Master. Up to 30
  minutes, transcribed while you talk. Failed recordings are kept to send again. A
  menu-bar app on macOS.
- **Transcription is yours to choose:** a local command such as Whisper, or a provider.

### Marks

- **Photos.** Draw boxes and highlight strokes on an agent's image, each with a typed
  or spoken note. The agent gets numbered marks and a picture showing where each is.
- **Video.** Mark a single frame or an In and Out segment, with a box on it if needed.
  A filmstrip to scrub, frame steps, 0.25× to 2× speed.
- **Narration and on-screen text.** When the agent sends a video with text tracks, the
  cue list shows a frame at each cue. For any cue: change it to your exact wording,
  remove it, add one after it, or leave a note. The agent re-voices and re-renders.
- **Audio.** Mark a time or a segment on a waveform, so a note names the sample it is
  about.
- **Diffs.** Mark a line, a range, or a file of a change; comments follow the code as
  it moves.
- Up to 20 marks in one reply, sent with typed or spoken words.

This is a review tool for anyone having an agent edit video, sound, images, or code.
It gets its own use case page: **"Edit a video with an agent"**, reviewed entirely from
a phone. The site's own films are made this way, which is the proof.

### Progress

- **Working line** above the composer: elapsed time, the tool call running now, "todo 3
  of 7" and the current step. It opens to the full plan.
- **The plan** is the agent's own todo list, live.
- **In-between responses** can fold into one row that still shows the newest line, with
  the final reply outlined. Settings also show or hide thinking and tool calls.
- **Overview cards** show progress through the todo list.
- **Lock screen.** A status Live Activity with how many agents need you and the
  question waiting longest. An agent can run its own with a title, a progress figure,
  counters, and a countdown.
- **Usage.** Each provider's weekly and 5-hour limits with reset times, on the overview
  and the lock screen, and a per-chat view of the model and how full its context is.

There is no single "progress bar" control in the apps; the working line and the Live
Activity's progress are what exists. Copy says "see the step it's on", not "progress
bar".

### Simple and Advanced

- Every device starts in **Simple**: chats by project, newest first, with three states
  (working, needs you, idle).
- Simple hides models, providers, effort, managers, history, the overview, tasks,
  schedules, plugin pages, the queue, voice mode, the terminal view, usage, and the
  chat settings.
- A link into a hidden screen still opens, with a note and a switch.
- One switch at the top of Settings turns on Advanced.

## Card

| Feature | What it is |
| --- | --- |
| Pages in the chat | An agent answers with an interactive page: a checklist, a comparison, a form. It can send your choices back and keeps its state across devices. Pin up to ten per chat. |
| Changes | Committed work as a change with revisions, merged state, three views, unified or side-by-side diffs, line comments |
| Schedules | Cron, once, or on demand; a new agent, the same agent, or one exact conversation; 1,000 runs of history; a failed run stops until you look |
| Webhooks | A URL that runs a schedule, with signed requests from GitHub, Forgejo, or any HMAC sender |
| Restore | Ended conversations stay listed for a week; Enter, or a message in the chat or topic, restores the exact one |
| Alerts and timers | An agent can sound an alert or start a countdown on your devices, heard even with notifications muted |
| Share sheet | From Photos or any app on iPhone: files, a link, or text to the Master, a recent chat, or a new one |
| New agent from the phone | First message with photos, files, video, or a voice note; pick project, provider, model, effort; or make it ephemeral |
| Queue | Up to 50 messages held for after the agent's turn; reorder, edit, remove |
| Project file | `vendetta.toml` declares always-running agents, teams, and schedules; nothing runs until you trust it |
| Sandboxes | A project's agents in a sandbox, a Docker or Podman container on a private clone, with your logins served through a proxy and never copied in |
| Telegram and Discord | A topic or channel per conversation, progress edited into one message, questions as buttons, voice and photos in |
| Desktop HUD | Cards over your windows for agents, to-dos, and alerts that never take the keyboard; any program can add a section by printing JSON |
| The chooser | See below |

### The chooser, in the terminal

Projects with counts per state · jump hints on every row · a live preview of the
selected agent that you can type into · search across names, paths, providers, and
states · filters for "needs you" and by provider · multi-select for bulk actions ·
start agents and managers · history and restore · schedules, tasks, and a week calendar
as screens · a diff viewer with marks · layouts you arrange · a compact mode down to
20×6 for SSH from a phone · every key rebindable · agents outside tmux listed too.

## List

**Chat.** Rich-text composer with shortcuts and a full-screen editor · drafts that
survive a relaunch · reply with a quote · photo editor (pen, shapes, arrow, text, crop,
rotate) · `@Photo 2` to name an attachment · slash-command suggestions from the agent's
own commands, skills, and MCP prompts · links between chats that open at the exact
reply · interrupt · mute · keep · ephemeral chats · a picture per chat · copy, share,
open in reader · search in a chat and across chats.

**Media.** Videos play in place and full screen · a viewer that pages through every
photo and video in a chat · Picture in Picture · captions menu · uploads up to 256 MB
with progress and resume · camera, drag and drop, paste.

**Lists.** Tree or projects layout · pinned projects and chats · history with resume ·
mark all as read · agents per project · project colours, 12 of them, the same on every
surface.

**Notifications.** iPhone push with an Answer action · web push and desktop
notifications · reading on one device clears the others · ntfy · desktop notifications
and Notification Center.

**Look.** Light, dark, or system · an app colour · match project colours.

**Web.** Keyboard for everything: a letter per screen, numbered list rows, back, jump to a chat, step through chats, answer
and approve on the overview; every shortcut rebindable; `?` lists them.

**iPad.** Split view with the list beside the chat.

**Teams.** Teams nest · an agent can have several managers · members start muted and
their manager relays what matters · team model and effort · reminders for members not
acted on.

**Master.** Lists, reads, prompts, answers, starts, resumes, and renames agents, and
manages schedules. It has no shell and never answers an approval.

**People.** Their own Vendetta in sandboxes · per-person switches for your Claude, git,
services, and Master · limits on memory, CPUs, and sandboxes · skills and MCP servers
shared one by one · their own GitHub · managed from the app with each step shown.

**Tasks.** From any plugin that serves them, such as an Obsidian vault: list, week
calendar, snooze, priority, in the terminal, the apps, and the HUD.

**Terminals.** tmux with an Agents tab per project and agent states in tab labels ·
Kitty as a terminal · desktop-wide shortcuts on Hyprland and macOS · a Kitty HUD.

**Connections.** GitHub sign-in, with your repositories as a source for new projects ·
Tailscale names for your endpoint and each person's.

**For agents.** A skill tells each agent what reaches you: images, video, audio, and
subtitle tracks in a reply; questions as buttons; pages; alerts, timers, and Live
Activities; follow-ups it schedules for itself; links to chats and changes;
`vendetta agent` to start and drive other agents.

**Housekeeping.** Auto-delete for stopped conversations with a dry run · idle timeout
that pauses agents and a message that resumes them · `vendetta config check`.

## What the read found that the plan must handle

| Finding | What to do |
| --- | --- |
| Voice mode, Simple and Advanced, the Listen player, search, the usage dialog, and the chooser's schedules and tasks screens are in the code and barely in the docs | New docs pages; they are among the best features |
| "View terminal" in the apps is a snapshot with Refresh, while the agents' skill says the owner can watch it live | Check which is true before any copy says "live terminal on your phone" |
| The usage strip shows in the apps only, not in the terminal overview | Copy and clips show it in the apps |
| The web client has push but no manifest and no offline shell | Don't call it installable |
| Sandboxes run Claude and omp only, and have no Master | Say so on /friends and /families, since their agents run in sandboxes |
| macOS: omp and OpenCode report no state there | The provider table gets a platform note |
| There is no diagnostic command for a broken install | Worth adding before launch; issue templates need it |
| On macOS dictation always pastes and never submits to an agent | The dictation card says so |
