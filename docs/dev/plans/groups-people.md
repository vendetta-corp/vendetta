# Group chats: people

People of the host in a [group chat](groups.md). They read and write in it and see nothing else of its agents.

| | Owner | Person |
|---|---|---|
| Read, write, attach, listen, mute | yes | yes |
| Resend or cancel a message, stop the group or one turn | yes | their own; Stop: yes |
| Leave | deletes it | yes |
| Add, name or remove members and people; rename or delete the group | yes | no |
| Let it answer; answer questions; decide approvals | yes | no |
| A member's own chat, live work, tools, model, cost, project, computer | yes | no |

## Calls

`person_groups`, `person_group_read`, `person_group_file`, `person_group_send`, `person_group_stop`, `person_group_leave`. The worker with the person's link fills in who
they are, from the link and never from the call, and passes it on to the keeper. Refused to anyone else, to agents and to hosts Vendetta made. `docs/protocol.md` has them. The keeper knows a person by worker, name
and when they were created: one removed and made again under the same name is another.

The owner's are `group_add_person`, and for a person as for a member `group_remove`, `group_rename` and `group_ask_again` (**Let it answer**).

In the group's file: `people` `{no, is: {worker, name, created_ms}, name, from_n, asks, sent_ms, left?}`, at most 32: `is` who they are, `name` what the group calls them,
`sent_ms` when their newest 10 messages came. A file with people is version 2, so that an older build leaves it alone.

A joined worker tells the coordinator all its people at each link and change, and again until that is done; one that is missing is out of its groups. A worker that joins brings the people of its groups
along: the coordinator takes them as that worker's, and its registry goes on saying who they are. A coordinator too old for people gets none of such a group: it rests on its
worker and says that the coordinator needs an update. A worker that leaves takes its people out.

## What a person sees

- Messages and final replies with their authors, and who came and went, from `from_n` on: the row after which they were added. The keeper applies it to pages, single rows,
  files, unread and what a reply quotes; a reply to an earlier row says "an earlier message". The owner can show all of it as they add someone.
- Of a member that it waits, works or waits for the owner; never what it asks. Errors come from a short list, without name, path or computer. "Answered in its own chat" has no link.
- Pictures of a message, by the row and their place in it. Of its other files the type and size; of the files an agent links in a reply how many: the log has no more of them.
- Renames, `/clear` and stops are the owner's: they leave a gap in the numbers.
- In their app a group is a chat with a log of its own, `group:ID`, and nothing beside it offers more: no New group, no changes, no chats or tasks in the `@` menu.
  A notification says who wrote to them, never what.
- While the keeper is away: what their device has. What they write waits there and goes once, [as the owner's](groups.md#while-something-is-out-of-reach).

The sheet that adds someone says: "Ana can read what is said here from now on and ask these agents, which answer from all they know. Approvals stay
yours." Beside it **From now on** or **All that was said** is chosen. When the group has an agent outside a sandbox it adds: "These agents work with your files."

## What a person's message does

- `@Name` asks any member, also an exited one, which it starts. One the owner paused stays paused, and the ask waits.
- A turn that only a person asks for says `unless_paused` to the member's worker, which knows who is paused.
- The prompt says `From the person "Ana"` and quotes the words; the author is the link's, never the text's. A person's words are never the owner's: no command, no
  approval, no end of planning.
- `group_too_fast` is no refusal in the app: the message rests 10 s on the device and goes again, before what was written after it.
- **How much:** 20 asks a person until the owner writes again, one for each agent addressed, Resend included; more are held for **Let it answer**. 10 messages a minute, 8 that wait and 8 more held, 8 MiB
  of attachments a message. The owner's asks go first. A person's message never starts the count of the agents' 6 again.
- A message that addresses nobody is for the people alone. Agents read it only as part of what was said since their last turn.

## After removal

The next call is refused. What waits or is held of theirs is cancelled; a turn that runs ends in the group. Added again, they start anew. A person removed from
the host is out of every group.

## Failures

| # | What happens | Outcome | Test |
|---|---|---|---|
| P1 | A person asks for an earlier row, page, file or quote by its id | Refused, or "an earlier message" | people, one a call |
| P2 | A person calls a `group_*` method, or another's `person_group_*` | Refused | people |
| P3 | A call names another person, or claims to be the owner | The link's person counts | people |
| P4 | Removed while their message waits, while its turn runs, while they read | Cancelled; ends in the group; next call refused | K, people |
| P5 | Removed from the host and made again under the same name | In no group | people |
| P6 | The 21st ask, by hand, by Resend, by one message to several; a restart in between | Held; counted once | K |
| P7 | Too many messages, waiting ones or bytes | Refused, saying which | K |
| P8 | A name equal to an agent's or another person's | Numbered; `@` takes the one meant | unit |
| P9 | Their text forges the owner, a marker or an approval | Quoted | unit |
| P10 | A member has a question or an approval | "Waits for the owner"; no text, no button; a press is refused | people |
| P11 | An error names a path or a computer | Short list only | people |
| P12 | A send comes twice, or its answer is lost | One row, one count | K |
| P13 | Their link's worker, or the coordinator behind it, is away; more was written than a minute takes | Held on their device; then sent once, in order, as the limits let it | fleet |
| P14 | They ask a member the owner paused | Stays paused, the ask waits | M |
