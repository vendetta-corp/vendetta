# Telegram and Discord

Messaging gives each conversation its own Telegram topic or Discord channel. The
`vendetta-telegram` and `vendetta-discord` plugins are supervised by the notification
worker, each on its own, so there is no other daemon to run. They handle all five
providers, in tmux or in any other terminal. Only the configured owner can send input.
The `vendetta-app` plugin serves the [iOS and web apps](apps.md) with the same
routing; most of the commands and behavior below apply to them too.

```sh
vendetta notify status   # plugins: telegram=running, discord=running
```

## Telegram setup

Enable **Topics** for your bot in @BotFather, then:

```toml
[master.start]                # optional: a Master (docs/master.md)
harness = "claude"

[plugins.telegram]
owner_id = 123456789          # your numeric user ID
token = { env = "VENDETTA_TELEGRAM_TOKEN" }
# or a command that prints only the token:
# token = { command = ["op", "read", "op://Vault/Item/password"] }
```

A token `command` runs as a literal argv, with no shell, within 8 seconds. Unlock
your password manager before starting the worker. Tokens are kept only in memory.
Stop any other poller for the same bot.

Saving the table starts the plugin, or restarts it when it changed; it reads the token
as it starts.

**New conversations.** Message an unbound topic to open a picker:

- choose **New chat** (a conversation in Chats, in a folder of its own), a project
  (Chats first, then recently active), or type a project name or path;
- choose a provider the worker launches (`[harnesses]`), and for omp or Claude a profile,
  then press **Start**; it starts in the worker's launch terminal (`[launch] terminal`);
- once the agent is identified, choose whether your first message becomes its prompt.

`/session` starts another conversation from an existing Telegram chat, and `/cancel`
leaves the picker. Optional profiles:

```toml
[[master.sessions.profiles]]
provider = "omp"                      # a harness that takes session profiles
name = "reader"
description = "Read and search only"
skills = []
tools = ["read", "grep", "glob", "web_search"]

[[master.sessions.profiles]]
provider = "claude"
name = "claude-reader"
description = "Claude read/search tools"
tools = ["Read", "Grep", "Glob"]
```

`provider` is required. Omitted fields inherit native settings, and empty lists
disable that capability.
A profile is fixed for the conversation's lifetime. It selects launch options only:
an agent on your host runs as you, unsandboxed; a sandbox project's agents run in its sandbox.

**Topic titles** start with the agent's state: `◌` starting, `▶` running, `✓` ready,
`▷` team working (a manager done with its turn while its team still works; it takes
messages as a ready one does), `?` question, `⚠` approval, `○` unknown for over 10
seconds, `■` exited while running. Exited topics stay
and keep their last title, without a notice. A new message in one restores that
exact conversation.

## Discord setup

