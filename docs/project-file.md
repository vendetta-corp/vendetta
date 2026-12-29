# Project file

A `vendetta.toml` at a project's root declares agents that always run, or run
on demand, and schedules for that project. Vendetta reads it from the repository's
default branch, and nothing in it runs until you trust the project.

```toml
# vendetta.toml
project = "shop"              # optional: the project (tmux session) its agents open in;
                              # default: the one the folder shows under
workflows = ["careful-teams"] # optional: installed workflows for this project; see Workflows

[defaults]                    # optional: what every agent takes unless it says otherwise
idle_stop = true              # stop agents idle for 6 hours; a prompt starts them again

[team]                        # optional: defaults for agents started in a team in this project
headless = true               # start team agents headless (without a terminal) by default

[agents.lead]
name = "Lead"
provider = "claude"           # a harness Vendetta resumes; default: [harnesses] default
model = "opus"
effort = "medium"
cwd = "."                     # inside this folder; default "."
manager = true
brief = """
You lead the shop rewrite. ...
"""

[agents.backend]
name = "Backend"
manager = "lead"              # in lead's team
idle_timeout = "2h"           # stop after 2 hours idle instead of 6
brief = "You own the API ..."

[agents.ops]
idle_stop = false             # always running, whatever [defaults] says
headless = true               # headless (without a terminal); false forces regular (in a terminal)

[agents.trainer]
on = { os = "linux", tag = "gpu" }   # where it may run; see Placement

[schedules.nightly-review]
cron = "0 3 * * *"            # or at = "2026-12-01T09:00:00+02:00", or neither: run now only
timezone = "Europe/Athens"
agent = "lead"                # prompt this declared agent
prompt = "Review yesterday's merges."

[schedules.weekly-deps]
cron = "0 9 * * 1"
provider = "codex"
reuse = true                  # or new = true (the default)
cwd = "backend"
prompt = "Check for outdated dependencies."
```

## Trust

```sh
vendetta project status            # project files Vendetta found, and each agent's state
vendetta project check PATH        # whether a vendetta.toml as written checks, before you commit it
vendetta project adopt FOLDER ID AGENT   # bind declared agent ID to one already running
```

An agent already doing a declared agent's work can be adopted, before or after trusting,
so trusting starts none beside it: AGENT is its conversation or process key from
`vendetta agent list`, of the declared provider, in the folder (or its sandbox). Only you
may, from a terminal you can see. Where several workers run a file in that folder, `--at
WORKER` says which.

Trust or untrust a project, and start a paused or failed agent, from the chooser or the
Vendetta app.

In the chooser, a project's row marks its file right after its name: ⚿ waiting for
trust, ‼ invalid, ∅ missing, ⧗ items awaiting approval; the preview says why, and the
overview lists such files under what needs you. Inside the project, the file has a row
of its own, `≡ vendetta.toml` and its state, holding its schedules and the declared
agents not running at the top of their team. Left and Right fold and open it; it is
open while the file or a declared agent needs you and folded otherwise, until you fold
or open it, which the chooser remembers. Enter on it shows the folder and its worker,
its state and error, every agent and schedule it declares, and what waits for approval.
`A` on the project, its file row, or that info confirms trusting, approving, or
untrusting it with the agents and schedules it runs. Declared agents carry ≡ and their
state (‖ paused, ☾ stopped while idle, ✗ failed, ⚠ start uncertain, ⊖ superseded, ⧗ awaiting approval,
◷ waiting to start); those not running are listed beneath their declared manager, and
Enter starts a paused, idle-stopped, or failed one. File schedules are marked ≡ on the schedules
screen, which offers pause and run now but not edit or delete. (These are the text
glyphs; Nerd Font icons replace them when installed.)

Vendetta reads `vendetta.toml` from each repository's default branch as pushed: the
branch its origin names (`origin/HEAD`, else `origin/main` or `origin/master`), as last
fetched, never your working tree. A branch you are on or an edit you have not pushed
changes nothing; a push from anywhere arrives within 5 minutes, when Vendetta fetches that
branch, or at once when you push from this host. That fetch runs no credential helper: a
remote that needs a login is read as your own git last fetched it. A repository with no remote reads its
local `main` (else `master`). The project is the repository: every checkout and worktree of
it shares one file, and its agents run in its main checkout. A folder in no repository has
no file. A file that names no
`project` belongs to the project its folder shows under: a tmux session's there, else a
running agent's, else a recorded one's, else the folder's name; once its agents run,
theirs while the folder still shows under it. An untrusted file
shows as waiting for trust in the chooser, the apps, and `status`; nothing in it runs.

