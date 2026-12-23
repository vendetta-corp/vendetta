# Group chats

Several agents in one conversation (#811), and people the owner adds: one writes once, names who should
answer, and reads one timeline that says who wrote what. Agents keep their own chats. They may be of different projects
and of the owner's different computers, or all of one sandbox, never of both sides of one.

A **group** has an **owner** (whoever made it, on their own Vendetta), **members** (agents), **people** the
owner added ([Group chats: people](groups-people.md)), and a timeline of **entries**. An **ask** is one entry waiting for
one member's answer. A **turn** is one prompt a member got from the group, carrying one or more asks, and the
replies it gave. The **keeper** is the worker that keeps the group; a **member's worker** runs its agent.

## Decisions

Each says what it is, why, and what was turned down.

1. **Who answers.** Only the members a message is for. That is data on the message (`to`), which an `@Name` or a
   reply fills in; the message box always shows it in words, and a message for nobody cannot be sent. Voice notes
   and photos have no text to find a name in, so text alone cannot decide it. It also puts every message in at
   least one transcript (4). Whether the box remembers the last addressee is the owner's to say, with screens.
2. **What an agent sees.** Nothing until it is addressed. Its turn's prompt then carries what was said since its last
   turn here: at most the newest 20 entries, 8 KiB each, 32 KiB in all, saying how many were left out or could not
   be read. A new member, and one whose conversation was cleared, starts with the same 20; earlier messages are read,
   never asked of it. Turned down: every message as it arrives (a turn per member per message).
3. **Agents asking each other.** `@Name` of a member in a reply asks that member. At most 6 such asks are taken after
   one message of the owner's, counted for the whole group as they are asked, and saved, so neither a loop, a fan-out nor a
   restart gets past it; nobody else's message starts the count again. Asks beyond that are **held**, with one line and one button
   for the owner, **Let it answer**, which starts those, checked again like any other, and no more. Held too: an
   agent's ask of an exited agent, which it would start. The owner's next message to an agent drops the held asks of agents.
   **Stop** drops what waits and ends what runs; what a turn begun before it still says asks nobody, one begun after it may ask within the same 6.
   What the owner lets through or sends again is their own word: outside the 6, and no new count. One message that waits can be cancelled alone, and one member's turn stopped alone. A message nobody took before that stays as an
   entry, marked stopped or cancelled, with its text while an app or device has it, and is given to no agent, also not as context.
4. **Storage.** Ids, order, states and references, never text. A reply is kept as its `FinalReference`, a message as the
   same reference to the prompt record of a turn that carried it: conversation, record and digest, so
   they outlive the seven days history lists a conversation, a `/clear`, a reboot, and the deletion of a member's
   chat (its files stay). A message for people alone is a note between people, kept where those are now. An entry that cannot be read
   says which it is: *not now* (its host is away) or *gone* (its file is removed or moved). Turned down: a new exception to
   keep text; nothing here needs one.
5. **Text that waits.** A message for a busy member is in the keeper's memory until a member took it. A restart or update
   passes it on in the worker's handover, in memory. After a crash or a reboot the app or the device gives it again; the entry keeps
   the send's ID and author, so it is the same entry. Until then, or if nobody has it, the entry says it was not
   delivered. It is never dropped in silence.
6. **Which worker keeps it.** One, for the group's life: the Master's, where the owner chose their always-on host,
   else the one the app speaks to; never a host Vendetta made. While it is out of reach the group is read-only, as a chat
   is. Turned down: the coordinator (it holds no conversation and reads no payload); a lease (a keeper that moves needs
   its state to move: the hardest failures); an app plugin (each worker's and the coordinator's would keep its own).
7. **Core, not a plugin.** Turns need prompt origins, quiet turns, handover, routes to workers and sandboxes, an event for
   the fleet, and who called. Services have none of these.
8. **Busy members.** A turn starts only on a member at rest: idle, or with nothing but background work of its own; not at a
   question, not at a limit, nor past it while its own resume is due, not in a restart. Until then the ask waits and the timeline says for what. One
   group turn at a time per agent. Asks that arrive meanwhile go together in the next, the owner's first.
   Turned down: joining a running turn, which mixes the group with private work.
9. **Which replies are the group's.** A final reply is the group's when every prompt it answers is. Prompts are what someone sent:
   Vendetta's own resume and resend go with the prompt they continue. A background job that ends counts only when that starts the
   agent working again: then the reply goes with the turn that started the job, or, when that is not known, with none of the group's. So "tests
   are running" and, later, the result are two replies of one turn, and a private job's result stays private.
   A reply that also answers a prompt from elsewhere (the owner's in its own chat, a team update) is in its own chat only; the group says
   "answered in its own chat", with the link for the owner. When a turn is over matters only for starting the next one: a late reply
   still lands.
10. **Its own chat.** The prompt shows there as a card from the group, with the work and the replies, quiet: the group's copy
    is unread and alerts. A manager hears nothing of its member's group turns.
11. **Questions and approvals.** The member's own card, shown in the group too, not a copy: a press answers the one card, and it
    says whose message the turn is for. In the group only the owner answers. One alert, which opens the group; where groups do not show
    (Telegram, Discord) it alerts and counts in the member's own chat, as today. After Stop an open card says the turn ends once answered.
12. **Alerts.** A reply to one's own message alerts, by every channel a chat's reply does, and so does a message that names
    one. The rest is unread but silent, except, for the owner, the last reply when nothing else runs, and a held ask.
    Mute is each reader's own; a member muted by its manager still answers here.
13. **Who can be a member.** Any agent of the owner's whose harness declares `transcripts` (no harness is named), up to 8, never
    the Master (it speaks for the owner; teams have the same rule), nor an agent another person shares with the owner:
    its approvals are that person's, and teams and schedules take none either; and only agents of the group's place.
    A picker shows one that cannot join greyed out, with the reason. Auto-delete leaves members alone, as it does teams; adding an
    ephemeral agent makes it a lasting one.
14. **Access.** Membership is no right to anything. Every `group_*` method is the owner's or the workers' own, refused to agents,
    also as a call they ask the owner to allow, and to hosts Vendetta made: a member speaks only through its replies and hears only
    its prompts. A member answers from all it knows, its own chat included: the sheet that adds it says so.
15. **Attachments.** The group takes what the asked members' own chats take, and refuses the rest before sending, in the same words.
    They go to the asked members alone; other agents read that something was attached.
16. **Agents others can read.** Sharing a sandbox project shares its agents' chats, and so what a group of them says. The group says it in
    one line, to everyone in it, for as long as it is true: "This project is shared with Ana, who can read what is said here and
    answer these agents in their own chats." One line too for a member that a Telegram group can write to.
17. **Turned down for groups:** slash commands (each is one harness's own; the box says to use the agent's chat), voice mode and
    calls (turn-taking with one agent; **Listen** works on each reply), schedules to a group (a schedule prompts an agent,
    which can be a member), agents making or changing groups (one could hand itself another's words), Telegram and Discord, on
    anyone's Vendetta (the owner's choice: iPhone, web and the terminal).

## One place

The owner's choice: agents in a sandbox and agents outside it are never in one group, since a shared timeline would carry text over the
sandbox's edge. Every agent works in one **place**: one sandbox; one host Vendetta made, contained as a sandbox is; or, all
together, the owner's own computers outside both. A group has the place of its first agent, for its life, and takes agents of that
place only.

- **Who says so.** The host, never the sandbox. A sandbox is the worker that runs it, its name, and when its record was made
  (`projects.json`), so one removed and made again under its name is another place: its old groups take nobody and are read-only.
  Only the coordinator knows which hosts Vendetta made: it gives each worker's place with its listing, and puts the caller's and the called
  worker's own on every group call it passes on. Without them an agent of another worker cannot join, and a call is refused.
- **Where it is checked.** The keeper, in one function behind the pickers' answer, `group_create` and `group_add`. The member's worker
  checks again at every turn and every read, against the place the call names, so no keeper's mistake crosses either.
- **An agent does not cross.** Vendetta moves no conversation over a sandbox's edge: an agent's key names its sandbox, so what runs on
  the other side is another agent, also for the same `vendetta.toml` entry or a copied transcript, and cannot join. A member whose
  sandbox is gone, or whose declared agent now runs elsewhere, leaves; the group says why. A project made into a sandbox changes
  nothing for the agents that go on outside it.
- **What could carry text.** The timeline holds only this place's conversations, and a member's worker reads out no other. A reply's
  files are read where its agent works, never at the same path here. `@` offers members, people, and references of this
  place; a link to anything else stays a link, which nothing opens for a member. A reply can quote only this group. What
  the owner or a person writes or attaches themselves goes where they send it, as in any chat.

## Model

The keeper's `groups/ID.json` (0600, whole, atomic, synced before a turn is sent). It is read back with all checked that makes it this group; limits on
sending are none of that. A damaged one, or a newer build's, also by one field or word unknown here, stays as it is, says which, and only that
group is out of use. A step whose save fails never was. A `cursor` that moved over nothing of the group's waits for the next write.

- group: random `id`, `place`, `title`, `created_ms`, `owner` (their name), `last_no`, `agent_asks`, those taken since the owner last wrote;
- members and people share one row of numbers, never reused; the owner is 0. A member: `{no, address, harness, name, conversation, cursor?, read_ms, stopped_ms, left?}`;
  `cursor`, up to where its transcript is read, from when it joined; `read_ms`, the time up to which its current conversation has read the group, 0
  after a clear; `stopped_ms`, its last Stop. A person, at most 32: `{no, address, name, from_ms, asks, sent_ms, left?}`,
  their own count and when they sent in the last minute;
- entries, newest 500 and every older one with an open ask: `{id, at_ms, from, kind, to, send?, re?, size?, files?, asks?, tell?}`, in order, `id` random,
  `at_ms` always rising; `send` the sender's ID for it; `re` the entry it replies to, never a copy of its text; `size` in bytes, quoted; `tell`, whom it
  still has to alert, over a restart too; `kind` `message`, `note`, `reply` and `elsewhere` (answered in its own chat) with their reference, `joined`, `left`, `renamed`, `cleared`,
  `stopped`;
- asks, with their entry: `{member, state, released_ms?, cut?}`; `released_ms`, when the owner let it through or sent it again; `cut`, only the start of the reply went
  to this member. **Resend** adds a new ask of the same entry, and a member's last one holds;
- turns: random 16-hex `id`, `member`, `at_ms`, `state`, `replied`, `prompt?`, the reference of its prompt;
- transcripts: `{no, of}`, what the references into one transcript say alike, kept once. An entry's or a turn's reference is `{transcript, id, digest, offset}`.

An **address** is a worker and the agent's own key there; the keeper's own are kept as "here" and named as the reader needs them on the way
out. Addresses and references travel in fields the coordinator's key wrapping leaves alone, and references go only to the worker
they name; clients get text. The reasons are fixed lists. The clients have the words.

```
ask:  waiting ─▶ in_turn (turn, its place there)     waiting, held ─Stop, cancelled, left, removed, its text gone─▶ dropped (why)
      held (agents' count, a person's count, exited) ─Let it answer─▶ waiting
      on the owner's next message to an agent: held, an agent's ─▶ dropped (newer)     held, a person's ─▶ waiting, up to their new count
turn: sending ─taken─▶ running ─at rest; exited, stopped, cleared, gone, left─▶ over (why)
         ├─ rejected: nothing was sent and never will be under this id; it is forgotten, its asks wait again, after a Stop they are dropped
         └─ not confirmed: its asks say so, with Resend; running after all if its line shows up
```

What an ask waits for is how its member stands now, and is not saved. A message's text is read from the prompt of a turn that took it, by its place among the
messages that one asks. A message no agent took has its text only in the keeper's memory and with the app or device that sent it; a note, where notes are kept.
So a text is here, in a transcript, not to be read now, or nowhere; by that an ask of it goes, waits for the host, or is not delivered.
Files are kept until each agent asked has them.

A turn's id stands for one exact text: trying again is a new turn. A start is sent once; without an answer it is asked about under the same id, without its text.
Nothing is asked of a member before its worker said how it stands, also after a restart or a lost call. An exited one whose start failed is tried
again when it stood otherwise or someone asks once more, not over and over.

Memory: 4 MiB of text a group, 32 MiB in all, oldest first out and read again by reference; never text not yet delivered, which is
bounded on the way in and with the handover's own limit. Attachments are files on the keeper's disk (`group-files/`, 0600, 1 GiB, oldest first
out as in the apps' store, never one that still waits), not in memory nor the handover.

## The member's side

The member's worker keeps `group-members.json`, ids only:

- **memberships** `{group, no, keeper, place, conversation, process}`, set by the keeper before it saves the member, cleared as it leaves, or when
  the keeper is no longer one of the owner's workers. Auto-delete reads them; a `/clear` is followed by the process;
- **turns** `{id, group, no, conversation, process, state, stopping, jobs}`, kept 90 days, rejected ones 2; a turn's Stop stays `stopping` until it is
  carried out, also over a restart; the agent's latest turn is quiet until it ends or another prompt reaches it, also woken by its `jobs`; `jobs`, by ID, the background calls it started while every prompt
  it had was the group's: one started after another prompt joined is not the group's, nor is its result. **A turn is recorded, synced, before it is submitted, and one with a
  record is never submitted again.** A second call for it waits for the first or gets the recorded answer. A record left `sending` by a
  restart is settled from the transcript: its line is there (taken), or the agent is at rest, nothing is held, and it is not (not
  confirmed).

Methods for the keeper alone, checked on the coordinator (the owner's own workers) and on the member's worker, routed on into
sandboxes, whose own worker keeps the turns while the host checks place and shares. The host notes a turn before it passes it on, so it never
says of one that may have arrived that nothing was sent; it keeps the pause of a sandbox's agents and claims their start. What cannot be read is
an error, never a refusal. Each names the group, its place, the member's `no` and its `agent`:

- `group_member {agent, join?}`: `{ok, reason?, place, name, provider, asks?, shared_with, …}`: may it join; with `join`, the record too, and
  the `cursor` it starts from; none for a conversation with no transcript yet, which is read from its start. `asks` is whether its mode is known
  to ask the owner first.
- `group_file {upload?, offset, size, extension, data}`: a turn's file, in pieces, before the turn that names it.
- `group_turn_start {turn, conversation?, text?, resume?, files?}`: checks again; resumes an exited conversation under one claim if `resume` lets it
  (`person`: not one the owner paused; `owner`: that one too, the pause cleared; none, an agent's ask: neither), waits for its input; needs it
  at rest, and in the conversation the text was written for, else it is rejected with the one it is in now, which is read from its start; puts the files where its own chat's go;
  submits. `{taken}`, `{rejected: true, reason}` or `{not_confirmed}`, with `asks` and `shared_with` as they are now. Without `text`, all a keeper
  has after a crash, it answers the record, or records the turn as refused (`unsent`).
- `group_read {cursor}`: what came after: each final reply with its turn (text and reference, or that it is elsewhere), each turn's state and
  its prompt's reference, the next cursor. After a clear, what was left of the old conversation first, then the new one and a cursor at
  its start. One cursor a member, however many turns, so a late reply lands as any does. The keeper saves the
  cursor and the entries it made of it in one write, so a reply lands once. It uses the reader every chat uses, behind the harness
  trait; a harness that does not say which call a job's end belongs to has such replies in the agent's own chat only.
- `group_turn_stop {turn}`: marks the record and interrupts once it can (an open card, a turn just taken), never another prompt's turn; for a turn
  not seen yet, records it as refused.
- `group_text {refs}`: text of old entries; `group_leave {gone}`, or `{kept}`: every membership of this keeper's but those.

Who else reads a member comes from two sides: its project's shares from its host, the Telegram groups from the worker that runs their plugin.

Only `group_turn_start` and Vendetta's own resend give a prompt the group's origin. A final is tied to its turn as to a schedule's run
now (`schedule_run`): by the group's line in its prompt. The listing's `group_turn` comes of the record, so the turn stays quiet over a
restart: a quiet of its own kind, not a routine team update. The keeper reads on the member's `transcripts` event, and again
whenever a link comes back.

### The prompt

```
Vendetta group "Release plan" (turn 7c1f09ab52e6d344).
Members: "Backend API" (you), "iOS app", "Docs lead". People who read this: the owner, "Ana".
…how to ask one, that replies are posted, whose words count…

[7c1f09ab52e6d344 1] From agent "iOS app", 14:05:
  > The push path goes through apns.rs.
[7c1f09ab52e6d344 2] From the person "Ana", to you, 14:06:
  > Could you look at the tests too?
[7c1f09ab52e6d344 3] From the owner, to you, 14:07, a reply to 1:
Fix the server side first.
[7c1f09ab52e6d344 end]
```

- Only the worker writes the first line, decided by the prompt's origin; any other prompt that starts so has it quoted, on every
  harness. The turn's id marks each entry and the end and is new each time, so no text passes for a marker.
- A harness may join prompts that wait into one record, so the line is looked for anywhere in it. What stands outside the line and the end,
  and is nothing the harness is known to add, is another prompt: the reply is in the agent's own chat only.
- Role words stand outside the quoted names, which lose quotes and line breaks. Agents' and people's text is quoted on every line
  break, owner messages for others too; only an owner message to this member stands unquoted.
- In quoted text and names one backslash stands wherever the member's own harness acts on it: before an `@` (a file) for all, behind a `$`
  that a name follows (a skill) for Codex alone, and inside its own words (`ultrathink`, `orchestrate`, …) for Claude Code and for omp; two
  harnesses drop a word joiner and act all the same. The prompt says which where one stands, and by that line they are taken off again
  exactly: a message is read back from here (4). An answer's text stays as its agent wrote it: only names and mentions are compared without them.
- A reply to an entry names it by its number, or gives its first line if this member may see it and it is not here.
- An ask of an agent's says so: "Agent "iOS app" asks you; the owner has not." A new conversation is named from the message, never from
  this header.
- A message is at most 24 KiB as quoted, counted when sent with the marks of every harness; a refusal says by how much it is too long. An agent's reply that asks someone is cut there for that agent, saying so; the entry says for whom it was cut. Asked messages are whole; the
  owner's go first, then the oldest, and what does not fit waits for the next turn.

### Names

A member's name in the group is its title when it joined, shown and editable in the sheets that add and list it; creating and adding take a name
for each member, those already in too. Where names start alike or equal a person's, the sheet suggests shorter ones. It does not follow the
agent's title, which its harness changes as it works: that tells others of private work and moves names under the reader. `@` and a
name, also in quotes, ignoring case, longest first, outside code, not inside a word, a web address or another name, never the writer itself.
Names that differ in case or spaces alone are equal, and take a number behind the whole name, everywhere, an agent before a person, a person
before the owner; "owner" and "Vendetta" are taken. A rename says so in the timeline, and a name as it was when the turn started still counts.

## The apps

- The app plugin lists each group as a `Topic` with `group_chat {members, people, turns, held?, can, readers?, place {kind, name}, …}`, a `fleet_key`, and
  messages of its own with `author` and `to`. A reply is copied from the member's chat by its `anchor`, so images, files, pages and links are as there; when that
  chat no longer holds it, and for a person always, it is the text the keeper reads. Message IDs are the entries': nothing shows twice, also after a restart.
- Live work and open cards are not copied. A card made in a member's chat during a group turn is tagged with the group; the kit shows it in
  the group from the member's chat and presses the original.
- A send goes through the checks of any (`client_id`, marks, quotes, photos, files, voice), then `group_send` under the same ID; it stays
  `queued` in the app's ledger until a member took it. Its marks are per member: waiting (for what), read, not confirmed, not
  delivered, ended without an answer, with Resend where one makes sense.
- Row state from the members' group turns: approval, question, limit, working, also when they only wait for busy members, else idle; "2 of 3 working". An ask that waits
  for a limit or for a host out of reach shows as that, not as working. Held (an agent's, a person's) and unanswered ones are counted in the row, and a person's held one waits for the owner. A member's question is listed and counted once, at the group, by every
  client that shows groups. While something waits for the reader, the row's time and place come from the longest wait, else from the last message.
- Snooze, settle, pin, mute, read, search, links and reorder work as for a chat, by the group's key.
- "New group" shows while the server's `features` has `groups`, which the last change turns on.

## Failures

One row, one test. "Once": the member's transcript holds the turn once and the timeline each reply once. `P` rows are in
[Group chats: people](groups-people.md).

| # | What happens | Outcome | Test |
|---|---|---|---|
| 1 | Keeper restarts or updates before a turn is sent, also with files and with its memory full | Text handed over; sent once | worker |
| 2 | Keeper crashes before a turn is sent | Given again under the same send ID: the same entry, once; with nobody to, "not delivered" | engine, app |
| 3 | Keeper restarts between sending and the answer | Asked again under the same id: the record answers | fleet |
| 4 | Keeper restarts during the turn | Reads on from its cursor, once | engine |
| 5 | Member's worker restarts during the send | Settled from the transcript: taken, or not confirmed with Resend | fleet |
| 6 | Member's worker restarts during the turn | Read on, still quiet in its own chat | fleet |
| 7 | Coordinator restarts, a link drops mid-call, the same call comes twice at once | Asked again when linked; never taken for a refusal; also 25 hours later; submitted once | fleet |
| 8 | Member's host out of reach | Waits, says so, goes when it is back, in order | fleet |
| 9 | Keeper's host out of reach | Read-only everywhere; nothing runs twice when it is back | app |
| 10 | The coordinator's app is relayed by another worker; the app sits on one host, the keeper on a second, a member on a third | Same rows, IDs and names | fleet, app |
| 11 | Member busy, asking, in a restart, at its limit or about to resume from it, or stopped with Escape at its terminal, where it takes nothing until something is typed | Rejected, waits, goes in a new turn with all asked meanwhile; its own resume runs first | engine |
| 12 | It became busy between check and submit, the owner prompts it privately, a team update joins | The reply is in its own chat only; the group says so, to everyone, without its text | engine |
| 13 | It ends with background work running, a private prompt or the next ask comes, then the result; a private job ends while it answers the group; a job started for a private prompt that joined the group's turn; a job of unknown origin | The next ask need not wait; the result lands in the turn that started the job; the answer is the group's; the last two's stay in its own chat | engine |
| 14 | A usage limit mid-turn; Vendetta's own continuation; an API error that recovers | The same turn; the reply after it counts | engine |
| 15 | It exits during the turn; the turn ends with no reply | Ended, says so; Resend starts it again | engine |
| 16 | It is exited when asked | Owner's or a person's ask: started once, however slow; agent's: held | engine |
| 17 | `/clear`, `/new`, also while idle, with a reply not read yet, and between writing the prompt and sending it | Follows the process, the old conversation read to its end first; that prompt is not sent but written anew; reads the last 20 anew; no old message is asked again | engine |
| 18 | Compact, model change, resume, a restart of the agent, update, reboot | Same member, not an exit; an open turn is read on or ended, once; old entries still read | engine |
| 19 | Vendetta resends the turn's prompt itself | Still the turn's; each reply once | engine |
| 20 | The agent is renamed; renamed in the group | Nothing; the new name from then on, old names count for open turns | engine |
| 21 | Its chat is deleted | Leaves, says so; what it wrote stays while its files do | engine |
| 22 | Removed during a turn | Later replies stay in its own chat, no longer quiet | engine |
| 23 | Removed and added again | A new membership; nothing old is asked | engine |
| 24 | Its project is shared, or no longer; its worker cannot be asked | The line comes and goes; "not known now" | fleet |
| 25 | Two agents ask each other forever; one asks all; Resend in between | Held at the limit, also with a restart in the middle | engine |
| 26 | Agents of two places: created with, added, two adds at once, by every client and the CLI | Refused with the reason, one test a way in; greyed out in the pickers | fleet |
| 27 | One waiting message is cancelled; Stop while asks wait, before a turn arrives, turns are sent, run, or sit at an approval | Dropped, interrupted once possible; no later reply asks; private turns untouched; nothing is asked again | engine |
| 28 | A transcript is rewritten, gone or moved, or its host away | Still read; *gone*; *not now*, and a prompt that needs it says one message could not be read | engine |
| 29 | Text that forges a marker, an end, header, role, name, origin or line break, or names a file | Quoted; nothing comes of it; read back exactly | unit |
| 30 | Group deleted during turns; the keeper is taken off the coordinator | As 22 for each; memberships end; a late reply goes nowhere | engine, fleet |
| 31 | Two devices write at once, or one sends twice, also around a restart | Two entries in one order; one entry | app |
| 32 | Two groups ask one agent | One turn after the other, each reply in its group | engine |
| 33 | The keeper's clock steps back; hosts' clocks differ | Order kept; `at_ms` still rises | engine |
| 34 | An agent, one with the owner's card, or a host Vendetta made calls any `group_*` method; `send_message` claims the group's origin | Refused, one test a method | fleet |
| 35 | A message of 24 KiB of line breaks; a reply of 1 MiB that asks someone | Refused when sent, saying so; cut, saying so; nothing behind them is stuck | engine |
| 36 | A member never asked yet, or whose keeper is off, comes up for auto-delete | Stays | worker |
| 37 | A project becomes a sandbox, a declared agent's `on` moves it, a transcript is copied to the other side and resumed there | The agent outside stays a member; the moved one's member leaves; no new agent gets text or can join | fleet |
| 38 | The sandbox is recreated; removed and made again under its name; seen from two workers | Same place, goes on; another place, the old group read-only, its text not given; two places | fleet |
| 39 | A turn or a read for a place that is not the agent's; the coordinator does not answer | Refused by the member's worker; cannot join | fleet |
| 40 | A reply attaches a path that also exists on this host; a message links a chat, page or change of another place | The sandbox's file or none; a link and no text | fleet, unit |
| 41 | A harness joins the group's prompt and a private one in one record, either first | Taken; the reply is in its own chat only | engine |
| 42 | A message is cancelled or stopped before anyone took it; after one of two took it | Marked, in nobody's context; as any message that was read, for the other cancelled | engine |
| 43 | A member asks or needs an approval while the owner has only Telegram or Discord at hand | Alerts and counts in its own chat there, once per surface | app |

## Changes, in order

Each lands alone with its tests and docs. Nothing shows in an app or in `--help` until the last switch.

1. **A call cut off on its way is uncertain,** not refused, and a retry under its ID runs nothing twice.
2. **One place for the worker's own prompt lines:** wording, reading, quoting, by origin; the group's line is one more entry.
3. **`older` with an empty `before`** is answered, as the app protocol and the kit have it.
4. **References and cursors hold over a reboot and a rewrite:** the record's digest decides, not the file's device or place, and a
   reference of another host keeps a mark of its own.
5. **The member's side,** with this plan: its records and methods, then its reading, which lands before anything that can make a
   group. Until then a listing alone says when a turn is over, at rest or with nothing but background work left, and what wakes the agent
   later is its own. What a listing cannot tell the transcript does: the reading sets the turn's mark again, before that end is told or a
   Stop looks, for a wake by one of the turn's `jobs` (row 13), and for a turn still running after its worker restarted (row 6), of which
   the listing then has another start.
6. **The keeper:** engine with people's rules, places, listing, event, methods, routes, handover, attachments, alerts.
7. **People:** the link's methods, passing on to the keeper, notes.
8. **App plugin and wire.** 9. **Kit.** 10. **iPhone.** 11. **Web.** 12. **Chooser and `vendetta group`.**
13. **On:** `features.groups`, docs (`people.md` among them), pictures.
14. **OpenCode's answers readable,** once OpenCode 2 support is in: its harness serves the transcript reads from OpenCode's database,
    read-only, and declares `transcripts`. Its own chats then show replies, not a screen, and decision 13 lets it join.

A nightly test with two workers, a coordinator, a sandbox, a person and the fixture harness starts with 6 and grows with 7 and 8;
10 and 11 bring the apps' tests on the same frames.