- In the [Developer Portal](https://discord.com/developers/applications), create a bot
  with **Message Content Intent**.
- Create a private category: deny View Channel to `@everyone` and allow it for you and
  the bot. Add a `#control` channel inside it with synced permissions.
- Grant the bot Manage Channels, View Channel, Read Message History, Send Messages,
  Attach Files, Embed Links, and Pin Messages.

```toml
[plugins.discord]
owner_id = "123456789012345678"   # quoted IDs
guild_id = "234567890123456789"
category_id = "456789012345678901"
channel_id = "345678901234567890" # #control
token = { env = "VENDETTA_DISCORD_TOKEN" }
```

Discord layout and behavior:

- Each project gets a private category copied from yours, and each conversation a
  channel inside it. Channel names don't change after creation. Chats, which holds the
  Master and your chats, is kept as the top category, the Master's channel first in it.
- Each channel has a pinned status card with **Open**, **Latest reply**,
  **Refresh**, and **Stop** (interrupt only). A manager whose team still works
  shows **Team working**, listed with the running ones, and an idle one names the member
  that works or waits for you. A team member whose
  managers all work in other projects is marked **Managed by** its oldest such
  manager, linked to that manager's channel, on its card and in the dashboard.
- `#control` has a pinned dashboard with filtered, paged views of all
  conversations, and text there goes to the Master.
- After downtime, missed messages are recovered from channel history, in order.
- Slash commands are typed as ordinary message text.

## Commands

| Command | Effect |
| --- | --- |
| `/help`, `/agents` | Commands; live agents and idle-timeout eligibility |
| `/status` | Whether the agent can take a prompt now, and why not |
| `/usage`, `/cost`, `/stats`, `/context` | The agent's model, context, tokens, cost, and plan limits, from its own records; Claude's usage panel never opens in its terminal |
| `/read` | Read-only terminal snapshot (untrusted) |
| `/progress` | The agent's Progress in full (omp and Claude natively, any agent through `vendetta agent plan`); your personal tasks in the Master's topic |
| `/queue <prompt>`, `/q` | omp's native queue: a follow-up without steering |
| `/stop` | Telegram and app: SIGTERM the agent once; its conversation and topic stay restorable. Discord: interrupt the turn; with the agent idle, drop what waits on its terminal or is being transcribed. |
| `/delete` | Delete the agent and its topic: after Yes/No confirmation on Telegram and in the app, at once on Discord |
| `/undelete` | Take back a deletion that waits for the agent's computer |
| `/photo <path>` | Send an image file from the agent's host or sandbox; a relative path starts at its directory |
| `/new` | Reset an idle omp conversation in the same topic, on Telegram and in the app. While its last answer is still on its way, nothing is reset and the chat asks to send it again. For Claude, use `/clear` locally. |
| `/mute`, `/unmute` | Mute the topic's agent, or unmute it (see below) |
| `/keep`, `/unkeep` | Keep the topic's conversation from auto-delete, or stop keeping it |

Other slash commands go to the provider literally. Claude's built-ins that open a panel in its terminal never run from a chat: `/mcp`, `/memory`, `/agents`, `/skills`, `/hooks`, `/permissions`, `/tasks`, `/diff`, `/doctor`, and `/release-notes` are answered in the chat; others, such as `/config` or `/resume`, are refused with a line saying they open in the terminal. Optional: register `queue` and
`transcribe` with BotFather's `/setcommands` so they appear in the menu.

## Talking to agents

- **Text** goes to the topic's agent while it is idle, ready, or running, as a
  normal prompt and never an interrupt. In the root chat it goes to the Master.
  While the agent waits for an approval, or Vendetta can't tell what it is doing, the
  message waits and then goes by itself.
  Telegram reacts 👍 when the agent accepts a message and 👎 when it rejects one.
  A message the agent accepted but will never read, as when Claude drops it after
  Escape in its terminal or Codex's turn is stopped before it, turns 👎 with a "Not delivered" notice (Discord gives
  the notice alone); send it again to retry. Nothing is resent for you.
- **Replies** from omp, Codex, Claude, OpenCode, and Antigravity come from their transcripts,
  formatted. An OpenCode terminal without Vendetta's plugin, or with an older one, writes none: its chat
  says so.
- **While it works**, one message is edited as the agent goes; the apps label it
  Activity. It holds commentary and quoted reasoning:

  ```toml
  [plugins.telegram.progress]   # or [plugins.discord.progress]
  commentary = true
  reasoning = true    # may contain sensitive context
  tool_calls = false  # one line each: `⏺ Tool “description”`, else `⏺ Tool(input)`
  ```

  The app always receives readable reasoning, marked as thinking, and the tool
  call lines; each device's Show thinking and Show tool calls settings show or
  hide them.
