# Group chats

The owner talks with several of their agents in one chat. Agents of different projects, harnesses and computers can be in
it, and people of the host: [Group chats: people](groups-people.md).

## What a group is

- **Members:** up to 8 agents of the owner's. Each keeps its own chat and answers from all it knows, which the sheet that adds
  it says. One cannot join when its harness keeps no message log, another person shares it with the owner, or it is of
  another place; the picker shows it greyed out with the reason.
- **Who answers:** only an agent that is addressed, by `@Name` or by a reply to one of its messages. A message that names nobody asks nobody.
- **What an agent reads:** nothing until it is asked. Its turn then carries what was said since its last one: the newest 20
  messages, 32 KiB in all, and how many were left out. A new member and one whose chat was cleared get the same.
- **Agents asking agents:** `@Name` in a reply asks that member. 6 such asks are taken after a message of the owner's, for the
  whole group. More are held, and so is an agent's ask of an exited member, behind one button, **Let it answer**. What the owner
  lets through is outside the 6. Their next message drops what is held of agents and starts the count again.
- **Stop** cancels what waits and ends the group's turns that run. What a stopped turn said asks nobody. One waiting ask can be cancelled
  alone, one member stopped alone.
- **Questions and approvals** are the member's own cards, shown in the group too. Only the owner answers them.
- **Its own chat** shows the group's prompt and the work, quiet: the group's copy is unread and alerts, and a manager hears nothing of
  its member's group turns.
- **Alerts:** a reply to one's own message, one's own name, a held ask, a question or approval, and for the owner the last reply when nothing else runs.
  All else is unread and silent. Mute is each reader's own.
- **Not in groups:** Telegram and Discord, slash commands, voice mode and calls, schedules to a group, agents that make or change groups.

### Names

A member's name is its title when it joined, shown and editable where it is added. It does not follow the agent's title. `@` takes the name, also in
quotes, ignoring case, longest first; not in code, a web address or a word, and never the writer's own. Equal names get a number;
`owner` and `Vendetta` are taken. Names are resolved once, as the message is written down: a later rename changes no ask.

### One place

Agents in a sandbox and agents outside it are never in one group, nor those of two sandboxes: a shared chat would carry text over the
edge. A place is one sandbox (the worker that runs it, its name, when it was made), one host Vendetta made, or all the owner's own computers together.
A group has the place of its first agent for its life. The host says what an agent's place is, never the sandbox; the coordinator says which hosts
Vendetta made. The keeper checks it as an agent is added; the member's worker checks it again at every call.

## Who keeps it, and where

One worker, for the group's life: the Master's, else the one the app speaks to; never a host Vendetta made. While it is out of reach the
group is read-only, from the coordinator's copy as any chat.

**The words** are in its message log: a chat of harness `group`, with the group's id as conversation. No harness plugin may have that name. Pages, unread, mute, the
coordinator's copy, offline reading and deletion are the log's. Every row is written settled, by `append` under a source of its own. A group's row is never
accepted as a waiting message: the inbox would look for an agent to give it to.

| Row | Source | `data` |
|---|---|---|
| message of the owner or a person | `send:ID`, the client's id of it | `from`, `to` (whom it asks), `re` (the row it answers) |
| reply of a member | `turn:ID`, part: which of its replies | `from`, `turn`, `to`, `re`; `cut` when it was too long |
| answered in its own chat | `turn:ID:own` | `from`, `turn` |
| joined, left, renamed, cleared, stopped | `event:ID` | `what`, `who` |

**The rest** is `groups/ID.json` (0600, atomic, synced), with no words in it:

- `id`, `place`, `title`, `created_ms`, `agent_asks` (since the owner last wrote), `taken` (the last row whose asks were made);
- `members` `{no, agent, harness, name, read_n, left?}`, `people` (their plan); numbers are never used again, the owner is 0;
- `asks` `{row, member, state, turn?, why?}`; `turns` `{id, member, state, upto, why?}`, `upto` the last row its prompt carried. The newest 500, and all that are open.

