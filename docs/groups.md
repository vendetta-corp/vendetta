# Group chats

A group is one chat with several of your agents, and with [people](people.md) of yours if you add
them. Use it where one answer needs more than one agent: the backend and the app agree on a field,
a reviewer reads what another agent proposes, two projects plan a release.

Each agent keeps its own chat and goes on with its own work. The agents can be of different projects,
harnesses and computers.

## Make a group

- **iPhone and web**: open **New agent**, tap its title and choose **Group**. Pick the agents, change
  what the group calls each if you like, and press **Create**.
- **Terminal**: in [Chats](chooser.md#chats), press **n** and set **Type** to **Group**. In **New
  group**, Space picks an agent, F2 changes its name here, Tab goes to the group's name, and Enter
  makes it.

A group has 1 to 8 agents. Without a name of its own it is called after them. An agent that can't join
is greyed, with the reason:

- **Sandboxes.** The first agent decides: agents outside every [sandbox](sandboxes.md), or agents of one
  sandbox. The two never mix, nor do two sandboxes, as a shared chat would carry text over the edge. The
  agents of one [host](hosts.md) Vendetta made are in groups of their own too; these aren't greyed, and
  adding them to another group is refused.
- **Sharing.** An agent another person shares with you, or whose chat you share, can't join. If you
  share the project of a group's agents later, that person can read the agents' own chats, and there what
  the group asks them. While they can, the group says so over the message box.
- Neither can one that is still starting, one whose conversation can't go on, or one whose harness has no
  messages Vendetta can keep.

**Agents and people**, in the chat's menu, shows who is in the group and what each is at. There you add,
rename and remove them, stop one, and open an agent's own chat. What an agent wrote stays when it is
removed.

## Who answers

Only an agent you address answers: write `@` and its name, or reply to one of its messages. Name several
and each answers. A message that names nobody asks nobody, and the message box says so before you send
it. The agents read it once they are asked something.

Under your message a line for each agent you asked says how it stands, until it has answered:

| It says | What happens |
|---|---|
| is answering | It works on it |
| is next | It is about to get it |
| is busy with something else | It answers once its own turn is over and the messages you wrote in its own chat have gone |
| has a question for you, needs your approval | It waits for you ([below](#questions-and-approvals)) |
| is at its usage limit | It goes on after the limit resets |
| is starting | It had exited; your message starts it |
| answered in its own chat | You wrote to it there meanwhile, so its answer is there alone |
| couldn't answer, was stopped, … | Its turn ended without an answer: **Resend** asks it again |
| may not have got this | Vendetta can't tell whether it arrived: look in its own chat before **Resend** |

**Cancel** takes back what one agent was asked, while it waits.

## What an agent reads

Nothing until it is asked. Then it gets your message, who is in the group, and what was said since it was
last asked: the newest 20 messages, up to 32 KiB, and how many older ones were left out. An agent you
just added, or whose chat you cleared, gets the same of what was said before.

It answers from all it knows, its own chat and its project included. Its final reply is posted in the
group; its own chat shows what it was asked and the work.

Photos, videos and files go to the agents the message asks; the others read only that there were some.
Agents in a sandbox get no files, only how many there were. A message takes up to 20 files, 256 MB
together. A Claude without a terminal reads them without asking you, also when a person sent them. Other
agents may ask you first.

## Agents asking agents

An agent asks another by writing `@Name` in its reply. After each message of yours, 6 such asks go by
themselves, counted for the whole group. Each one after that waits for you, and so does an agent's ask of
an agent that has exited:

- **Let it answer** lets that one ask go. It doesn't count towards the 6.
- **Cancel** takes it back.
- Your next message drops the agents' asks that still wait for you, and starts the count again.

What an agent asks is marked as that agent's: it is never taken for your word or your permission.

## Stop

**Stop** in the message box (Ctrl+X in the terminal) cancels all that waits and ends the turns the agents
run for the group. Work they do in their own chats goes on. What a stopped agent still says asks nobody.
**Agents and people** has a **Stop** for each agent.

An agent with a question open stays at it until you answer.

## Questions and approvals

An agent's question or approval shows under the message that asked it, and in its own chat. Answer it in
either; it is one card. In the chat list the agent's own chat is the one that needs you, and the group
says who asks. In the terminal, an answer in your own words is written in the agent's own chat, which
opens for it.

Only you answer them, never a person or another agent.

## Names

An agent's name in a group is its title when it joined. It stays when the title changes; rename it in
**Agents and people**, for this group only. Of two equal names the second gets a number.

Upper and lower case don't matter after `@`, and quotes are fine: `@"Backend API"`. A name in code or in
a web address asks nobody.

## People

**Agents and people → Add person** adds one of your [people](people.md), up to 32. The group is then a
chat in their app. Choose what they read:

- **From now on**: what is said after they are added.
- **All that was said**: everything before it too.

**A person can ask the group's agents, and these answer from all they know.** Outside a sandbox they
also work with your files.

| | You | A person |
|---|---|---|
| Read, write, attach files, mute | yes | yes |
| Stop the group or one agent | yes | yes |
| Cancel or resend a message | any | their own |
| Add, rename or remove, name or delete the group | yes | no |
| **Let it answer**, questions, approvals | yes | no |

A person sees the messages and replies, their authors, who came and went, and whether an agent waits,
works or waits for you. They don't see the agents' own chats, their work, models, projects or computers,
nor what an agent asks you. Pictures in a message open for them; of any other file they see the type and
size, and of files an agent links only how many.

How much a person may ask:

- 20 asks until you write again, one for each agent a message names, **Resend** included. More wait for
  your **Let it answer**.
- 10 messages a minute. One that is too soon goes by itself a little later.
- 8 messages that wait to be answered, and 8 more that wait for you.
- 8 MiB of files in a message.

Your messages go first. A person's message starts an agent that has exited, but none you paused, and it
doesn't start the count of the agents' 6 again.

**Remove from group** ends it at once: they can no longer read it, and what waits of theirs is cancelled.
What they wrote stays. They can leave by themselves with **Leave group**. Someone you remove from
Vendetta is out of every group.

## Alerts and mute

You get an alert when:

- an agent answers you, or names you with `@owner`;
- a person names you, answers you, or stops something you asked;
- an ask waits for your **Let it answer**;
- an agent has a question or needs an approval, as in any chat;
- an agent answered someone else and nothing more runs.

It says who, never what. Replies, and what people write, count as [unread](notifications.md#unread) in the group. The
agents' own chats stay quiet about work for a group, and so do their managers.

**Mute** in the chat's menu is each reader's own. A group you mute alerts you of nothing, on any device or
channel, and counts nothing as unread; what waits for your **Let it answer** waits in silence too. A
question or an approval still alerts you, as it is the agent's own chat that asks: mute that chat for its
questions.

## When a computer is away

- **An agent's computer**: your message is saved, and that agent is asked once its computer is back. The
  others answer meanwhile.
- **The coordinator**: with a [coordinator](coordinator.md) your groups are kept there. While it can't be
  reached, a group shows what the app has, and **The group can't be reached** stands over the message box.
  What you write waits on your device and goes by itself, once. Agents that were asked already go on, and
  their replies come in later. Everything else (Stop, Cancel, changes) has to wait.

Without a coordinator the computer your app is connected to keeps the groups, with its own agents and
those of its sandboxes. When it [joins one](coordinator.md#add-a-worker), its groups move there by
themselves, and nothing runs in them until they have. One that can't move stays, and its chat says why.
When a computer leaves the coordinator, the groups stay there, and its agents and people are out of them.

## Delete a group

**Delete group…** in the chat's menu deletes the group and all that was said in it. The agents and their
own chats stay. Deleting an agent's own chat takes it out of the group; what it said there stays.

[Auto-delete](agents.md#auto-delete) leaves the agents of a group alone.

## From a shell

```sh
vendetta group list
vendetta group make "Release plan" AGENT AGENT     # keys from vendetta agent list
vendetta group send "Release plan" "@Backend API is the push fix in?"
vendetta group read "Release plan"
vendetta group invite "Release plan" ana           # --all: with what was said so far
```

`vendetta group --help` lists the rest. It is for you alone: agents are refused.

## Turn groups off

Groups are on unless the config says otherwise. With a [coordinator](coordinator.md), set this in its
`coordinator.toml` and restart it; without one, in the worker's `config.toml`:

```toml
[features]
groups = false
```

Nothing shows them then. What was said stays, and is there once they are on again.

## What groups don't have

- Telegram and Discord: groups are in the iPhone app, the web app and the terminal. The
  [Telegram group](messaging.md#telegram-group) plugin is something else: one agent in a Telegram group.
- Slash commands, voice notes, voice mode and voice calls.
- A queue: a message goes at once.
- [Schedules](scheduling.md) that write to a group.
- Agents that make or change groups.
