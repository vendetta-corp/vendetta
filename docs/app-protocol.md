# Native app protocol

The `app` messaging transport serves one WebSocket endpoint, `/v1`, on a
loopback address. A private proxy (for example `tailscale serve`) provides TLS.
Every frame is a JSON text message. IDs are decimal strings.

Plain HTTP `GET` and `HEAD` requests on the same port serve the built web
client from `[plugins.messaging.app] web` (by default
`~/.local/share/muxscope/web` when it holds `index.html`), so the page and its
WebSocket share an origin. Only regular files inside that folder are served.

## Authentication

The first client frame must arrive within 10 seconds and is one of:

| Frame | Reply |
|---|---|
| `{"type":"pair","code":"…","device_name":"…"}` | `{"type":"paired","device":"…","token":"…"}`, then a snapshot |
| `{"type":"hello","token":"…","epoch":"…","cursor":"…"}` | `welcome` plus missed events, or a `snapshot` |

`muxscope-messaging app pair` creates a single-use code valid for 10 minutes;
five wrong codes discard it. The token is shown once and stored by the server
only as a SHA-256 digest. Failures reply `{"type":"error","code":"unauthorized"|"pairing"|"busy"}`
and close. Ten failures in a minute make every new attempt wait. Revoked devices
are disconnected within seconds.

## Synchronization

`snapshot` carries `epoch`, `seq`, `groups`, `topics`, recent `messages`, and
`root_read`. Every later change is an event with a strictly increasing `seq`.
Reconnect with the last `epoch` and `seq`: the server replays missed events, or
sends a new snapshot when the epoch changed (plugin restart) or the bounded log
no longer reaches the cursor. Clients merge snapshots into their own history by
message ID; the server keeps messages and media in memory only.

Events (`type`):

- `group` `{group:{id,name}}`: a project.
- `topic` `{topic:{id,name,state,group,master,read}}`: created or renamed.
  `state` is `running`, `idle`, `question`, `approval`, `unknown`, or `exited`.
- `topic_deleted` `{topic}`.
- `message` `{message}` and `edit` `{message}`: a full message replaces the old one.
- `buttons_cleared` `{topic,id}`, `outcome` `{topic,id,outcome}` (`accepted`/`rejected`),
  `delivered` `{id}` (the router consumed owner input), `read` `{topic,upto}`.