A file that is damaged or of a newer build stays as it is and puts only its own group out of use. A log that cannot be opened makes groups read-only.

## The life of a turn

```
ask:  waiting ─▶ in turn ─▶ answered | ended without an answer | may have arrived
      held ─Let it answer─▶ waiting            waiting, held ─▶ cancelled (why)
turn: made ─▶ waits ─▶ given ─▶ running ─▶ over (why)
              └▶ cancelled, refused   └▶ may have arrived
```

| Step | On disk before it |
|---|---|
| 1. A message comes | nothing |
| 2. Its row is appended, with whom it asks | the row: from here on it is never lost, and the same send is the same row |
| 3. The sender hears that it is saved | the row |
| 4. Its asks are made, or held by the count | group file, one write: `asks`, `agent_asks`, `taken`. After a crash the rows behind `taken` are gone through again |
| 5. A turn is made of all that waits for one member | group file: the turn's id, its asks, `upto` |
| 6. `group_turn` hands it to the member's worker | that worker's inbox has the row, with the turn's id as its request, before it answers |
| 7. The agent is given it, at rest | that row says `given` |
| 8. `group_read` tells what became of it | the member's log |
| 9. A reply is copied in | the group's row, then 4 again for whom it asks |
| 10. The turn is over | group file: turn and asks |

- **An id stands for one text.** Asking again is a new turn. A call without an answer is made again under the same id, any time later.
- **An ask that comes while a turn waits** cancels that turn and makes a new one of both. If the cancel says that the turn was given, the ask waits for the
  next. A turn whose cancel is not answered yet is asked again; nothing is made in its stead before.
- **One open turn a member and group.** Two groups that ask one agent have their rows given one after the other.
- **When it is given:** at rest, as a message queued with "After this turn": idle, no question, not compacting, not at a limit. The owner's own
  messages go first. The group's rows are not of the owner's queue: its pause, order, limits and Clear say nothing of them, it does not
  show them, and what becomes of them never pauses it. Closing the agent cancels them, as any message that waits; the group says so, with Resend.
- **An exited member** is started by an ask of the owner's or a person's, never by an agent's.
- **May have arrived:** where a harness cannot say whether it took the prompt, it is not given again. The turn's line in the transcript settles it, also later;
  until then the ask says so, with Resend.
- **Whose reply:** the member's final replies between the turn's prompt and the next message in its chat. Each is copied once, also one that a background job
  brings later. Vendetta's own prompts after a limit or a move are no next message. Where another message came before the
  turn's end or went in with its prompt, the group says only "answered in its own chat". So does a result that comes after another prompt.
- **Over:** the agent is at rest, and its log has read the transcript to its end since. An error, a limit, an interruption, an exit and a deletion are its `why`.

## The calls between the two halves

The keeper calls; the member's worker answers. Each goes to the computer that runs the agent, or ran it last, and on that host stays outside the sandbox: its log
and inbox have the sandbox's chats. Two callers may make them: the coordinator itself, over its link to a worker that is joined to it, and else the worker itself. The
coordinator passes on no such call of another worker, and agents, plugins, the apps, people and hosts Vendetta made are refused. Each but the last two names `agent`, `group` and
`no`, and is refused when the membership is another's or the agent's place is no longer the group's, which `join` named.

| Method | Fields | Answer |
|---|---|---|
| `group_member` | `join` with the `place`, or none to ask only | `ok` or `reason`, or `is`, the number it has in this group already; `name`, `harness`, `conversation`, `asks_first`, `shared_with` |
| `group_turn` | `turn`, `text`, `files`, `starts` (an exited agent) | as `group_read` |
| `group_read` | `turn`, `have` (the `part`s the keeper has) | `state`, `why`, `waits_for`, `resets_ms`, `conversation`; `replies` `{part, at_ms, text, files, cut}`; `own_chat`; `closed`, when no reply can come any more. `unknown` only once the log has read the chat whole, an error until then; the last reply only once the turn is over |
| `group_file` | `turn`, `file` | stages a file for a turn, as `stage_agent_file` does |
| `group_stop` | `turn`, `only_waiting` | `state`: `cancelled`, never given and never will be; or `given`, interrupted unless `only_waiting` |
| `group_leave` | no agent | done, also when it was no member |
| `group_kept` | `groups`, no agent | done: every other membership of this keeper's ends |