Trust belongs to the project, the repository by its remote, whichever checkout you
trust it from. Trusting it approves every agent and schedule its file
declares then; later edits to those apply without asking. An agent or schedule id
added afterwards waits as awaiting approval, started or scheduled only once you
approve it, and one removed and added back needs approval again: an agent in the
repository or a push cannot add work that runs unasked. Only you trust a project
or approve what it adds, from the chooser or the app; a shell, agents, the Master,
schedules, Telegram, and Discord cannot. Trusting and approving take the file's hash as
you were shown it, and are refused (`changed`) if the file changed since, and while it
does not check: fix it first. This keeps
agents from doing it by accident, not a boundary: an agent of your user can edit
Vendetta's state files, as it can anything of yours.

Untrusting stops Vendetta managing the file: its agents keep running as ordinary
agents and its schedules are removed. Trusting it again picks up the same
conversations. A project with no checkout left is untrusted by its id. At most 256
projects are trusted.

## Agents

Each `[agents.ID]` is always running unless it stops while idle (below). Vendetta
starts it the first time, with its `brief` as its first prompt, and resumes the
same conversation whenever it exits, crashes included. An agent that keeps exiting
soon after starting is marked failed and you are told; it waits for you to start it
again.

- **Stopping** a declared agent pauses it, whoever stops it and from whichever computer
  or sandbox: it is not restarted until you or an agent start it again. The apps' idle
  timeouts cannot stop one.
- **Deleting** its conversation pauses it too; its next start is a fresh
  conversation with its brief. Auto-delete never deletes one.
- **`name`** is its name everywhere; rename it in the file, as clients refuse to.
- **`model`** and **`effort`** apply from its next start or resume. A member without
  them takes its manager's team choices, else its workflows' `[team]`.
- **`headless`** (`true` or `false`) starts the declared agent headless (without a terminal)
  or regular (in a terminal), overriding `[team]` and `[harnesses.PROVIDER] headless`.
  Refused on managers and on harnesses that cannot run headless. `[team]` takes `headless`
  too as the default for agents started in a team in this project, under any workflow
  scoped to the project and over `[harnesses.PROVIDER] headless`.
- **`provider`** or **`cwd`** changed, or the agent removed from the file: the
  running conversation is left running as an ordinary agent, marked superseded, and
  a changed agent starts fresh.
- **`/exit`** or Ctrl+D in the agent's terminal reads as an exit: Vendetta resumes
  it. To stop one, stop it from Vendetta, which pauses it.
- **`manager = true`** starts it as a manager, with `brief` as its request.
  **`manager = "ID"`** puts it in that declared agent's team, muted, as agents a
  manager starts are. Teams nest: a manager can be in another manager's team. The file
  names one manager; managers added from a client stay alongside it, and changing or
  removing `manager` takes it out of only the declared one's team.

### Stopping while idle

`idle_stop = true` lets an agent stop once it has been idle for 6 hours;
`idle_timeout = "2h"` sets another time (`90m`, `1d12h`, `30s`) and turns it on.
`[defaults]` takes the same two keys for every agent in the file; an agent's own
`idle_stop` or `idle_timeout` wins. Off unless set.

- Its idle time counts once it has run for that long: one just started or woken, by a
  schedule, a prompt, or a team update, gets its prompt before it can stop again.

- It stops only when it is safe to: idle, no question or approval open, no prompt
  waiting, its terminal untouched and its transcript saved for that whole time, as
  the apps' idle timeout judges it. A manager also waits while any member of its
  team is working. A Claude whose Vendetta Mod stopped reporting reads unknown; it
  stops once that has lasted the timeout if the Mod last read it idle with no question.
- Stopped this way it shows as stopped while idle (☾ in the chooser), not paused
  or failed. Vendetta does not restart it on its own.
- It starts again, resuming the same conversation, when something needs it: a
  prompt from the app, Telegram, Discord, or `vendetta agent send`; a schedule
  with its `agent`; a member of its team or its manager sending to it; or a team
  update for it as a manager. Prompts sent while it starts wait as they do for any
  resumed conversation, and a team update is given once it takes input. Start from
  the chooser or the app starts it too.
- Stopping it from the chooser or the app still pauses it: nothing starts it until
  you do.
- The idle time counts from the worker's start: a worker restart begins it again.
- Agents in sandbox projects keep running: `idle_stop` is ignored there.

## Placement

