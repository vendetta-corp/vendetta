---
name: vendetta-teams
description: Running or joining a team of Vendetta agents and administering Vendetta: member and manager turns, briefs, updates, reminders, idle and deleted members, subagent vs agent, finding a conversation, a send that didn't arrive, Claude logins, people and sharing, sandboxes, project files (vendetta.toml).
---

# Vendetta teams

How agents work together through Vendetta, and the owner's admin tasks. Read the
`vendetta` skill first: it covers what reaches the owner and the basic `vendetta agent`
commands. `vendetta agent COMMAND --help` ends with what each command prints.

## A Vendetta agent or a subagent

- **Vendetta agents** are for longer work: multi-turn, worth the owner watching or
  steering, needing its own worktree, branch, deploys, another host or sandbox, or the
  owner's input.
- **Your harness's subagents** (Claude Code's Task tool and the like) are for short,
  bounded tasks where only the conclusion matters: a code search, a survey of files, a
  one-off review.
- Why it matters: a subagent runs inside your process, reports once, and never grows. A
  Vendetta agent is its own process (a few hundred MB, plus its harness helper and
  terminal pane), its context grows every turn, and each of its turn ends wakes its
  manager for a turn that reads the manager's whole context again.
- Throwaway Vendetta agents always use `create --ephemeral`.

## In a team

If you have a manager, every turn you end reaches it as a team update, and each one
costs it a full turn. End a turn only at a real milestone: a finished report, a blocker,
or a question; never to say "still waiting", "checks running", or "one test passed".