- Files of a turn are staged with `group_file` first: the prompt names their paths. A member in a sandbox takes none.
- `group_read` answers about the turn it names and nothing else: no other row, title or count of that chat.
- `group_turn` for a conversation that the member no longer has gives nothing unless its turn is known: `unknown`, with the present `conversation`.
- `group_stop` cancels a turn that waits, also one that has not arrived. One that runs is interrupted only while the last message of the
  chat is the group's and nothing else went in with it. At a question it stays, and waits for the owner.
- The keeper reads when a member's listing changes, when a link comes back, and after its own start. An idle group asks nothing.

**The member's worker** keeps `group-members.json`: `{group, no, keeper?, place, conversation, process, stopped?}`, `keeper` the id by which the coordinator that keeps the group knows this worker,
none for the worker itself, `stopped` the last turn that was stopped. The rest is in its inbox and log. The membership follows its process over `/clear`; after a move the keeper joins again at the new computer. Auto-delete leaves members alone, and all
chats while the file cannot be read. A stopped turn is not continued after a limit. A turn is quiet while the log's last message to
its agent is the group's.

### The prompt

```
Vendetta group: "Release plan", turn 7c1f09ab52e6d344
Members: "Backend API" (you), "iOS app", "Docs lead". People: the owner, "Ana".
…that replies are posted, how to ask one, whose words count…

[7c1f09ab52e6d344 1] From agent "iOS app", 14:05:
  > The push path goes through apns.rs.
[7c1f09ab52e6d344 2] From the owner, to you, 14:07, a reply to 1:
Fix the server side first.
[7c1f09ab52e6d344 end]
```

- The first line is one of Vendetta's own (`prompt_lines`): only the worker writes it, and in any other prompt it is quoted. By it the log knows
  the message for the group's, on every harness and after any restart; the origin is the worker's, never the owner's.
- The id is new for each turn, so no text passes for a marker. All but the owner's words to this member is quoted on every line; names lose quotes and line breaks.
- In quoted text a backslash stands before what the member's harness would act on: `@`, and its own skill marks and words. The prompt says so.
- An agent's ask says that an agent asks and the owner has not. Attachments go to the asked members; others read that there was one.
- An ask is 24 KiB at most, counted as quoted, and refused before it is sent. The whole is under the inbox's 64 KiB. The owner's asks go first, then the oldest;
  what does not fit waits for the next turn. A reply too long to ask with is cut for the asked member and says so.

## Who may read what

| | Reads |
|---|---|
| The owner, their apps | the group, and each member's own chat |
| A person in the group | what was said from when they were added; no member's own chat, tools, project or computer |
| A person a member's project is shared with | that member's own chat, the group's prompts in it included. The group says so in one line while it is true |
| A member | its prompts |
| The keeper | of a member's chat: the final replies of its own turns, and how they stand |
| The coordinator | its copy of the keeper's log, as of any |
| Agents, plugins but the app, hosts Vendetta made | nothing, by any `group_*` method |

Deleting a member's chat leaves its replies in the group; deleting the group deletes them there and in the copy.

## Failures

One row, one test. **M** member's side, **K** keeping worker, **A** app and clients.

