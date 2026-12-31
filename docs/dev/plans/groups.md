# Group chats

The owner talks with several of their agents in one chat. Agents of different projects, harnesses and computers can be in
it, and people of the host: [Group chats: people](groups-people.md).

## What a group is

- **Members:** up to 8 agents of the owner's. Each keeps its own chat and answers from all it knows, which the sheet that adds
  it says. One cannot join when its harness keeps no message log, another person shares it with the owner, or it is of another place;
  the picker shows it greyed out with the reason.
- **Who answers:** only an agent that is addressed, by `@Name` or by a reply to one of its messages. A message that names nobody asks nobody.
- **What an agent reads:** nothing until it is asked. Its turn then carries what was said since its last one: the newest 20
  messages, 32 KiB in all, and how many were left out. A new member and one whose chat was cleared get the same.
- **Agents asking agents:** `@Name` in a reply asks that member. 6 such asks are taken after a message of the owner's, for the
  whole group. More are held, and so is an agent's ask of an exited member, behind one button, **Let it answer**. What the owner
  lets through is outside the 6. Their next message drops what is held of agents and starts the count again.
- **Stop** cancels what waits and ends the group's turns that run. What a stopped turn said asks nobody. One waiting ask can be cancelled
  alone, one member stopped alone.
- **Questions and approvals** are the member's own cards, shown in the group too. Only the owner answers them. Each needs the owner once, in the
  member's own chat: the group stands under Working meanwhile. While a member that waits has no chat in an app, the group itself
  counts there, once.
- **Its own chat** shows the group's prompt and the work, quiet: the group's copy is unread and alerts, and a manager hears nothing of
  its member's group turns.
- **Alerts:** a reply to one's own message, one's own name, a held ask, a question or approval, and for the owner the last reply when nothing else runs.
  All else is unread and silent. Mute is each reader's own: the owner's is the group's, kept with it, and stops
  every alert where the group is kept, so on all devices and channels; a person's is their app's.
- **Not in groups:** Telegram and Discord, slash commands, voice mode and calls, schedules to a group, agents that make or change groups.

### Names

A member's name is its title when it joined, shown and editable where it is added. It does not follow the agent's title. `@` takes the name, also in
quotes, ignoring case, longest first; not in code, a web address or a word, and never the writer's own. Equal names get a number;
`owner` and `Vendetta` are taken. Names are resolved once, as the message is written down: a later rename changes no ask.
The name of one that left asks nobody until another member has it, and a group's `@` menu leaves out every chat and task whose name reads as a member's.

### One place

Agents in a sandbox and agents outside it are never in one group, nor those of two sandboxes: a shared chat would carry text over the
edge. A place is one sandbox (the worker that runs it, its name, when it was made), one host Vendetta made, or all the owner's own computers together.
A group has the place of its first agent for its life. The host says what an agent's place is, never the sandbox; the coordinator says which hosts
Vendetta made. The keeper checks it as an agent is added; the member's worker checks it again at every call.

## Who keeps it, and where

The coordinator, in its own process; without one, the worker the app speaks to, for its own agents and sandboxes. Both run the crate `groups`: one engine behind
one small interface (the log, calls to members, the clock, news and alerts).

**The words** are in the keeper's message log: a chat of harness `group`, with the group's id as conversation. No harness plugin may have that name. Pages, files
and deletion are the log's; unread and mute the app's, as of any chat. Every row is written settled, by `append` under a source of its own, never accepted as a
waiting message: the inbox would look for an agent to give it to.

**The coordinator's log** is its own, in a folder beside the workers' copies, and has no copy.