An agent runs on one place its project has a checkout on: this host, or, for a
[sandbox](sandboxes.md) project, its sandbox. With no `on`, that is the
project's default place (its sandbox for a sandbox project, else this host). `on`
picks a place by `os` (`linux` or `macos`), `tag` (one of the place's
[tags](projects.md#places)), or `place` (a name, `host` for this host); every key
given must match, and one of the matching places is picked at random.

With a [coordinator](coordinator.md), the places include each linked worker with a
checkout of the project, by its name (`place = "studio"`), and its sandboxes as
`studio/NAME`; a worker's own places answer to those names too. One worker runs the file, whichever worker its agents land on, and
starts them there through the coordinator.

The pick sticks: the agent keeps its place, conversation, and checkout across restarts
until that place is gone or a changed `on` no longer matches it. Then it is placed again
and starts a fresh conversation there; the old one runs on unmanaged. While no place
matches, it waits for a place (`waiting_place` in `vendetta project status`, with what
it asks), you are told once, and it starts once one matches.

[Placement rules](configuration.md#placement) apply too: a place where the agent's harness
is denied is not one of its matches. An agent whose place becomes denied is placed again, as
for a changed `on`; while every place denies its harness it waits for a place, with the
rule's reason.

## Sandbox projects

A [sandbox project](sandboxes.md)'s file is its repository's, on this host, from its
default branch as above: what its agents change in the sandbox's clone counts once it is
there. It is trusted from the chooser or the app as any other, and what it declares runs
in the sandbox, not in a checkout here:

- Its agents start, resume, and restart in the sandbox, and its teams are the
  sandbox's. A `project` naming anything else is ignored, which `status` notes: the
  same file may serve a host checkout.
- A stopped or unreachable sandbox's agents wait for it: nothing starts the sandbox,
  and nothing in it counts as exited until it runs again.
- Its agents are kept from the sandbox's other agents as the host keeps them: the
  host tells the sandbox which they are, and its worker refuses renaming or deleting
  one. Inside a sandbox this keeps them from accidents only: anything there can act as
  its worker.
- An agent whose conversation is gone from the sandbox fails (`conversation_gone`);
  starting it again starts a fresh one with its brief.
- `model` and `effort` apply when an agent starts fresh, not when it resumes.
- Shared with another person, every change to an agent or schedule waits for your
  approval, as an added one does: it shows as awaiting approval and runs on as you last
  approved it until you approve the change.
- A person's sandbox projects work the same for that person: their app or chooser
  trusts and approves, as their owner; the admin is not asked. Nothing runs on the host.

## Schedules

Each `[schedules.ID]` is a schedule like any other, kept in step with the file:
added, changed, and removed as you edit it. The chooser and apps show them
read-only; you can pause one, run it now, and acknowledge an uncertain run. A pause
stays in Vendetta, not the file. To change one, edit the file.

- Timing: `cron` (with `timezone`), `at`, or neither (run now and webhooks only).
- `agent = "ID"` prompts that declared agent while it runs, and starts one stopped
  while idle first; a run while it is paused, failed, or starting fails and is not
  retried.
- `quiet = true`, with `agent`: the turn a run starts alerts nobody unless the agent
  flags its reply (`vendetta agent notify`), as a team update's turn; for a schedule a
  webhook runs often, such as a manager routing pull request events.
- Otherwise `provider`, `cwd`, `headless` (`true` for headless without a terminal, `false`
  for regular in a terminal; absent takes `[harnesses.PROVIDER] headless`), and `new = true`
  (default) or `reuse = true`, as `vendetta schedule add` takes them.

## Workflows

`workflows` names [workflows](workflows.md) installed in your config, by name, at most 16.
They apply to the project's agents beside those your config scopes there, once you trust
the file; a name added after you trusted it waits for your approval, as an added agent
does, and one taken out stops applying. Your config still decides: a workflow you turned
off or whose `skip_projects` lists the project stays off. A name you have not installed
is shown in the file's note and applies nothing. With a [coordinator](coordinator.md), the names
reach the project's agents on every linked worker, each applying those it has installed.
A workflow may also [start agents and keep schedules](workflows.md#agents-and-schedules)
in the project, as `NAME.ID`, once you trust the file.

## Errors

A file that does not parse or check changes nothing: running agents and schedules
stay as they were, and the chooser, apps, and `status` show why. Neither does a file
that is gone or empty on the default branch: it shows as missing, and what it declared
runs on. To stop managing a project, untrust
it, or take the agents out of a valid file. Unknown keys are
errors. Limits: 64 KiB, 32 agents, 64 schedules; IDs are 1–64 of `a-z0-9_-`;
`cwd` must be a folder inside the project; a `manager = "ID"` must name a declared
agent, with no cycles. A file in Chats is refused: Vendetta keeps that project itself.
An agent in Claude Code or omp that writes a `vendetta.toml` is told its error with
the write's result, before it commits; `vendetta project check PATH` checks one the
same way, trust aside.

The wire: [Project files](protocol.md#project-files) in the control protocol.