| # | What happens | Outcome | Carried by | Test |
|---|---|---|---|---|
| 1 | Keeper stops before, between or after the writes of a message | One row, its asks made once | log source; `taken` | K, each step |
| 2 | One send comes twice, two devices write at once | One row; two rows in one order | log source, row number | K |
| 3 | Keeper stops between `group_turn` and its answer; the call comes twice at once; again a day later | One row, given once | inbox request | M, K |
| 4 | Keeper restarts during a turn, or stops between a reply's row and its note | Read on; each reply once, its asks once | log source; `taken` | K |
| 5 | Member's worker restarts while the prompt is handed over | A harness with message ids is asked; any other: may have arrived, given to nobody again | inbox states | M, both kinds |
| 6 | Member's worker restarts during the turn | Read on, still quiet, managers told nothing | log | M |
| 7 | A link drops during a call; coordinator restarts | Asked again, never taken for a refusal | uncertain errors of `fleet_call` | K |
| 8 | Member's computer out of reach | Waits, says so, goes when it is back | link up | K |
| 9 | Keeper out of reach | Read-only from the copy; nothing runs twice after | coordinator's copy | A |
| 10 | Member busy, asking, compacting, at a limit or about to go on from it | Waits, says for what; its own continuation first | "After this turn" check | M |
| 11 | The owner paused or cleared their own queue, or has messages in it | Theirs go first; a paused queue holds up no group; Clear leaves the group's | rows of their own | M |
| 12 | A group's prompt may have arrived | The owner's queue goes on | rows of their own | M |
| 13 | An ask comes while a turn waits; while it is just being given; the cancel's answer is lost | One turn with both; two turns; no ask in two | inbox cancel | M, K |
| 14 | The owner writes to it privately during the turn, or both prompts go in as one | "Answered in its own chat", no text | log rows | M |
| 15 | Background work ends later, before and after another message | Copied; not copied | log rows | M |
| 16 | A limit and Vendetta's continuation; an error; an interruption by the owner | The same turn; ended with its reason | log rows and notices | M |
| 17 | It exits in the turn; the turn ends without a reply | Ended, says so; Resend is a new turn | log, listing | M |
| 18 | It is exited when asked | The owner's or a person's ask starts it, three tries, then says so; an agent's is held | inbox starts | M, K |
| 19 | The owner closes it while a turn waits | Cancelled, says so | inbox `stopped` | M |
| 20 | `/clear`, idle, during a turn, with a turn waiting | Old chat read to its end; what waited is written anew; same member | process of the membership | M, K |
| 21 | Compact, resume, model change, update, reboot | Same member; an open turn read on or ended, once | conversation key | M |
| 22 | Its chat moves to another computer, with a turn waiting or running | Its membership here ends, and what waited is cancelled as `moved`; joined there, a new turn has its asks. One that was given is found there in the transcript, and its replies read there | chats' homes | M, K |
| 23 | Its chat is deleted | Leaves, says so; what it said stays | deletion | M, K |
| 24 | Removed during a turn, and added again | Later replies stay in its own chat, no longer quiet; a new number, nothing old asked | membership | M, K |
| 25 | Group deleted during turns; keeper taken off the coordinator | Waiting turns cancelled, memberships end | `group_leave`, `group_kept` | M, K |
| 26 | A turn, read or stop of another keeper, group, number or place | Refused, one test a method | membership | M |
| 27 | An agent, plugin, person, app or made host calls a member's method | Refused, one test a method | reach table, coordinator policy | M |
| 28 | Agents of two places: created with, added, two at once | Refused with the reason | place check | K |
| 29 | A sandbox made again under its name; a project becomes a sandbox | Another place: old group read-only; agents outside stay | place | M, K |
| 30 | A sandbox is stopped or removed | Exited, or left; what was said stays | host's log | M |
| 31 | Two agents ask each other for ever; one asks all; a restart in between | Held at 6 | `agent_asks`, written with the asks | K |
| 32 | Stop while asks wait, a turn is on its way, runs, sits at a question or approval, was at a limit | Cancelled or ended, not continued; no later reply asks | inbox cancel; `stopped` | M, K |
| 33 | Stop as the owner's private prompt runs | That goes on | last message of the log | M |
| 34 | Text forges a marker, header, role, name, first line or line break, or names a file or skill | Quoted, nothing comes of it | `prompt_lines`, turn id | unit, each harness |
| 35 | 24 KiB of line breaks; a reply of 1 MiB that asks | Refused, saying so; cut, saying so; nothing behind is stuck | size check | unit, K |
| 36 | Renamed in the group while an ask waits; the agent's title changes | The ask stands; nothing | `to` in the row | K |
| 37 | Two groups ask one agent | One turn after the other, each reply in its group | inbox order, turn id | M |
| 38 | A member never asked yet, or whose keeper is away, comes up for auto-delete; the file is damaged | Stays | auto-delete reason | M |
| 39 | Disk full; log damaged; group file damaged or newer | Not taken, says so; read-only; that group alone | log's own check | M, K |
| 40 | The keeper's clock steps back | Order kept | row number | K |
| 41 | Log checks, the app's check of its chats, a deletion heard from the coordinator | A group is no missing conversation; its file goes with its rows | constant check, tombstones | K, A |
| 42 | A reply attaches a path of its computer; a sandbox's names one of the host's | The reply says how many files it has, and never where they are | the log's own files | M |
| 43 | A member asks or needs approval while only Telegram or Discord is at hand | Alerts there in its own chat, once | alerts as today | A |
| 44 | The switch is off | No method makes a group, no client shows one | `features.groups` | K, A |