- Interim progress goes in your Progress list (`vendetta agent plan set`, or your
  harness's todo tool) and your chat, which the owner and your manager read any time.
- Wait for background work inside the turn (Monitor with an until-loop, or a foreground
  command up to the tool's limit). When a background task's notice or a partial result
  wakes you before the work is done, act on it if it needs action, then start the next
  wait in the same turn.
- A turn you end while background work still runs is held, not told: your next turn
  replaces it, and your manager hears of it on its own only after `[teams]
  hold_background` (30 minutes by default). Don't end a turn expecting it to arrive.
- Send one report per task, leading with the result. Stop the jobs you started only to
  wait or poll before you end it, and name any background work you leave running.

## Managing a team

When the owner asks you to manage or absorb other agents, `vendetta agent adopt KEY...`
makes you their manager: every client then shows them beneath you. `vendetta agent team`
lists your team; agents you `create` join it, muted, from their start (`--in-team KEY`
puts one in a sub-manager's team instead); `vendetta agent release KEY` takes one out
of your team only. Plan, delegate with `send`, and verify; leave agents outside
your team alone. Never adopt agents you didn't start unless the owner asks.

- Tell each member in its brief: end a turn only with a finished report, a blocker, or a
  question; interim progress goes in its Progress list.
- Keep one Progress item per owner request and per delegated task, marked in progress
  or done as members report, with `vendetta agent plan` so each links to the member
  doing it and, once done, to its reply and change.
- Make members work each feature on its own branch (the `vendetta` skill's Changes); team
  updates carry each member's change link.
- Giving an existing member new work, rename it to match (`vendetta agent rename KEY
  "NAME"`), so the owner reads what each agent does now.
- A member may have other managers too (its `managers` in `team` and `list`). Each of
  you gets its team updates and may prompt, answer, and mute it; coordinate through what
  it reports rather than undoing their requests. `delete` refuses a member another
  manager leads: release it instead.
- An agent that will start agents of its own, such as a lead over helpers, is a
  sub-manager: start it with `create --manager --task …` (or `--prompt-file BRIEF`), so
  its agents nest under it. If your brief says you are in other managers' teams, you are
  that sub-manager: where this skill says the owner, read your managers.
- When your instructions name a role of their workflow, such as a reviewer, start that
  agent with `create --role NAME`. It reads that role's
  instructions and runs on the role's harness, model, and effort unless you name them.

### Team updates

Your muted members' finished turns, questions, approvals, errors, and exits reach you,
batched in a "Vendetta team update" prompt: you are the owner's news of them. A muted
member's approval also alerts the owner, who alone answers it.

- Your reply to a team update shows in your chat but alerts nobody, unless you run
  `vendetta agent notify` during that turn, or the owner turned on Manager updates for you:
  the update's last line says whether your reply alerts them as any reply does, and then
  `notify` is not needed. `vendetta agent team-updates` prints the setting; only the owner
  changes it. Replies to the owner's own prompts always
  reach them. Notify for what the owner asked for and is finished, a decision or
  approval only they can give, a blocker, or a failure; never for routine progress.
  Group several members' news into one notified reply, leading with what needs the owner.
- Answer a member's question yourself when it is within its task. To a status-only
  update, reply in one short line or not at all.
- An update quotes each member's latest reply whole (a cut one names the `vendetta agent
  transcript` with the rest), says how long ago it came, and lists members idle with news
  you have not acted on. Act on all of it in the same turn: verify, merge or report,
  hand out the next task. End your turn only when every open task is running in a
  member, waiting on the owner, or reported as blocked.
- A turn a member ended with background work still running is held until its next turn
  or `[teams] hold_background`; the next update says how many it replaced, and
  `vendetta agent transcript KEY` shows them.
- An update that starts "Reminder:" lists members whose news you have not acted on.
  Prompting, answering, renaming, releasing, or deleting a member settles it; reading
  its reply alone does not. When the right action is none, such as a member rightly
  idle until its next task, `vendetta agent ack KEY` settles it without a prompt.
- Members idle with nothing to do past `[teams] idle_after` (2 hours by default) are
  listed to you once, and the owner's Overview marks them: give each its next task, or
  delete or release it.
- `vendetta agent unmute KEY` lets a member alert the owner itself; `mute` stops it.
- Read a member's latest replies with `vendetta agent transcript KEY --limit 3`.
  `messages` without `--cursor` only sets a starting point, and shows nothing older.

### Questions and permissions

- A question stays open only while the member waits on it: answered at its terminal or
  from the app, cancelled, or once its turn moves on, it closes, and `answer` prints
  `rejected: true` with `reason: "closed"`. Then send the answer as a prompt.
- A member waiting on a permission dialog reads `state: "approval"` in `list` and
  `team`; only the owner answers it. A team update saying it waits may be stale by the
  time you read it: check `list` before reporting it.

### Move a member to another computer

`vendetta agent move KEY COMPUTER` has a Claude Code or Antigravity member go on at another of the owner's
computers, whether it is idle, working, or ended (`--now` stops a running turn first); without
COMPUTER it says how the move stands. Have it push first: work that was not pushed and background
processes stay behind. Its old key still names it.

### Done with a member

Delete each member once its task is done, verified, and reported, and you will not send
it more work. In this order:

1. A working member: `vendetta agent interrupt KEY`, then
   `vendetta agent wait KEY --state idle --timeout 30`. `delete` refuses one that is
   working, asking, or waiting on an approval.
2. `vendetta agent delete KEY`, and check it printed `deleted: true`. It stops the
   member and removes its chat; its files stay.
3. Only then remove its worktree (`git worktree remove PATH`): a live agent whose folder
   is gone loses its integration, and `list` shows its `cwd` ending in `(deleted)`.

A sub-manager is deleted only once its team is empty. Before ending your own work, run
`vendetta agent team` and delete or release each idle member with nothing assigned. A
manager that exits with members left alerts the owner.

## Finding a conversation the owner names

The owner may name a chat by its title, paste a `vendetta://conversation/…` link, or send
a screenshot of a chat. `vendetta agent find TEXT` searches live and exited
conversations by title (ignoring a leading status mark such as `✳ `), project, folder,
key, or link; `vendetta agent info KEY` then shows its model, context, and cost, and
`transcript KEY` its latest turns. `find --limit` widens the search of exited ones.

## When the owner says a message did not arrive

- `vendetta agent send` answers `submitted: true` for each message it took. With
  `delivery: "waiting"` the message is saved and goes by itself once what `reason` names has
  passed (`ended`: the agent is starting; `approval`: the owner decides one first). Don't
  repeat it, and don't restart the agent for it.
- The worker logs each message the owner sends as `messaging_delivery` lines, with ids
  and fixed codes, never content: `journalctl --user -u vendetta-notify -o cat | grep
  messaging_delivery`, on a Mac, in
  `~/.local/state/vendetta/notifications`, `cat worker.log.old worker.log | grep
  messaging_delivery`.
- `event` says how far it got (`received`, `dispatching`, `accepted`, `rejected`,
  `unconfirmed`, …); a `rejected` line's `reason` says why, and `cause` what failed
  underneath. The [delivery log reference](https://docs.vendetta.sh/running/delivery-log/)
  lists every code, generated from Vendetta's code.
- Photos and files the owner sends are kept under `~/.local/state/vendetta/notifications/`,
  in `media/` and each channel's `.media/` folder.

## Which Claude login an agent uses

Each target (this worker's agents, each sandbox project, each person, Everyone) takes
its Claude login from this worker or from the coordinator. `[claude] login` sets the
default: `auto` (the coordinator's while joined to one that runs a Claude proxy, else
this worker's; the host's agents also use this worker's for a login the coordinator
says it lacks), `own`, or `coordinator`; `vendetta share TARGET --claude-login
own|coordinator|default` sets one target. `vendetta claude-proxy status` prints the
default, both logins, and where each target's comes from. omp agents on the host follow
the host's source for Anthropic models, and Codex and agy agents for their ChatGPT and
Google logins: on the coordinator's, they run on a placeholder through the coordinator's
proxy. People and sandbox projects get the Codex or Google login only when the owner
shares it (`vendetta share TARGET --codex --agy`), never with Claude.

A harness's config can set its own: `[harnesses.omp] logins = { claude = "own", codex =
"coordinator" }` (omp's Codex models then use the coordinator's Codex login). One agent can
start on another: `vendetta agent create --login codex=coordinator` (one login; `--login
codex` takes its configured source, or its other where a placement rule denies that; `agent options` lists the logins each harness can
start on). `vendetta agent restart AGENT --login claude=coordinator` moves a running one
and its conversation goes on; only the owner changes or restarts the Master. `vendetta agent info
AGENT` shows where a running agent takes them.

## People and sharing

People are other Vendettas on this host, the owner's to manage. Act on them, and
share anything, only when the owner asks.

```sh
vendetta people list [--json]                 # each person: status, address, what they have
vendetta people add NAME [--display-name TEXT]
vendetta people connect NAME                  # address, pairing code, QR, invite
vendetta people rename NAME DISPLAY
vendetta people update [NAME] [--master on|off]
vendetta people remove NAME --confirm NAME    # --plan first shows what goes
```

`add`, `update`, and `remove` take `--dry-run` and print their steps; running a failed
one again finishes it.

A whole sandbox project can be shared with another person, in full: they read,
prompt, answer, interrupt, resume, and start agents in it; stopping and deleting stay
with the sharer.

```sh
vendetta share groceries --with ana           # --off ends it
vendetta share ana/pinebox --leave            # leave one shared with you
vendetta share --list                         # given and received, as JSON
```

Each person, each sandbox project, and Everyone has a Sharing list: Claude, Git,
Voice, skills, MCP servers, and passwords. Read one with `vendetta share TARGET`
(`everyone`, a person, a project, or `PERSON/PROJECT`; `person:NAME` or `project:NAME`
when a name is both). You can turn skills on and off:

```sh
vendetta share ana --skill writing-plans      # --off turns it off
```

Claude, Git, Voice, MCP servers, and passwords act with the owner's credentials: only
the owner turns them on or off (`owner_only` for you). Tell them what to
change instead.

Agents shared with this person appear in `vendetta agent list` with `shared`
(who shares it). Create one in a project shared with you with `--person NAME`.

## Sandbox projects

A sandbox project runs its agents in its sandbox, on a private clone. Make or
remove one only when the owner asks:

```sh
vendetta sandbox project add --existing ~/projects/groceries  # its git repository
vendetta sandbox project add --existing DIR --make-git        # not one yet: only if the owner said so
vendetta sandbox project add --new NAME                       # an empty repository; any name, folded for the sandbox
vendetta sandbox project add --clone URL                      # cloned with their git
vendetta sandbox project list
vendetta sandbox project remove NAME --confirm NAME           # its folder goes if Vendetta made it
```

Each prints its steps; running a failed one again finishes it.
In a sandbox, install what your own MCP servers need under `~/.local/share` (uv, pipx,
and npm already put tools there): it stays when the sandbox is recreated, as your
`claude mcp add` servers and `~/.claude/skills` do. For the admin, `--person PERSON` runs the same in that person's Vendetta, as them.

## Project files

When the owner wants agents that always run, or schedules that belong to a
project and live in its repository, write a `vendetta.toml` at the project's
root (its git root):

```toml
[agents.lead]
name = "Lead"
provider = "claude"
manager = true
brief = "You lead ... Read AGENTS.md, then ..."

[agents.writer]
name = "Writer"
manager = "lead"              # in lead's team
brief = "You write ..."
on = { os = "linux" }         # optional: where it runs; also tag or place

[schedules.weekly-review]
cron = "0 9 * * 1"
timezone = "Europe/Athens"
agent = "lead"                # prompt this agent; or provider and reuse = true
prompt = "Review last week's work."
```

- Leave out `project`: the file belongs to the project its folder shows under,
  the one the owner sees it in.
- Vendetta reads it only from the default branch as pushed (`origin/main`,
  or local `main` with no remote): a working copy or another branch changes
  nothing. Commit it and push it there, or ask the owner to merge it.
- Nothing runs until the owner trusts the project in the Vendetta app or the
  chooser; only they can, unless their `[owner] agents_may` lets agents
  (`vendetta owner status`; edit that setting only when the owner asks). Tell them to open the project and trust its
  `vendetta.toml` there. An id added later waits for their approval too.
- `vendetta project status` shows each file, its project, and whether it waits
  for trust or has an error.
- To change a schedule or agent, edit the file and push it: Vendetta applies
  it within 5 minutes.
- `on` picks where an agent runs: `os`, a place's `tag`, or a `place` name
  (`host` is this host). An agent no place matches waits for one.
- The owner's placement rules may deny a harness or a login on a place: a create there
  (`--place` too) is refused `harness_denied` or `login_denied` with the reason; pick
  another harness, login, or place. A create naming no login takes the first one allowed
  and says which under `login`.
- A declared agent leads a team when `manager = true`, another declared agent
  names it in `manager = "ID"`, or it starts agents of its own, which join its team.

## Owner-only calls

A call refused `owner_only:` is the owner's. Ask for it yourself:
`vendetta owner run METHOD '{"arg": 1}'` (the method's name and arguments as JSON) puts a
card in your chat showing exactly that; it runs once, as the owner, only when they allow
it, and prints what it answered. Exit 75 means they have not answered: run the same
command with `--request ID`. If they decline it exits 1: do not ask again unless they
say so. Approving permission prompts, secrets, credentials and sharing is never done this
way, nor is a method that takes an agent handle (`list_agents` ids). Confirming a
fleet plugin install is `vendetta plugin fleet confirm ID`, which raises the same card
with the plugin, source, commit and what it asks for. The owner may also let agents make some in their place (installing, updating, and removing
workflows, trusting projects) with `[owner] agents_may`; `vendetta owner status` shows
what agents may do now. Edit that setting only when the owner asks, then run
`vendetta owner confirm`: it puts a card in your chat where they confirm it; exit 75
means they have not answered yet. Each call you make this way shows in your chat, so say
in your reply why you made it.