A message has `id`, `topic` (null for the root chat), `from` (`agent`/`owner`),
`ts` (ms), `kind` (`text`, `image`, `audio`, `voice`, `document`, `album`),
`text`, and `format` (`plain`, `markdown`, `question`, `progress`, `styled`).
Optional fields: `bold` (UTF-16 ranges), `footer` `{text,bold}`, `buttons`
(rows of `{text,data}`), `reply_prompt`, `reply_to`, `blob`/`blobs`
`{id,mime,size,width?,height?,file_name?,duration?}`, `client_id`, `outcome`, `edited`,
`transcript` (an owner voice note's confirmed transcription, added by an `edit`).
In `progress` text, U+2029 begins each separate agent response, so a client can
show them as separate messages.

When the plugin first sees a conversation, it adds that conversation's recent
prompts, in-between responses, and final replies from the agent transcript as messages with
`history: true`. Their IDs follow their transcript time and stay the same across
restarts. They never count as unread and never trigger a push; a client may drop
one that repeats a message it already has.

## Requests

| Request | Reply |
|---|---|
| `send {client_id, topic, text?, reply_to?, attachments?:[{kind,mime,data,file_name?,duration?}]}` | `sent {client_id,id}` or `send_failed {client_id,message}` |
| `press {topic, message, data}` | later `toast {text}` and router output |
| `read {topic, upto}` | `read` event |
| `fetch {blob, request?}` | `blob {blob,mime,data,…}`; a refusal is `error` with that `request` as `id` |
| `presence {foreground, topic?}` | none; foreground devices suppress pushes |
| `push_token {token, sandbox}` | `push_registered` |
| `tasks` | `tasks {available, tasks, timezone, as_of, pending}` (Master personal hub) |
| `task {request, action:"mutate", args}` | later `task_result` |
| `schedule {request, action, args?}` | later `schedule_result` |
| `queue {request, topic, action, id?, text?, index?}` | `queue_result {request, ok, id?}` and a `queue` event |
| `narrate {request, text}` | later `narration_result {request, ok, mime?, data?, message?}` |
| `agents {request, action, args?}` | later `agents_result` |
| `ping` | `pong` |

Attachments are base64. Photos must be JPEG, PNG, or WebP up to 8 MiB; voice
notes are AAC `.m4a`, WAV, MP3, or Ogg Opus up to 5 minutes and must be sent alone;
documents are up to 20 MiB. Several attachments form one album. A `press` is
accepted only for a button currently on that exact message. Replies bind to
question prompts and to media in the same topic. The app never approves
provider dialogs: approvals appear only as topic state and a notice.

### Tasks

`tasks` lists the personal hub's active tasks with `id`, `hash`, `title`,
`details` (multiline notes), `status`, `priority`, `scheduled`, `deadline`, `snoozed_until`, `next_reminder`,
`reminder_times`, `project_ids`, and `updated_at`. A vault that cannot be read
completely replies `available: false`, never a shorter list. While a device is
connected, the server sends a changed list as a `tasks` event as soon as the
core reports a vault change, so changes made elsewhere appear without asking.

`task` `mutate` takes `{id?, expected_hash?, mutation_id, patch}`, the core's
`hub_task_mutate`: an edit names the task's current `hash` and conflicts if the
task changed; a snooze sets `snoozed_until` alone and never moves a deadline.
`project_ids` lists Muxscope project names (hub project IDs where the hub has
that project); a task without one is personal. `details` is plain text up to
16 KiB; an empty string clears it.
Reusing a `mutation_id` with the same change returns the first result.

### Schedules

`schedule` actions map to the scheduler tools of the same meaning: `list`
(`scheduler_status`), `history`, `create`, `update`, `enable`, `disable`, `run`,
`delete`, and `start` (the worker). `args` are those tools' arguments. Personal
hub reminders are neither listed nor reachable. A `history` run whose conversation has an app chat carries
that chat as `topic`.

`task_result` and `schedule_result` carry `request`, `action`, and either
`ok: true` with `value`, or `ok: false` with `message` and `uncertain`. An
uncertain result means the request reached the core but its outcome is unknown;
neither the server nor the app resends it.
A request refused before it runs replies `error` with `code: "request"` and its `id`.

### Queue

Each agent chat can hold up to 50 messages for after the agent's turn.
`queue` actions are `add {text}` (replies with the new `id`), `edit {id, text}`,
`remove {id}`, `move {id, index}`, `resume`, and `clear`. The `queue` event
`{topic, items:[{id,text}], sending?, paused}` follows every change and is in
snapshots under `queues`.

Once the agent has been idle for a few seconds with no other input pending,
the first item is sent as an ordinary owner message; the next waits until the
agent has run and stopped running again, however its turn ended. A refused message pauses the queue until
`resume`. Queues live in memory only and are lost when the plugin restarts.

### Narration

`welcome` and `snapshot` carry `narration: true` when a voice service is
configured (`[plugins.messaging.narration]`). `narrate` reads up to 20,000
characters aloud and replies with base64 audio (`audio/mpeg`). Recent texts are
cached in memory, so replaying one does not call the service again. With
`narration_rewrite: true`, a small model first rewrites the text for listening, so
clients send the reply whole, Markdown included.

### Agents

`agents` actions map to the agent tools: `projects` (`list_tmux_sessions`),
`history` (`list_history`: live and exited conversations, each history entry
with an app chat carries it as `topic`), `create` (`create_agent`), and `resume`
(`resume_agent` with a history `id` from this server's latest `history`).

With `[notifications.ntfy] app_links = true`, an alert's tap target is
`muxscope://conversation/HASH`: the first 32 lowercase hex digits of SHA-256
over the conversation's `conversation_key`. Clients match it against `history`
entries and open that entry's `topic`.

### Pages

Muxscope installs the `muxscope-pages` skill, which has agents write small
self-contained HTML pages to `~/.local/state/muxscope/pages/` and link them at
the end of a reply. A final reply's links to `.html` files inside that folder
(at most three, up to 2 MiB each, rechecked when sent) arrive as blobs with
`mime: "text/html"` on the message; other transports keep the link. Clients
render pages without network access and may offer the page a `muxscope`
script message handler whose `{reply: text}` fills the composer.