- **Name:** `worker: "coordinator"` in `chat_log*` and the apps' `log`, which no worker's id can be.
- **Room:** below 2 GB free (on a worker, its log's own limit) a message is refused, saying so; a reply stays in its member's log and is copied in later; deletion
  goes on. Below 4 GB the owner is told, as for the copies.
- **Checks:** the log's daily one. The hourly comparison and the copier pass over groups.
- **Delete** goes to the keeper, never through `delete_agent`.

**Apps:** the owner's show every group, at the coordinator as at each computer of theirs that joined it. A joined computer's worker passes the app's `group_*` calls
and reads on over its link (`group_log` for its log), and the coordinator checks them. Files of a message go up by `group_attach`, as the coordinator has no other
way to take one. `fleet_key` is of the group's id alone, so what is read on one app is read on the other.

| Row | Source | `data` |
|---|---|---|
| message of the owner or a person | `send:ID`, the client's id of it | `from`, `to` (whom it asks), `re` (the row it answers) |
| reply of a member | `turn:ID/PART`, the part as its worker names it | `from`, `turn`, `to`, `re`; `cut` when it was too long |
| answered in its own chat | `turn:ID:own` | `from`, `turn` |
| joined, left, renamed, cleared, stopped | `event:ID` | `what`, `who`; `by`, the person who stopped it, and then `to` the owner if they had asked it |

**Deleting a group** takes its rows, then its file, and then tells each computer with members which groups are left (`group_kept`), again at every link until it
answered. No `group_leave` a member goes out for it: that is for one taken out.

**The rest** is `groups/ID.json` (0600, atomic, synced), with no words in it:

- `id`, `place`, `title`, `created_ms`, `agent_asks` (since the owner last wrote), `taken` (the last row whose asks and changes were taken in);
- `members` `{no, is, agent, harness, name, read_n, cleared_n}`, `cleared_n` the last row before its conversation began; `people` (their plan); numbers are never used again, the owner is 0;
- `asks` `{row, from, member, state, turn?, released?, dropped?}`: the owner let it go, or takes it back; what came of one is what came of its turn;
- `turns` `{id, member, is, upto, names, why?}`, `upto` the last row its prompt may carry, `names` the members' as it was made; and whether it `answered`,
  did so in its own chat, was `stopped`, is `recalled` to be written anew, or is `closed`. The newest 500, and all that are open.

A file that is damaged or of a newer build stays as it is and puts only its own group out of use. A log that cannot be opened puts all of the keeper's out of use, and they say so.

**Who hears of them:** the owner's computers that speak the calls. A host Vendetta made is called for its own agents' groups alone, as `group_kept` for it lists no other,
but also each whose file can't be read, by its id alone: nobody can tell where the members of that one are, and one left out loses its members there.

### Joining and leaving a coordinator

A joined computer keeps no group. Its own go over at each link, one by one, until none is left; until then they can be read there and nothing of them runs.
That computer lists them as on their way, so its app keeps their chats, and holds what the owner writes until they are over.

1. The coordinator looks at the file: it takes no group whose file it can't read, that it has already (a copied disk), or that was deleted there.
   Then rows and files go up in order, appended under their sources: each keeps its number, and one sent again is the same. No list shows them there yet.
2. The memberships, all on this computer, take the coordinator for their keeper.
3. The file is noted as handed over, then sent. One the coordinator has, or has deleted since, is not taken again.
4. The computer deletes its rows and file.

Until 3 the coordinator lacks the group, so its `group_kept` cannot name it. The computer ends no membership of a group whose file, noted or not, is still here.
If a noted one is missing from the list, it answers `group_failed`, and the coordinator asks again with a new list. The coordinator takes no
file while a list is on its way to that computer: no list made before a group came ends its memberships after 4.

One that can't go (no room, switched off there, an older build, a file that is damaged or can't be read there, a copy of one it has) rests as it is and is tried every 10 minutes and at each link; the owner is told
once for each coordinator joined, and its chat says why. One that can't be read here is asked for first: if the coordinator has it, that one is shown and called. It holds no other back. One that keeps failing is tried on, and told of after six tries.

Turns keep their ids, so the inbox gives each once. A computer that leaves before 3 has the group back, and the coordinator drops its rows; after 3, only to read and delete.

**On leaving,** or being removed, groups stay with the coordinator; the computer's agents and people leave them, and what waits for them is cancelled.
`vendetta coordinator leave` says so. Joining again adds none of them by itself.

### While something is out of reach

- **A member's computer:** the message is saved; its ask waits for the link.
- **The keeper:** the message waits on the device (kit `chat/held.rs`) and goes at each connection under its `client_id`, in order, until its row is there; `send:ID` makes
  that one row, however late. A joined computer's app, and a person's, is told that the group is `away` while a link to the
  keeper is down (`group_away`): the composer stays, and the kit holds.
  A send that reaches the app plugin meanwhile is refused as `starting`, and the kit holds it again.
