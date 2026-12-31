# Managed agents

Agents Vendetta starts run in native panes inside one pinned **Agents** tab (window 0)
per project, on your tmux server. Agents you start by hand stay where they are and are
listed within 2 seconds. The chooser, `vendetta agent create`, schedules, messaging, the
apps, and the Master all use the same launcher, unless you ask for a
[terminal window](chooser.md#without-a-terminal) instead. Several agents can share one chat with you:
[Group chats](groups.md).

- **`n`** in the chooser opens a form seeded with the selected project and folder, and
  the `[harnesses] default` provider: an omp or Claude profile, a model and effort
  (←/→ cycles the provider's suggestions, or type any), the
  [place](projects.md#starting-an-agent) it runs, and — when the chosen harness on the
  chosen computer supports it, outside a sandbox — **Regular** (in a terminal
  you can open) or **Headless** (Claude Code and Antigravity: without a terminal, lighter,
  and all in the apps; the web and iPhone apps offer the same choice). Codex, omp, Claude Code, OpenCode,
  and Antigravity can be launched.
- **`N`** creates an ordinary tmux session (a name and an existing folder) without an
  agent.
- **Enter** on an agent selects and zooms its pane; scrollback and copy-mode work as
  usual. **Alt+z** shows the tab's agents side by side, and again zooms the one in focus.
- Every agent shows its conversation's title: in tmux its pane's, or the one its harness
  saved where the pane has none; elsewhere, such as a plain terminal tab, the saved one.
  Until it has one, it shows its folder's name; a name you give it always wins.
- Codex terminals can share one background server that runs their conversations. A
  terminal then shows the conversation its title names. While that is not certain it reads
  unknown, with no conversation, and takes no message from the apps:
  - in a side chat (`/side`) or a sub-agent's view;
  - while another open conversation has the same name, as after `/fork` until you `/rename`
    either;
  - in a conversation another terminal opened, until the line under the composer names it
    too: `/statusline` must keep the conversation's name;
  - while several are open and `/title` leaves out the conversation's name, or Vendetta
    cannot read the terminal's title: outside tmux and Kitty, or renamed in Kitty.
- A message goes to its conversation through the server, even as the terminal switches to
  another, and so do `/compact`, `/review INSTRUCTIONS`, `/rename NAME`, `/stop` and `!`
  lines; the first two only between turns. Other commands are typed, as is a message while
  the conversation compacts or reviews, which Codex holds until that ends. Nothing is typed
  while a question, a menu or your own half-written message holds the terminal, and one
  that opens meanwhile leaves the text unsent there; the reply says so.
- Stopping, restarting or deleting such an agent ends its turn in the server too, unless
  another terminal has the conversation open, or may be switching to it; the reply says
  when work goes on.
- Background launches never take your focus. A missing project session is created.
- Closing the Agents tab or its session ends its agents. The tab closes itself when its
  last agent exits.

From a shell, `vendetta agent create` does the same:

```sh
vendetta agent create --project api --provider claude --model opus --effort high \
  --prompt "Fix the failing login test"
vendetta agent create --name "Trip to Athens" --prompt "Find trains on Friday"  # a chat in Chats
vendetta agent options   # each provider's models, efforts, and logins, the places, what placement rules deny (`denied`), and the login a start naming none moves to (`placement_notes`)
```

A `--prompt` is sent once the agent takes input; `create` waits for that up to 30
seconds and holds the prompt meanwhile. In the apps, the first message waits in the new
chat the same way. `--place` picks where it runs, `--ephemeral` makes it
[ephemeral](#ephemeral-chats), `--headless` starts it headless (without a terminal; Claude
Code and Antigravity 1.6.3 or newer), `--regular` starts it regular (in a terminal, overriding any
headless default), and `--placement terminal` opens it in a new terminal window.

Claude Code agents Vendetta launches skip the workspace trust prompt for their git root,
or their folder outside a repository; Vendetta records Claude's own
`hasTrustDialogAccepted` setting before launch. On a host where Claude never ran, it
also marks Claude's first-run setup done. Claude started by hand still asks.

## Launch arguments

Agents Vendetta starts ask for approval as their provider normally does, and Codex's
sandbox stays on. Agents in a [sandbox](sandboxes.md) run without approval prompts: the
sandbox is their boundary. Configure each harness:

```toml
[harnesses]
default = "claude"   # preselected for new agents; unset: the first launchable harness that would start (in a sandbox, one it has a login for)

[harnesses.claude]
args = []
# headless = true               # start new agents headless (without a terminal) by default; [harnesses.agy] takes it too
# command = ["claude1"]         # the program this host runs; unset: claude on PATH
# models = ["opus", "sonnet"]   # offered at creation; any other may be typed
# env = { NAME = "value" }      # only for the launched process
```

`args` and `env` are the harness's own flags and variables, passed as written. Every agent
of that harness Vendetta starts on this host gets them: new, resumed, or restarted, from the
chooser, the apps, or `vendetta agent create`, by a schedule or a project file, and the
Master, whose own `[master.start] arguments` come after them. A running agent takes a change
at its next restart. Sandboxes and people's agents never take them. To give them to all your
workers, [share them from the coordinator](coordinator.md#confirmed-shared-settings).

**A harness missing from New agent.** The worker looks for its program on its own `PATH`,
which launchd and systemd may keep shorter than your shell's. `vendetta status` names each
program the worker does not find, and exits 1. That includes a harness you never installed
but turned on with a `[plugins.harness-ID]` table: turn it off with
`vendetta plugin disable harness-ID`. For one you have, give its full path,
or a script's that ends in `exec PROGRAM "$@"`:

```toml
[harnesses.codex]
command = ["/Users/ana/.npm-global/bin/codex"]
```

To have a provider's agents run without asking (YOLO), give it these. Tools are then
approved automatically, and Codex runs without its sandbox: use it only in projects you
trust.

```toml
[harnesses.claude]
args = ["--dangerously-skip-permissions"]
env = { CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS = "1" }   # removals too, see below
[harnesses.codex]
args = ["--dangerously-bypass-approvals-and-sandbox"]
[harnesses.omp]
args = ["--approval-mode=yolo"]
[harnesses.opencode]
args = ["--auto"]
[harnesses.agy]
args = ["--dangerously-skip-permissions"]
```

**Claude's removal prompts.** Even with `--dangerously-skip-permissions`, Claude asks before
an `rm` that could take your home, a project, or a folder it can't work out, such as
`rm -rf "$DIR"/*`. In the main conversation it denies the command itself after two minutes;
a background subagent's prompt waits for you. The variable above turns these prompts off,
for subagents too. You give up two things:

- The last check before a destructive delete: a mistaken `rm -rf ~` then runs.
- Claude in Chrome's checks. If your account has it, an agent can act on any site in any
  Chrome connected to that account, logged in as you, without asking.

Claude ignores the variable while its settings have a deny or ask rule for Bash, Edit, or
Read, or a `PermissionRequest` hook. What else stops it is in
[Claude's docs](https://code.claude.com/docs/en/permission-modes#turn-off-the-critical-path-removal-prompt-in-bypasspermissions-mode).
In a terminal, Claude goes on ignoring it until it restarts, and its startup message says
whether it is on.

Headless, Claude itself always ignores the variable, so Vendetta answers these prompts for you.
It leaves them to you in the cases above, with `--disallowedTools` in `args` for Bash, Monitor,
Read, Edit, Write or a pattern (other tools change nothing), with any
[mod](https://code.claude.com/docs/en/plugins/mods/overview) loaded besides Claude's own, and
whenever Claude doesn't say why it asks, what its settings are, or what it loaded.
Everything else Claude asks still reaches you.

- A model or effort picked for an agent stands in for the one in `args`.
- A running agent takes a change of `args`, `env`, or `command` when it next restarts or
  resumes: `vendetta agent restart KEY` once it is idle ([Restart](#restart)). Its
  conversation, profile, model, and effort stay. The Master takes it at its next start:
  exit it in its terminal, then `vendetta master-start`.
- Efforts are Claude's `low` to `max`, Codex's `minimal` to `xhigh`, and omp's `off` to
  `max`; OpenCode takes none.
- `models` replaces the models offered at creation and in a chat's model switch. Unset,
  Claude offers the newest model of each family on the login its agents start on (this
  host's own, as its `/model` picker lists them, or the coordinator's), Codex what its
  `/model` lists, omp the models it can run on its logins, and OpenCode none: a launch on a model is
  refused, as its terminal takes none.
  Claude's, Codex's and omp's lists are renewed when something asks for them and they are an
  hour old, without using a model: that ask gets the list as it was, and one after the renewal
  the new list. omp's renewal also runs the `!command`s its `models.yml` takes keys from. The
  chooser asks every few seconds. The iPhone app and the web app ask each time you open a
  new chat, and again when they reconnect, so after a quiet spell a new model may show only
  the second time. Codex's list waits while its login is within an hour of its expiry, until
  Codex refreshes it. Offline, the last lists stay. Any model may be typed.
- `command` is the program this host runs for the harness, then any arguments that lead
  every launch. A name is found on `PATH`. Launches, schedules, project agents, team
  members, and the Master use it. A harness whose program is missing is not offered.
- Each harness is a plugin that ships with Vendetta; `[plugins.harness-NAME] enabled =
  false` turns one off.
- Apart from the workspace trust above, provider safety checks and approvals still need
  you; Vendetta never answers them. A file you attach for a Claude without a terminal needs
  none: that agent may read it.

## Claude Code

Claude's Vendetta Mod reports its state, takes prompts and slash commands through
Claude's own APIs, and bridges its questions and permission dialogs.

- **Prompts.** A prompt sent mid-turn shows above Claude's prompt, marked sent from
  Vendetta, and joins the next tool result as a typed one does, or runs next if the turn
  ends first. A slash command runs as if typed; one sent mid-turn runs once the turn
  ends. Only the first that waits shows there; one sent after a slash command goes once
  that has ended. A command Claude doesn't know is refused.
- **Approvals.** Each permission dialog reaches the iPhone and web apps and the chooser as
  a card with **Allow once** and **Deny**; a subagent's names the subagent. Several open at
  once are answered one by one, in any order. One that only the terminal can answer says so
  and has no buttons. A [plan](apps.md#questions-and-approvals) shows whole, with **Approve**
  and **Reject**. What you send while a dialog is open waits until its call is done.
- **Titles.** A session started by a Vendetta prompt is titled at once with a short
  Haiku title, as is the first prompt after `/clear`, and a `/goal` session from its
  goal. A manager is titled from your request. A session started with `--name`, or
  already titled, keeps its name.
- **Retries.** A turn that ends on a temporary API error (a dropped connection, an
  overload) is continued after 5 s, 30 s, and 2 min: Claude Code's, and Antigravity's
  without a terminal.
- **Background work.** A turn that ends while its subagents, background tasks, or
  background commands run reads running until they end; the apps say "Background ·
  2 jobs · 12m". You hear it finished only then; its manager hears at once. In Claude
  Code and omp, a background command that listens on a TCP port for 5 s is a server and
  leaves the agent ready.

## Restart

**Ctrl+r** in the chooser, **Restart agent** in a chat's menu, or `vendetta agent restart KEY`
stops the agent and resumes its conversation on the harness build a launch starts now,
in its project. Messages it still held are sent again once. It asks first, and again when
the agent is mid-turn or has a question or approval open (`--force` from a shell). An
agent on an older build reads "Claude 2.1.330 · update available" in the chooser and the
apps. The agent keeps its chat, team, and project.

For a Claude Code or Antigravity agent (and not the Master, a sandbox, a shared chat, or a
declared agent), **Go on headless** or **Go on in a terminal** beside Restart in a chat's
menu — or **H** in the chooser — switches a running agent between headless and a terminal
while keeping its conversation.

**Login** in an agent's details, `l` in **Usage & context** in the chooser, or `--login
claude=coordinator` from a shell restarts it on [another login](coordinator.md). Only you can restart the Master, not another agent.

```toml
[harnesses]
restart_stale_when_idle = true   # restart one on an older build once idle for 10 minutes
```

A Claude agent whose state Vendetta has lost for two minutes is restarted by the worker, with a
note in its chat, once its last turn is over, its background work has ended, and its prompt is
empty; at most once in 30 minutes. Messages wait meanwhile. One you started by hand in a terminal
is left alone: a note in its chat says so, and **Restart agent** brings it back.

Claude Code loads an update of Vendetta's Mod by itself. A session that still runs an earlier
version is not restarted: a note in its chat says so once, and **Restart agent** loads the new one.

## A folder that moved

A Claude Code conversation goes on in the folder it began in. After you renamed or moved that
folder, say where it is now:

```sh
vendetta agent resume KEY --cwd ~/projects/new-name
```

A relative path or `~` counts where you type it, also for a chat on another computer.

The whole conversation goes on there, in the same transcript, and so does every later resume:
yours, a message to it, a schedule, or the one after an idle stop. Only you can do this, not an
agent, and not for one a `vendetta.toml` declares, which runs where that file says.

## On another computer

A Claude Code or Antigravity conversation can go on at another of your computers on the same
[coordinator](coordinator.md), whether its agent ended or is still running:

```sh
vendetta agent move KEY studio         # the computer's name
vendetta agent move KEY studio --now   # stop a running turn first
vendetta agent move KEY                # how it stands
```

An idle agent is ended by its worker and goes on at the other computer in one step. One in a
turn, asking a question, waiting on an approval, or running background work takes the move and
waits until that ends (`--now` stops it first). It goes on from the coordinator's copy, so the
computer it leaves may be off if its agent ended; what the copy lacks is said first. The other
computer must be on: it is asked whether it can take the conversation before anything is stopped,
and if it can't, the agent runs on where it is. A move that gets stuck later sends you an alert.
There it runs in the folder it had before, else its project's checkout, cloned if there is none,
else a new folder in Chats. The agent starts and is told where it is.

- Its name, team, mute, pin, schedules, model and effort go along. Other launch options stay,
  and its agent is told so.
- Links and keys of before open it at the new place, and lists show it there alone.
- A message sent while it waits or moves waits, and is given at the new place. What is queued
  with "After this turn" goes along in its order, paused if it was; a "Not confirmed" one
  stays. A schedule of it due meanwhile waits too.
- Work that was not pushed and what runs in the background stay behind.
- Moving it to the computer it is leaving gives the move up; while waiting, the agent keeps
  running as if nothing had been.
- Deleting it deletes what is left of it at the other computers too, once they are on.

An Antigravity chat needs an `agy` there that is no older than the one it is from. Its copy is a minute behind a running agent.

An agent may move only members of its own team, and none you keep. The Master, and an agent a
`vendetta.toml` declares, stay where they are.

## Usage limits

An agent whose turn ended on its provider's usage limit reads *limited*, with when the
limit resets where its harness knows (Claude's and Codex's plan windows; omp's from its
usage reports, for the providers omp reads usage of), and turns idle once that time has passed. You get one alert when it happens.

```toml
[harnesses]
resume_after_limit = true   # prompt it to continue a minute after the reset, once
```

## Login expired

A Claude agent whose login was refused reads *Login expired*. When another session has
renewed the shared login since it started, the worker restarts it once and sends the
refused message again, with a note in its chat; otherwise sign in with `/login`. One you started
by hand in a terminal is yours to restart: a note in its chat says so.

## Waiting for the organization policy

Claude holds its Mod's reports until it has loaded your organization's policy, which a
sandboxed Claude fetches through the Claude proxy each time it starts. Meanwhile the agent
reads unknown with *Waiting for Claude's organization policy*. If that lasts more than a
minute, check the proxy and the coordinator.

## Idle timeout

The worker stops managed omp, Codex, and Claude conversations bound to Telegram or the
app after **six hours without activity**:

```toml
[plugins.telegram.idle_timeout]   # and the same in [plugins.app]
enabled = true
timeout_secs = 21600
```

It stops only managed agents with a saved transcript that are idle with no question or
approval. It never stops the Master, agents you started by hand, agents running or in an
unknown state, or declared agents, which follow their file's `idle_stop`
([Project file](project-file.md#stopping-while-idle)). A Claude whose Mod stopped
reporting reads unknown; once that lasted longer than the timeout, it stops if the Mod
last read it idle.

Typing in the preview or its terminal, new transcript records, clients attaching to its
pane, and unsent text in Claude's prompt count as activity. Worker restarts keep the
elapsed time. `/agents` in Telegram shows each agent's eligibility.

Stopping is silent; the conversation and its chats stay. A message there restores the
conversation and delivers the message. While a restored agent waits for approval or
readiness, up to 16 messages are held in memory; if the worker restarts first, they are
not sent, and the chat says how many to send again.

## Keeping and deleting

**Delete** stops an idle agent and removes it from Vendetta: its history entry, app chat,
Telegram topics, and Discord channels. Its messages go from Vendetta's own log; the
harness's conversation files stay. It is **x** in the
chooser, **Delete** in the apps, and `/delete` in messaging. The Master, a kept
conversation, a manager whose team has members, and an agent working or asking are
refused. A deleted conversation you resume later gets new chats; the old ones never come
back.

### Auto-delete

The worker can delete stopped conversations once they have been stopped a while:

```toml
[auto_delete]
enabled = false
after = "72h"           # 1m to 6d: 3d, 72h, 1d12h, 90m
projects = []           # regexes over project names; empty means every project
skip_projects = []      # regexes; a match is never auto-deleted
ephemeral_after = "30m" # 1m to 6d; ephemeral conversations, even with enabled = false
```

A pattern matches anywhere in the name unless anchored: `"^coach$"` is that project
alone. Auto-delete leaves kept and skipped conversations, live agents, those a message
still waits for, those a schedule reuses or targets, the Master, members of a [group chat](groups.md), a
manager whose team has members, and a member whose manager runs. `after` stays under the history's seven
days, which a pass needs to see a conversation. The worker runs a pass soon after the
setting changes, then every ten minutes. Exited rows it will delete say when ("deletes
in 2d").

```sh
vendetta agent auto-delete --dry-run   # what the next pass would delete, and why the rest stay
vendetta agent keep KEY...             # never auto-delete these; unkeep undoes it
```

**P** in the chooser and **Keep** in the apps and `/keep` in messaging do the same. A kept
conversation shows a bookmark: in the apps, after its name (on a phone, under it) on its row and in
its chat's header, where an ephemeral one shows a flame and an agent its `vendetta.toml` declares a
file with a gear.

### Ephemeral chats

An ephemeral conversation is stopped and deleted once it has been idle for
`ephemeral_after`, whether auto-delete is on or not: no turn running, no question or
approval open, and no message sent or waiting for that long. The worker checks every
minute. **Ephemeral** in New agent makes a new chat ephemeral (a switch on the
web, the flame button on iPhone), and **Make ephemeral** in a chat's menu an existing
one; `vendetta agent create --ephemeral` and
`vendetta agent ephemeral KEY` (`--off` to clear) do the same. Keeping a conversation
ends its being ephemeral, and the reverse. The Master, a manager whose team has members,
a member while a manager of it runs, a declared agent, and a schedule's conversation
never go this way.

## Commands

`vendetta agent --help` lists every command. Those for agents you run:

| Command | Does |
| --- | --- |
| `list`, `history`, `sessions` | Live agents and their keys; every conversation, exited ones too; tmux project sessions |
| `create`, `resume`, `restart` | Start, restore, or restart an agent |
| `send`, `image`, `answer`, `interrupt` | Prompt it, send images, answer its question, end its turn |
| `read`, `messages`, `transcript`, `progress`, `todos`, `info` | Its terminal, replies, running turn, Progress, model, context, and limits |
| `rename`, `close` | Name it everywhere; SIGTERM it once |
| `keep`, `unkeep`, `ephemeral`, `auto-delete --dry-run` | [Keeping and deleting](#keeping-and-deleting) |
| `mute`, `unmute` | [Muted agents](notifications.md#muted-agents) |
| `team`, `assign`, `release`, `managers`, `adopt`, `team-defaults`, `delete` | [Managers](master.md#managers) |
