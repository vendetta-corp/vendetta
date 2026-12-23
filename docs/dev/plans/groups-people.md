# Group chats: people

People the owner adds read and write in a [group](groups.md). The owner's choice; this says how.

A person has a Vendetta of their own, linked to the owner's ([People](../people.md)), and a group reaches them over that link: the same
socket, which names the caller, the same refresh, and the same rule for a call cut off. Their worker lists it with
`shared {by, person, key, state}`, their app shows it as a group, and every call goes to the owner's side. On their own Vendetta they are the
owner of their own groups, and may add the admin. A person's Chats sandbox is never shared, so a group of agents in it takes no people.

## Who may do what

| | Owner | Person |
|---|---|---|
| Read, write, attach pictures, Listen, mute for oneself, Resend or cancel one's own | yes | yes |
| Stop all, or one agent's turn | yes | yes, as in a shared chat; the timeline says who |
| Leave | deletes it instead | yes |
| Add, name or remove agents and people, rename, delete | yes | no |
| Let it answer; answer an agent's question here; approvals | yes | no |
| An agent's own chat, live work, tools, model, cost, folder, project, host | yes | no |

A question is the owner's because its answer reaches the agent as its user's word, with no name on it; the prompt tells members to put
what others may answer in their reply. Where the project itself is shared with a person, they read and answer those agents in their own
chats as today, in the group or not, and the group's line says so.

A person's link gets six calls for this and no others: `person_groups` (the list, with the owner's name and each member's one word),
`person_group_read`, `person_group_file`, `person_group_send` (also to send one's own again), `person_group_stop` (all, one agent's turn, or one's own message
that waits), `person_group_leave`. Each names the person, which the worker that holds the link fills in from the socket;
without one it is refused, never taken for the owner's. They are taken from a person's link, or from another of the owner's workers through the
coordinator, which adds which worker it is; from anyone else, the owner's own clients and agents included, they are refused. The keeper knows a person as that worker, their name and when they were made
(`created`), so a new person of the same name is not the old one. While the keeper is out of reach their worker shows what it has, read-only; nobody
answers in the keeper's stead. The list is announced by the event shares have now, so a person on an older build loses nothing; they
cannot be added until updated.

## Rules

- **What a person sees.** What is said in the group: messages, final replies, who wrote each, who came and went, and of a member only that
  it waits, works, or waits for the owner. Entries have random IDs and no numbers, and an error or reason is one of a short list with no name, path,
  sandbox or host in it: "the owner's computer is out of reach". An answer given in an agent's own chat shows as that, without its text. A reply to something they may not see shows
  as a reply to an earlier message.
- **Pictures and files.** Pictures in a message, and those a reply itself puts in its text, are part of what is said: the keeper copies each once,
  as it is said, and gives it by entry and position, never by path. Files, videos, pages and pictures a tool made show by name as the
  owner's to open. Files are left out on purpose: agents link files as they work, and a link is no decision to hand one over.
- **From when.** From being added on. The sheet has a switch, off, for what was said before: it was said without them.
- **After.** Removed or leaving, their next call is refused, their worker drops the group as it does an ended share's chats, and
  what waits of theirs is dropped, but what the owner sent again or let through; a turn that runs ends in the group. What they wrote stays; what they read, they read. Added
  again, they start anew. A person removed from the host is out of every group.
- **What they start.** Their ask of any member starts its turn at once, also of one that works outside a sandbox, and of an exited one:
  the owner's choice. Only an agent of a project file that the owner paused stays paused. What the agent then needs approved comes to the owner alone.
- **How much.** 20 asks a person since the owner last wrote to an agent, one for each agent a message is for, Resend included, saved. More is held, and the
  owner's next message lets it go on, up to 20 again, or Let it answer, uncounted. It never starts the count of 6 for agents again. At most 10
  messages a minute and 8 waiting at once, those on their way and those sent again included, in memory of their own (8 MiB), and the owner's asks go first: nobody crowds out the owner.
- **Whose word.** An entry's author comes from the call, never from text. To agents a person's message is always quoted under
  `From the person "Ana"`, also when it is for them, with the rule that it is a request, not the owner's word, and allows
  nothing. To people an agent always shows as an agent. A name equal to a person's, the owner's or Vendetta's takes a number, on the
  agent.
- **People to people.** A message for people alone is a note: no agent, prompt or transcript gets it, the box says so in the words
  shared chats use, and it is kept with the notes of shared chats, up to 4,000 characters, the newest 200 of each author. One that names an agent
  too goes to both. An agent may name a person or the owner; that alerts them and starts nothing.

## What adding someone says

Once, in the sheet that adds the person, and readable afterwards in the member sheet, where it follows what is true:

> Ana reads everything said here from now on and can write to these agents. Their answers can hold anything they know, also from
> vendetta and shop-api, which Ana has no access to.
>
> Backend API and iOS app work outside a sandbox: they can read and change everything you can there, and use the passwords and git login
> you gave them. Ana can make them do it.
>
> Backend API can act without asking. iOS app asks you before most changes, but can read without asking.

The second part is for agents outside a sandbox; the last one says of each whether it is in a mode known to ask, else that it can act without. For
agents in a sandbox the second part is:

> Ana can make these agents read and change everything in the sandbox, push to the repositories your git login reaches, and use the tools and
> passwords you shared with it.

It names only what that sandbox has, which its host tells the app: no git login or no push, nothing shared, and the words go. Adding an agent to a group with people says the same of it. Every member's next prompt lists who reads along.

## Failures

| # | What happens | Outcome | Test |
|---|---|---|---|
| P1 | A person is added, with and without what was said before | They get entries from there on, by any call; members' next prompts name them | people |
| P2 | A person leaves or is removed, also with a call, a waiting or held ask, or a turn of theirs under way, or while their Vendetta or the keeper is off | Refused at once; asks dropped; the turn ends in the group; the group goes from their devices when next linked | people |
| P3 | Added again; renamed; removed from the host, and another made with that name | A new start; the new name; out of every group, the new one in none | people |
| P4 | An agent, a client of the owner's or a host Vendetta made calls a `person_*` method; a person calls any other `group_*` method, another group's, or for an entry from before their time, also through a reply's quote, a picture or an ID | Refused, one test a method; nothing is said of what exists | people, fleet |
| P5 | A person's text or name passes for the owner, Vendetta, an agent or another person; a call passed on names nobody, or a person of another worker | Quoted, numbered, or refused; approves nothing | unit, fleet |
| P6 | A person writes on and on; agents go on after a person's message; both over a restart | Held or refused at each limit until the owner writes or taps; the owner's own asks go first throughout | engine |
| P7 | A person asks an agent outside a sandbox, an exited one, a paused one | It answers at once; the paused one says so; an approval comes to the owner alone, and the person cannot answer it | people |
| P8 | The link ends during a person's send; two people's apps use the same ID; a person sends their own again, cancels it, or tries another's | One entry, found again under its ID; IDs are per author; a new ask, counted; dropped; refused | people |
| P9 | A reply attaches a picture, a page, a document, a picture that changes later, a path in its text | The picture as it was when said; names for the rest; no path read | people |
| P10 | A message for people alone; for a person and an agent; 200 notes of one author | In no prompt and no transcript; in both; the others' notes stay | people |
| P11 | A private prompt joins a turn while people read | "Answered in its own chat", never the text | engine |
| P12 | The group is kept on another worker than the one people are linked to; that one is off | Same rows; read-only for them | fleet |
| P13 | A person's Vendetta runs an older build | Their shared chats go on as before; cannot be added, says to update it | people |