- Nothing between them keeps a message or calls it saved. Buttons and `vendetta group` are refused. What can be read is what the device has.

## The life of a turn

```
ask:  waiting ─▶ in turn ─▶ answered | ended without an answer | may have arrived
      held ─Let it answer─▶ waiting            waiting, held ─▶ cancelled (why)
turn: made ─▶ waits ─▶ given ─▶ running ─▶ over (why)
              └▶ cancelled, refused   └▶ may have arrived
```

| Step | On disk before it |
|---|---|
| 1. Its row is appended, with whom it asks | nothing |
| 2. The sender hears that it is saved | the row, never lost from here on; the same send is the same row |
| 3. Its asks are made, or held by the count | group file: `asks`, `agent_asks`, `taken`. After a crash the rows behind `taken` are gone through again |
| 4. A turn is made of all that waits for one member | the same write: the turn's id, its asks, `upto` |
| 5. `group_turn` hands it to the member's worker | that worker's inbox has the row, with the turn's id as its request, before it answers |
| 6. The agent is given it, at rest | that row says `given` |
| 7. `group_read` tells what became of it | the member's log |
| 8. A reply is copied in | the group's row, then 3 again for whom it asks |
| 9. The turn is over | group file: turn and asks |

- **An id stands for one text.** Asking again is a new turn. A call without an answer is made again under the same id, any time later.
  So is one that the worker refused for want of the membership, once the member is joined there: nobody knows whether that turn was given.
- **A chat that moves** leaves behind what waited for it: those turns are cancelled there for good, as `moved`, and go along with nothing. When the keeper
  hears `moved`, it joins the member where the chat is now and asks in a new turn, with a new id.
- **An ask that comes while a turn waits** cancels that turn and makes a new one of both. If the cancel says that the turn was given, the ask waits for the
  next. A turn whose cancel is not answered yet is asked again; nothing is made in its stead before.
- **One open turn a member and group.** Two groups that ask one agent take turns.
- **When it is given:** at rest, as a message queued with "After this turn": idle, no question, not compacting, not at a limit. The owner's own
  messages go first. The group's rows are not of the owner's queue: its pause, order, limits and Clear say nothing of them, it does not
  show them, and they never pause it. Closing the agent cancels them; the group says so, with Resend.
- **An exited member** is started by an ask of the owner's or a person's, never by an agent's.
- **May have arrived:** where a harness cannot say whether it took the prompt, it is not given again. The turn's line in the transcript settles it, also later;
  until then the ask says so, with Resend.
- **Whose reply:** the member's final replies between the turn's prompt and the next message in its chat. Each is copied once, also one that a background job
  brings later. Vendetta's own prompt after a limit is no next message; that after a move is, as its answer says only where the agent is. Where another message came before the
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
- `group_stop` cancels a turn that waits, also one that has not arrived, and that for good. With `only_waiting`, which the keeper asks
  with to write a turn anew, one that was given goes on. Without, one that runs is interrupted only while the last message of the chat is the group's and nothing else went in with it, by its name where its harness knows its messages, so that what was typed there since goes on, and one its harness still holds is withdrawn, or is an error until it has begun: the keeper asks again. At a question it stays, and waits for the owner.
- **After a move** the worker looks for a turn in the chat's transcript first, and only then in its own inbox: one that was given elsewhere is that one, also where
  an older row here says `moved`. Until its log has read the whole transcript as it came, it answers an error for a turn it did not find, never `unknown` or
  `cancelled`. The keeper closes a given turn at `unknown`, and gives one again that was not.
- Each call has a time limit, but is over only when it was answered or its link dropped. Until then the keeper neither joins nor asks that member at another computer:
  a turn that arrives very late could else be given twice. While a `group_kept` is not over, nothing else goes to that computer: taken up after a member joined, the older
  list would end that membership and cancel its turn for good.