- **Progress** is the agent's todo list. When the agent makes a plan, the chat gets it
  once in full, `Progress 0/5` and each item; each change after that posts one short
  line, such as `Progress 2/5 · ✓ Fix login · ▶ Tests · + Docs`, edited in place while
  it is the newest message. These messages notify no one
  ([Progress](https://docs.vendetta.sh/using/progress/)).

- **Questions** from omp, Claude, OpenCode, and Antigravity appear as buttons, with multi-select,
  custom answers, and cancel. For a custom answer, reply to the question, or
  choose **Other / custom**: the app puts your message box in reply to the card,
  Telegram opens a reply, and Discord posts a prompt to reply to. A message sent
  while a question is open waits, shown Queued in the app and said so in Telegram
  and Discord, and goes once the question is answered or cancelled. A receipt confirms
  what was accepted. Answering locally removes the buttons. While the agent's worker
  can't be reached, its card stays open and a press says why nothing was sent.
- **Approvals** are never offered in Telegram or Discord: answer a permission dialog in
  the terminal, or a Claude Code or omp one, plans too, in the [apps](apps.md#questions-and-approvals).
  A message sent meanwhile waits until the call it asks about is done; `/stop` drops it.
  Antigravity's permission prompt, read off its terminal, comes to every chat as a
  card with its own options, as below.
- **Claude's own prompts** in its terminal, such as its offer to switch models after a
  flagged message, its usage-credit consent, or an MCP server's request, come to every
  chat as a question card when Claude runs in tmux or Kitty: pick an
  option, or reply to the card with one, or with the text an MCP form's field asks
  for. A form's checkbox is ticked when you press Accept. Vendetta types your answer into Claude's terminal and checks the dialog closed;
  if it did not see it close, the chat says so and you check the terminal. Messages you send
  meanwhile wait.
- **Codex's questions** in its terminal, one the agent or an MCP server asks, come to
  every chat as a question card when Codex runs in tmux or Kitty, with their options and
  Cancel (Esc), which for the agent's own question also ends its turn, or closes the notes
  open there. Pick an option, or reply with your own words where it takes them: Vendetta
  types them into Codex's field, in place of what is there. If Codex does not take them, a new card says why. Messages you send meanwhile wait.
  Codex tells of an MCP server's question only in its terminal title: if you set
  `tui.terminal_title` in Codex's config, keep `activity` in it.
  Codex's newest models can also ask without waiting: that question comes as the agent's
  message, and your next message answers it.
- **Something open in Claude's, Codex's, or Antigravity's terminal** when your message arrives: a view
  that only shows in Claude (`/mcp`, settings, `/memory`, `/hooks`, `/help`) is closed
  with Esc and your message sent, with one line saying so. A picker or dialog with
  numbered options becomes a card with those options and Cancel (Esc). Anything else
  Claude reports, and Codex's lists and longer menus, shows its text with Dismiss
  (Esc, or in Codex's transcript the key that closes it) and Leave it. Your message waits until it closes; nothing is typed into it. A
  screen Vendetta does not recognise holds nothing, except in Codex, where a message is typed
  only into its empty message box: while a draft or anything else is there, it waits, and
  the chat says why. A form an MCP server opens in the instant a message is entered may take
  its Enter; the chat then tells you to look at the terminal.
  A message to a Codex conversation its background server runs goes past an open menu, its
  card showing or not; a slash command waits. If Vendetta cannot read the terminal, a
  message it has to type is not sent and the chat says why; send it again, or type it there.
  A card already shown stays until the terminal shows its dialog closed. In omp and OpenCode your
  messages go past anything open in their terminal; only a slash command waits behind one of
  their selectors or dialogs, on a card with its text, Dismiss (Esc), and Leave it, and
  messages you send after it wait behind it. If Vendetta cannot check the dialog while something
  waits, the chat says so once: cancel the message in the apps, or send `/stop`. Other MCP forms, such as one of
  several fields or a number, and Claude outside tmux and Kitty get a message instead,
  "Claude is asking in its terminal:", with the question and its choices; answer it there.
  Once it closes, the message says so. A panel left open while Claude works is never told
  as a question.
- **A card that can no longer be answered** loses its buttons in the iPhone and web
  apps and says why. If the agent exited, the card says to send a message, which resumes
  the conversation. If another process took the conversation over, the dialog closed or
  changed in the terminal, or Vendetta can no longer reach the session, nothing here
  answers it. A question still open when Vendetta restarts is asked again on a new card.
  Pressing such a card sends nothing and tells you why.
- **Photos**: JPEG, PNG, and WebP images up to 8 MiB each:
  - omp and OpenCode receive them natively;
  - other providers get a private file path on the agent's own machine.

  An album or reply-to-image batch is at most 10 images and 16 MiB, submitted in
  order. If any image fails, none is sent.
- **Files** arrive as private file paths with their caption, kept in a private cache
  for a day: up to 20 MiB from Telegram, whose Bot API downloads no more (send
  uncompressed for originals, such as HEIC), and up to 256 MiB from the app, which
  uploads larger files and videos in resumable pieces. Videos from the app also play
  in the chat. For an agent on another machine (another worker's, or any from the
  coordinator's app), files and photos are written on its worker, and the images its
  replies name are read there.
- Discord takes one image per message and no other files.
- **Images from agents**: final-answer images, tool screenshots, and local image
  links are sent to the topic.
- **Files from agents**: a final reply's links to local PDFs, archives, office
  documents, and text files (`.pdf`, `.zip`, `.docx`, `.csv`, `.txt`, `.md`, and the
  like; absolute paths or `file://`, at most 10 a reply) come as documents after
  its text: up to 20 MiB on Telegram, 10 MiB on Discord, 64 MiB in the app. One that
  is larger, or not what its name says, stays a link with a line saying why.
- **Voice**: with transcription enabled, a voice note becomes a prompt. After the
  agent accepts it, the transcript is posted back. Replying to a voice note includes
  its transcript as context. A note longer than the plugin's `voice.max_seconds`
  (15 minutes by default) is cut there: its first part is sent, and a notice says
  how much. While a note is transcribed your other chats go on, and
  what you send after it in the same chat follows it.
- **A voice note that fails** before it reached the agent (transcription, a
  download, or the agent starting a question meanwhile) is told in the chat. On
  Telegram and Discord the notice has a **Retry** button for an hour, until the
  plugin restarts, that fetches and transcribes the same note again; the app
  keeps the recording on the device and offers to send it again. A note over
  20 MB on Telegram cannot be fetched and gets no Retry.
- **Replying** to an earlier text message, yours or the agent's, sends up to
  2,000 characters of it (on Telegram, just the part you quote) as quoted context
  before your message. Replying to a question's prompt answers it instead.

- **Links to other agents**: an agent can link another agent's chat, or one of its
  replies, as `vendetta://conversation/…` (the `vendetta` skill tells it how). The
  app opens them in place. Discord links to that channel or reply message; otherwise
  it is a web link ([Links](apps.md#links)) when `[plugins.app] public_url` is set,
  and is shown as its label alone without it.

**Muted agents** keep their topics current, but Telegram delivers their messages
silently and Discord suppresses their notifications; `/mute` and `/unmute` in a topic
change it ([Muted agents](notifications.md#muted-agents)). Worker notes in a topic are
always silent ([Quiet notes](notifications.md#quiet-notes)).

**Secret requests**: when an agent asks for a password or token
([`vendetta secret`](protocol.md#secrets)), its topic gets a card naming the agent, the
item, and the agent's reason and command, with **This session**, **Once**, **Project,
8 h**, **Always**, and **Deny**. It sounds even in a muted topic and expires after 10
minutes; once decided here or anywhere else, it says how it ended. A save goes to the
vault the agent named; pick another in the app. To show no cards here:

```toml
[plugins.telegram]   # or [plugins.discord]
secret_approvals = false
```

Cards come back once you remove it and [confirm](secrets.md#what-agents-see) that.

Input is refused while the agent has a pending approval, is in an
unknown state, or has been replaced by a new process. A refused message is never
replayed later; send it again.

**Voice transcription** uses the speech plugin's [transcription](voice.md#transcription).
Without `[plugins.speech.transcription]`, voice notes are refused, unless this is a person's
Vendetta that takes the admin's services ([voice for people](voice.md#for-people)). One that
arrives while the speech plugin is still starting, as just after the worker restarts, waits
for it, up to 30 seconds.

```toml
[plugins.telegram.voice]   # and the same in [plugins.discord] and [plugins.app]
max_seconds = 900  # 60–1800: one voice note, or all of an app send's voice
```

## When the agents can't be reached

A message sent while Vendetta can't reach its agents, as when a computer's connection just
dropped, waits and says so. It goes by itself, once and in the order you sent it, also after
the messaging service restarts. `/stop`, or Stop in the apps, takes it back before it goes.
On Telegram and Discord, a message that Vendetta was still passing on as it ended is read there
again and goes once. If it is gone there (you deleted it, or Telegram dropped it after a day), the
chat asks you to send it again.
A message to a deleted chat is refused.

A message waits the same way for an agent that can't take it yet: its sandbox isn't linked or is being updated,
its computer is away, or the agent is still starting, as right after Vendetta restarted. In the
apps the message shows what it waits for, with Cancel.

## Stopping and deleting

- `/stop`, crashes, and the [idle timeout](agents.md#idle-timeout) keep the conversation
  and topic. A new message restores the conversation. An agent that `/stop` does not end
  at once is said to be still stopping: what you send meanwhile waits, and restores the
  conversation once the agent has exited, or up to 15 minutes later when its last answer
  may not have arrived. `/queue`, and messages in the root chat, are refused until then.
  An agent that still runs after 15 minutes gets what waited, and the chat says so;
  `/stop` then tells it again.
- `/stop`, and Stop in the apps, drop what still waits for the agent, a voice note being
  transcribed included, and the chat says how many messages that was. A restart keeps
  them for the restarted agent, or restores the conversation with them if the agent
  did not come back. If the agent exits by itself, what waits restores the conversation,
  once: if the agent exits again, the chat says what did not go.
- An agent that waits on an approval or a question is not ended by `/stop` or `/delete` in
  Telegram and the app: the chat says so, and you answer it first.
- `/delete` (after **Yes, delete** on Telegram) SIGTERMs the exact agent once; its topic
  is deleted after it has exited. On Telegram and in the app, a `/delete` whose agent has
  not exited after 15 minutes is given up, and the chat says so. If the conversation was
  resumed or kept meanwhile, nothing is deleted. Auto-delete and ephemeral chats delete topics the same
  way ([Keeping and deleting](agents.md#keeping-and-deleting)).
- Deleting a topic in Telegram itself does not stop the agent: the Bot API reports no
  such event.

## Uncertain operations

Telegram and Discord can lose a response. When Vendetta can't tell whether
something happened (a prompt, launch, stop, deletion, or reply), it **never repeats
it**:

- A prompt (text, voice, photos, or a question answer) is marked on its own message
  as possibly not arrived. The chat takes your next message at once.
- A notice of Vendetta's own holds nothing up, whether or not it arrived.
- What asks you something (a question, a terminal dialog, an approval, a secret
  request, a `/session` menu) is shown again until it arrives or closes: after 15
  seconds, then at longer waits of up to an hour, and at once when you write in the
  chat. It says that it is shown again, and once it has arrived only its buttons work.
- For anything else the affected conversation pauses. On Telegram and in the app,
  after 15 minutes the operation is retired with a notice asking you to check the
  agent terminal. An uncertain reply is dropped without one.
  A reply cut off as the messaging plugin itself ended holds nothing: the chat takes
  your messages once the plugin is back. What was not posted of it is not sent later; the
  app's history has it whole.
- An uncertain deletion counts as done.
- The app looks whether it already has a new agent's chat, and makes the missing one.
- An unconfirmed tool image is skipped at once, so the final answer still arrives.
- A send the platform refuses is not uncertain: a rate-limited reply waits and is
  sent later; any other refused part is skipped. The worker's log names the reason.

To retire a Telegram one sooner, stop the worker, then:

```sh
vendetta telegram recovery list
vendetta telegram recovery retire --checkpoint BASENAME --revision REVISION \
  --operation OPERATION --without-replay
```

Checkpoints in `~/.local/state/vendetta/notifications/` hold IDs, cursors, and
receipts, never credentials, prompts, or replies. Don't delete them to force a
retry. A chat whose checkpoint is out of step is dropped as it loads, with a
log line. If a platform's checkpoint can't be read at all, its chats stop
updating and you get an alert naming the platform.

`worker.log` records each message's handling as `messaging_delivery` lines with IDs
and fixed categories, never content; a `rejected` line's `reason` says why, such as
`question_open` or `worker_not_running`. [Delivery log](delivery-log.md) lists every code. Bot chats are not end-to-end encrypted.

## Telegram group

`[plugins.telegram-group]` (`vendetta-telegram-group`) shares a single agent 1:1 with a
Telegram group chat. Give it its own bot token, separate from `[plugins.telegram]`, so two
pollers never share one bot:

```toml
[plugins.telegram-group]
token = { env = "VENDETTA_TELEGRAM_GROUP_TOKEN" }
allowed_user_ids = [123456789]       # default whitelist of Telegram user IDs

[[plugins.telegram-group.groups]]
chat_id = -1001234567890             # negative group or supergroup chat ID
project = "vendetta"                 # optional project name, id, path, or basename
title = "^backend-.*"                # regex matched against the agent's title
# id = "vendetta:conversation:..."   # or exact conversation_key, process_key, session_id, id, or declared.id
# allowed_user_ids = [123456789, 987654321]  # overrides top-level allowed_user_ids when non-empty
# auto_resume = true                 # resume an exited or idle-stopped match on message
# label = "ops-group"                # optional 1–40 char single-line prompt label
```

- **Authorization and addressing.** Only positive user IDs listed in the group's
  `allowed_user_ids` (or the top-level `allowed_user_ids` default when empty) can reach an
  agent, and only when they mention `@bot`, or reply to one of the bot's messages or to their
  own message that was addressed to the bot.
  `/status` and `/help` answer locally; other messages prompt the bound agent only while
  it is idle, and final replies are posted back to the group (and the same forum topic
  `message_thread_id` when sent in a supergroup with topics enabled).
  Turn the bot's privacy mode off in BotFather (`/setprivacy` → Disable), then remove and
  re-add it to the group: with privacy on, Telegram may withhold `@bot` mentions. The
  plugin still acts only on mentions and replies from listed users. Only replies to turns started from the group are posted back to the
  group.
- **Waiting and failures.** While the agent is working, waiting on you or a usage limit's
  reset, or on another group turn, a message waits, marked 👀, and goes once the agent is
  free, oldest first, one turn at a time; up to 20 wait per group, in memory only, so a
  plugin restart drops them. When the plugin restarts, each message or album it had not yet sent
  to its agent gets a short reply asking to send it again; a crash, or Telegram not answering,
  leaves out that reply. The group never sees why a message waits or fails: a message no agent
  took gets 👎 (🤷 when delivery is uncertain), and the reason (delivery failed, binding
  conflicting, ambiguous, or matching no agent) comes to you as an alert. You also get one when an
  answer may not have reached the group: it also answered a prompt of yours, the agent stopped at a
  usage limit or an error, it exited, it or its transcript could not be reached, or Telegram may
  not have posted it. That is decided ten minutes after the agent stops, or after 30 seconds when
  only this keeps another message waiting; an answer that comes before then is posted, after a
  restart of the agent too. A message you ended yourself, by interrupting its turn, or by
  clearing or deleting its conversation, brings no alert. Questions and
  approvals reach you as usual and are not announced in the group.
- **Fleet lease.** On a fleet with a [coordinator](coordinator.md#jobs-that-run-once),
  `vendetta-telegram-group` runs under a single-worker lease (`telegram-group`) so only
  one host polls the bot token at a time; while the coordinator is unreachable, it keeps
  running on its current holder. A new holder knows a follow-up only by the `@bot` in the
  message it replies to.
- **Strict 1:1 binding.** Each `[[plugins.telegram-group.groups]]` entry binds one
  negative `chat_id` using `title` (regex) and/or exact `id` (`conversation_key`,
  `process_key`, `session_id`, `id`, or `declared.id`), optionally narrowed by `project`.
  Resolution is strictly 1:1: ambiguous matches (more than one matching agent or
  resumable conversation) are refused rather than picking arbitrarily. `auto_resume`
  defaults to `true`.
- **Bindings live in config.** Put the same `groups` in `config.toml` on every worker
  that may hold the lease.
- **Media both ways.** Addressed messages (or replies to a photo, video, audio, or
  document while mentioning `@bot`) can include photos, image documents, documents
  (PDF, DOCX, XLSX, etc.), videos, audio, voice notes, and multi-item albums
  (`media_group_id`), downloaded through `getFile` into the private 24-hour expiring media
  store and handed to the agent by private local path. The images in the agent's final reply,
  and the local images, videos, audio, or files it links in Markdown, are sent back to the group
  (`sendPhoto`, `sendMediaGroup`, `sendVideo`, `sendAudio`, or `sendDocument`) in the same
  forum topic, replying to the asker's message. A tool's screenshots are not. An agent on another
  computer sends its images only, and a sandboxed one no images or files: a note in the group
  says what was left out.
- **Sandboxing.** Because whitelisted group members can prompt the bound agent, run
  shared agents inside a [sandbox](sandboxes.md) project whenever other people are
  listed in `allowed_user_ids`.
- **Posting from agents (`telegram-group` service).** Only replies to turns started
  from the group are posted automatically. Any of the owner's agents (never group
  members) can post text (rendered as Markdown like replies) and local files to a bound
  group—optionally into a forum `topic`—via the worker's `telegram-group` service:

  ```sh
  vendetta service call telegram-group post '{"chat": -1001234567890, "text": "**Deploy done**", "files": ["/tmp/report.pdf"]}'
  vendetta service call telegram-group post '{"chat": -1001234567890, "topic": 42, "text": "Topic update"}'
  ```