## Code of the two earlier branches

`group-member` and `group-engine` are read, never merged.

| Files | |
|---|---|
| `protocol/group_prompt.rs` | carried over with its tests; new first line; reading a message back out of a prompt goes |
| `protocol/rpc/groups.rs` | rewritten to the seven calls |
| `agents/group_members.rs` | the memberships and place check stay; turn records, claims, cursors and following go |
| `agents/relay/quiet.rs`, its tests | dropped: quiet is read from the log |
| `control/methods/groups/{mod,stops}.rs` | rewritten on inbox and log |
| `control/methods/groups/turns.rs` | dropped: the inbox gives |
| `people/sandboxes/route/groups.rs`, `sandboxes/link/*`, `world/group_sandbox.rs` | dropped: the host's log and inbox do it |
| `world/group_members.rs`, `fleet_tests/group_members.rs` | tests carried over by what they check |
| edits in `auto_delete`, `limit_resume`, coordinator `route` | made anew, small |
| `groups/names.rs`, `model.rs`, `act.rs`, their tests | names carried over; the others rewritten without entries |
| `groups/{event,hear,saved,shown,keeper,prompt}.rs` | dropped or rewritten: words, order, paging and references are the log's |
| app, kit, web, iPhone, chooser parts | read for looks and tests, written on today's log rows |

## Pull requests, in order

`main` can be released after each. Until the last no client shows anything, and `group_create` refuses.

1. **Members' side.** Nothing calls it yet.
   - **a.** `group_member`, `group_turn`, `group_read` and who may call them, the prompt line, the group's own rows in the inbox, membership and place, quiet. Until b a
     turn carries no files. A reply says only how many it has. Rows M of 3, 5, 6, 10 to 12, 14, 15, 17 to 19, 21, 26, 27, 29, 30, 34, 35, 37 and 39; of 13 the
     cancel, of 16 the reasons, of 20 all but a turn that waits.
   - **b.** `group_stop`, `group_file`, `group_leave`, `group_kept`, files of a turn, auto-delete, a turn over a limit, moves, `/clear` with a turn waiting, leaving the
     coordinator. Rows M of 13, 16 and 20 that are left, 22 to 25, 32, 33, 38 and 42.
2. **Keeping worker.** Crate `groups`, the log chat, places, count, Stop, alerts, `group_*` of the owner, the switch. Rows K, with a nightly test of two workers, a coordinator and a sandbox.
3. **People.** Their calls and limits; rows P.
4. **Web,** with the app plugin, wire and kit it needs. Rows A.
5. **iPhone.** Built on this commit before the merge.
6. **Terminal:** the chooser and `vendetta group`.
7. **Switch on:** `features.groups` by default, user docs, README, skill, pictures.