- A worker of an older build answers no such call: its agents can't be added, with the reason `older`.
- A computer forgets the membership of a chat that left it. An agent that is in the group under another number already is told with `is`: the keeper has that one leave there, then joins the new one.
- The keeper reads when a member's listing changes, when a link comes back, some time after a call without an answer, and after its own start or failure. An idle group asks nothing.
  A stop that the worker answered is made again only after a read finds the turn still open.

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
| A person a member's project is shared with | that member's own chat, the group's prompts in it included. The group says so in one line over the message box while it is true (`read_by`): the apps offer no agent whose project is shared already, but it can be shared later, or the agent added from a shell |
| A member | its prompts |
| The keeper, so the coordinator | all words of its groups, to find names and write prompts; of a member's chat, the final replies of its own turns and how they stand |
| A computer of the owner's that joined | every group, for the owner's app; for a person of its own, the groups they are in, as they may see them |
| Agents, plugins but the app, hosts Vendetta made | nothing, by any `group_*` method |

Deleting a member's chat leaves its replies in the group; deleting the group deletes them there.

## Failures

One row, one test. **M** member's side, **K** keeper, **A** app and clients.

| # | What happens | Outcome | Carried by | Test |
|---|---|---|---|---|
| 1 | Keeper stops before, between or after the writes of a message | One row, its asks made once | log source; `taken` | K, each step |
| 2 | One send comes twice, two devices write at once | One row; two rows in one order | log source, row number | K |
| 3 | Keeper stops between `group_turn` and its answer; the call comes twice at once; again a day later | One row, given once | inbox request | M, K |
| 4 | Keeper restarts during a turn, or stops between a reply's row and its note | Read on; each reply once, its asks once | log source; `taken` | K |
| 5 | Member's worker restarts while the prompt is handed over | A harness with message ids is asked; any other: may have arrived, given to nobody again | inbox states | M, both kinds |
| 6 | Member's worker restarts during the turn | Read on, still quiet, managers told nothing | log | M |
| 7 | A link drops during a call | Asked again, never taken for a refusal | uncertain errors of `fleet_call` | K |
| 8 | Member's computer out of reach | Waits, says so, goes when it is back | link up | K |
| 9 | Keeper out of reach while turns wait and run | They go on; replies are copied in after, once; nothing runs twice | `group_read` | K |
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
| 22 | Its chat moves to another computer, with a turn waiting or running | Joined there; what waited is cancelled as `moved` and asked in a new turn; replies read there once the transcript is; there and back again the same | transcript, chats' homes | M, K |
| 23 | Its chat is deleted | Leaves, says so; what it said stays | deletion | M, K |
| 24 | Removed during a turn, and added again | Later replies stay in its own chat, no longer quiet; a new number, nothing old asked | membership | M, K |
| 25 | Group deleted during turns; a member's computer off just then | Waiting turns cancelled, memberships end, there at its next link | `group_kept` | M, K |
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
| 39 | Disk full; log damaged; group file damaged or newer | Not taken, says so, a reply copied in later; all out of use; that group alone | log's own check | M, K |
| 40 | The keeper's clock steps back | Order kept | row number | K |
| 41 | Log checks, the copier, the app's check of its chats | A group is no missing conversation; its file goes with its rows | constant check | K, A |
| 42 | A reply attaches a path of its computer; a sandbox's names one of the host's | The reply says how many files it has, and never where they are | the log's own files | M |
| 43 | A member asks or needs approval while only Telegram or Discord is at hand | Alerts there in its own chat, once | alerts as today | A |
| 44 | The switch is off | No method makes a group, no client shows one | `features.groups` | K, A |
| 45 | Joining breaks off at each step, a turn waiting, one running; `group_kept` comes between 2 and 3; the group is deleted at the coordinator in between | Goes on at the next link; no row doubled, no turn given twice; its memberships stay; stays deleted | log source, inbox request, the file here | K, each step |
| 46 | It leaves again halfway | Has the group back, or only to read: never two that run it | `handed over` | K |
| 47 | A computer leaves or is removed during turns; joins again, or another | Its members and people have left, waiting turns cancelled; the groups stay | `group_kept`, registry | M, K |
| 48 | The owner writes while the keeper is away, at each kind of app; the answer is lost; a day passes | Held, then sent in order, one row each | held messages, `send:ID` | A |
| 49 | Coordinator restarts, or hands over to a new build, at each step of a turn | The new one opens log and groups once the old let go; read on, each thing once | the log's lock; `taken` | K |
| 50 | Apps at the coordinator and at a joined computer write, stop and read at once | One order, one row each, the same shown and read on both | one keeper, `fleet_key` | K, A |
| 51 | A joined computer asks for a worker's copy, or for a person what they may not see; an agent, another plugin or a made host asks | Refused | coordinator policy | K |

