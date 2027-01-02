# Native app protocol

The `app` messaging transport serves one WebSocket endpoint, `/v1`, on a
loopback address. A private proxy (for example `tailscale serve`) provides TLS.
Every frame is a JSON text message. IDs are decimal strings. The message,
topic, and other payload types are defined in
`crates/app-wire/src/lib.rs`, which generates the web app's
`web/src/kit/wire.ts` and the iOS kit's `Wire.swift`.

On the same port, plain HTTP `GET` and `HEAD` requests to `/` get a page that leads a browser, and
an old web link, to the [web app](apps.md#web-app) at `web_address`, or says how to run one;
`/icon-180.png` is its icon, by which the web app tells a server that refuses it from one that is off.
`/media/…` streams [photos, videos, and audio](#photos-videos-and-audio).

A browser names the page a request comes from in `Origin`. `/v1` and `/media/…` take the page of:

- the address the request came to: over `https` when the proxy says so (`X-Forwarded-Proto: https`,
  as Tailscale does), over `http` only at `localhost` or an IP address;
- `[plugins.app] web_address`, or `vendetta-web` on the same computer, `http://127.0.0.1:8742` or
  `http://localhost:8742`.

Any other, `null` too, gets `403` before the WebSocket opens, and counts as no failed attempt. A client that
is no browser sends no `Origin` and needs none. An allowed page reads `/media/…` across addresses
(`Access-Control-Allow-Origin`).

`vendetta api schema --app --json` prints the frames as JSON Schema, published at
<https://docs.vendetta.sh/schema/app.schema.json>: what a client sends as `oneOf`, each
with the type it is read as, the frames the server answers with as `x-replies`, and every
wire type in `$defs`.

## Authentication

The first client frame must arrive within 10 seconds and is one of:

| Frame | Reply |
|---|---|
| `{"type":"pair","code":"…","device_name":"…"}` | `{"type":"paired","device":"…","token":"…"}`, then a snapshot |
| `{"type":"hello","token":"…","epoch":"…","cursor":"…"}` | `welcome` then the missed events, or a `snapshot` |

`vendetta app pair` creates a single-use code valid for 10 minutes;
five wrong codes discard it. A local client of the owner gets one from the
control socket's `app` service `pair` (docs/protocol.md). The token is shown once and stored by the server
only as a SHA-256 digest. Failures reply `{"type":"error","code":"unauthorized"|"pairing"|"busy"}`
and close. Ten failures in a minute make every new attempt wait. Revoked devices
are disconnected within seconds.

A `hello` with `live_diffs: false` gets no [live edits](#live-edits).

The server sends each frame of 2 KiB or more, such as a snapshot or a batch,
as a binary frame holding that frame's JSON deflated (RFC 1951, no header),
about a fifth of its size. Shorter frames are text.

A `hello` with `deflate: "stream"` asks for more: the first frame comes as
above, and its `features.deflate_stream` says the server agreed. Every frame
after it is binary and continues one raw deflate stream for the connection,
each ending at a sync flush with its last four bytes (`00 00 ff ff`) left off,
as WebSocket's permessage-deflate does. A frame much like an earlier one, such
as a chat's topic after a tool starts, then costs tens of bytes; a device's
stream is about a fifth of what per-frame deflate sends. A frame the client
cannot inflate breaks the stream: it reconnects. Both apps ask for it.

## Synchronization

`snapshot` carries `epoch`, `seq`, `device`, `features`
(`personal_hub`: a plugin serves [tasks](protocol.md#tasks), `narration`, `narration_rewrite`, `transcription`: the server can
transcribe voice, which [voice marks](#voice-in-marks) need, and `voice_max_seconds`:
the most voice one send carries, a voice note or all of a marked send's clips
together; clients stop recording there and send; `web_push_key`, while
[Web Push](#web-push) is on; `admin`: this device's person is the admin; `deflate_stream`: later frames continue one deflate stream (above); `voice_conversation`: a [voice call](#voice-conversation) can start; `send_age`: a send may carry `ago_ms`; `live_text`: it takes [`live_text`](#a-reply-as-it-is-written); `restart_headless`: `agents` `restart` takes `headless` to go on without a terminal or in one; `restart_login`: it takes `login` to go on with another login; `worker_outdated`: the admin's devices only, while the worker still runs a binary an install has since replaced, checked every 10 s: clients show a banner on every screen asking to restart it), `harnesses` (below), `groups`, `topics`, each chat's
20 newest `messages` (the root chat's from its oldest open [secret card](#secret-requests) on, when that is older), `older`, `waiting` (every owner message that waits for its agent, see `receipt`), `root_read`, `queues`, `progress` (each chat's [Progress](#progress),
absent when none has one), `workers`, `self_worker` and `coordinator_web` ([Workers](#workers)), `web_base` (the server's own address, `https://HOST/`, which [its links](#pages) name), `list` (the [chat list](#chat-list)) and `pinned` (as the event); `welcome` carries the same `epoch`,
`seq`, `device`, `features`, `harnesses`, `workers`, `self_worker`, `coordinator_web`, `web_base`, and `list`. Every later change is an event with a strictly increasing `seq`;
a `features {features}` event replaces the features while connected, as when a person's
voice comes from the admin once their link is up, or goes when the admin stops giving it.
Reconnect with the last `epoch` and `seq`: the server replays missed events, or
sends a new snapshot when the epoch changed (plugin restart) or the bounded log
no longer reaches the cursor. Clients merge snapshots into their own history by
message ID; the server keeps messages in memory only, and photos, videos, and voice
recordings as [private copies](#photos-videos-and-audio). What a chat said before the plugin
started comes from [the message log](#a-live-chat-from-the-log). While the log has nothing of a
chat, its topic's `lacks` says why its earlier messages are not there:

| `lacks` | What is known | Clients say |
|---|---|---|
| `loading` | not yet whether the log has the chat | "Loading history" |
| `unsaved` | the log doesn't have it yet; its conversation may still be read | "This chat's history isn't saved yet" |
| `away` | its computer, the topic's `worker`, can't be reached | "This chat's history can't be known while NAME is away" |
| `missing` | no worker has its conversation any more | "History not found" |
| `unreadable` | the log of its computer can't be read | "This chat's history can't be read" |
| `unconnected` | the agent Create started is gone or never joined it; its state is `exited` | "Not connected to its agent" |

Clients show it below any messages the chat has, and never call such a chat empty. It goes by
itself, without a request, once the log has the chat.

A snapshot's `older` lists the chats with older messages past those in the server's memory, by
topic, `""` for the root chat. `older {request, topic?, before, limit?}` reads them: up to
`limit` (at most 100, else 50) of the chat's messages ordered before message ID `before`,
whether the server still holds that one or not, or its newest when `before` is empty, as
`older_result {request, topic?, before, messages, more}`, oldest first, to that connection
alone, after the events of what it holds; `more` says there are older ones still. A client asks
when the owner scrolls up past the oldest message it holds, or opens an `older` chat holding
none of its messages.

Several events sent at once, such as the missed ones, come as one
`events` `{seq,events}` frame, which clients apply in one pass before taking its
`seq`. An event that a later one replaces is left out of it: a message, topic,
group, queue, read marker, or task list keeps its first event's place, `type`,
and `seq` with the content of its last, so a new message is still a `message`.

Events (`type`):

- `group` `{group:{id,name,shared_by?,shared_state?,sandbox?,project_id?}}`: a project, one group per
  [project record](protocol.md#projects): `project_id` is its record's id, `chats` for Chats,
  and `name` the record's, sent again when the record is renamed. `sandbox` `{name,state}` for a
  sandbox project; `shared_by`, the sharer's display name, for a project another
  person shares, which is its own group, never merged into one of this person's, and has
  no `project_id` (the sharer's ids are theirs). Its `shared_state` (`linked`, `unreachable`)
  says whether the sharer's worker answers, from its chats or, with none yet, from the share:
  clients offer a new agent there while it is `linked`, which starts at the sharer's. A group from a worker that keeps no records
  has none either and is keyed by its name.
- `group_removed` `{id}`: a group merged into its project's, or one whose every chat moved to
  one other project's; its chats follow as `topic` events.
- `workers` `{workers}`: the coordinator's workers changed, or an icon; see [Workers](#workers).
- `list` `{master?, sections}`: the [chat list](#chat-list), whole, replacing the last; sent
  only when it changed.
- `pinned` `{agents, projects}`: the owner's pins, both lists whole, replacing the last:
  `agents` topic IDs in the order pinned, `projects` titles in pin order. Clients read them
  for Pin or Unpin and for moving a pinned project, never to sort: the `list` is in order.
- `projects` `{}`: a project record changed (its name, colour, default place, or checkouts):
  read `agents projects` again.
- `topic` `{topic:{id,title,state,group,master,manager,managers?,read,created_ms,avatar?,tools?,pins?,muted,kept,ephemeral,reload_pending,stale_ms?,stopping_ms?,stale_build?,headless?,history?,ended?,deletes_ms?,deletion?,sandbox?,worker?,checkout?,start?,conversation?,fleet_key?,provider?,snoozed_until_ms?,settled?,git?}}`:
  created, renamed, given a picture, muted, unmuted, kept, or no longer kept. `checkout`
  `{place, path, name, branch?, cwd?}` is the checkout or worktree its agent works in, `name` its folder's, `branch` the branch it has out (a detached one's short commit), `cwd` the agent's own folder with the home folder written `~`:
  apps group a project's chats by it (`place` and `path`), absent in Chats and for another
  person's chats. `conversation` is
  the 32-hex hash of the chat's conversation, as `vendetta://conversation/HASH`
  names it ([References](#references)), absent while the chat has no conversation bound
  or links do not name it (its `process_key_spent`, [Protocol](protocol.md)):
  only links go by it, since a session's copies in other places share it;
  `fleet_key`, absent with no conversation bound too, names this chat alone, alike on every endpoint of a
  coordinator's fleet ([Workers](#workers)), and changes when its worker joins or leaves
  one; `command {looking_at}` names it by that. `created_ms` is when the chat's conversation was created, as the
  worker's listings give it ([`created_ms`](protocol.md#methods)), else when the chat was made.
  A `topic` event follows each change. `master` marks the Master's chat, by the worker's flag on its
  agent, never its name, and stays once given, as a Master that exits before its first message
  leaves the history nothing; Chats holds it beside the other chats. `title` is the agent's
  name without status symbols, icons, or the project. `state` is `running`, `idle`,
  `question`, `approval`, `starting`, `team_working`, `limited`, `unknown`, or `exited`; `limited`
  is an agent whose turn ended on its provider's usage limit, with `limit_resets_ms` when that
  resets where known (live, never history), shown as "Usage limit" with the time left, never
  a turn's end for what waits to be sent; a `running` chat whose turn ended with background
  work still running (sub-agents, shells, tasks; servers aside) carries `background`,
  `{jobs, since_ms}` (live, never history): shown as "Background · 2 jobs · 12m", the time
  since the turn ended, never as a running turn's timer; `running_jobs` (live, never history),
  how many commands, watchers, servers and other tasks its agent runs in the background,
  whatever its `state`, sub-agents not counted and absent for none: a quiet way in to
  [background jobs](#background-jobs), never a state; any other `running` chat carries
  `turn_started_ms` (live, never history), when its turn began by the worker, kept through
  approvals and questions: its working line's elapsed time counts from it on every client and
  open; `permission_mode` (live, never history), the harness's permission mode, shown as
  plain text after the effort, absent where it reports none; `headless` (live, never history),
  `true` when the agent runs without a terminal, so clients mark it "Headless" beside its
  harness in its details and hide terminal views and actions; `choice_ms` (live, never history),
  when its model or effort last changed outside a turn, or its context was compacted: read
  `agents` `info` again once it moves; `compacting_ms` (live, never history), since when its agent compacts its
  conversation, beside any `state` but `exited`: shown as "Compacting…" in place of what a
  working or idle chat says, its messages staying as they are; `team_working` is
  an idle manager with an agent beneath it at any depth still working (`list_agents`'
  `team_working`): shown as "Team working", and treated as `idle` wherever an app waits for
  a turn to end or decides what may be sent; `team_member` (live, never history),
  `{topic?, state, text}`, on an idle or `team_working` manager, names the agent beneath it that waits on a
  person or works (`list_agents`' `team_member`): show `text` as it is, with `state`'s mark, and open the
  chat `topic` on a tap; `starting` is an
  agent whose provider has reported nothing since its process started, a few
  minutes at most, as while a long conversation resumes. History entries and
  overview agents use the same states. `avatar`, the chat's picture, holds
  exactly one of `emoji`, shown in place of the chat's initials, or `image`, a
  blob ID `fetch` returns: a square JPEG, PNG, or WebP. A chat with no picture
  the owner set gets the one Vendetta drew for its conversation, while a plugin
  draws them ([plugins](plugins.md#roles)): `{image: "gen-…", generated: true}`. A
  `gen-` ID names its bytes, which never change: clients may keep them for good.
  Another worker's chat keeps its drawn picture while that worker is unreachable. A
  `topic` event follows when a drawn picture arrives or goes. `tools`, only while
  `state` is `running`, lists the tool calls the agent and its subagents have
  started and not yet finished, oldest first, each `{name,detail?}` as in
  `⏺ Bash(cargo test)`; an agent waiting on subagents that still work is
  `running`, its own turn over.
  With none open, it holds the newest call with `done: true` until another
  starts or the agent stops running, as a terminal keeps showing it while the
  agent thinks. A `topic` event follows each change. It is live state, never history, for
  each device to show or hide. `subagents`, whatever `state` is but `exited`, lists the
  sub-agents the agent runs now, background ones that outlive its turn too (Claude's
  working subagents, omp's task sub-agents and async task jobs, Codex's spawned agents, agy's sub-agents),
  oldest started first, at most 16, each `{id, description, status, kind?, name?, model?,
  started_ms?, activity?, tools?}`: its task, `running`, `waiting`, or `pending`, its agent
  type, model, start (for its running time), what it says it is doing when that differs
  from its task, and its calls in flight as `tools`, or with none open its newest, done.
  A `topic` event follows each change; live state, never history. Other harnesses list none.
  An omp async job's `tools` are left out once its call has returned, as omp tells no more of them. `manager` marks an agent that manages a team, and
  `managers` names the chats of the managers whose teams the agent is in, oldest first,
  leaving out a manager with no chat, absent when none is left; a `topic` event follows
  each change. `team_updates`, on a manager's chat only, is the effective Manager
  updates setting: `true` when its replies to team updates alert the owner as any reply
  does, `false` while they are quiet (a muted manager's always are); a `topic` event
  follows each change, live or exited. Clients show a member beneath each of its managers, marked there with
  the other managers' names. A chat keeps its place in a team while its
  host, or its manager's, is unreachable. `pins` lists the pages pinned to the chat in the
  order they were pinned, each `{page,title,blob}`: `page` is the page's file
  name without `.html`, kept as the agent rewrites the page; `title` its
  `<title>` or readable file name; `blob` the ID `fetch` returns its current
  content for. `muted`, always present, marks a muted agent: its chat updates
  as any other, but nothing about it notifies the owner (no push, client
  notification, or sound) except its alerts, and the app icon's badge leaves it
  out. What its chat gets while muted comes `quiet`, never unread, but for an
  approval it waits on. Agents a manager creates start muted, and the manager
  relays what the owner needs. A manager's quiet turn (see
  [the protocol](protocol.md#teams)) pushes nothing for its reply and progress
  either, in any chat; its questions and approvals push as usual. Clients show a muted glyph on the chat's rows
  and header. `kept`, always present, marks a conversation the owner keeps:
  auto-delete never removes it. `deletes_ms`, on a stopped conversation only
  while auto-delete is on and would remove it, is when it will; clients show
  "Deletes in …" from it, and a bookmark glyph on kept chats' rows and header.
  `ephemeral`, always present, marks a conversation that goes once idle for the
  server's `ephemeral_after_ms` (see [the protocol](protocol.md#auto-delete)),
  whether or not auto-delete is on; its `deletes_ms`, live or stopped, is when it
  will while it stays idle, absent while it works, asks, or waits on an approval.
  Clients show a timer glyph on ephemeral chats' rows and header.
  `reload_pending`, always present, is live state: the session reloads for new tools
  the admin shared once it is idle (it is working, asking, or waiting on approval
  now). Clients show a small quiet marker on the chat's row and header ("Updating
  tools" where words are shown), never as a state of its own.
  `stale_ms`, live state, is when the agent's status was last reported, present only
  while it reports no more (its harness's native bridge stopped; its `state` is `unknown`).
  Clients show "Status stale for 3h" in quiet text on the chat's row and header.
  `stopping_ms`, live state, is when the owner's Stop reached the chat's agent, present
  only while that process runs on: see `stop`.
  `stale_build` `{running?, installed?}`, live state, is present while the chat's agent runs
  an older build of its harness than a launch starts now: clients show "Claude 2.1.330 ·
  update available" (the kit's `update_label`) with Restart: see `restart`.
  `deletion` `{state, computer?, reason?}` is present once the owner deleted the chat while its
  computer was off: `waits` for that computer, `sent` while it deletes the chat, `refused` when
  it kept it, `reason` saying why. The chat stays meanwhile; clients say what it waits for, by
  the computer's name `computer`, and offer to take it back: see `take_back_deletion`.
  `lacks`, live state, says why the chat's messages from before the server started are not
  there: `loading`, `unsaved`, `away`, `missing`, `unreadable` or `unconnected`. A client ignores
  a word it does not know. See [Synchronization](#synchronization).
  `ended`, live state, only on an `exited` chat, is why its conversation can't continue
  (its saved conversation or its project is gone), the sentence a `send` to it would be
  refused with: clients show it with Delete in place of the composer. The server reads
  this again every ten minutes.
  `declared` `{folder,worker?,id,paused,idle_stopped,failed?}`, only for an agent a project's
  [`vendetta.toml`](project-file.md) declares: it always runs, a stop pauses it,
  `idle_stopped` says its file let it stop while idle and a message starts it, and
  `failed` (`crash_loop`, `start_uncertain`) waits for the owner. Clients show a
  declared badge, and Start (`agents` `start_declared {folder,at?,id}`) while paused,
  idle-stopped, or failed.
  `sandbox` `{name,state}`, only for an agent in a [sandbox](sandboxes.md),
  names it, with `state` `running`, `stopped` (its conversations are exited until
  resumed), `unreachable` (the state shown is the last one reported, and it takes
  no input until the sandbox is back), `unavailable` (the container runtime
  cannot be used), or `updating` (made again on a new image: its conversations are
  exited and it takes no input until it runs). Clients show a sandbox badge on the chat's rows
  and header with the state when it is not `running`; a `topic` event follows
  each change. History entries and overview agents carry the same `sandbox`.
  `worker`: see [Workers](#workers); a `topic` event follows each change.
  Clients name where a chat's agent runs, its place, from `worker` and `sandbox`: before the
  folder on its row (beside its name without one) `WORKER`, `WORKER/SANDBOX`, or `SANDBOX`, and
  in its header and details `WORKER · sandbox SANDBOX`, which search matches too (the kit's
  `place`). Off a coordinator a host's own chat names no place.
  `shared` `{by,state}`, only for a chat of a project another person shares (see
  [Shared projects](#shared-projects)): `by` their display name, `state` `linked` or `unreachable` (the
  last state reported, and no input). A shared project is full access: the chat works as
  one's own, but stopping and deleting it stay with the sharer, as does resuming one
  the sharer's project file declares; its `declared` shows with `folder` empty. Clients
  show "Shared by NAME" on its rows and header and offer no Stop or Delete. History entries and overview
  agents carry the same `shared`. `shares` `[{id,name}]`, on a chat
  of a project this person shares, lists who has it; clients show "Shared with …".
  `start` `{phase,reason?,since_ms,step?,steps?,place?,run?,retry?,manager?}`, only on a new agent's chat until the
  agent is ready (see [A new agent's start](#a-new-agents-start)).
  `group_chat`, only on a group's chat: see [Group chats](#group-chats).
- `topic_deleted` `{topic}`.
- `message` `{message}` and `edit` `{message}`: a full message replaces the old one.
- `progress` `{topic?, id, base, rev, from, responses, same, thinking?, links?, refs?,
  edited}`: a running turn's change at its end (see below).
- `agent_progress` `{topic, progress?}`: a chat's [Progress](#progress) changed.
- `receipt` `{topic?,id,receipt?,cancellable?}`: what became of an owner message the server no
  longer holds, as after its restart, on the devices that do.
- `buttons_cleared` `{topic,id,answerable?}`, `outcome` `{topic,id,outcome,reason?}` (`accepted`/`rejected`;
  a refused message's `reason` follows in a second `outcome`),
  `delivered` `{id}` (the router consumed owner input), `read` `{topic,upto}`.

A message has `id`, `topic` (absent for the root chat), `from` (`agent`/`owner`),
`ts` (ms), `kind` (`text`, `image`, `video`, `audio`, `speech`, `voice`, `document`, `album`),
`text`, and `format` (`plain`, `markdown`, `question`, `progress`, `progress_card`,
`progress_update`, `styled`).
Optional fields: `bold` (UTF-16 ranges), `buttons` (rows of `{text,data,role?}`,
where `role` is `destructive`, `cancel`, or `reply`), `reply_prompt`, `reply_to`, `blobs`
`[{id,mime,size,width?,height?,file_name?,duration?,duration_ms?,frame_rate?}]` (`duration` a voice note's or
spoken reply's seconds, `duration_ms` a video's or audio file's, `frame_rate` a video's), `client_id`, `outcome`, `reason`, `receipt`, `edited`,
`transcript` (an owner voice note's confirmed transcription, added by an `edit`),
`interrupted` (the owner interrupted the turn from an app after this message; see `interrupt`),
`quiet` (a worker's note in an agent's chat, such as a reload for new tools, or what a muted agent's chat gets but an approval: shown, never pushed or counted unread),
`routine` (with `quiet`, a manager's reply to a team update it did not flag while its updates are quiet; clients fold each run of them with the team updates that started them), `links` (web links in the text), `same`, content keys, by
which the server and the kit know a message and its row for one, `alert`, `page`,
`timer`, `anchor`, `refs`, `origin`, `marks`, `marked`, and `spoken` (see [Marks](#marks)), `page_marks` (see [Page marks](#page-marks)), `progress`, `progress_update`, and
`progress_item` (see [Progress](#progress)), `secret` (see [Secret requests](#secret-requests)), `in_group` (see [Group chats](#group-chats)), and `rev`. `alert` (`ping`, `chime`, `bell`, or `alarm`)
marks an agent's alert:
clients play that sound when a live `message` or `edit` event first brings it,
no more than a minute after the alert was due (`timer.ends_ms`, else `ts`),
even with notifications muted, and never for a snapshot or history copy.
`receipt`, on an accepted owner prompt, is `waiting` until the agent has it in
its input, then `read`, or `dropped` when it never will (Claude refused it after
Escape in its terminal, or the agent exited first), or `cancelled` when the owner
took it back first: clients mark a dropped one not delivered and offer to send
its text again, as a new message, and mark a cancelled one cancelled. While one
waits and its agent runs a turn, and the agent's harness has `delivers_now` or the agent is `headless`,
clients offer Send now: `press` with `data: "n:now"` on that owner message stops
the turn (an interrupt) and what waits for it goes at once as the next turn; a
toast says how it went. One the turn took meanwhile stops nothing: the turn goes on
with it, and the toast says so. While one waits and Vendetta can still keep it from the
agent (it waits behind a question or an approval, or the agent's harness holds it, as Claude's
does mid-turn), it carries `cancellable: true`, and clients offer Cancel beside
Send now: `press` with `data: "n:cancel"` takes it back, never sent, and its
receipt becomes `cancelled`; a toast says how it went, or that it already went.
Codex and omp take a mid-turn message into their own queue at once, so theirs
are never cancellable. Each change comes as an `edit`; one without `receipt` is
untracked or no longer known. The server follows what waits over its restart by ID, though it
forgets the message: a `receipt` event tells what it learns, and a snapshot's `waiting` lists
`{topic?,id,receipt,cancellable?}` for every message that waits, and is sent even when empty. One a client holds as waiting
that a snapshot neither carries as waiting nor lists waits no longer: it loses its receipt and
Cancel, never to be shown as read or sent again by itself. So does one a `buttons_cleared`
names, as when Cancel is pressed on one nobody follows. When the agent's worker no longer knows
what became of one, the chat says that it may still be delivered.
Photos and albums carry none, nor do history copies; a slash command only while the agent's harness holds it mid-turn, as Claude's does.
`reason`, on a `rejected` owner message, says why the worker refused it; clients show
it from the message's failure mark. On a `waiting` one it says what it waits for
("Waiting: Claude is between two steps"), where Vendetta knows; clients show it
in place of "Queued". The chat gets no notice for it, nor for a
change that only reports the agent's state (resumed, unknown, a question only its
terminal can answer), which the topic state shows.
`page` is the title of the page an owner message was sent from. `timer`
`{id,ends_ms,state}` is an agent's countdown: clients count down to `ends_ms`
while `state` is `running`; `done` and `cancelled` end it. `anchor`, on the
first message of each agent final reply, live and history copies alike, is
what a reference link names that reply by (see [References](#references)).
`refs` `[{link,topic?,anchor?}]` lists the `vendetta://conversation/…` links
in the text, in order and without repeats: `link` as written, `topic` the app
chat of that conversation when there is one, and `anchor` the reply it names.
`origin` `{kind,name?,topic?}`, on an owner-side message (`from: "owner"`) the
owner did not send, live and history copies alike, says who sent it in their
place: `kind` `agent` (another agent's `vendetta agent send`), `worker`
(Vendetta itself: a manager's brief and its team's updates), `plugin` (a plugin's
`plugin_prompt`, `name` its label, such as "Changes"), `schedule`, or
`dictation`, or `person` (another person a project share lets prompt, `name` their display
name, `via` `{kind,name?}` what of theirs sent it: `app`, `terminal`, `agent` with its
title, `dictation`, or `schedule`); `name` what to call the sender ("Team update", the
sending agent's title, the schedule's ID); `topic` the sending agent's chat when it
has one. In a shared chat, history copies of prompts carry `origin` `person` too, read
back from the worker's sender line, which the text leaves out. Such a message is `markdown` with `links` and `refs` as an agent
reply has. Clients show it as a compact card labeled with its sender, not the
owner's bubble: it has no delivery marks, receipt, or Resend, and is not among
the owner's own messages. Clients show any `worker` one as Markdown, and a team
update (text starting `Vendetta team update:`) one line per member: its title
linking to its chat, the event, the reply's link, and the quote, without the
preamble, provider, project, or conversation key the manager's copy carries. A line
whose wording they don't know shows as written, beside the members they can read.
Without `origin`, the owner sent it, or no one knows.
An agent-side alert or timer message (`alert` or `timer` set) in the root chat
carries `origin` `{kind,name}` naming what sounded it (`process` with `name` its systemd
unit or program, such as `bambu-watch-p1p`, or `vendetta` for a worker's own alert; or `plugin`
with `name` the plugin's name) and `notice` `{computer?,target?}` with `computer` the computer
that raised it when known and `target` `{kind,name?}` what a tap opens (`resources` for Resources,
`project` with the project's name, or `topic` with a chat ID). The apps draw the root chat as a
**Notices** screen (open decisions on top, then alerts and timers newest first, with no message
box); a client that does not know `target.kind` shows the text without a tap. Alerts in an agent's
own chat carry none: the chat is the agent.
Clients derive what agent text reads aloud when they read it, with the shared kit
(`crates/kit`), as the server's narration does; `fixtures/kit/speakable.json` holds cases.

The server prepares what clients show:

- A running turn (`progress`) carries each separate agent response in
  `responses`, shown as its own message, and nothing else: the agent's todo
  list is its [Progress](#progress). `thinking` lists the indices of `responses` that are the
  agent's readable thinking, plain text that clients style apart or hide by a
  device setting. The app always receives thinking; Telegram and Discord follow
  their `progress.reasoning`. A turn whose progress outgrows a
  message's 8,000 UTF-16 units continues in a new `progress` message below; the
  full one keeps every response it showed. A Progress card or update posted
  during the turn ends its message the same way.
  Final replies are `markdown`; nothing else is.
- `rev` is a message's revision: 0 (absent) when sent, greater with each change,
  and greater across server restarts. A change that keeps a running turn's
  responses up to some index comes as a `progress` event instead of an `edit`: on
  a held copy whose `rev` is `base`, keep `responses`, `same`, `sources` and `said` up to `from`,
  append the event's (one each per response; `sources` and `said` may be absent on both sides), take its `thinking` (all indices),
  its `links` and `refs` (all, absent meaning none), then set `rev` and `edited`. An
  event whose `rev` the held copy already has (not above it) changes nothing. A
  client holding the message at another revision, or not at all, changes nothing,
  sends `get_message {topic?, id}`, and holds later `progress` events for that
  message until `message_copy {topic?, id, message?}` answers: the message as it is
  now, with no `seq`, or no `message` when the server no longer has it. A copy not
  older than the held one replaces it; then the held events whose `base` follows
  apply in order, and the rest are dropped. The batch after a `welcome` never
  carries `progress` events: each message one changed comes whole as an `edit`.
  A later batch carries a message's `progress` event only when it is that
  message's one event there.
- A question menu carries `question`: `step`/`steps` (absent on the review
  page), `review`, `prompt`, `multi`, `freeform`, `options`
  `[{number,label,detail?,recommended,selected,data}]`, `actions` (custom, note,
  done, back, submit, and cancel buttons), `extras` (the custom answer and note
  given so far), and `submits_on_pick`. Picking presses the option's `data`.
  Other / custom and the note are `reply` buttons: a client presses them and
  puts its composer in reply to the card, whose reply is that answer; no prompt
  message follows. A reply to an open card without a press is its custom answer;
  on a card with no Other / custom it picks the option it names, by number or label.
  There is one live card per question: its pages turn in place.
  A dialog open in an agent's terminal that the owner can answer from here (Claude's
  own confirmations, and MCP servers' forms of no fields or one choice, text, or checkbox
  field) comes as such a card of one
  page, with no Cancel: picking answers it in the agent's terminal.
  Messages live in the plugin's memory, so after it restarts a question still open
  comes again as a new menu. A menu that takes no more answers (answered, cancelled,
  or resolved in the terminal) loses its buttons and keeps its card with
  `resolved: true`; a `buttons_cleared` event says so for a menu a client holds.
- A question card and an approval carry `answerable`: how they can be answered.
  `{by: "now"}` while the agent's live session takes an answer from the card.
  `{by: "message", reason: "exited"}` once the agent exited: a message resumes its
  conversation. `{by: "no_longer", reason}` when nothing here answers it any more:
  `restarted` (another process took the conversation over), `vendetta_restarted`
  (shown before Vendetta restarted, which forgot it; one still open comes again),
  `closed` (it closed or changed in the agent's terminal), `answered`, or
  `unreachable` (Vendetta cannot reach the session; the terminal can). A card that
  becomes so loses its buttons through an `edit`, or a `buttons_cleared` event that
  carries `answerable`, which the client sets on the card. A `press` on such a card
  fails with that reason: a toast, or for a card from before a restart an `error`
  answering the press, after its `buttons_cleared`.
- The receipt for an answer the agent took carries `answered`: `cancelled` and
  `items` `[{header?, question, choices?, custom?, note?}]`, each question as asked
  with what was picked or typed, beside its plain text.

What a chat said comes from the message log, each row with a message of `history: true`: a prompt,
also one the chat did not send, as from the Master, the agent's terminal, or a schedule; an
in-between response or thinking block, a `progress` message with that one response, `thinking: [0]`
for thinking; and a final reply. They never count as unread and never trigger a push. A message
carries `same`, keys of its shown content (a voice note's transcript, each response of a running
turn). [A live chat from the log](#a-live-chat-from-the-log) says when a live message goes for its row.
`fixtures/app/` holds generated frame sequences
with the state clients must reach, and for some, `progress` (the `rev` and
`responses` chosen messages end with) and `requests` (the `get_message` requests
the client sends).

### Chat list

The server orders the chat list, so every device and the chooser show the same order
([List order](protocol.md#list-order)); clients show it as given and never sort it. The
snapshot and `welcome` carry it as `list`, and a `list` event carries it whole again when it
changed: pinning or unpinning, a manual reorder, an agent starting or exiting, a chat made or
removed, a team or a project changing. A message, activity, unread messages, or a state
change that keeps a chat on the same side of exited never sends one.

`list` is `{master?, sections}`. `master` is the Master's chat, above every section: of the
Master's chats, one not exited first, then the newest created; the others are in no section.
`sections` are every project home lists, each once by `id`, chats or not, so clients add
none, each `{id, title, rows}`: `id` the group's ID (`ungrouped` for chats in none, titled
`Other`), else `project:NAME` for a project no group names; `title` the group's or project's
name, shown as given. A project shared with this person is titled `NAME · SHARER`
(`groceries · Ana`), which is its name among the pins too, apart from one of their own of that name.
In this order:

- Chats, always, with no rows when it has no chats (`id` its group's, else `chats`).
- Pinned projects, in pin order, rows or not.
- Projects with chats: the one whose newest listed chat was created last first, manual
  order then the name breaking ties.
- Projects with none: those shared with this person while the share is received, by name;
  this person's sandbox projects, in the sandbox list's order (`sandbox projects`); every
  other group of their own with no chats, by name; projects only the history knows (its
  exited conversations, less those another person shares), the newest updated first; then
  projects only a `vendetta.toml` names, in `project_files` order.

How a sandbox project's sandbox is (building, stopped, …) stays the clients' to show, from
its group's `sandbox`, else the sandbox list and jobs, by the section's title.

`rows` lists every chat of the section in display order, exited ones too, each
`{topic, depth, band, managed_by?, elsewhere?}`:

- `depth`, 0 to 8: how many managers above it the row is listed beneath. Its manager is the
  nearest row above it one level up. A chat with several managers has a row beneath each;
  members past the eighth level show at the eighth.
- `band`: `pinned`, `declared`, `live`, or `exited`, the group it sorts in among its
  siblings: the rows of its depth beneath the same manager row, or the section's top rows.
- `managed_by`: on a top-level row of a member none of whose managers share its project,
  its oldest manager's chat. The row reads "Managed by" it, which opens that chat. Such a
  member also has a row beneath each of its managers, in their sections.
- `elsewhere`: on a nested row whose chat's project differs from its manager's; the row
  shows the chat's project.

Clients derive their views from the list, each keeping its order:

- **Hiding exited chats** (the show-exited switch off): a row is hidden when its chat is
  `exited`, this device is not resuming it, it is no new agent's `start`, and it holds no
  unread messages. Hidden rows go. A shown row beneath hidden ones moves up to the level
  beneath its nearest shown manager row, depth 0 when none, and its `elsewhere` is read
  again: whether its chat's project differs from that row's chat's, or at depth 0 from the
  section's. A chat shows once among moved rows: a moved row goes, with the rows beneath it,
  when the same chat has another shown row with no hidden row above it, or an earlier
  moved row. Sections stay, those left with no rows too; the Master always shows.
- **Search**, over the rows left shown: home matches a chat's title, place, or project title,
  a project's page its title or, for a declared agent, its id in the project's file,
  ignoring case; the Master shows only when it matches. A matching row keeps the rows
  beneath it; a row that does not match stays while a row beneath it matches. On home a
  section with no matching row stays only when its title holds the query. A search shows
  folded teams open.
- **A project's page**: its section's rows, its teams beneath their managers wherever they
  run.
- **Mentions**: `@` in a chat offers a bar of projects over the chats of the one chosen: All,
  that chat's project, where it starts, then the others in the list's order, and the open
  tasks. A chat in no project starts on All. The chats that work or wait for the owner come
  first, then the idle ones, each by last activity, without the chat itself; those idle for
  three days and the ended ones stand behind one row that counts and opens them. What is typed
  matches every word against title, project, computer, manager, and harness, in the chosen
  project, older and ended ones included; one more row counts the matches elsewhere and
  chooses All. No limit hides a chat.
- **Resuming**: a chat this device resumes shows Starting in its row; the server's next
  `list` moves it once its agent runs.
- **Mark as read** covers the list's nesting, over the whole list whatever a view hides: on
  a chat, the chat itself, though no row holds it (the Master), then each of its rows with
  every row beneath it, wherever they are; on a project, every
  row of its section; Mark all as read, the Master, then every row in list order, then any
  chat in no row. Each chat once.
- History keeps its own order: newest activity first.

A manual reorder is `agents` `reorder {topics}`: one row's siblings by topic ID, in their new
order (the worker's `set_agent_order`); it replies `{}`. A reorder and a pin (an agent's
`agents` `pin` or a project's `projects` `pin`, below) change the list on every device. On the
connection that sent the request, the `list` event the change caused always comes before
the request's reply; when the list did not change, only the reply comes. Every server keeps
this, a client's test mock included. A client keeps its own move until that reply, then
shows its newest `list`, so the row never jumps back.

### Chat lifecycle

The owner snoozes and settles chats; the server keeps both for the owner, so every device
shows the same. Only times and reasons are saved, never content. Neither stops or deletes an
agent, and the Master takes neither.

- **Snooze** hides a chat until a time. `agents` `snooze {topic, until_ms}` (ahead, within a
  year; it replaces a settle) and `unsnooze {topic}`; each replies `{}`. The chat's `topic`
  carries `snoozed_until_ms` while snoozed. It wakes at that time, and early when its agent
  asks a question or for an approval, reaches its usage limit, or sends a new reply.
- **Settle** is done with it. `settle {topic}` and `unsettle {topic}` reply `{}`. The `topic`
  carries `settled {at_ms, why}` while settled, `why` one of `manual`, `pr_merged`,
  `pr_closed`, `read` (the owner read the final reply of an exited agent with nothing
  uncommitted), `idle` (`[plugins.app] settle_after`, default `7d`, `off` to never). Any new
  event (a prompt, a reply, a question, an approval, a new turn) unsettles it. A chat is
  never both snoozed and settled.

`git`, on a `topic`, is `{added, removed, pr?: {number, state}}` (`state` `open`, `merged`,
`closed`): the lines its agent's open change adds and removes (else its newest change's), and
its pull request, as the `diff` plugin knows them, read every 30 s; absent when it knows none.
A chat whose pull request merges or closes settles (`pr_merged`, `pr_closed`) once its turn
has ended, once for each pull request and state: after a new event brings it back, the same
pull request never settles it again.

Another worker's chat may be snoozed or settled too: the state is the owner's, here.

The list sections are the kit's (`list_state`): By state puts the Master first, then Needs
you, Review, Working, Snoozed and Settled, flat: each chat once in the section of its own state, a team's
member still naming its manager, and a muted chat left out unless an approval waits on the owner; By project is the list above, each project's
Needs you rows first.

### Workers

`self_worker`, on `snapshot` and `welcome`, is the id of the worker this endpoint is: a
worker's own app while it has a coordinator, linked or not. Absent on the coordinator's app
and on a worker with no coordinator. A server naming `self_worker` is a worker: a client
reads its `workers` for showing and for which are in reach. `coordinator_web` beside it is the
web app's address at the coordinator, absent where that names none. Asked for a chat such a
server doesn't list, a client can't tell a deleted one from another worker's: it says which
worker it is connected to and that the others' chats are on the coordinator. A topic's
`managers` leave out those on other workers.

A topic carries `worker: {id, name}`, the worker its agent runs on. On a worker with a
coordinator every chat names `self_worker`, by the name the coordinator last gave it, even
while the link is down: its app has that worker's chats alone, and its projects, timers,
alerts and approvals. On the coordinator's app, each names the worker its key does. The endpoint keeps
each chat's last `worker`, so a chat whose worker is gone from the listings, or a restart
while the coordinator is down, still names it. Absent off a coordinator. A coordinator's app
has the fleet's Master: its chat is `master`.

On a coordinator's app, `agents projects` names every place by its worker: the worker
it is relayed through by its name, never `host`, and its sandboxes `WORKER/SANDBOX`, as
another worker's are. `create` and `project_set` take those names back.

`workers` is `[{id, name, os, icon?, run?, url?, state, needs_update?, no_agents?}]`: every worker of the server's
[coordinator](protocol.md#coordinator), absent from a worker with no coordinator. `os` is
the worker's (`linux`, `macos`, …). `icon` is the owner's pick: one of `linux`, `apple`,
`desktop`, `laptop`, `server`, `raspberry-pi`, `cloud`, or one emoji; absent, clients draw
`apple` for `macos` and `linux` for any other. `run`, on a run's worker, is its kind as
`projects` gives it: its chats carry its name and mark. `url` is its endpoint's `wss://…/v1`, only
on the coordinator's app, absent for a worker with no app endpoint, or an address where the
coordinator finds nothing serving, and for a [host](hosts.md) a worker made; `state` is `linked` or
`unreachable`, as the coordinator's registry has it, `needs_update` with it when the worker is
linked but its Vendetta is older than the coordinator's, and `no_agents` when no agent may start on it
or move there. A worker's app serves the list it last
heard from the coordinator: while its link is down, every worker reads `unreachable`, itself too.
A `workers` event carries the whole list again whenever it changes, as a worker links or
drops off or its icon changes. A coordinator that just started names none (`[]`, and no event) while
one that was linked as it stopped may be about to link again, 30 s at most.

Clients name each chat's worker in words, first in the line that says where it runs, wherever the chat
is listed and in its header; its icon goes with the name where a worker is picked.

A device paired with the coordinator is paired with each worker too, so a client can offer
the owner each worker with a `url` to connect to, with the same token. It stays on the server
it is connected to until the owner chooses another: while that one does not answer it says so,
keeps showing what it had, and tries it again, a coordinator with workers at least every 2 s. A
message on its way goes to the server it was written for and to no other.
Until a connection was answered or failed since the client was last suspended, hidden, or
without a network, a list that reads every worker `unreachable` marks none so. It keeps the
last `workers` across its own restarts too; an empty list clears none it knows.

Each endpoint numbers its chats itself, so one conversation's topic has another `id`
on the coordinator than on a worker. A topic's `fleet_key` names its conversation alike
on every endpoint of the fleet: the hash of its key, an endpoint's own key wrapped with
its worker's id, or with an empty one while the worker has joined no coordinator. It then
tells apart the worker's own agents, each sandbox's and each person's, but names no worker.
A just-started endpoint may name a conversation only after its snapshot, in a later `topic`:
the kit holds such a chat's messages by `fleet_key` until a `topic` or snapshot names that key. The owner's unconfirmed ones among them
the iPhone app shows meanwhile, to put in another chat or discard.

A worker's app takes everything for another worker's chat that the coordinator's app does: the
worker passes it on through the coordinator to the one that runs the agent, which confirms it.

A chat is out of reach, and read-only, while its `worker` reads `unreachable` and is not the one
serving the client (the kit's `worker_unreachable`). Such a chat stays listed, marked
unreachable with no state; it opens and reads, older messages load, its photos and videos play,
and the owner may pin it, mute it, and mark it read. Clients take no input there: no composer
(the kit's `unreachable_note` in its place, which names the worker with no link to the
coordinator: that one, or the one serving the client), no answers to questions or approvals, and none of the menu's changing actions (the
kit's `chat_menu`). What is sent all the same comes to nothing, with that reason: a message as a
notice in the chat, a request as its `error`, `reason: "worker_unreachable"`.

A chat of a worker that left or was removed is no longer the fleet's, and snapshots list
it no more. A worker that joins again with its identity is the same worker, with its id
and name, and its chats are listed again.

## Progress

An agent's todo list, from its harness's todo tool or `vendetta agent plan`, is its
Progress. The server compares each list the agent shows with the last one its chat
showed for that conversation and process: items match by text (trimmed, inner
whitespace collapsed, case folded), each new item taking the first unmatched old one,
whatever its phase or place.

| Comparison | When | Strip | Chat |
|---|---|---|---|
| Created | No list before (none yet, cleared, or a new conversation or process), one now | The new plan | The card |
| Replaced | Fewer than half of the larger list's items match | The new plan, new `id` | The card |
| Changed | An item added, removed, or of another status | Updated | An update |
| Same | Reordered, regrouped, renamed phases, links changed | Updated | Nothing |
| Cleared | A list before, none now | Gone | Nothing |

A list already there when the plugin starts shows on the strip without a card.

`Progress` `{id, rev, summary, phases:[{name, items}]}`: `id` is new when a plan is
created or replaced; `rev` grows with each change the strip shows, across restarts.
An item is `{id, text, status, link?, change?}`: `id` (`1`, `2`, … within its plan,
never reused) stays while the item continues; `status` `pending`, `active`, `done`,
`blocked`, or `abandoned`; `link` who does it, a reference as `refs` lists one
(`{link, topic?, anchor?}`); `change` the change holding its work,
`vendetta://page/diff/change-ID`. `summary` `{done, total, active, pending, blocked,
abandoned, now?, next?, last_done?}`: `total` counts every item but abandoned ones,
`now` is the first item in progress, `next` the first pending one after `now` (else the
first pending one), `last_done` the last done one, in list order.

- **The strip.** `snapshot.progress` and `agent_progress` carry `{topic, progress?}`,
  `progress` absent when the plan was cleared or its conversation changed. A client
  keeps the newest per chat: one whose `progress.id` is the held one's and whose
  `rev` is not above it changes nothing. Clients show the plan on the
  message box's top edge while the chat has a `progress`, whatever the agent's state: its
  `done`/`total` and `blocked` when not 0, with `now` (else `next`, else `last_done`) in
  words unless the agent waits; opened, every item with its status, `link`, `change`, and a
  reply button.
- **The card.** An agent message, `kind: "text"`, `format: "progress_card"`, with
  `progress`: the plan as it was when created or replaced, never changed after. `text`
  is the plain list: `Progress 0/7`, then one `mark text` line per item. Each item has
  the strip's reply button, but for one no longer in the current plan (`progress.id`
  changed, or its `id` gone).
- **An update.** `format: "progress_update"` with `progress_update` `{plan, changes:
  [{kind, item}], done, total}`: `kind` `added`, `removed`, `pending`, `started`,
  `done`, `blocked`, or `abandoned`; `item` as it is now, as it was for `removed`; in
  list order, status changes and additions, then removals. `text` is the plain line:
  `Progress 3/7 · ✓ Fix login · ▶ Review · + Docs · − Old step`. While the update is
  the chat's newest message, the next change edits it (`edit`, a new `rev`), its
  `changes` counted from the list before it; once anything else posts, the next change
  posts a new one.
- Cards and updates notify no one and count as read. Marks: `○` pending, `▶` started,
  `✓` done, `⚠` blocked, `⊘` abandoned, `+` added, `−` removed. Clients render them
  and derive nothing.
- **Replying to an item.** `send` takes `progress_item: {plan, item}`, the plan's `id`
  and the item's; with `reply_to` the send fails. The server resolves it against the
  chat's current plan, failing a stale one with `send_failed` "That Progress item is no
  longer in the plan". The owner's message carries `progress_item` `{plan, item, text}`,
  the item's text then, which clients show as the replied-to quote. The agent's prompt
  quotes the item as a JSON string, with its status then and, when the plan has several
  phases, its phase:

  ```text
  Replied-to item of your Progress, now done, under "Release" (quoted context):
  "Fix login"

  Current message:
  Did you also cover the expired-token case?
  ```

The overview's `todo` `{done, total}` counts as `summary` does.
`fixtures/app/progress-plan.json` holds the frames the server sends for one chat,
with each step's strip and an item reply's prompt.

## Live edits

While an agent works, a running turn shows its code changes as they are made: a
`progress` message carries `edits` `[{key, status, files}]`, one per tool call that
changes files (Claude Edit, Write and MultiEdit; Codex `apply_patch`; omp `edit` and
`write`; agy's file tools). The server reads them from the harness's transcript, in
memory only: never stored, never in a snapshot of history, never sent to Telegram or
Discord.

- `key`: letters and digits. The tool line of the response it belongs to (`⏺ Edit(a.rs)`)
  ends with U+FDD1, the key, U+FDD1 (`EDIT_MARK`); the kit strips these from
  `responses` and ties each line to its edit. An edit with no line left (the
  turn's text was cut) shows nowhere.
- `status`: `pending` until the tool's result arrives, then `applied` or `failed`
  (a harness that never says, agy, shows `applied`).
- `files` (at most 6): `{path, added, removed, new_file?, truncated?, lines}`. `added`
  and `removed` count the whole change; `lines` are at most 40 and 4 KiB of it,
  each starting with its kind: `+`, `-`, a space (context), or `@` (a hunk starts,
  the rest its heading, often empty). A new or huge file shows its start and
  `truncated`. A `progress` event's `edits` holds the new or changed ones: each
  replaces the held one with its `key`, and one with no `files` only moves `status`.
- `edits_link`: `vendetta://page/diff/work-ID`, the turn's full uncommitted
  changes, while the agent has a change to show; a host agent's only.
- **Per connection.** Live edits are on unless the `hello` says `live_diffs: false`
  or a `live_diffs {on: false}` request turns them off. Off, no frame to the
  connection carries `edits` or `edits_link` (its tool lines show as any tool line, with their [tool keys](#tool-details)); turning
  them on sends the running turns' held edits at once. The kit's link carries the setting: `Link::set_live_diffs(on)` (web `setLiveDiffs`, iOS `setLiveDiffs(on:)`) makes every `hello` say it, and `Link::live_diffs_frame(on)` (web `liveDiffsFrame`, iOS `linkLiveDiffsFrame(on:)`) is the request for an open connection. Clients keep the setting
  with their other chat display settings, on by default, and never write `edits` to disk.

The kit draws them (`RowsOptions.show_live_diffs`): a shown response's `edits`
come in the order of their tool lines, the lines themselves removed.
`fixtures/kit/live_edits.json` holds its cases.

## Tool details

A tool line is `⏺ Name(input)`, the call's most telling input, or `⏺ Name “description”` for a call
that describes itself, as Claude's `Bash` does; an app draws a description as words, not as code.

Every tool line of a running turn (`⏺ Bash(cargo test)`) whose harness keys its calls
ends with U+FDD1, a key, U+FDD1, as a [live edit](#live-edits)'s line does: the key
is `k` and 12 hex digits of the call's ID. The kit strips the marks and ties each
line to its key: only a mark, a key and a mark at a line's end is one, and any other
U+FDD1 goes alone. A chat a client saves holds its lines' keys beside the text, so they
still open after the app does. A line with no key cannot be expanded.

Every connection gets the keys, whatever its live-diffs setting. A client asks for a call when the owner expands its line:
`tool_detail {request, topic?, key}`, answered with `tool_detail_result {request, topic?, key, detail?}`
to that connection alone, without `seq`. The worker reads the call, and its result when
it is written, from the agent's transcript at that moment; it holds nothing of it and
stores nothing, and a call for Telegram or Discord is never made. `detail` is
`{key, name, status, input, input_truncated?, output?, output_truncated?}`:

- `status`: `running` (no result yet), `ok`, or `failed`.
- `input`: what the tool was given, as fields to draw in order, each `{label, text,
  style, short?, depth}`:
  - `label` is the argument's name, or an array item's number from 1; empty when the
    whole input is one string, such as a patch.
  - `text` is the value with real line breaks and quotes. An array of one-line values is
    one field, a line each (a `command` given as words is joined by spaces). An object or
    other array has an empty `text`, and its parts follow one `depth` deeper.
  - `style` is `code` (commands, paths, patches: monospaced) or `prose` (words; a value
    that is not `short` is Markdown).
  - `short` values sit beside their labels, and come first at each depth.
  - At most 200 fields and 16 KiB of labels and values; `input_truncated` says the rest
    was left out.
- `output`: what it returned as text, the last 40 lines and 4 KiB; absent while it
  runs. `output_truncated` says the start was left out.
- `detail` is absent when the call can no longer be read: its harness keeps no
  transcript, the file is gone, or the call is older than the worker reads. The client
  shows the line as it is.

A connection reads at most 2 calls at once, and all connections 3; past that the request
is refused with `busy`, and the kit asks again as for any read.

The kit gives each shown response its `parts` (`Message.parts`): `{kind, text, key?, edit?}`
in the order the agent made them. `kind` is `text` (markdown), `tool` (`text` is its line,
`key` expands it) or `edit` (a card, `edit` is the change). The tool-call setting drops `tool`
parts; the live-diffs setting turns `edit` parts into `tool` ones. Clients draw `parts` one after
another instead of `text` and then cards. `fixtures/kit/tool_parts.json` holds its cases.

### Background jobs

`agent_jobs {request, topic?, job?}` asks what the chat's agent runs in the background now, answered with
`agent_jobs_result {request, topic?, jobs}` to that connection alone, without `seq`. `jobs` is the worker's
[`read_agent_jobs`](protocol.md#methods) answer, `{jobs, untold?, open?}`; `job` names one of them, whose command
and latest output come as `open`, also when it is no longer in `jobs`. Only `open.ended` says that it ended: one that
is merely not listed may still run, so say that this can't be told and go on asking. It is read as asked and kept nowhere. Ask only while the list or the job is on the
screen, one request at a time: the clients ask again after 5 s for the list and 2 s for an open job, and drop an
answer for one closed meanwhile. The text is what a program printed: draw it as plain text, never as Markdown.

Sub-agents stand in the list by kind alone, as their words come with the running turn's `subagents`. `untold: true` with
no jobs comes from a worker of a release without the read. A refusal is an `error` frame whose `request` is `agent_jobs`.
It counts toward the reads a connection may have at once, with tool details.

The kit says it all in words: `jobsView` gives the list's rows and its note, `jobRead` lays an answer over the open job, and
says it ended, keeping what was shown.

### View modes and runs

The reader's view mode (`reply`, `normal`, `all`; each device keeps its own and passes it to the kit's `rows`) decides what a chat shows. `reply`: owner prompts, final replies, questions, approvals; no in-between responses, thinking, tool calls or cards. `normal` (text, runs and cards stay visible): two or more tool calls (live edits counted) between two pieces of agent text, across responses, fold into one `run` part `{label, tools, seconds?, added, removed, working, parts}`: `label` is `Worked 9m · 17 tools · +14 −2` (`Working · …` while the newest run's calls go on). `seconds` comes from a transcript's times only; `added`/`removed` from live edits. Edit cards follow their run's line. `all`: no runs, each tool call opens (`ViewMode::opens_tools`). Also from the kit: an answered question's one line (`receipt` on its look, `receiptLine` on its thread), a live question's options numbered with their digit keys, on its row look (`options`, `submitsOnPick`; none once it takes no answer from here), a chat's plan as one bar (`planBar(topic)`: done/total, the step in hand, and its `stepStatus`, `running`, `blocked` or `pending`), and the cards for messages sent while the agent works (`queued`: waiting messages with Send now / Remove where the harness takes them, then the queue with Edit / Remove). `fixtures/kit/transcript.json` holds their cases.

### Routine team updates

A manager's final reply in the quiet turn a team update starts ([Manager updates](notifications.md#manager-updates)) is sent with `routine: true` and `quiet: true`; a quiet schedule's reply is `quiet: true` alone. The kit's `rows` folds each turn that holds a Team update card (an owner message from the worker named "Team update"), its in-between work and at least one routine reply, and none of the manager's non-routine messages, into a run; adjacent such turns form one run. `ChatRows.routine` lists the runs: `{id, updates, title, messages}`, where `id` is the run's first card, shown in its place (key the expanded state by it), `title` reads "1 routine team update" or "N routine team updates", and `messages` are all the run's messages, in order, for an expanded run. `looks` holds each one's row, computed as a shown message's. A search hit inside a folded run carries `run`, that run's `id`, to expand it. A run never starts or ends at the window's edge. A flagged reply, an owner message, a question or approval, or a running turn leaves its turn open. A quiet schedule's reply is no routine one and stays open. A chat's list preview and activity time skip routine messages. History copies rebuilt after a worker restart carry no `routine` and show open.

A message counts as unread (`Chat.unread`, `unreadUpto`, `markable`) only when it is an agent's own, not a history copy, not `quiet`, not Progress or a card or update, and carries no `responses`. In a muted chat (`topic.muted`) a message counts only when it carries an approval, alert or timer and is not `quiet`; the kit applies this to messages the phone holds from before the chat was muted too.

A row's busy facts carry `team_updating` while a team-updates change is on its way; the row shows "Changing team updates".

## Requests

| Request | Reply |
|---|---|
| `send {client_id, topic, ago_ms?, text?, reply_to?, progress_item?, mentions?, attachments?:[{kind,mime,data?,upload?,file_name?,duration?,marks?}], marks?, page?}` | `sent {client_id,id,outcome?}` or `send_failed {client_id,message,unsure?}` |
| `upload_start {upload, kind, mime, size, file_name?}` | `upload_status` (see [Uploads](#uploads)) |
| `upload_chunk {upload, offset, data}` | `upload_status` |
| `upload_cancel {upload}` | none |
| `press {topic, message, data, vault?, value?, request?}` | later `toast {text, warning?}` and router output (`warning: true` when the press did nothing, or its outcome is unknown); `vault` with a [secret request](#secret-requests)'s choice, `value` with an ask's |
| `read {topic, upto}`, or `read {reads:[{topic, upto}]}` for up to 2000 chats at once (a project's or a team's Mark as read), saved once | a `read` event per chat that moved |
| `fetch {blob, request?}` | `blob {blob,mime,data,…}`; a refusal is `error` with that `request` as `id`; videos use `media` |
| `media {request, blob}` | `media_result {request, ok, url?, expires_ms?, gone?, message?}` (see [Photos, videos, and audio](#photos-videos-and-audio)) |
| `presence {foreground, topic?}` | none; foreground devices suppress pushes |
| `live_diffs {on}` | none; [live edits](#live-edits) on or off for this connection (a `hello` may carry `live_diffs` too) |
| `live_text {topic?}` | `reply_text` as there is more, to this connection alone; with `features.live_text` (see [A reply as it is written](#a-reply-as-it-is-written)) |
| `push_token {token, sandbox, bundle?}` | `push_registered`; `bundle` is the app's bundle identifier, the APNs topic its pushes use |
| `live {start?, activities: [{key, token?}], status?, info?}` | `live_registered {start, activities, status}`; with `features.live_activities` (see [Live Activities](#live-activities)) |
| `web_push_subscribe {key, subscription}` | `web_push_registered` (see [Web Push](#web-push)) |
| `web_push_unsubscribe` | `web_push_unregistered` |
| `tasks` | `tasks {available, tasks, timezone, as_of, pending}` (while a plugin serves tasks) |
| `task {request, action:"mutate", args}` | later `task_result` |
| `schedule {request, action, args?}` | later `schedule_result` |
| `queue {request, topic, action, id?, text?, index?}` | `queue_result {request, ok, id?}` and a `queue` event |
| `narrate {request, text}` | `narration_part {request, index, mime, data, length}` per piece, then `narration_result {request, ok, parts?, message?}` |
| `transcribe {request, voice:{mime, data}}` | `transcribe_result {request, ok, text?, message?}` (see [Transcribing](#transcribing)) |
| `voice_start {request, topic?, transports}` | `voice_started {request, ok, session?, transport?, expires_ms?, message?}`, then `voice` events (see [Voice conversation](#voice-conversation)) |
| `voice_focus {session, topic?}` | a `voice` event |
| `voice_provider {session, event}` | none |
| `voice_stop {session}` | `voice {session, phase:"ended", reason:"stopped"}` |
| `agents {request, action, args?}` | later `agents_result` |
| `page {request, action, args}` | `page_result {request, ok, data?, message?}` |
| `timer {request, action:"cancel", id}` | `timer_result {request, ok, message?}`, then an `edit` |
| `get_message {topic?, id}` | `message_copy {topic?, id, message?}` |
| `tool_detail {request, topic?, key}` | `tool_detail_result {request, topic?, key, detail?}` ([Tool details](#tool-details)) |
| `agent_jobs {request, topic?, job?}` | `agent_jobs_result {request, topic?, jobs}` ([Background jobs](#background-jobs)) |
| `older {request, topic?, before, limit?}` | `older_result {request, topic?, before, messages, more}` ([Synchronization](#synchronization)) |
| `log {request, action, args}` | `log_result {request, ok, value?, message?}` ([The message log](#the-message-log)) |
| `command {on, looking_at?}` | none (see [Command mode](#command-mode)) |
| `ping` | `pong` |

A send's `client_id`, and the `request` of a `queue` edit, a `press`, and each
`schedule`, `task`, and `agents` request that changes something, are the device's
own IDs for them, unique on that device. The server saves each with what it
does, before it runs, so the same one sent again by that device, as after a
dropped link, runs nothing: a send is answered with its first `sent`, a request
with its first result, or with that once it ends, and a press with nothing. Reads
run again: `agents` `projects`, `options`, `history`, `conversation`, `project_colors`,
`project_files`, `info`, `commands`, `team_choices`, and `team_updates`, and `schedule` `list`,
`history`, and `preview`. One refused before it ran (`send_failed`, `error`) is
not kept, so it may go again under the same ID. One still running when the
server restarted answers `uncertain`. IDs are kept for a day,
that of a send lost in a restart until it is sent again.
A text send whose `client_id` is a UUID (32 to 64 letters, digits, `-`, `_`) is also saved under
it on the computer of an agent that saves its messages: sent again, it is that message for as long
as its chat is kept.

`sent` means the message is on its way to the agent, not that the agent has
read it. Until the server has passed it on (`delivered`), it is held in memory
only, as message text is never saved. If the server restarts before then, the
send is lost, and the server tells the device that sent it with `lost
{sends:[{client_id, id, topic}]}`, `id` the message it had made: after the
device's `welcome` or `snapshot`, and again whenever a restart finds more. The
device sends each again under the same `client_id`, with its attachments, and it
runs; one it can no longer send shows as not sent.

A client keeps a message until it sees that it arrived: its `outcome`, a `receipt` of `read`, `cancelled`
or `dropped`, or its row in [the message log](#the-message-log), whose `request` is its `client_id`. Until then it
goes at each connection, over the client's end too, each chat's in the order written, and again when `lost` names
it, always under the same `client_id`, so it runs once. There is no time limit, but after three connections in a row
that ended without an answer to it, it waits as not confirmed for the owner: it may be what ends them. A `sent` for one sent again says its
`outcome` once there is one. Attachments go again too, under their uploads' same IDs: an upload the server still
holds whole needs no bytes again.

With `features.send_age` a send that was written before says how long ago it first was, `ago_ms`. When that is
longer than the server knows (before this device was paired, or before the oldest send it has forgotten) and neither
its record nor the chat has the ID, it answers `send_failed` with `unsure: true`: the message may have arrived. The client shows it,
unless it had a `sent` for it, as not confirmed and never sends it by itself; when the owner does, it goes without `ago_ms` and runs. To a server
without `send_age`, a client sends one again for 23 hours, as the same device, and then shows it as not confirmed.
One whose row in the log is `may_have_arrived` reads so too. Under its `client_id` it runs no more, so when the owner
sends it again it goes as a new message under a new one, which takes its place on the device (the kit's `goes_anew`).

Clients send an unanswered `stop` or `interrupt` again once when they reconnect, under the same ID.

The server sends a WebSocket ping every 20 seconds and closes a connection that sends
nothing for 70 seconds; a pong to its ping counts, so a client with nothing to say stays
connected.

`mentions` lists the agent chats (`{kind:"agent", id}`) and hub tasks
(`{kind:"task", id}`) the text names as `@Name`. The server appends a
"Vendetta references:" block telling the agent how to find each one the text
still names, an agent by `link vendetta://conversation/HASH, conversation_key KEY`, `HASH`
its chat's `fleet_key`; a queued message takes `mentions` the same way. A send also
names its own photos: `{kind:"photo", id:"N"}` is `@Photo N`, its Nth
attachment from 1, which must be a photo; the block calls it album member N
when there are several attachments, as the agent receives them. The message keeps
the block; clients show its text without it, each `@Name` it lists a link: an
agent's the `link` its line has, which `refs` lists too with the chat it opens (without
one, the reference to `conversation_key` as a worker joined to no coordinator names it), a
task's to that task, a photo's (`vendetta://photo/N`) to
the message's own Nth attachment.

Attachments are base64. Photos must be JPEG, PNG, or WebP up to 8 MiB; voice
notes are AAC `.m4a`, WAV, MP3, Ogg Opus, or WebM Opus up to 32 MiB and must be
sent alone; documents are up to 20 MiB inline, or 256 MiB [uploaded first](#uploads), as videos
always are.
The server measures each recording, and
its length is what the message's blob `duration` shows, whatever the client
declared. A voice note is never refused for its length: past
`features.voice_max_seconds` only its first part is transcribed and sent, and a
notice in the chat says how much. A voice note that fails before it reached the
agent is `rejected` with a `reason` saying why; clients keep its recording until
it is `accepted` and offer to send it again. Several attachments form one album, which goes at
once: the server has all of it. A `press` is
accepted only for a button currently on that exact message. `reply_to` names a
message in the same topic, or one response of a running turn as `{id}~{index}`.
A reply to an open question card or prompt answers it, one to media sends that media along,
and one to any other text gives the agent up to 2,000 characters of that text as
quoted context. A live message's ID is its own server's, so once the message has a row, `reply_to` names that, as `CHAT.KEY`,
which is found after a restart too. A send that was lost in a restart and
went again is found under its earlier IDs too. One that is not found fails the send, except with [marks](#marks). Any other message sent while the agent waits on a question or an approval
is held with `receipt: waiting` and goes, in order, once the question is answered or
cancelled, or the call that asked for approval has ended; a worker restart while it is held reports it unsent.

### Uploads

A video the owner sends, and a document too large to send inline, is uploaded in
pieces first, then named by a `send` or [`agents create`](#a-new-agents-start)
attachment `{kind, mime, upload, file_name?}` (`kind` `video` or `document`), which
carries no `data`. Either is up to 256 MiB. A video must be what an agent's video may
be: `video/mp4` or `video/quicktime`, H.264 or HEVC with AAC audio or none; clients
convert anything else before uploading it, or send it as a document.

- `upload_start {upload, kind, mime, size, file_name?}` starts or resumes one. `upload`
  is the client's ID for it (1 to 64 characters, unique on that device), `size` its bytes.
  The same ID with another `kind`, `mime`, or `size` starts over.
- `upload_chunk {upload, offset, data}` adds `data` (base64, at most 4 MiB decoded) at
  `offset`, which must be what the server holds so far; any other offset adds nothing.
- Both reply `upload_status {upload, received, size, chunk, complete?, message?}`:
  `received` the bytes held, from which the client continues, and `chunk` the piece
  size to send. Once `received` reaches `size` the server checks it (a video as above)
  and replies `complete: true`, or `message` saying why it was refused. A `message` (an
  unknown upload's chunk, a refused or evicted upload) means the server no longer holds
  it: the client starts it again from 0 or gives up and says why.
- `upload_cancel {upload}` removes it. Clients cancel an upload when the owner removes
  the file, once the message that named it is `accepted`, and once an `agents create`
  naming it replied.

A `send` naming an upload that is not `complete`, or of another `kind`, fails. A
complete upload stays until cancelled, so a failed send is sent again without uploading
again. Uploads are held per device, privately, at most 20 on a device, two messages'
worth (starting another removes its least recently used), and 2 GiB in all, a device's
newest nine never removed for room; one untouched for 24 hours is
removed, and none survive a plugin restart. A connection that drops mid-upload resumes
with `upload_start`. A send's uploads are at most 1 GiB together.

An uploaded file is kept like an agent's media, a private copy named by its hash, its
blob an `m-` ID that `media` streams. A video shows as a `video` message (an `album`
with its other attachments), played and [marked](#marks) like an agent's. A document
shows as a `document` message; its URL always answers as a download
(`application/octet-stream`, `Content-Disposition: attachment`). The agent gets each as a
private local file the prompt names with its quoted metadata, kept 24 hours, as inline
documents; a [sandbox](sandboxes.md) agent cannot take one yet.

A dialog a Claude Code session waits on in its terminal (Claude's own prompts, an MCP
server's request, or a picker or view someone opened there) comes as the chat's
question card when Vendetta can type its answer, and a message sent meanwhile waits
behind it. One read off the terminal's screen offers its numbered options, then
`Cancel (Esc)`, or its screen text with `Dismiss (Esc)` or the key that closes it, then `Leave it`, which
drops the card until the next message finds the terminal still held; one that takes the
owner's own words takes them as any question does. A message that finds Codex's terminal
held by what no card can show, such as a draft in its message box, waits too, and the
chat says why. A view that
only shows (`/mcp`, settings) is closed for the next message instead, which is
followed by `Closed /mcp's panel in the terminal.` Any other comes once as a plain
message: `Claude is asking in its terminal: QUESTION`, then each choice on a line of
its own, or `(HEADER)`, or nothing, in place of a question it cannot read. One known only
to hold the prompt, as a refused send found it, says `Something open in Claude's terminal
holds its prompt.` Sends are refused meanwhile, `terminal_prompt`. Once it closes, that
message is edited to say so; once a newer card or notice tells what the terminal shows, to
`See the newer message below for what Claude's terminal shows.`

Each permission dialog of a Claude Code session, its subagents' too, comes as a message
naming the call in its text, `Approval needed`, with `Allow once` and `Deny` buttons bound to that
dialog of that process, and `approval`: `tool`, and when known `title` (what the call is
for), `code` (the command or other text it acts on), `path`, `old` and `new` (an edit's
text and its replacement, or a write's content as `new`), `args` (its other arguments,
`name: value` a line each, a text of several lines set in beneath its name), and `reason`
(why the provider asks). `partial` says some of the call is not there, being too long or
beyond what its harness can say: a client shows that and asks before it allows one.
A press answers it once (`answer_agent_approval`): its buttons go and its
`approval` gains `decision`, `allowed` or `denied`. Allowed, the call ends unrun and the
agent makes it again, which runs once; denied, it is refused. One only the agent's
terminal can answer has `terminal: true` and no buttons. A subagent's has `agent`, its
task. A plan has `plan: true` and its Markdown whole in `code`; its buttons are `Approve` and
`Reject`, and it is answered only where it is shown. `Reject`'s `press` may carry `value`, what
should change, up to 4,000 characters; its `decision` is `allowed` or `denied` too, and Claude
goes on by itself. Several may be open in one chat. When the dialog closes in
the terminal or changes, the buttons go with `decision: closed`; a `buttons_cleared`
event for an approval a client holds means the same. Other dialogs appear only as
topic state and a notice.

### Secret requests

When an agent asks for a password manager's secret (`vendetta secret request`, `exec`, or
`save`), for a value only the owner has (`vendetta secret ask`, or a browser tool's
`type_secret` with an ask), or to confirm config's secrets (`vendetta secret confirm`; see
[Secrets](protocol.md#secrets)), its chat gets a card: a message with
`secret` and buttons. One from an agent with no chat here goes to the root chat, as does
[the card a computer raises itself](protocol.md#a-workers-own-card) for changed config secrets,
what agents may do in the owner's place, and what they launch with. Clients show that one, while open,
at the top of Notices and Needs you, in their list where they have no home page beside it, and count it there
(`crates/kit/src/secret_card.rs` `waiting`). Computers that wait for the same share one card; as one comes or goes the card is
edited, its buttons new. While every computer it is of is out of reach the card is hidden: at once
when they are not linked, else once a `press` finds it so, which decides nothing. An `edit` without content
empties its message, so clients drop it and count it nowhere, and another `edit` brings the card back, its
buttons new and without a push, once a computer that still waits is linked. A card
pushes as an approval does, in a muted chat too; the push says only who asks and for
what ("Agent “Release” asks for GitHub PAT", "Agent “Release” asks to save
Cloudflare deploy", "Agent “Release” asks you for “GitHub 2FA code”", "Agent “Release”
asks you to confirm config's secrets", "mac and box ask you to confirm settings from the coordinator"), the agent's title and an ask's label quoted as
its own words, never the reason or command. `secret`:

- `request`, the worker's ID; `access` `read`, `save`, `ask`, or `confirm`; `expires_ms?`,
  when it expires undecided, 10 minutes after it was made; absent for one that waits until it is decided.
- `requester` `{name, provider?, project?, sandbox?, worker?, person?, computers?}`: the agent, `name` its
  title, `worker` the name of another worker it runs on; or `computers`, the names of those that raised
  the card themselves, empty for one without a name.
- `items`, a read's: `[{reference, provider, vault, title, kind, field}]`, `provider` the
  password manager as the owner knows it ("Proton Pass").
- `save`, a save's: `{provider, title, fields, vault, vaults: [{id, name}]}`: the new
  item's title and field names, `vault` the ID the agent named, and `vaults` those the
  owner may pick instead, the agent's first.
- `ask`, an ask's: `{label, origin?}`, `label` what the owner is asked to type, the
  agent's words; `origin` the page a browser tool types it into.
- `confirm`, a confirmation's: `{title, changes: [{title, detail}]}`, `title` what it
  confirms after "asks you to confirm" ("config's secrets", "what agents may do",
  "settings from the coordinator"), and
  `changes` everything confirming applies, in the server's words: config's
  secrets as `vendetta secret requests` lists them; `[owner] agents_may` a
  line per name saying what it lets agents do, new ones marked, and what agents never do;
  the coordinator's changed launch settings a line per argument and variable, now and once
  confirmed;
  an owner-only command an agent asked to run, a line for the method and one per argument
  ("running workflow_install"), run once as the owner when they allow it. A command's
  `confirm` has `command: true`: apps head it "Command", its yes reads "Allow" and settles
  as "Allowed", and the agent's chat gets a note once it ran or failed.
- `reason` and `command`: the agent's words and the command it will run, cut to 200
  characters, only while the card is open. Clients show them as plain text, marked as
  the agent's.
- `choices` `[{scope, label, data}]`, the ways to allow, the first the default: `session`,
  `once`, `project`, and `always`, `label` as the server words it ("This session",
  "Project, 8 h"); an ask's one `once` choice "Send", a confirmation's "Confirm". `deny`
  is Deny's button.
- `decision` `{state, scope?, vault?}`, once it ended: `state` `allowed` (with its
  `scope`, and a save's `vault` by name), `denied`, `expired`, or `closed` (decided
  elsewhere in a way the card cannot tell, or the worker restarted).

The message's `buttons` are the choices, then Deny. A save's vault is picked on the
device: the picker shows `save.vaults` with `save.vault` first chosen, and a choice's
`press` carries `vault`, the ID the owner saw picked; a choice's press on a save without
one of `save.vaults` is refused. An ask's card has a masked field (secure text entry, no
saved-password autofill or history, iOS's one-time-code suggestion from Messages
allowed, cleared once sent or settled): Send is enabled once it
holds something, and its `press` carries `value`, the text as typed; a choice's press on
an ask without `value`, or `value` on any other press, is refused. The value goes to the
worker's `secret_decide` and nowhere else: never into a message, `text`, a log, or the
checkpoint. Telegram and Discord never show asks or confirmations; there a hidden card's message says instead that the
computer can't be reached. A `press` of a choice or of Deny answers the request once
(`secret_decide`), then a `toast` says how, and an `edit` sets `decision`, takes the
buttons away, and drops `command`, from `text` too. When the request ends anywhere else
(the owner's terminal, another device, Telegram, Discord, the chooser) or expires, an
`edit` settles the card the same way, `allowed` with its scope when a grant shows it,
else `closed`; a `buttons_cleared` event for a card a client holds means `closed`, and so does a
snapshot without an open card with `computers` that it holds. A
request still open whose card the plugin lost to a restart comes again as a new card.
The message's `text` is the card in plain words.

### Photos, videos, and audio

An agent's final reply that links local images (as before) or videos, `.mp4`,
`.m4v`, `.mov`, `.webm`, `.mkv`, or `.avi` (absolute, `file://`, or relative to its
working directory; at most 10 of each), brings each as an `image` or `video` message
after the reply's text. A video that is not H.264 or HEVC with AAC, or is past
256 MiB, is converted with the plugin's ffmpeg (H.264 and AAC MP4, named after it,
up to 2 GiB in and 256 MiB out, one at a time, four waiting, 15 minutes each): the
reply says it follows, and its `video` message comes once kept, or a plain message
saying why not. Without ffmpeg it stays a link, as before. A video's one blob is `{id,mime,size,width,height,duration_ms,frame_rate?,file_name}`:
`video/mp4` or `video/quicktime`, H.264 or HEVC with AAC audio, up to 256 MiB
(1 GiB for a reply's videos together), `width` and `height` as displayed
(rotation applied). `frame_rate` is its first video track's frames a second, its
samples over their length (`stts` in the track's timescale) to three decimals: exact
for a constant rate (29.97 for 30000/1001), a variable rate's average, as
AVFoundation's `nominalFrameRate`; absent when the track lists no samples (a
fragmented file) or the rate falls outside 1–1000, where a frame step assumes 30. What becomes of each is decided once: a later attempt to
deliver the reply shows the same, a copy removed since listed with `size: 0`. Other videos, and a
[sandbox](sandboxes.md) agent's, stay links, with a line beside the reply saying
why. An `album` may mix images and videos; clients tell them apart by `mime`.
Clients make poster frames themselves, and the gallery lists videos with images.

Audio files linked the same way, `.m4a`, `.mp3`, `.wav`, or `.flac` (and an
`.mp4`, `.m4v`, or `.mov` without a video track; at most 20 per reply), each come
as an `audio` message in link order with the reply's videos. Its one blob is
`{id,mime,size,duration_ms,file_name}`: `audio/mp4` (AAC), `audio/mpeg`,
`audio/wav` (8-, 16-, or 24-bit PCM, or 32-bit float), or `audio/flac`, up to
256 MiB, a reply's videos and audio 1 GiB together; ALAC, Opus, and other
formats stay links with a line saying why. `file_name` is the linked file's
name, and the message's `text` the link's text when that says more (`[soft](…/whoosh-1.wav)`
gives `soft`), else empty. Only a reply's first audio message makes a push
("Audio whoosh-1.wav"); all count as unread. Audio is never in an `album` or the
gallery. A `speech` message is something else: the agent's reply read aloud, an
in-memory blob fetched with `fetch`, `duration` in seconds.

Other files linked by an absolute path or `file://` (never a relative one) come
as a `document` message each, in link order with the reply's videos and audio:
`.pdf`, `.zip`, `.docx`, `.xlsx`, `.pptx`, `.odt`, `.ods`, `.odp`, `.epub`,
`.doc`, `.xls`, `.ppt`, `.gz`, `.tgz`, `.7z`, `.tar`, `.rtf`, `.csv`, `.txt`,
or `.md`, at most 10 per reply, each up to 64 MiB (a reply's media 1 GiB together).
Its one blob is `{id,mime,size,file_name}`, `mime` by its extension
(`application/pdf`, `text/csv`, …), kept only when its first bytes are what that
extension says (a PDF's `%PDF-`, a ZIP's `PK`, UTF-8 text); one that is not, or is
too large, stays a link with a line saying why. The message's `text` is the link's
text when that says more than the name, else empty. Its URL always answers as a
download, as an owner's document's does; clients open a PDF from its bytes in
their own viewer.

`.srt` and `.vtt` links in the same reply are a video's tracks: each goes with
the video whose name it starts with (`intro.narration.srt` with `intro.mp4`), or
the reply's only video, and is listed on that video's blob as `subtitles`,
`[{id,file_name,role,label,language?,cues}]`. `role` is `narration` (the
voice-over's words), `onscreen` (text drawn on the frames), or `subtitles`,
from words in the name (`narration`, `vo`, `onscreen`, `titles`, `captions`…);
`language` a two-letter part (`bg`, `pt-BR`); `label` the link's text when it
says more than the name, else the name's other words, else the role. At most 6
tracks a video and 16 links a reply; UTF-8 SRT or WebVTT up to 1 MiB, 5,000
cues in time order, each 1,000 characters and 8 lines, ending at most 5 s past
the video. One that does not fit stays a link with a line saying why. Each is
kept as a small WebVTT (`WEBVTT`, then per cue its number, times, and plain text,
escaped) that `media` grants and the URL serves as `text/vtt; charset=utf-8`;
`cues` is 0 once the copy is gone.

The server keeps every photo the app shows, the agent's and the owner's, every
video, audio file, and document, and the owner's voice notes and spoken marks' clips, as a
private copy named by its SHA-256 (2 GiB in all, a small file counted as 64 KiB,
the oldest removed first). Their blob IDs, `m-` and 32 hex digits, survive
restarts, and always show what the message first showed, whatever happens to
the file later; the owner's voice recordings have `v-` IDs instead, so they stay
voice notes, never an agent's audio file. A removed copy is gone, never replaced
by another. `fetch` serves `m-` images and `v-` recordings whole; videos and audio
are streamed.

A final reply's row in the message log carries its photos, videos, audio, and documents as `blobs` on that
Markdown message: the copies its live delivery kept, or, for a reply never
delivered live, its files as they are when first seen. A removed copy is listed
with `size: 0`; clients show it unavailable. Each live `image`, `video`,
`audio`, and `document` message of a reply has one content key in `same`, `r` and 16 hex digits, which
its reply's row also carries, so no photo or video shows twice or goes missing.

`media {request, blob}` takes an `m-` blob and replies `media_result` with
`ok: true`, `url`, a path to resolve against the endpoint's origin (`wss://` as
`https://`), and `expires_ms`, an hour away; or `ok: false` with `message`, and
`gone: true` only for a copy kept once and removed since. The URL is for this
device and blob only; revoking the device ends it at once, a response being
sent included. Ask again whenever a player opens and
within 5 minutes of expiry. It needs no headers or cookies, so `AVURLAsset`,
`<video src>`, and `<audio src>` use it as is. `GET` and `HEAD` answer `200` (also for
several ranges at once), `206` for one byte range (the whole range asked for, open-ended
ones included), or `416`, with
`Accept-Ranges: bytes`, the content type, and an `ETag`; `404` means the URL is
unknown, expired, or revoked (ask again), `410` that the copy is gone. The same
URL with `?download` (any value) answers alike with `Content-Disposition:
attachment`, named as the blob's `file_name` (a track's with `.vtt`), so a browser's
Save keeps the file under its name; without it the file is served inline. Media
connections keep alive (15 s idle, 100 requests, no new request after 10 minutes),
up to 32 at once beside the app's own; past that a connection gets `503` with
`Retry-After`. A response goes on at its reader's pace for as long as its URL lasts,
waiting up to 5 minutes for a reader that takes nothing, as a paused player does.

### Marks

A `send` replying to a message with photos, videos, or audio may carry `marks`, the
owner's notes on places in them, numbered in the order shown across the
message, and the pictures that show where:

```json
{"type":"send","client_id":"c-81","topic":"42","text":"Fix these.","reply_to":"1793959200123",
 "marks":[
  {"number":1,"blob":"m-3f2a…","note":"Logo pops in too early","at_ms":3200,
   "rect":{"x":0.1,"y":0.2,"w":0.32,"h":0.35}},
  {"number":2,"blob":"m-3f2a…","note":"Make this part slower","start_ms":5000,"end_ms":7500},
  {"number":3,"blob":"m-9b1e…","note":"Label overlaps the axis",
   "stroke":{"width":0.02,"points":[[0.30,0.10],[0.32,0.12],[0.48,0.22]]}}],
 "attachments":[
  {"kind":"photo","mime":"image/jpeg","data":"…","marks":[1]},
  {"kind":"photo","mime":"image/jpeg","data":"…","marks":[3]}]}
```

- 1 to 20 marks, `number` 1 to N in order, `note` up to 1,000 characters
  (newlines allowed, may be empty).
- Each `blob` is an `m-` photo, video, or audio file this chat showed, live or in a history
  copy. When the server still holds the `reply_to` message, at least one is on
  it (a reply's photos and videos are messages of their own, so one send marks
  them all); after a restart, a `reply_to` it no longer holds is fine.
- On a photo: `rect` `{x,y,w,h}` or a highlight `stroke` `{width,points}` (2 to
  64 points, `width` up to 0.25 of the image's width), 0 to 1 of the image as
  displayed, from its top left.
- On a video: `at_ms` (a frame) or `start_ms` and `end_ms` (a segment), within
  `duration_ms`, and optionally a `rect` or `stroke` on that frame or the
  segment's first.
- On an audio file: `at_ms` or `start_ms` and `end_ms`, within `duration_ms`;
  never a `rect`, `stroke`, or picture.
- On a cue of a video's track (`track`, its `m-` ID, and `cue`, its number from
  1), never a region or picture: `cue_edit` `change` with `suggest`, the new text
  (1 to 1,000 characters, 8 lines, not the cue's own); `remove`; `add` with
  `suggest` and `at_ms`, where it starts (from the start of cue `cue`, the one it
  follows, 0 for before the first; no end); or none, a note on the cue, which
  then has a typed or spoken note. All but `add` carry the cue's own `start_ms`
  and `end_ms`. One mark per cue, besides new cues. A send's typed block stays
  under 48 KiB. `marked` lists the video with the tracks its marks name.
- `attachments` are only the marked pictures: JPEG or PNG, up to 2048 pixels
  long, one per marked photo or video frame, showing its highlights and their
  numbers, never the notes; `marks` lists the numbers it shows. Every mark with
  a place is on exactly one picture. At most 10 pictures, 8 MiB each and 16 MiB
  in all.

Anything invalid fails the whole send with `send_failed`; nothing reaches the
agent. Then it goes as any photo prompt does, with the same guards.

The owner's message is `text` with `marks`, each `blob` as sent, and `marked`,
those blobs in first-mark order (not in the gallery); clients draw the marks
over them. The pictures are not on it.

The agent receives the owner's text, then a block, then the pictures as images
(or private files for agents that take none):

```
Fix these.

Vendetta marks: the owner marked 2 things you sent. Act on each numbered note. Images 1-2 below show where each mark is, with its number, not its note.

Video 1 intro.mp4
- Sent from: /home/owner/site/out/intro.mp4
- Pinned copy: /home/owner/.local/state/vendetta/notifications/media/3f2a….mp4 (what the owner saw)
- 1920x1080, 0:12.480 (12480 ms)
- Mark 1 at 0:03.200 (3200 ms); rectangle x 0.1000-0.4200, y 0.2000-0.5500 (pixels 192,216 to 806,594); image 1. Note: "Logo pops in too early"
- Mark 2 from 0:05.000 to 0:07.500 (5000-7500 ms). Note: "Make this part slower"

Photo 2 plot.png
- Sent from: /home/owner/site/out/plot.png
- Pinned copy: /home/owner/.local/state/vendetta/notifications/media/9b1e….png (what the owner saw)
- 1600x900
- Mark 3 highlight over x 0.2900-0.4900, y 0.0822-0.2378 (pixels 464,74 to 784,214); image 2. Note: "Label overlaps the axis"
  Highlight path (width 0.0200): 0.3000,0.1000 0.3200,0.1200 0.4800,0.2200
```

An audio file is an item of its own, named by its file, so its marks say which
sample they mean; its copy is `(what the owner heard)` and its one line its length:

```
Audio 3 whoosh-2.mp3
- Sent from: /home/owner/film/sfx/whoosh-2.mp3
- Pinned copy: /home/owner/.local/state/vendetta/notifications/media/0e9d….mp3 (what the owner heard)
- 0:01.850 (1850 ms)
- Mark 4 at 0:00.420 (420 ms). Note: "Cut the attack here"
- Mark 5 from 0:00.900 to 0:01.600 (900-1600 ms). Note: "Fade the tail"
```

The block's images sentence appears only when pictures follow.

A video with cue marks lists each marked track, then says per mark what to do
to which cue, with the cue's text and the owner's on lines of their own; the
block's first line says what a change means for each role it touches:

```
- Track "Narration" (narration) intro.narration.srt
  Sent from: /home/owner/ads/out/intro.narration.srt
  Pinned copy: /home/owner/.local/state/vendetta/notifications/media/5d1c….vtt (normalized WebVTT, what the owner saw)
- Mark 1: change narration cue 3 of "Narration" (intro.narration.srt), from 0:08.200 to 0:10.900 (8200-10900 ms).
  Current:   "Most people who hate Teslas have never even driven one."
  Suggested: "Most of them never drove one."
- Mark 2: remove narration cue 1 of "Narration" (intro.narration.srt), from 0:00.000 to 0:02.500 (0-2500 ms). Note: "too much"
  Current:   "Hey."
- Mark 3: add a narration cue to "Narration" (intro.narration.srt) after cue 3, at 0:11.500 (11500 ms).
  Suggested: "Link in bio."
- Mark 4: note on narration cue 2 of "Narration" (intro.narration.srt), from 0:03.000 to 0:05.400 (3000-5400 ms). Note: "different footage under this line"
  Current:   "Scroll the comments on any Tesla post."
```

The prompt's row is read back from that block: its `text` is what
precedes it, and it carries the same `marks` and `marked` (a copy no longer kept
with `size: 0`). A block that does not read back whole stays plain text. The live
message and its row share a content key over the block.

#### Voice in marks

A marked send may carry the owner's voice as `voice` attachments (the formats of
voice notes, with `duration` in seconds):

- `{"kind":"voice",…,"marks":[2]}` is mark 2's note, spoken: at most one per
  mark. Its typed `note` may be empty; with both, the agent gets both.
- One `voice` without `marks` is the reply's text, spoken, in place of `text`
  (which must then be absent).
- Together the clips run at most `features.voice_max_seconds`, as the server
  measures them (5 seconds' grace), and 16 MiB, beside the 16 MiB of pictures;
  a longer send fails with `send_failed`, never cut, so no mark loses its note.
- Without `features.transcription` the send fails with `send_failed`; clients
  check it before offering to record.

Before the prompt goes, the server transcribes the clips with the configured
`[plugins.speech.transcription]`, two at a time across every chat, with the same checks of the
audio and its text as a voice note. Other chats are served meanwhile; the same
chat's later messages wait and go after it, in order. To an agent that saves voice (`saves_voice`,
[control protocol](protocol.md)) it is `accepted` at once, as a voice note is, waits in the agent's log through restarts,
and lets later messages go ahead once speech was away for two minutes. For any other agent a restart meanwhile rejects
the send with a notice, and reports the messages waiting behind it as unsent. Each clip keeps the transcriber's own deadline,
and the whole send has 600 s from the first clip's start. Once every transcript is
in, the agent is checked again, as after a voice note. Any failure, a changed agent,
or the deadline fails the send whole, with `outcome: rejected` and a `reason` naming
the clip; nothing reaches the agent. Clients keep the draft, recordings included,
until the message is `accepted`.

The owner's message carries `spoken`, one `{mark?, blob?, transcript?}` per clip
(`mark` absent for the reply's text): `blob` the clip, which `fetch` serves until
the plugin restarts, as voice notes; `transcript` arriving with the `edit` that
follows acceptance, which also adds the message's content key. Its `text` is empty
when the reply was spoken. Clips are never kept as copies.

In the agent's prompt a spoken reply's transcript stands where the text would.
The block's first line then adds `The owner's message above was spoken.`, and
with any clip, `Spoken notes and messages are transcriptions; read past misheard
words.` A spoken mark's line ends with its typed note, if any, then `Spoken note:
"…"`:

```
- Mark 2 from 0:05.000 to 0:07.500 (5000-7500 ms). Spoken note: "slow this down to half speed"
- Mark 3 highlight over …; image 2. Note: "Label overlaps". Spoken note: "and move it left"
```

Its row reads `spoken` back from the block, transcripts without `blob`; a
spoken reply's copy has empty `text` and its transcript in `spoken`.

### Page marks

A `send` may instead carry `page_marks`, the owner's notes on lines of a plugin page
([Plugin UI: diffs](dev/plugin-ui-diffs.md)), such as a diff, never with `marks`,
`reply_to`'s media, or attachments:

```json
{"type":"send","client_id":"c-90","topic":"42","text":"A few things.",
 "page_marks":[
  {"number":1,"plugin":"diff","page":"change-c7f3a-r3","node":"h:2:0","line":4,"end_line":6,"note":"Read this from the config"},
  {"number":2,"plugin":"diff","page":"change-c7f3a-r3","node":"f:2","note":"Split this file"}]}
```

- 1 to 20, `number` 1 to N in order, `note` 1 to 1,000 characters.
- `node` is a node of that open page with `mark`; `line` and `end_line` (default
  `line`) index its `lines` from 0, `end_line` at most 50 past `line`; no `line` marks
  the node itself. The page is read from the worker as the send arrives; a node it no
  longer has fails the send with `send_failed` ("The page changed; mark it again").

The agent receives the owner's text, then:

```
Vendetta page marks: the owner marked 2 places on pages. Act on each numbered note.

Mark 1 on "change c-7f3a r3 · src/auth.rs", new 42 to new 44
- Page: diff change-c7f3a-r3 "h:2:0" lines 4-6
- Lines:
  > + let retry = 3;
  >   let wait = 100;
  > + loop {
- Note: "Read this from the config"

Mark 2 on "change c-7f3a r3 · src/auth.rs"
- Page: diff change-c7f3a-r3 "f:2"
- Note: "Split this file"
```

The item and node are JSON strings. `Lines` quotes each line as the node's `lines` hold
it, a tag and its text, cut at 300 characters. A page's root may name `chat_key`, a
conversation; devices get it as `chat`, its topic, the chat the marks go to. The owner's message carries `page_marks`, each `{number, plugin, page,
item, where?, note}` (`where` its labels, such as `new 42 to new 44`), and its history
copy reads them back from the block, as for [marks](#marks).

### Tasks

`tasks` lists the active tasks of the plugin serving [tasks](protocol.md#tasks) with `id`, `hash`, `title`,
`details` (multiline notes), `status`, `priority`, `scheduled`, `deadline`, `snoozed_until`, `next_reminder`,
`reminder_times`, `project_ids`, and `updated_at`. A vault that cannot be read
completely replies `available: false`, never a shorter list. While a device is
connected, the server sends a changed list as a `tasks` event as soon as the
plugin serving tasks reports a change, so changes made elsewhere appear without asking.

`task` `mutate` takes `{id?, expected_hash?, mutation_id, patch}`, the
[`tasks` service](protocol.md#tasks)'s `task_mutate`: an edit names the task's current `hash` and conflicts if the
task changed; a snooze sets `snoozed_until` alone and never moves a deadline.
`project_ids` lists Vendetta project names (hub project IDs where the hub has
that project); a task without one is personal. `details` is plain text up to
16 KiB; an empty string clears it.
Reusing a `mutation_id` with the same change returns the first result.

### Schedules

`schedule` actions map to the scheduler tools of the same meaning: `list`
(`scheduler_status`, each schedule with `next_run` and its cron in words as
`description`), `history`, `create`, `update`, `enable`, `disable`, `run`,
`delete`, `start` (the worker), and `preview` (a draft's `cron`, `at`, and
`timezone` checked, with its `next_run` and `description`, for editors). `args` are those tools' arguments:
`create` and `update` take one of `cron`, `at`, or `on_demand: true` (no time of its own:
`run` or a webhook runs it), and one of `new: true`, `reuse: true` (the same agent each run,
starting from the newest one its runs started), `reuse_from` (a conversation key to reuse), or
`session_id`. `list` shows a reusing schedule's agent as its record's `conversation`, and their
reply as its own `conversation`. Personal
hub reminders are neither listed nor reachable. A `history` run whose conversation has an app chat carries
that chat as `topic`. With a coordinator, `history` holds every worker's runs; `missing` then says
in a sentence each which workers did not answer, their runs not in it. A client shows those lines, and does not
say that the schedule has not run. A schedule with `source` `{kind: "file", folder, id, agent?}` comes from a
project's `vendetta.toml`: clients show it read-only; `update` and `delete` refuse it with
`read_only`, while `enable`, `disable`, and `run` work.

`agents` actions `project_files` (every project file with its agents' states, as the core's
`project_files`, each with the `worker` that runs it, its `hash` and `trusted` (whether its folder is trusted: offer Trust only when false with no `error`, Untrust only when true); each schedule's `cwd` absolute; each agent with its `provider`, `model`, `effort`, `manages`, and declared `manager`'s id; each schedule with its timing and target but no prompt; its `workflows`; each pending item with its agent or schedule: what the dialogs list), `trust_project {folder, at?, trusted, hash}`,
`approve_project_item {folder, at?, kind, id, hash}`, both refused with `changed` when the file
differs from the `hash` the device showed, and when it does not check,
(an agent or schedule a trusted file added, which waits until approved), and
`start_declared {folder, at?, id}`, `at` the file's `worker`, are the owner's; Telegram and Discord offer none of them. While a device is connected, the
server sends a `project_files {files}` event, the same list, whenever the core reports a
file found, edited, or trusted, or a declared agent's state changing, so trust prompts and
declared states update without asking; a batch keeps only the last one.

`task_result` and `schedule_result` carry `request`, `action`, and either
`ok: true` with `value`, or `ok: false` with `message` and `uncertain`. An
uncertain result means the request reached the core but its outcome is unknown;
neither the server nor the app resends it.
A request refused before it runs replies `error` with `code: "request"` and its `id`, and
`reason` when the refusal has one (as `send_failed` does), `message` then its sentence alone.
Requests run a few at a time across every device, the rest waiting their turn in order, and
changes never take every place, so reads go on;
only when too many already wait (128 in all, 32 from one connection) is one refused with
`code: "busy"`, having run nothing: clients ask a read again after a pause, and leave a
change for the person to retry. One device's changes run one after another, in the order they
came; a schedule's manual run goes after those before it, and those after it do not wait for
it. What starts, stops, or interrupts an agent waits for none of them, and a restart, a
deletion, or a new model only for those before it to the same agent.

A request the worker refuses for a sandbox (see [Sandboxes](sandboxes.md))
carries `reason` beside `message`, on `send_failed` and on any `*_result` or
`page_result` with `ok: false`: `sandbox_stopped` (start the sandbox, or resume
the conversation, which starts it), `sandbox_unreachable`, `sandbox_unavailable`,
`sandbox_updating` (being made again on a new image: try once it runs),
or `sandbox_unsupported` (what sandboxes do not do, such as the Master or terminal
placement). Nothing reached the sandbox, so it is never `uncertain`. `message` is
the sentence to show. A prompt sent in a chat that the worker refuses this way is
`rejected`, with a `reason` saying why.

Sharing adds these `reason`s: `share_none`, `sharer_only` (only the sharer stops, deletes,
resumes a declared agent, or runs that command), `share_revoked`, `sandbox_busy`,
`peer_unreachable` (the sharer's Vendetta cannot be reached), `peer_unsupported`,
`not_sandbox`, `not_git` (offer "Make it a git repository", which sends the same
request with `make_git: true`), and `admin_only`.

### Shared projects

Shares are made and ended through the worker ([Sharing](people.md#sharing)); a received
project is its own [group](#synchronization), with `shared_by` and `shared_state`.
A share that ends removes its project's chats and group with `topic_deleted` events on the
receiver's devices; their own history copies stay with them. A page a shared reply links is copied here as `PERSON--SANDBOX--PAGE`, its state this
person's own; its images come inline, kept in this person's media store. A shared chat
alerts this person's devices as their own chats do, with their own mutes.

### Notes between people

In a shared chat (`shared` or `shares` on its topic), `@` lists the chat's other people
first, then what it lists elsewhere. A message that names any of them with `@Name` (the
kit's `people_named`, display names, longest first) is a note: it goes to the people of
the chat, never the agent, and the composer says so while it does ("Only people see
this; the agent won't."). A note carries no attachments, marks, or reply.

`notes {request, action, args}` replies `notes_result` the same way as `projects`:

- `people {topic}` → `{topic, people: [{name, display_name}]}`: who else sees the chat,
  this person left out. `not_shared` for a chat no one else sees.
- `add {topic, text, mentions: [name]}` → `{topic}`: the note is written at the chat's
  sharer and arrives as a `message` like any other. `not_in_chat` when a mentioned
  person no longer sees it.

A note is a `message` `from` `owner` with `note` `{by, mentions}`, each
`{name, display_name, me?}`, `me` on this person. It has no delivery, receipt, or
Resend, and is not among the owner's own messages; clients draw it as a card between
people, headed by the kit's `note_heading` ("Ana to you"). Notes written before the plugin
started come as `history`. A note keeps one content key (`note:ID`): a restarted server
gives it another ID, and a client that holds it keeps its own, taking only the words and
names. A note that
mentions this person, by someone else, pushes to their devices with the chat's title and
"NAME: text" ("NAME mentioned you" without previews), as their own chats do: never while a
device shows the chat, never in a muted chat. Telegram and Discord post a note written
while they run as one plain message.

### The message log

Every chat kept, whatever its age, also one left by `/clear` or `/resume`: on a computer its own
log's, on the coordinator every computer's, also while that is off. Beside the chats above, which
the apps still draw. The kit's `LogBook` holds it all: it says which `log` requests to send, takes
each answer and the `log` event, and gives the rows, the list and how a chat stands
(`jumped`: over 2,000 rows were new, so it shows the newest and the reader's place is gone).

`log {request, action, args}` replies `log_result {request, action, ok, value?, message?}`:

- `computers {people?}` → `{computers: [{worker, name?, at?, as_of?, failed?, earlier}], partly?}`: `as_of` is when one that can't be
  reached was last there; one that `failed` can't be read now. `earlier` counts the logs it lost that are read
  here with it: when it differs from before, here or in `changes`,
  read its `chats` again. With `people`, also [who shares chats](#shared-chats-from-the-log).
- `chats {worker, after?, limit?}` → `{chats, more}`, the last active first; `after` is the last
  one's `[ts, id]`. `fleet_key` names a chat's conversation, as a live chat's does: of two with one, the
  later told is it, the other from a log that was lost.
- `page {worker, chat, before?, limit?, missing?}` → `{rows, more, at}`: the newest rows, or those before the
  place `before`. `missing`: so many were missing between those the app had, and it reads the chat
  again, once for the same gap; the server's log says so.
- `changes {worker, at, open}` → `{rows, chats, gone, at, more, earlier}`: what is new after the place `at`,
  with whole rows of the chats `open`. `behind`: keep what is there, the server has yet to come as
  far. `anew`: read that computer's chats again.
- `file {worker, chat?, hash, offset?}` → `{data?}`, base64, 512 KB at a time.
- `delete {worker, chat}` → `{deleted, message?}`: that chat alone, everywhere, as Delete does;
  refused, with why in `message`, while it works or its computer is off.

A row has `key`, its name, which never changes; `n`, its place, absent while a message waits; and
`rev`: a later one replaces the row with its `key`. Order is by `n`, then the waiting ones by `key`.
`message` is what to draw, a [message](#synchronization) with the ID `CHAT.KEY`; a tool call,
question, approval or notice has a `name`, and `failed` once it ended. A question's or plan's row has
a `message` too, with what it asks, where the harness records it. The files, voice and recordings of a
message come with it while the app's server keeps them; one kept later, as a converted video, brings
the row again in `changes`, with the same `rev`.

`log {worker?}` tells a connection that asked for the log that `worker`'s, or any, has something new:
once, until it asks again.

#### Shared chats from the log

A chat someone shares is read from their own log, as `worker` `person:NAME`, by the same actions; their
computer checks at every request that the chat is shared.

- **Nothing of it is kept on the device:** not its rows, nor its files, for which `file` names the `chat`.
- `computers {people: true}` lists them. One who is away has `as_of` or `failed`: keep what is on screen. One
  who shares nothing any more is missing, and their chats go. With `partly`, somebody who is missing was not
  asked: keep theirs too.
- Their topics have `shared_log` in place of `log`; all of the next section holds for it.
- News of them (`log {worker: "person:NAME"}`) goes only to a connection that asked for people.
- An app takes at most 5,000 chats of one person, and pictures of up to 32 MB.
- `delete` is refused: only who shares a chat can delete it.

#### A live chat from the log

A chat whose topic has `log` `{worker, chat}` is drawn from that
chat's rows, then what comes live and is no row yet. Without it, also when a later `topic` event
leaves it out, the chat is drawn from its live messages, those since the server started. It is set only once the log, or its copy
where the app asks, can answer for that chat. A chat can get another `log`: `log_chat` beside a place `n`,
and on a live message beside `sources` or `call`, says which `chat` it is of; an empty one is of no chat kept. An `edit`
that brings a message its first `sources` brings its `log_chat` too; no `progress` event does. A live message of another
than the topic's now is not drawn, but an open card.

- **What is said.** A row has a `source`, which never changes. A live message names in `sources` the
  rows it becomes: one for each of `responses` (`""` for none), one for a final reply or an owner's
  message. Several may name one row, as the parts of a long reply or an album do. A piece goes when a
  row with that `source` is held, never by its words.
- **A response is several rows:** its text, by `sources`, and each tool line, whose row has the line's
  [key](#tool-details) as its `source`. Each part goes as its own row comes, and `n` alone orders them.
  A tool call's row has the whole line in `line`, as a running turn shows it but for the key;
  `tool_detail` takes the `source`.
- **The owner's message** names its row before the agent gets it where the harness's bridge tells the
  log, as Claude Code's, omp's and OpenCode's do: the row stands with `state` `waiting` until it is read. One typed to
  Antigravity stands too, and is read once a record surely is it: of two equal ones that cannot be told apart both
  stay, beside the record. A row's `request`
  is the `client_id` of what an app sent: the live message with it is that row's, whatever its `sources`
  say or lack, so the two never both show. Codex's own record of a message sent to its background server
  has the message's name: its row is there once the server has it. The row of any other, as of one typed
  into a terminal, comes from the transcript, and an `edit` names it then: the `log` event of that row
  waits up to 250 ms for it. Later than that, while the message waits, or when other news came just
  before, both show until the `edit`. Several messages the harness took as one prompt name one row, whose
  `message` has the files of all. While a row has no `n`, the live message, if
  held, is drawn in its place, with Cancel and Send now: last until its `receipt` is `read`, and from then on
  above every piece without a row that came after that. A slash command that
  is saved as a row names it like any message; one that is not names none.
- **What the row draws** is its own `message`, whole. What that lacks it takes from the live messages
  that name it, while they are held: `routine`, `edits`, `edits_link`, `progress_item`, a tool's
  images, and, while a message waits, its files, marks and recordings. "Interrupted" is a row, the notice `interrupted`: with that row held, the
  flag on a live message draws nothing.
- **A reply's files** come live as messages of their own, with no `sources`, and on the reply's row, which
  may come again with them under the `rev` it had. Both have the file's key in `same`: the live one
  goes once a row has it.
- **What to leave out.** Live messages come for such a chat as for any other. One held from before the chat first got its `log`, with neither `sources` nor
  `call`, is left out if it is of a kind that gets a row: the agent's `markdown`, `progress` and closed
  cards, and the owner's messages but notes and those that wait, have no `outcome` yet, or were dropped, cancelled or refused. Nothing is drawn before the chat's newest page is read, but open cards;
  a chat that showed live messages as it got its `log` goes on with those until then.
- **What is further up.** While there are older rows to load, a piece `said` no later than the `ts` of
  the oldest row held is not drawn. `said` has a time for each of `sources`: the row's `ts`, so both
  are by the clock of the chat's own computer. A message's `ts` is by the server's, and is never
  compared with a row's to leave anything out. A `said` of 0 is not known, and leaves nothing out.
- **A row that never comes**, as of a record the harness dropped. Rows come in the order of the
  records: a piece or tool line is passed once a row with an `n` is held of one after it: of what the
  agent said, and from a final reply on also of what the owner sent. With nothing
  after it, it is passed once it has been here, and the chat not running, for a minute by the client's
  own clock, with its rows read to the newest. The minute starts again with each connection, once its
  first `changes` are answered, and after the client slept; none passes while offline. What was passed stays so. Passed, a running turn's text or line goes. A final reply or the
  owner's message stays where it was, marked "Not in the message log". A row that comes after all
  takes its place.
- **Cards.** A question's or permission dialog's message has `call`, the key of the call that asks, where
  the harness tells it; so has the message with what was `answered`. It stands after that call's row,
  or last while there is none, as for a subagent's, and always shows while open. Closed, it goes once
  the call's row has `failed`, whatever it says, or a `decision` row has that `call`: the first covers
  an answer nobody here knows of. With no row of the call held, a closed one does not show while there
  are older rows to load, and else goes as a piece whose row never comes.
- **An approval's message** may have `always`, `{says, data}`: `data` pressed allows the call and saves
  the rules `says` tells of, so an app that offers it shows `says` with it. With `deny_words`, the press
  of its Deny takes the owner's words as `value`, as a plan's Reject does. An older app shows neither.
- **`decision` rows** say how a permission dialog ended: `ts`, `about` the call's row, and `decision`
  `{call?, allowed, by}`, `by` `owner`, `rule`, or a word to say nothing of. What the call was given is
  on its own row. Claude Code's and omp's have them; a call a rule allowed with no dialog has none. Of
  Codex's and Antigravity's only a refused one has: they do not record who allowed a call.
- **Anything else live** (notices, timers, notes, secret requests) has neither: it stays, after the
  last row not said later. Here alone the server's `ts` is set beside a row's: two clocks apart put it
  some rows off, no more.
- **The list.** `snapshot.lines` and the event `chat_line` `{topic, preview?, active_ms, unread, read_n,
  newest_n, log_chat}`, whole each time, for each chat with `log`, whether or not its rows are held. A running turn's
  words and open cards come live for every chat, and show in place of `preview`.
- **Reading.** `read` takes `n` and `log_chat`, the place of the newest row read, beside `upto`, the
  newest live message that is no row, once the chat's newest page is read and drawn. "Mark as read" from a list sends the line's `newest_n` as `n`, also
  for a chat this device never opened, without `upto` where it holds no message. The `read` event has all three. An `n` of another `log_chat` than
  the chat has now moves nothing. Whichever a device sends, the server moves both marks: a live message
  that was read is not unread again as a row, nor a row's live message.
- **Naming a row.** `reply_to` takes `CHAT.KEY`. `agents conversation` answers a link with `log`,
  also where no app chat has the conversation; then with `reason` too, for an app that shows no log.

#### A reply as it is written

With `features.live_text` a client that shows a chat drawn from the log sends `live_text {topic}`, and
`live_text {}` as it shows none any more; again on each new connection. One connection shows one chat.
It then gets `reply_text {topic, reset?, blocks: [{block, at, text, source?, gone?}]}`, without `seq`,
never replayed: what the chat's agent writes now, at most every 150 ms or so, and less often to a slow
link, which gets what is new by then in one. The first frame has the block being written whole.

- `text` goes at byte `at` (UTF-8) of `block`, in place of what is held past it. A block not held is passed
  over unless `at` is 0.
- `source`: the block is whole, and is the row of that `source`. It stands until that row is held, which
  may be before this is told.
- `gone`: the agent took the text back (a request made again, a reply sent back), also after its `source`.
- `reset`: drop the blocks held without a `source` first. Also sent, with no blocks, for a chat left.

Nothing of it is a message: never save, count, announce, search or quote it, and drop it all with the
connection and as the chat's `log` changes. Only text of the main conversation comes, no thinking and no
sub-agent's. A response that began while nobody showed the chat is not told; the next is. An agent whose
harness tells no text (now all but Claude Code and Antigravity) gives one empty frame and no more. It works alike
for agents on other computers, in sandboxes, and shared ones, where a person has few places for such reads
(docs/protocol.md, `read_agent_live`).

The kit does all of this: send what `Chat::live_text_frame(topic)` gives (none for a server without
it), give it the frames as any other, call `Chat::unlinked()` as the link goes, and draw as ever
(`draw_logged`, then the rows). A block being written is a message with `writing`, after the newest row, which
has nothing to press, copy or quote; its row takes its place under the same ID. Clients pace newly appended
text onto the screen per frame using the kit's `pace` (`pace::advance_with_context`), always cutting on grapheme
boundaries: the initial block on a `reset` frame (opening mid-reply), history, Reduce Motion, and a tab or
app returning from the background appear at once, while a reply whose `source` or log row arrives drains
its remaining tail quickly without jumping.

### Group chats

A group of agents and people ([the worker's side](protocol.md#group-chats)) is one chat of the list, with
`features.groups` on: off, no list, snapshot or event has one. A person's app has the groups they are in, which
[another keeps](#anothers-group), and `features.groups` off: it makes none. Its topic has no project, no
conversation of its own and `harness` absent; `log` names its messages, which come from the
[log](#the-message-log) alone, and no `message` event ever does. `state` is `running` while a member
answers, `question` or `approval` while one waits for the owner in its own chat.

`group_chat` `{you?, members, people?, asks, sandbox?, read_by?, away?, rests?, out_of_use?}` is the group as it is now:

- `you`: the reader's number, 0 and absent for the owner.
- `members` `[{no, name, topic?, harness?, left?, busy?, waits_for?, resets_ms?}]`, also those that left. `no`
  never becomes another's; the owner is 0. `topic` is the member's own chat, which has its picture, its
  question and its approval: a client draws those in the group too and answers them there. `waits_for` is
  `working` (on something else), `question`, `approval`, `limit` (until `resets_ms`), `exited`,
  `cleared` or `no_input`.
- `people` `[{no, name, person?, left?}]`, at most 32, numbered with the members. `person` is their name in
  `group_people`, for the owner alone; absent for one of another computer.
- `asks` `[{row, from, member, state, why?, again?}]`: `row` is the message that asks, by its
  `in_group.n`, `from` the number of its writer. `state` is `waiting`, `held` (until the owner lets it answer), `given`, `answered`,
  `own_chat`, `unanswered` (`why` it ended), `cancelled` or `may_have_arrived`. With `again` it can be asked
  again. A word a client does not know draws nothing.
- `read_by`: for the owner, the display names of the people whom its agents' project is shared with. They read those agents'
  own chats, with what the group asks them; the chat says so while it is true.
- `away`: who keeps the group can't be reached, or the group is on its way to the coordinator. What the owner writes waits on the device; the rest is refused.
- `rests`: with `away`, why the group can't go to the coordinator, as a sentence to show in the chat. What is written waits all the same.
- `out_of_use`: why nothing works in it but reading and Delete, as a sentence.

A message has `in_group` `{n, by, name?, to?, cut?, re_earlier?, withheld?, linked?}`: its place, who wrote it, whom
it asks, and `cut` when the rest of it is in its writer's own chat. `name` is what the writer was called, for one
the group no longer lists. What a person or, for a person, the owner wrote is `from` `owner` with an `origin` of
`kind` `person`: only the reader's own has none. `reply_to` is what it answers. A `notice` row has its sentence in
`line`.

`send` to the chat takes `text`, `reply_to`, `mentions` and `attachments` as any does. It asks whom the text
names with `@`, and whose message it answers. Sent again under its `client_id` it is the same message.
`send_failed` with `reason` `starting` keeps it on the device until the group can be reached.

`agents` actions, `topic` the group's chat and `no` a member:

- `group_create {group, title, agents: [{topic, name?}]}` → `{topic}`: `group` is 16 lowercase hex digits
  the client makes, so the same create sent twice is one group. 1 to 8 agents, by their chats.
- `group_add {topic, agent, name?}`, `agent` its chat; `group_remove {topic, no}`;
  `group_rename_member {topic, no, name}`.
- `group_people {topic}` → `{people: [{person, name}]}`: whom the owner can add. `group_add_person {topic, person,
  name?, all?}` adds one, who reads what is said from then on, with `all` everything. `group_remove` and
  `group_rename_member` take a person's `no` too.
- `group_ask_again {topic, row, no}` lets a held ask go, or asks again; `group_cancel_ask {topic, row, no}`.
- `interrupt {topic, no?}` ends what one member, or all, do for the group and cancels what waits there.
- `rename`, `delete`, `mute`, `snooze` and `settle` work as in any chat; `rename` needs a name. The owner's `mute` is
  the group's, for every device and channel, and is refused like the rest while it can't be reached; a person's is their app's own.

The new state comes with the `topic` event.

#### Another's group

A person's `group_chat` has `you`, members without `topic` or `harness`, whose `waits_for` is `turn` (theirs comes)
or `owner`, and only the asks of this person, whose `why` is `owner`, `author`, `stopped`, `left` or `failed`. Its `log` is one
of its own, `worker` `group:ID`, which ends with the group; `computers` lists it, `page`, `changes` and `file` read it.
`in_group` says what the owner alone has: `re_earlier` (it answers a message from before they came), `withheld`
(`[{mime, size}]`, files that can't be opened) and `linked` (how many an agent linked).

It takes `send` (8 MiB of files at most), `interrupt`, `group_ask_again` and `group_cancel_ask` for their own asks, what
marks a chat read or mutes it, and `group_leave {topic}`; `topic_deleted` follows when they left or were taken out.

### Providers

What a person connects is plugin UI ([Plugin UI](#plugin-ui), [slots](dev/plugin-ui-providers.md)),
which `vendetta providers` reads: `connect` and `disconnect` each `connections`
contribution, `items` each `new_project` one. The apps draw neither slot. No client names
a provider.

The `provider` node: `{name, description?, icon: {symbol?|image?}, origin: "own"|"admin",
state: {status, account?, detail?, flow?}, actions: [{id, on}], items?}`.

- `icon.symbol` is one of `code`, `git`, `cloud`, `key`, `mic`, `sparkles`, `server`,
  `person`, `crown`, `box` (draw any other as `box`); `icon.image` a PNG or SVG data URL
  (draw anything else as `box`).
- `status`: `not_connected`, `connecting`, `connected` (with `account`), `error`,
  `shared` (given by the admin), `off`, `unavailable`. Show an unknown one as its `detail`.
- `flow`, while `connecting`: `device_code {code, url, expires_ms}` (show the code with
  Copy and open `url`), `open_url {url, expires_ms}` (open it), `secret {label,
  placeholder?, help_url?}` (a password field, sent by the `submit` action with
  `context: {secret}`; the secret is passed to the plugin and kept nowhere else). Each
  has Cancel. Open only `https://` addresses, or `http://` on loopback. An unknown kind
  says "Update the app to connect this".
- `actions`: each `id` the client knows (`connect`, `disconnect` asking first, `cancel`,
  `submit`) is a button with the client's own words, `ui_action` with `item` its index;
  skip the rest.
- `items`, when present: read-only rows `{id, title, subtitle?, status, detail?}`, on
  their own screen, grouped by `subtitle` with a search box once there are more than 8.

A `new_project` source lists with `ui_action` (no `page`) and `context: {query?,
cursor?}`, answered with `items: [{id, title, subtitle?, private?, updated_ms?,
clone_url}]` and `cursor?`; the picked item is made with `projects create {from: {clone:
clone_url}}`.

### Plugin UI

Buttons and pages plugins add ([Plugin UI](dev/plugin-ui.md) has the slots, node
kinds, and how to draw them). Nothing here is replayed after a reconnect: open pages again.

- `ui {version, contributions}` follows each `snapshot` or `welcome`, and comes again
  on change: each contribution `{plugin, id, slot, label, icon?, badge?, key?, letter?,
  order?, when?, on}`. `letter` is a page's key in every client.
- `ui_keys {taken}`: the bare letters a client's own keys bind now, which pages'
  letters keep clear of; a `ui` with new letters follows a change.
- `ui_open {request, plugin, page}` replies `ui_page {request, plugin, page, rev, title,
  root, nodes}`, or `{request, plugin, page, gone: true}`; then `ui_patch {plugin, page,
  rev, set, root?, title?}` while it is open, each `rev` one past the last (`set` maps a
  key to its new node, or `null` when it goes). Anything else is a gap: open it again. A
  page that goes sends `ui_page {plugin, page, gone: true}`. `ui_close {plugin, page}`
  ends its patches.
- `agent` nodes carry an `OverviewAgent`, its `topic` and `todo` filled in here.
- A node's `on` may be `{copy: TEXT}` (the clipboard), and a `navigate` may carry a
  `draft` for the composer (`new_agent`, `forward`): the app follows them itself, with no
  `ui_action`. `{navigate: {page_view: {page, preview?, topic?}}}` opens a pages-folder page by
  name, through `page` `open` with that `topic`, and the chat it answers beside it: messaging
  sets `topic` on a node naming its chat (`chat_key`) and drops it from any other; `preview` opens it
  with sending and saving refused on the device and no chat.
- A `page_preview {page, aspect?}` node draws a pages-folder page small and inert, opened
  through `page` `open` and its blob fetched as any page's, once it nears the screen
  ([Plugin UI](dev/plugin-ui.md#elements)). A row's `media` names one to draw on its tile.
- `ui_action {request, plugin, page?, node, item?, choice?, context?}` replies
  `ui_action_result {request, ok, notice?, on?, items?, cursor?, message?}`. `context`
  is `{topic}` from a chat's menu, a chat of this person's (the plugin gets its
  conversation too), `{secret}` from a secret flow, `{query?, cursor?}` from a source's
  search, `{fields}` from an `ask`'s fields (one line of 2,000 characters each, 16,384 with
  newlines for a `multiline` one); nothing else reaches the plugin. `choice` is the picked choice of the node's
  (or with `item`, that action's) `ask`. Show `notice`, follow `on` (a `page` or a
  `navigate`).

### Queue

Each agent chat can hold up to 50 messages for after the agent's turn.
`queue` actions are `add {text}` (replies with the new `id`), `edit {id, text}`,
`remove {id}`, `move {id, index}`, `again {id}`, `pause`, `resume`, and `clear`. The `queue` event
`{topic, items:[{id, text, unconfirmed?}], sending?, paused}` follows every change and is in
snapshots under `queues`. An item's `text` keeps its references block; clients
show it without the block, and an edit of that shown text sends the edit with
the block's lines for each `@Name` it still has. The same `request` again changes nothing and
answers the same, so clients ask once more after a dropped connection.

The queue stands in the message log of the agent's computer, over a restart of everything here. Once
the agent has been idle for a few seconds with no other input pending, the first item goes; the next
waits until the agent has run and stopped running again, however its turn ended. A refused message goes
back in its place and pauses the queue until `resume`, as stopping the agent does. `unconfirmed: true` says that
nobody knows whether an item arrived: it pauses the queue and never goes by itself; `again` queues it
once more. A refused `add` queued nothing: clients put its text back in the message box.

### Transcribing

`transcribe {request, voice:{mime, data}}` turns a short recording into text and nothing
else: no agent gets it, no chat shows it, and the server keeps neither the audio nor the
text past `transcribe_result {request, ok, text?, message?}`, to that connection alone.
`voice` takes a voice note's formats (`data` base64), at most 1 MiB; the first 30 seconds
are heard. It needs `features.transcription`; refused, `ok` is false with `message`
saying why. Clients use it to recognise spoken words, such as command mode's, where the
browser has no recognition of its own.

### Command mode

`command {on, looking_at?}` puts the device in command mode (`on: true`) or takes it
out, and is sent again whenever `looking_at` changes: the `fleet_key`, else the
`conversation`, of the chat open beside the Master in the command screen, absent when none. It
holds for the connection: a dropped connection is `on: false`. The server calls the
worker's [`set_command_mode`](protocol.md#command-mode) for the device, and sends it
again after reconnecting to the worker. While a device is on:

- each `send` from it to the Master's chat starts with the command marker, one line
  before the text (for a voice note, before its transcript), which the worker records
  as the owner's prompt:

  ```
  [Vendetta command mode: the owner hears your reply aloud. Looking at "TITLE" (vendetta://conversation/HASH).]
  ```

  The "Looking at" sentence comes only with `looking_at`; `TITLE` is that agent's
  title, quoted as untrusted data, one line of at most 80 characters. When its session has
  a copy in another place, `HASH` is that of its key as the Master's worker lists it, and
  the place follows: `…HASH), the copy in sandbox "NAME" on worker "NAME".` The server
  takes the command feed's waiting events from the worker
  ([`command_feed_take`](protocol.md#command-mode)) and puts their notice after the
  owner's words, separated by a blank line, so the Master answers with everything
  pending and hears those events once. The chat shows the owner's words without the
  marker and the notice, history copies too.
- the device gets no pushes for chats other than the Master's (the root chat counts
  as the Master's), and its `message` and `edit` events of those chats come without
  `alert`, so they play no sound; the Master's arrive as usual, and it speaks the rest
  from the [command feed](protocol.md#command-mode).

In the command screen, a paragraph or list item of a Master reply whose whole content
is one `vendetta://conversation/HASH` link (bare or `[text](…)`, no reply anchor)
renders as a live agent row: state glyph, title, project colour, and what it does now
(its running progress line, else its last reply's opening, else its state), kept
current from the client's own state. A hash the client does not know stays a plain
link. Speech skips those lines. Elsewhere the reply renders as any other.

### Voice conversation

A spoken call with a partner who knows what the focused agent has been doing. A voice
provider hears the owner and speaks; a brain decides what is said and may act on the
agent. The client streams audio straight to the provider; audio never passes through
Vendetta. It needs `features.voice_conversation`, which only the admin's devices get,
while `[plugins.app.voice]` names a provider and a brain.

`voice_start {request, topic?, transports}` opens a call about `topic`'s agent, or the
Master's when absent. `transports` lists the transport kinds the client implements,
most preferred first. The owner has one call at a time: a new one ends the last
(`replaced`). The reply is `voice_started {request, ok, session, transport, expires_ms}`:
`transport` is `{kind, ...}`, the first kind in the client's order the provider serves,
with that kind's fields; the client connects before `expires_ms`. Refused, `ok` is false
with `message`.

| Kind | Fields | Provider events | Client events |
|---|---|---|---|
| `elevenlabs-websocket` | `url`: the signed `wss://` URL | `{kind: "nudge", nonce, continue?}`, `{kind: "unanswered"}` | `{kind: "nudged", nonce}` |

Then `voice {session, phase, topic?, agent?, reason?}` follows each change:

- `phase`: `connecting` until the provider's side connects, `live`, `thinking` while a
  turn is open and unanswered, `ended` with `reason`: `stopped`, `limit`, `connection`
  (the device's connection dropped, or the provider's side never connected),
  `provider`, `brain`, `refused`, `replaced`, or `hangup`.
- `topic`: the focused chat, absent for the Master; `agent`: its state, as in `topics`.

`voice_focus {session, topic?}` moves the call to another chat's agent, or the Master's.
`voice_provider {session, event}` carries a transport module's event to the provider,
and the provider's to the client, each a JSON object of at most 4 KiB its kind defines.
`voice_stop {session}` ends the call. Listening, hearing, and speaking are the client's
own, from its transport. Nothing is kept or replayed: a dropped connection ends the call.

Only what the brain sends an agent reaches a chat, as a prompt labelled Voice.

**`elevenlabs-websocket` nudges.** The provider speaks first by a nudge: on
`{kind: "nudge", nonce}` the client sends ElevenLabs `{"type":"user_message",
"text":"⟦vt NONCE⟧"}` once both sides have been quiet for 0.5 s and the phase is not
`thinking`, after the last turn's answer starts (at most 6 s), one at a time, and drops a
nudge older than 30 s; then it answers `{kind: "nudged", nonce}`. A nudge with
`continue: true` is the rest of an answer cut at the provider's bound: it skips the 0.5 s
of quiet and goes as soon as nothing plays and the owner is not speaking. A held nudge's
nonce sent again with `continue: true` becomes one. `{kind: "unanswered"}`: the last turn
closed without a word, so a nudge stops waiting for its answer.

### Narration

`welcome` and `snapshot` carry `narration: true` when a voice service is
configured (`[plugins.speech.narration]`). `narrate` reads up to 20,000
characters aloud in pieces, so playback starts after the first: a sentence or
two, then longer ones. Each piece arrives as soon as it is ready as
`narration_part` with its `index` from 0 and its own complete recording, base64
`data` of type `mime` (`audio/mpeg`); clients play them in order. Its `length`
is the whole reading's length in seconds, estimated from the text left to read
and the voice's pace, and all but exact on the last part and on cached replays,
so a player shows the full length from the first part. The `narration_result`
after the last says `ok: true` with the number of `parts`, or
`ok: false` with a `message`, possibly after some parts: those still play, but
the reading is incomplete. Clients send the reply whole; without a rewrite the
server reads only its prose, leaving out code, tables, quotes, and tool lines.
Recent texts are cached in memory, so replaying one sends its parts at once
without calling the service again. With `narration_rewrite: true`, a small
model first rewrites the text for listening as it streams, so clients send the
reply whole, Markdown included.

### Harnesses

`snapshot` and `welcome` carry `harnesses`, and a `harnesses {harnesses}` event replaces
the list when it changes: each `{id, name, logo?, capabilities, efforts, launchable,
running}`, as the worker's [`harnesses`](protocol.md#harnesses) says. Apps name no
harness themselves: they show `name`, and for an id no harness has (a topic, history
entry, or schedule of one since removed), the id itself with their generic agent icon,
as for a harness with no `logo`. `logo` holds blob IDs `fetch` returns, `svg` and `png`
(96×96), with `svg_dark` and `png_dark` for dark backgrounds when the brand has them;
an ID names its content, so it is the cache key. Browsers draw the SVG as an image from a
blob URL, never inline; the iOS app draws the PNG. What the apps offer follows the
capabilities: the harnesses a new agent can run are the `launchable` ones; a schedule's
new conversation takes a `launchable` one, its reused conversation one with `transcripts`
too, and an exact session any; sandboxes run those with `sandboxes`; the usage
strip shows those with `usage_limits`.

### Agents

A read (`projects`, `options`, `history`, `project_colors`, `project_files`,
`info`, `commands`, `team_choices`) whose `args` carry `etag` (empty when the client
holds no answer) is replied as `{etag, value}`, `value` the answer below, or as
`{etag, unchanged: true}` when `etag` is the current answer's: the client keeps
what it holds. Both apps read `history` and `projects` this way: history is read
again after every chat's state change, mostly to the same ~30 KB.

`agents` actions map to the agent tools: `projects` (`list_projects`, replied as
`{projects:[{id, name, color, default_place, pinned?, auto?, chats, agents, places:[{place, kind?, on?, os, tags,
checkout?, clonable, refused?, reason?}], checkouts:[{place, path, name, gone}]}], runs?:[{kind, name, glyph, svg, png}]}`: every
project record, Chats (`chats: true`) among them; `places` every place a new agent of it
could start on, `default_place` first; `auto`, the place of that name, where the coordinator may pick the
computer: a picker lists it first and starts on it, unless `pinned`, the owner having set `default_place`; each place a host (`kind` `host`, also when absent) or a
project's `sandbox` (`on`, the worker it is on; none for this one) or a new `run` (below), with its checkout there, else `clonable` when a
start there clones one first, else `refused` (`project_no_checkout`, `project_unreachable`,
`place_unknown`, `project_unknown`, `worker_unreachable`: another worker of the
coordinator's that does not answer now) and `reason` in words; `checkouts` its checkouts and
worktrees, `gone` once its folder is; a `run` place is a machine a plugin starts for the agent: `runs` has its
kind, the last part of `place`, in words (`name`, "Acme run": offer a "New Acme run") with its mark,
one colour to tint as text, `svg` or `png` (96×96, base64); `create` takes the `place` for a run
named after the project, or the `place` with `-NAME` added (`a-z 0-9 -`, at most 63 in all) for the run of
that name; not `clonable`, `reason` says why; a run already going is a `host` place by its worker's name,
its mark from that worker's `run` in `workers`, as the kit's `PlaceView.run` is only a new or ended run's), `project_set {id, name?, color?, default_place?}`
(`project_set`: sets each field given, `name` without ` · `, `color` 0 to 11, `default_place` one of its
`places`, or `auto`, which ends `pinned`; replies `{}`, and a `projects` event and the group's `group` event follow),
`options` (`launch_options`, replied as
`{default_provider, ephemeral_after_ms, providers:[{provider, models:[{id, name, login?, source?, efforts?}], team:{model?, effort?}, logins?:[{provider, source, label, signed_out?}], default_login?:{provider, source}}], project_teams?, placement?, headless?, defaults?}`:
what `create` may take, `project_teams` (`{PROJECT: {PROVIDER: {model?, effort?}}}`) a
project's team settings where its workflows set others than `team`; its efforts are the [harness](#harnesses)'s, and a running agent of one
with `changes_model_live` takes `set_choice`. `logins` is every login a new agent of the
provider can start on here (`provider` `claude`, `codex`, `google`, or `native`, the
harness's own; `source` `own` or `coordinator`, coordinator ones only while joined and
served; `label` what the Login row calls a `native` one, the others worded by their computer; `signed_out`: the
coordinator has no such login and neither has this worker, whose own a start takes), `default_login` the one a create naming none takes;
a model's `login` is the login it runs on (absent: every one), `source` set when only that
source has it, so the model list shows the picked login's. `placement`
(`{PLACE: {PROVIDER: {reason?, logins?:[{provider, source, reason}], default_login?}}}`, only
places and harnesses with something denied; `PLACE` as `projects` names places, `host` for
this worker) is what [placement rules](configuration.md#placement) deny: `reason` the harness
there, `logins` those logins there, `default_login` what a start there takes when it differs.
The kit's `logins::row` and `placement::denied` read it for every client. `headless`
(`{PLACE: {PROVIDER: boolean}}`, `host` for this worker, each other linked worker by name)
lists the harnesses that can run headless on each computer, with `true` when headless is
that computer's default (`[harnesses.PROVIDER] headless`) and `false` when regular is;
absent for an older worker or a harness that cannot run headless, so the form hides the
Regular / Headless choice there and sends `placement` (`"headless"` or `"tmux"`) whenever
the choice is shown), and `defaults` ([`launch_options`](protocol.md)'s, `host` for this worker) what an agent there
starts with when nobody picks: the form stands on it and sends it as `create`'s `model` and
`effort`), `history` (`list_history`,
replied as `entries:[{id,title,provider,project,state,updated_ms,topic?,conversation_key,muted,kept,ephemeral,deletes_ms?,avatar?}]`,
live agents first with running ones leading, then by recent activity; an entry
with an app chat carries it as `topic`; `avatar` is the picture its chat would show,
the owner's for that chat, else the one drawn for the conversation (`generated`), which
`fetch` returns; `muted` marks an agent the owner or its manager
muted, which clients list below the rest and rank after them in searches; no event says history changed, so a client
holding it reads it again when a chat appears, goes, or changes `state`), `conversation {hash}`
(`{topic?, reason?}`: the chat a [reference link](#references) names, or why none opens), `create` (an optional
`model` and `effort` from `options` start it on them; `login` (`{provider, source}`, one of
its provider's `logins`) the login it starts on, its harness's other logins routed as
configured; absent, `default_login`, or placement's for the place; refused `login_denied` or
`harness_denied` where a placement rule denies it; `info` adds a running agent's `login` and
`logins`; `project_id`, a project's `id`
from `projects`, starts it in that project's checkout on `place` (its `default_place` when
absent), in `subdir` within it, cloned there first when the place is `clonable`, and
takes no `cwd`; `group`, a received shared
project's group, starts it there, at its sharer's; `ephemeral: true` makes it ephemeral;
`prompt`, its first message; see [below](#a-new-agents-start)), `retry {topic}`
(below), `resume`
(`resume_agent` with a history `id` from this server's latest `history`), and
`rename` (`rename_agent`): `{topic, name}` names the conversation behind a chat,
`{conversation_key, name}` one `history` lists, and an empty `name` removes it.
The chat's `topic` event brings the new title; its reply is `{conversation_key, name}`.

#### A new agent's start

A `create` with neither `project`, `project_id` (but `chats`), nor `cwd` (absent or empty) is
a new chat: it opens in Chats, and the worker makes its folder. `project_id` `chats` with
a `place` Chats lists (another worker's, with a coordinator) starts that chat there. A `cwd`
needs its `project`; `place` and `subdir` need `project_id`. A place's refusal is the create's error, its words
as `projects` gives them.

`create` checks everything first: a refused create starts nothing and makes no chat. A Claude's
first message is on its computer's disk by then (not a manager's request, a voice note, a file for another computer, or one
for a sandbox or a run): a restart goes on with the start, and the message goes once. Then
it makes the new agent's chat in the project's group and replies at once with
`CreatedAgent` `{topic}`; clients open that chat. The agent starts after the reply, and
the chat's `topic` carries `start` until it is ready:

- `phase` `launching`: the worker is starting its process. `state` is `starting`. While its
  place is made first, `steps` are that job's and `step` the one it is on: a run's `create`,
  `enroll`, `linked`; a clone's `clone`; a sandbox's, as its [job](protocol.md#jobs) has them.
- `waiting`: its process runs and does not take input yet. `state` is `starting`.
- `needs_you`: a provider dialog in its terminal waits for the owner, such as trusting
  the folder or a setup question; `reason` is the sentence to show. `state` is `starting`.
- `failed`: it did not start; `reason` says why, and `retry: true` offers Retry. `state`
  is `exited`.

`place` is where the agent will run, on every phase, a failed one and its Retry too: another
worker by its name, a sandbox as its chat's place reads (`WORKER/SANDBOX`, or `SANDBOX` off a
coordinator), a run by its name once its job has one. It is absent on this computer's own. For a run
made for the agent `run` is its kind, as `projects` has it in `runs`: draw its mark from it
until `workers` lists the run. A start that joins a run already going has no `run`: that run's mark
comes from the `run` of the worker `place` names in `workers`. The kit's `start_place` gives either.

`since_ms` is when the phase began. `manager: true` marks a manager's start. Once the agent takes input and
its first message went, or that is saved and has waited for 90 seconds, `start` is gone and the chat shows the agent's own state
(`running` with a first message, `idle` without, until the agent's own reports arrive). Clients
render `start` only as the kit's `start_view` words it, and show nothing else of the start.

Its first message shows in the chat at once as the owner's (the caption, its photos and
files, or the voice note with its `transcript`) with `receipt: waiting`; once the agent
takes it, its `outcome` is `accepted` and its receipts follow as any send's. Its row
in the [log](#a-live-chat-from-the-log) takes its place. If the agent starts and does
not take it, the chat is ready and the message `dropped`, with Resend. Nothing is ever
sent twice: a send whose outcome is unknown is `dropped` too. After a restart of the server a start whose
first message was not saved is `failed`, and Retry starts the agent without it.

While `start` is present, a `send` to the chat is refused (`reason: "starting"`), and so is a
[queue](#queue) `add`; clients keep what the owner sends and write it once `start` is gone.
Commands that only read are answered all the same, until the router binds the chat: `/read`
shows the agent's terminal as its snapshot reply does elsewhere ("Terminal snapshot …") as
soon as the start has a process, `waiting` and `needs_you` above all, and says it has no
terminal yet while `launching`; `/status` says where the start is. Nothing reaches the
agent's input.

`retry {topic}` runs a failed start again in the same chat and replies `RetriedStart`
`{topic}`; it is refused unless `start` is `failed` with `retry`. The server picks what
runs: a process of the start that still runs is waited on again, else the agent is
started again with the same choices. A start that never read its process waits on the agent
listed with the chat's id, which every agent carries from Create (`create_agent`'s `chat`), and
starts nothing while its terminal shows no such agent. A check the server
cannot make fails the start again. The first message goes with it. An agent Retry starts
takes the chat over from the one before it, which exited. Failures that offer
Retry: the launch was refused, the process exited before it took input, it took no input
within 90 s (`waiting`) or 30 min (`needs_you`), the plugin restarted during the start,
and a launch whose outcome is unknown and whose agent is not listed within 30 s, whose `reason`
says to check the terminal first.
A plugin restart keeps the start's choices, never the first message: Retry then starts
the agent without it.

Leaving the chat changes nothing: the start goes on. `delete {topic}` on a starting
chat deletes the chat at once and never sends its first message; a process of the start
is deleted as the worker's `delete_agent` deletes, and one that refuses keeps running and
gets a chat of its own. `stop` and `interrupt` are refused while `start` is present.
Auto-delete never counts down a chat with a `start` (no `deletes_ms`, failed ones too) and
never removes it: when an auto-delete pass or an ephemeral end deletes the conversation behind
it, the chat stays with its Retry, which starts the agent anew.

`create` may carry `attachments`, `[{kind, mime, data, file_name?, duration?}]` as
`send` takes them (photos, documents, and uploaded videos together, or one voice note; the
same formats and limits; no `marks`), with `prompt` as their caption. They are checked,
documents and videos saved and a voice note transcribed, before anything starts; a refused
one starts nothing. The first message reaches the agent through the worker's guards as a
chat's send would: photos natively where the provider takes images (OMP, OpenCode), else
as private local files the prompt names (Codex, Claude); each document and video as a
private local file the prompt names with its quoted metadata; a voice note as its
transcript, its first `features.voice_max_seconds` heard.
For an agent on another worker the files are written there first. With `manager: true` the caption
is the `task`, and it all goes in the manager's brief as its request. Refused with a terminal
placement, and with documents or videos for a [sandbox](sandboxes.md) agent, as `send` refuses them;
nothing starts then.

`mute {topic, muted}` (`mute_agents`) mutes or unmutes the agent behind a chat
and replies `{conversation_key, muted}`; every device gets the chat's `topic`
event. Typing `/mute` or `/unmute` in the chat does the same.

`team_updates {}` (`teams`) reads the global Manager updates setting and replies `{on}`;
`set_team_updates {topic?, on}` (`set_team_updates`) sets it, or with a `topic`, the setting of the
manager behind that chat (which overrides the global one and stays when it changes), and replies
`{on}`, the value now (a chat's effective one). It is allowed on another worker's chat, as `mute` is, and
kept in the request ledger as any write. Every device gets the managers' `topic` events.

`pin {topic, pinned}` (`set_pin`'s `agent`) pins or unpins the agent behind a chat, and
`projects` `pin {project, pinned, before?}` (`set_pin`'s `project`) a project by its title,
`before` a pinned project to move or pin it in front of; both reply `{agents, projects}`, and
every device gets the `pinned` event and, when the [chat list](#chat-list) changed, the `list`
event, which reaches the requesting connection before the reply. Pins are the owner's, kept by the worker (the
coordinator when joined) and the same on every device and the chooser.

`keep {topic, kept}` or `{conversation_key, kept}` (`keep_agents`) keeps a
conversation from auto-delete, or no longer, by its chat or, for a `history`
entry without one, its key; it replies `{conversation_key, kept}`, and every
device gets the chat's `topic` event. Typing `/keep` or `/unkeep` in the chat
does the same. A conversation deleted by hand loses its keep.

`ephemeral {topic, ephemeral}` or `{conversation_key, ephemeral}` (`ephemeral_agents`)
makes a conversation ephemeral, or no longer, the same way; it replies
`{conversation_key, ephemeral}`, and every device gets the chat's `topic` event. Making a
conversation ephemeral stops keeping it, and keeping it ends ephemeral.

Teams (see [the protocol](protocol.md#teams)): `create` with `manager: true`, an
optional `task` (the owner's request), and `members` (chat IDs) starts a manager with
that team, and replies at once with its chat as any `create` does, its `start` marked
`manager`. The start ends once the manager was briefed; when it started but was not
briefed, the start ends all the same and a notice in its chat says why, the manager and
its team standing either way. `create` with `in_team` (a manager's chat ID), an agent or
a manager, starts it in that manager's team (`create_agent`'s `managed_by`): its chat's
`topic` shows it under the manager and muted from its first event, as does the chat of
an agent a manager starts. `assign {manager, members}` (chat IDs) adds a manager to agents,
which keep the managers they had; `release {topics, manager?}` takes them out of
`manager`'s team, or, without it, out of every team, dismissing managers among them in
none; `managers {topic, managers}` (`set_managers`) sets a chat's managers to exactly
those chats, `[]` for none. They reply `{manager, members, notified, notice_error?}`,
`{released, dismissed, notified, notice_error?}`, and `{agent, managers, added,
removed, notified, notice_error?}` with conversation keys, `notified: false` with
`notice_error` when a manager could not be told; a link that would make an agent its
own manager at any depth is refused, changing nothing. The chats' `topic` events bring
the new places.
`create` with `manager: true` also takes `team: {PROVIDER: {model?, effort?}}`, what the
agents it creates run with. `team_choices {topic}` (`team`) replies `{choices:
{PROVIDER: {model?, effort?}}}` for the manager behind the chat, and `set_team_choice
{topic, provider, model?, effort?}` (`set_team_choice`) replaces one provider's and
replies the same; a part left out is that provider's `team` in `options`.
`set_choice {topic, model?, effort?}` (`set_agent_choice` for the running agent behind the
chat) moves it to another model, effort, or both, and replies `{model?, effort?, queued,
saved}`: `queued` when it waits for the running turn to end, `saved` when restores run with
it too, `switching: true` when the agent has not finished: it may yet apply, ask, or be
refused. A refusal (an open question or approval, OMP mid-turn, an agent not running) is an
error whose message says why; nothing changed. The chat's `info` shows the new pair once the
agent's provider records it.
`info {topic}` (`agent_info` for the conversation behind the chat) replies with
what the agent's own records say about it, each part `null` when its provider
does not record it: `model {id,name,provider,effort,detail}`, `context
{used,window}` in tokens, `session {input,output,cache_read,cache_write,reasoning,cost_usd,responses}`,
`limits [{name,scope,used_percent,window_minutes,resets_at_ms,as_of_ms}]`,
`plan`, `credits`, `supported`, and `as_of_ms`, when its newest record was written.

`commands {topic}` (`agent_commands` for the conversation behind the chat)
replies `{live, commands:[{name, description, hint, source}]}`, sorted by name:
the slash commands a message in that chat can run, for autocomplete. `name` is
what follows the `/`, `hint` the argument hint or `null`. The agent's own come
first-hand (`live: true`) or from its provider's vendored list, with `source`
`builtin`, `user`, `project`, `plugin`, `skill`, `mcp`, `extension`, or
`prompt`; names this router handles itself are replaced by its own that work
from the app, `source: "vendetta"`: `/help`, `/agents`, `/status`, `/usage` (`/cost`, `/stats`, `/context` too), `/progress`,
`/read`, `/photo <path>`, `/stop`, `/delete`, `/mute`,
`/unmute`, `/keep`, `/unkeep`, `/undelete`, `/queue <prompt>` when the chat's harness has `queues_prompts`, and `/new`
when it has `resets_from_chat`. Nothing is kept;
fetch it again after reconnecting. A `/read` and its answer, which starts `Terminal snapshot
(untrusted; read-only`, arrive as `message` events only: no snapshot or history holds them, and
clients show the screen apart from the chat.

`stop {topic}` ends the live agent behind a chat with the core's guarded shutdown
(`close_agent`): one SIGTERM to the process that runs it now, refused while a question or
approval is open, then a confirmed exit. Nothing is typed into its terminal or added
to the chat. It replies `{continues?}` once the agent exited; the chat's `topic`
event then shows `exited`, and a later prompt there resumes the conversation.
`continues` is a sentence to show: why what the agent was doing goes on, or may,
without it, such as in another terminal that has its conversation open. `ok: false`
means nothing was stopped (no live agent, several, or a question or approval to
resolve in the agent's terminal first), unless it is `uncertain`. Typing `/stop`
keeps working as before.

An agent the SIGTERM does not end within 5 s is stopping: `stop` replies `{stopping: true,
continues?}`, and the chat's `topic` carries `stopping_ms` until the process exits.
Clients show the control as "Stopping 0:07", counting from `stopping_ms`, and once
`FORCE_STOP_AFTER_MS` (10 s) passed as Force stop (the kit's `stop_control`), which sends
`force_stop {topic}`: SIGKILL to that same process (`kill_agent`), even with a question or
approval open. It replies `{}` once the process exited; `ok: false` when the chat's agent
is not the process the Stop reached, such as a new run of its conversation.

`restart {topic, force?, headless?, login?}` stops the chat's agent and resumes its conversation in the same
chat on the harness build a launch starts now (`restart_agent`); messages it still held
are sent again once it takes input. Optional `headless` switches it to headless without a
terminal (`true`) or to a terminal (`false`), and when absent keeps how it ran. Optional `login`
(`{provider, source}`, one of `info`'s `logins` that `options` offers) is the login it goes on with. It replies
`{resending, continues?}`: how many, and `continues` as `stop`'s. Refused, `ok: false` with
a message starting `busy:`, while it works or a question or approval is open: clients ask
(the kit's `restart_question` with `force_restart_prompt`, or `force_switch_prompt` when
switching) and send
`restart {topic, force: true, headless?, login?}`.

`interrupt {topic}` ends the agent's current turn, as Escape does in its
terminal (`interrupt_agent`); the agent keeps running and waits for the next
prompt. Claude, omp, and OpenCode take it natively, also outside tmux; other
agents get Ctrl+C in their terminal. It is refused unless the agent is
running, and while a question is open. Behind an approval it ends the turn, the approval
unanswered, for the owner's own Claude and agents without a terminal. It replies `{}` once the
agent took it; the chat's `topic` event then shows the agent ready, and the
chat's newest message gets `interrupted: true` in an `edit`, so every device
marks where the turn was cut short. Nothing is added to the chat, and messages
sent during the turn and the chat's queue go on as after any turn. `ok: false` means nothing was interrupted, unless it is
`uncertain`.

`avatar` sets a chat's picture, for any chat but the root: `{topic, emoji}`
an emoji (1 to 32 bytes, no spaces), `{topic, image, mime}` an image (base64
JPEG, PNG, or WebP of type `mime`, at most 512 KiB and 1024 pixels a side;
clients send a square of at most 512×512), and `{topic}` alone removes it. It
replies `{}`, and every device gets the chat's `topic` event. Pictures stay
with the chat across restarts and go when it is deleted. A `generated` picture
is not the owner's: `{topic}` removes only one they set, and the drawn one
shows again.

`delete {topic}` or `{conversation_key}` (`delete_agent`) deletes the agent behind a
chat, or a `history` entry without one, once the owner confirmed it where they chose
Delete: it stops a live agent with one SIGTERM once it is idle, waits for its confirmed
exit, then deletes the conversation with its app chat, Telegram topics, and Discord
channels, with all their messages; its files stay. Nothing is sent into the chat. It
replies `{conversation_key, continues?}`, `continues` as `stop`'s; the entry leaves
`history`, the app chat goes with a `topic_deleted` event, and Telegram and Discord
follow once their routers run. It is refused, changing nothing, for the Master, a kept
conversation, a manager whose team still has members, an agent working, asking, or
awaiting an approval, and another person's agent; show the `message` where Delete was
chosen. When the chat's computer is off, an app that sent `waits: true` in the `args`, as it shows
a chat's `deletion`, gets `{conversation_key, waits: true, computer?}`: the chat stays, with its
`deletion`, until that computer is back; any other gets that as an error's `message`. Typing `/delete` in a chat still
asks there; apps never send it. Auto-delete
removes a conversation the same way, with the same `topic_deleted` event.

`take_back_deletion {topic}` or `{conversation_key}` takes back a deletion that waits for a computer,
or puts away one that was refused; the chat's `topic` event comes without its `deletion`. It is
refused once that computer was asked to delete the chat, and when no deletion of it waits any more.

`move {topic, to?, knowing?, project?, only_moving?, stop?}` (the worker's `move_agent`) moves the conversation behind
a chat to the owner's linked computer named `to`, or without `to` asks how a move stands (a read,
with no ledger record or lane); `knowing` (`"copy_lacks"` or `"copy_unclear"`) moves anyway after a
copy refusal, `project` names the project ID after a `project_unknown` refusal, `stop` (`"when_done"`
default or `"now"`) controls whether a running turn waits or stops first, and `only_moving: true`
only gives up a move under way (when neither `waiting` nor `moving`, begins nothing and answers how it stands). Replies
`{agent, computer, state?, waiting?, trouble?}`, where `state` is `"waiting"`, `"moving"`, or `"settled"` (absent for one that
never moved) and `waiting` is `"turn"` or `"background"`. Refusals carry their `reason` (`chat_runs`, `copy_lacks`, `copy_unclear`, `copy_cannot`, `project_unknown`,
`project_no_checkout`, `chat_moved`, `declared`, `owner_only`, `worker_unreachable`, `unsupported`,
`sharer_only`) with the server's sentence as `message`.

`project_colors` (the core's `project_colors`) replies `{colors: [{project,person?,color}]}`,
every project colour kept, each live project's among them (a live project gets one the first
time it is asked for), so lists colour projects with no live agent: `color` 0 to 11, hue
`45 + 30 × color` degrees at the client's lightness for its theme. `canvas_color
{project,color,person?}` (`person` for another person's shared project) gives a project another
of the 12 and replies `{}`. Clients reread the colours on `topic` events, after their own
colour change, and every minute.

With `[plugins.ntfy] app_links = true`, an alert's tap target is
`vendetta://conversation/HASH`, a [reference](#references) to the chat.

### References

A reference link names an agent's chat or one final reply in it:

- `vendetta://conversation/HASH`, the chat: `HASH` is the first 32 lowercase
  hex digits of SHA-256 over the conversation's own key: its `conversation_key`
  without the `worker`, `peer` and `machine` keys around it
  ([Keys](protocol.md#keys)). It is the same in a sandbox, on its host, on every
  worker of a coordinator, and for a person it is shared with. A hash of the
  key with any of those around it names the conversation too, wherever its key
  still carries them. A topic's `fleet_key` as `HASH` opens that chat alone, never a
  copy of its session in another place: an alert's link has it. A link made before
  the agent had a session, by its process key, opens the conversation that agent
  then began, and no other.
- `vendetta://conversation/HASH/reply/ANCHOR`, one final reply: `ANCHOR` is
  the first 16 lowercase hex digits of SHA-256 over `agent`, a newline, and
  the reply's trimmed text as `vendetta agent messages` returns it.
- `<web base>/?conversation=HASH&reply=ANCHOR` (`reply` optional), the same as a
  web link, `<web base>` as for [pages](#pages); with a `web_address`,
  `<web address>/#/at/HOST/conversation/HASH[/reply/ANCHOR]`.

Agents write them as Markdown links, `[Login fix is done](vendetta://…)`, and
messages list them in `refs`. Tapping one, a client opens the chat it holds whose
`fleet_key` is `HASH`, as a tapped alert names it, else the ref's `topic`, else the
chat whose `conversation` is `HASH`, or else the one `agents` `conversation {hash}`
answers: `{topic?, reason?}`, `reason` the words for the toast when it has no chat
here. It says a conversation was deleted only when this app's chat of it was; one it
cannot find and one the asker may not see read the same. When one session is in two
chats, the live one opens, then the one in the same place as the chat the link is in.
With an `ANCHOR`, it scrolls to the message whose `anchor` matches, the newest if
several, among all the chat's messages it holds, rendering older ones as needed, and
highlights it briefly. A reply it cannot find opens the chat at its end, and a chat
it cannot find opens nothing; either way a toast says so. Discord gets a link to the
chat's channel, or to the reply's message when the router delivered it; otherwise
Telegram and Discord get the web link when `public_url` is set, else Discord the
chat's channel, else the link's label as plain text.

### Pages

Vendetta installs the `vendetta-pages` skill, which has agents write small
self-contained HTML pages to `~/.local/state/vendetta/pages/` and link them at
the end of a reply. A final reply's links to `.html` files inside that folder
(at most three, up to 2 MiB each, rechecked when sent) arrive as blobs with
`mime: "text/html"` on the message; other transports keep the link. A
[sandbox](sandboxes.md) agent's pages come from its sandbox and are kept in that
folder as `NAME--<page>.html`, `NAME` the sandbox's; a page it links that the
sandbox cannot give shows as the link's text alone. A page of another worker's
agent comes from that worker, and is kept as `WORKER~<page>.html`, `WORKER` its
name (`WORKER~NAME--<page>.html` from a sandbox there). One not handed over in
time stays a link, to the page's web link below. A name that several sandboxes'
or people's names begin is a page of the longest of them. A page's
blob ID pins its file's content, so `fetch` still finds it after the server
restarts or drops it from memory, until the file changes.

A page's web link is `<web base>/?page=<name>`: `<web base>` is
`[plugins.app] public_url` as an origin, `wss://` read as `https://`
(`ws://` as `http://`) and its path dropped, and `<name>` the file name without
`.html`, URL-encoded; `vendetta page link FILE` prints it. On a worker whose
coordinator runs an app, the base is that app's and the name `WORKER~<page>`.

With `[plugins.app] web_address`, web links open in the web app there:
`<web address>/#/at/HOST/ROUTE`, `HOST` the base's host and port, `ROUTE`
`view/<name>` for a page, `conversation/…` for a chat, `p/diff/<change>` for a
change, `pair/<code>` to pair, and empty for the server itself. The base is then
what `HOST` names. A server at plain `ws://` keeps its own links, unless it and the web app
are both on `127.0.0.1` or `localhost`: such a `HOST` is read as `ws://`.

In a final reply, a web link with exactly that base, or the base of the agent's own
worker, written as a Markdown link or bare, attaches its page as a `file://` link
does, with the same limits. Clients open such a link to a page the message does
not carry with `open`, which reads a page of another worker or of a sandbox
there each time. While that one is out of reach or does not answer, it opens the
copy kept here, and says that it is one. `open` names the chat the link is in; refused
with `page_not_shown`, the link opens as an ordinary web link. A link is to the server when it names the
address the client is paired at or `web_base`; one to any other server opens as an
ordinary web link.

Clients render pages without network access or storage of their own, and give
each page this script API:

- `vendetta.send(text)` sends `text` to the chat's agent as the owner, as `send`
  with `page` set to the page's blob ID; it works only within five seconds of
  the owner's tap or key press on the page, and resolves once the server
  accepts it. The chat shows the message with the page's title as its `page`;
  the agent gets it after a line naming the page and its file. The viewer
  shows what was sent and the agent's reply as it comes. The older
  `webkit.messageHandlers.vendetta.postMessage({reply: text})` does the same.
- `vendetta.state.load()` resolves to the page's saved JSON value, or `null`;
  `vendetta.state.save(value)` replaces it, up to 256 KiB. The server keeps it
  beside the page as `<page>.state.json`, so the agent can read it and every
  device sees the same. A page of another worker or a sandbox has it there,
  beside the agent's own file: `save` answers once it is written there and is
  refused while that worker or sandbox is out of reach, when `load` answers with
  the last value read from it. On the web a page that asked for its state stays
  covered until it has it (at most 1.5 s), and its `save` is refused until a `load`
  has answered, so an early press never replaces what was saved.
- `vendetta.state.onchange(callback)` calls `callback(value)` with the page's new
  saved value each time it changes while the page is open: the agent rewrote the
  file, or another device saved. Never for this page's own `save`. It returns a
  function that stops the calls. Clients get the changes by following the page
  (`watch`, below) while they show it.

`page` actions take a page by any of its blob IDs:

- `pin {topic, blob}` pins the page to that chat (at most ten; pinning again
  does nothing) and `unpin {topic, page}` removes it; both answer with a
  `topic` event. Pins are kept across restarts.
- `load {blob}` answers with `data`, the saved value or `null`; `save {blob,
  data}` saves it.
- `watch {blob}` follows the page's saved state on this connection and answers
  with `data` `{page, state}`: the page's name and its saved value or `null`, as
  `load`. `unwatch {page}` stops following it. A connection follows at most 16
  pages, and stops following them when it closes; a reconnecting client watches
  again and reads the current value from that answer.
- While a page is followed, the server sends `page_state {page, data}` (`page` its
  name, `data` the new value) to each connection following it when its
  `<page>.state.json` changes: written on disk, as by the agent, or saved by another
  connection. The connection whose `save` changed it gets no `page_state` for that
  save. Writes within 200 ms are one frame with the newest value; a removed file
  is `data: null`; a file that is not valid JSON or is over 256 KiB sends nothing
  until it is again. `page_state` is not an event: it has no `seq` and is never
  replayed. The server watches the pages folder only while some connection follows
  a page, with inotify, and reads only followed pages' state files; a followed
  page of another worker or a sandbox is asked for there every 3 s instead, and
  every 10 s while it is out of reach. A server
  without it answers `watch` with `ok: false`; clients then go without changes.
- `open {page, topic?}` takes a page by its name, `topic` the chat it is opened from,
  and answers with `data` `{blob, title, topic, copy?}`: its current content's blob ID,
  its title, and the chat it was last delivered or pinned in, else the one asked, or
  `null` for the root chat or none. A chat opens the pages its agent may show: any
  other is refused with `reason` `page_not_shown`, as are `pin` and a `send` with such a
  `page`. The server
  remembers that chat for the newest 500 pages, across restarts. `copy` true says
  that the content may be old, for clients to show: the page is another worker's
  or a sandbox's, which could not be asked. One it says is gone is refused.

### Alerts

An agent sounds an alert with `vendetta alert TEXT [--in DURATION | --at TIME]
[--sound ping|chime|bell|alarm]`, now or up to a day ahead, or starts a
countdown with `vendetta timer DURATION [TEXT]`, which is the same alert set
`--in DURATION`. An alert due now is an agent message with that text and
`alert` set, which counts as unread. One due ten seconds or more ahead is a
timer: its chat gets the message at once with `timer` `running`, quietly, and
unread from then on; when it is due, an `edit` sets `timer.state` `done` and
`alert`. Either way, devices not in the foreground get a time-sensitive push
with the alert's sound when it is due. The owner cancels a running timer with
`timer {action:"cancel", id}` and the agent with `vendetta alert --cancel ID`;
an `edit` then sets `cancelled`, and nothing sounds.
An alert's push is titled as its chat, as any notice is, except in the root chat:
there it is titled "From NAME", `NAME` its `origin`'s `name`.

### Live Activities

With APNs set up, `features.live_activities` is `true` and the server shows Live
Activities on iPhones through it (`apns-push-type: liveactivity`, topic the app's
bundle identifier plus `.push-type.liveactivity`). Both kinds use the attributes type
`VendettaActivity` with `{kind: "status"|"agent", key}`, `key` the activity's id and
start (`ID@MS`); `content-state` is `vendetta_app_wire::live::Content`
(`crates/app-wire/src/live.rs`; its limits `crates/kit/src/live.rs`): one-word keys, times in integer milliseconds. An agent's
activity carries `source` (at most 40 characters): the agent's title, or the plugin's or
process's name that started it; the status activity never does. The widget shows it as a
small line on the lock screen and in the expanded island; a tap opens `topic`, the
agent's chat, and nothing for a source without one. The device
sends `live {start?, activities: [{key, token?}], status, info}`, tokens in hex, once
the snapshot, welcome, or `features` event says the server takes it, and whenever its
push-to-start token or any activity or its update token changes; it replaces the
server's list for the device, which still keeps the server's starts of the last two
minutes the phone has yet to list. `status` (default `true`) is the device's switch
for the status activity; `info` is what iOS says (`os`, `enabled`, `frequent`,
`push_to_start`, `start_token`, `start_token_seen`, `request`, the outcome of the
app's own start), which the server logs with the counts, never a token. The reply
`live_registered {start, activities, status}` says what the server now holds. The status
activity is always on for a device whose switch is on: "Nothing running" when nothing
happens. In the foreground the app starts it itself (`Activity.request`) when none runs
and ends all but the newest; the server push-starts it otherwise. The server
push-starts what should show and the device lacks, sends updates to each activity's token (the status one at
most every 20 s at priority 5, at once at priority 10 when something newly needs the
owner; an agent's at most every 5 s at priority 10) with a `stale-date` 30 minutes out
on the status one, ends what should no longer show, and restarts one after 7 h 45 min.
Live pushes never sound. The status activity's `summary` carries the fleet (`needs`, `approvals` and `limited`, out of usage, among them, and `working`, as the Overview's lanes hold them, muted agents too, but for one out of usage and the chats the owner snoozed or settled), and `asks` the two longest waits, an approval always among them, with their `topic`, `message`, `host` (the machine's short name, where known), and up to two answers (`options`, each the `data` a `press` sends; none where this person can't answer it from here, as in a chat shared with them that asks an approval, or while its host, sandbox or share is out of reach); the lock screen's buttons send that `press`, an approval's behind Face ID. A push notice rings only for a question, an approval, a secret request, a mention, an alert, or a reply its agent flagged (`notify_reply`); any other reply arrives silently. A token APNs disowns is dropped. The status
activity's `usage` is the percent used of one account's weekly and 5-hour limits, or each account's weekly (at most three), from `agent_info`, as the apps'
usage strip reads it: harnesses whose model vendor and weekly reset match are one account, named by that vendor
(with its plan, or a number, beside another account of the vendor), its freshest reading shown; a change to it alone
is sent only when an account crosses 80% or 95% used.

## Web Push

What pushes, on APNs and Web Push alike, and what clients notify of themselves: a
turn's final reply, a question, an approval, a secret request, an alert or a timer that rings, and the
pictures, audio, and video an agent sends. A turn's in-between responses (its
`progress` copy and the responses it carries) never do. A muted chat pushes only
its agent's alerts; the Overview, the status Live Activity, and the home screen's
counts still count its agent.

One rule makes them agree:

- A notice is titled as the apps title the chat, its project beneath (APNs
  `alert.subtitle`), and names its chat and message (`topic`, `message`), and the chat's
  `fleet_key` when its topic has one. A worker's APNs notices and clears also name it
  (`worker`, its `self_worker`), as their ids are its own; a coordinator's name none. A root-chat
  alert or timer is titled "From NAME", `NAME` its `origin`'s `name`, instead.
- A tapped notice opens its chat: the chat with its `fleet_key` first, since a coordinator
  pushes for the whole fleet with its own `topic` ids, else the chat with its `topic` when
  that chat names no other `fleet_key`, else the root chat when it names neither. A chat
  not listed yet opens once a snapshot or `topic` event lists it, within 30 s, unless the
  owner opened something else meanwhile.
- `badge` is what the apps count as unread: an agent's messages past a chat's read
  marker, not history copies, in agent chats that are not muted (a timer from its
  start); never the root chat. The server keeps which messages it counts, so the
  badge a push carries after a restart still counts those it sent before. A chat counted there stays in the clients' list with
  exited agents hidden until it is read, so a finished task's reply waits in view.
- A read (from any device, Mark all as read included) and an answered question or
  approval send every iPhone a **clear**: APNs `{aps: {badge, content-available: 1},
  clear}` (push type `alert`, priority 5). `clear` lists `{topic, upto}` (that chat's
  notices up to that message) or `{topic, message}` (that one). The badge updates as it
  lands; the app removes those notices. Browsers must show every push, so they get no
  clear: an open web page closes them as the `read` and `buttons_cleared` events
  arrive, and a chat's newer notice replaces its older one.
- After a notice, the status Live Activity's next change skips its 20 s gap, so it
  agrees with the notice as it lands.

Browsers get the pushes APNs gives the iPhone app: the same notices, at the same
moments, worded the same (`[plugins.app.web_push] preview`, on by default,
as APNs's `preview`). The plugin makes a VAPID key pair once and keeps it in its state
(`web-push.json`, 0600); `features.web_push_key` is its public key, base64url, absent
when `enabled = false`. A browser subscribes with that key as its
`applicationServerKey` and sends `web_push_subscribe {key, subscription}`,
`subscription` as `PushSubscription.toJSON()` gives it (`{endpoint, keys: {p256dh,
auth}}`, an `https://` endpoint). One with another `key` is refused, so a client
whose stored subscription names an old key subscribes again. A subscription belongs
to one paired device; subscribing again replaces it, `web_push_unsubscribe` and
revoking the device remove it, and so does the push service answering 404 or 410.
Each push is one `aes128gcm` record (RFC 8291) signed by the key (RFC 8292, `sub`
from `subject` or the `public_url`'s origin), `TTL` a day, `Urgency: high` for
questions, flagged replies and alerts. It is never retried. Its plaintext is JSON:
`{title, subtitle, body, topic, message, question, alert, rings, badge}`, `topic` the chat
(`null` the root chat), `message` its message, `alert` the alert's sound or
`null`, and `rings` whether it makes a sound, by the rule APNs notices follow; the browser shows
any other silently.

A web page that gets no pushes (the push service refuses, the browser or the server has none)
shows what it hears of on its connection itself, through the same service worker, which shows
each message once whoever brings it. It does not know of `preview`, of a reply flagged to ring,
or of another device's foreground, and shows no group chat's "wrote to you" and no group alert.