## Code of the two earlier branches

`group-member` and `group-engine` are read, never merged. Carried over: the prompt, names, memberships and place check, and by what they check the tests of
quiet, members, asks, count and Stop. Dropped, as the inbox and the log do it: turn records, claims, cursors, the sandbox's own route, the store of words, order and paging.

## Pull requests, in order

`main` can be released after each. Until the last no client shows anything, and with the switch off each `group_*` of the owner's refuses.

- **1. Members' side.** Nothing calls it yet.
  - **a.** `group_member`, `group_turn`, `group_read` and who may call them, the prompt line, the group's own rows in the inbox, membership and place, quiet. Until b a
    turn carries no files. A reply says only how many it has. Rows M of 3, 5, 6, 10 to 12, 14, 15, 17 to 19, 21, 26, 27, 29, 30, 34, 35, 37 and 39; of 13 the
    cancel, of 16 the reasons, of 20 all but a turn that waits.
  - **b.** `group_stop`, `group_file`, `group_leave`, `group_kept`, files of a turn, auto-delete, a turn over a limit, moves, `/clear` with a turn waiting, leaving the
    coordinator. Rows M of 13, 16 and 20 that are left, 22 to 25, 32, 33, 38 and 42.
- **2a. The engine.** Crate `groups` with its tests on a made-up desk: nothing runs it yet. Rows K that need no link.
- **2b. The keeper on one machine:** a worker joined to no coordinator.
  - **a.** Crate `group-host`, which worker and coordinator share: the log, the files, the calls and when it looks. Nothing runs it yet.
  - **b.** The worker's part of it, the owner's `group_*` (`docs/protocol.md`), alerts, the switch. Rows K of 1 to 4, 7, 13, 18, 20, 23 to 25, 28, 29, 31, 32, 35, 36, 39
    to 41 and 44.
- **2c. The coordinator as keeper.**
  - **a.** Its log, the calls over its links, the owner's `group_*` at every computer, leaving and being removed. Rows K of 8, 9, 47, 49 to 51, with a nightly test of a
    coordinator, two workers and a sandbox.
  - **b.** Joining: a computer's own groups go over. Rows 45 and 46, and in the nightly test a computer that joins with a group of its own.
- **3. People.** Their calls and limits; rows P.
- **4. Web.**
  - **a.** The wire, the app plugin and the kit: a group is a chat of the list, its actions, held messages, and in `crates/kit/src/group.rs` the words of
    members and asks, whom a message asks and who can join. No client draws one yet. Rows A 44 and 48.
  - **b.** Its screens: who wrote what, states, asks with their buttons, making and changing a group, a member's question and approval in the
    group. Rows A 41, 43 and 50, one test in the browser from making a group to a reply.
- **5. iPhone:** the web app's screens as the phone has them: New chat → Group, the **Agents and people** sheet from the chat's menu, a member's question or
  approval as Home's card. Voice notes, voice mode and calls are not offered in a group, nor is a group in a manager's picker. What waits for a group goes as `away` ends,
  as on the web, and what the kit asks to send again (`send_again`) after its rest.
- **6. Terminal:** the chooser and `vendetta group` (list, read, send, make, add, invite, remove, rename, stop, delete), which is no command while the switch is off.
  It has no files, and neither lets an agent answer nor resends.
  The desktop HUD shows no alert of a group yet. The worker tells a group's alerts to the owner and to plugins that deliver alerts or approve for the owner, and the HUD is
  neither: it needs a role of its own in the manifest, given to Vendetta's own plugins alone. A `Notification` of a group says `error` as what happened and has no chat to
  open, and the HUD opens panes alone.
  A person's apps are the same ones: `features.groups` is off there, and their groups show all the same. `vendetta group` is the owner's alone.
- **7. Switch on:** `features.groups` by default, user docs, README. A person's worker and a sandbox's keep none (`Config::has_groups`).
