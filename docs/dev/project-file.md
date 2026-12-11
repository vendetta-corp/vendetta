# Project files

Rules for the worker's side of `vendetta.toml` (user docs: docs/project-file.md; wire:
docs/protocol.md "Project files" and docs/app-protocol.md).

## Code

`projects::file` (parse, check, discovery, trust, the declared store) and
`projects::reconcile` (the worker's thread). Team calls go through one function,
`project_reconcile::place_in_team(manager, member)`, which calls the worker's own
`assign_agents` and `mute_agents`; a refused placement shows as that agent's
`reason`. A member whose manager has a conversation is created in its team, through
`Control::create_for`, the worker's own `create_agent` for a manager: it starts muted,
and a sub-manager's brief names its manager. Agents cannot reach it.

## State files

In the state directory, each 0600 with a `.lock`, written atomically, bounded:

- `project-trust.json`: `{projects: {PROJECT_ID: {trusted_ms, approved, versions}}}`,
  by [project id](projects.md#what-makes-one-project), at most 256. With a coordinator it
  is the coordinator's copy. `approved` holds `agent:ID` and `schedule:ID`: the file's ids when it was trusted, then each one
  the owner approved; a valid file that drops an id drops its approval. `versions` holds
  each one's content digest as approved, or as applied while the project is not shared.
- `project-agents.json`: `{agents: [Declared]}`, at most 1024, one per
  `(folder, id)`:
  `{folder, id, provider, cwd, process_key?, conversation_key?, session_id?,
  paused, idle_stopped, failed?: {reason, at_ms}, superseded, untrusted, starting?:
  at_ms, spec: {name?, model?, effort?, manager, managed_by?, idle_stop?}}`
  (`idle_stop` in seconds). A superseded entry
  is an old binding left unmanaged after a provider or cwd change, or its id left the
  file; it is kept until its conversation is deleted, so an id back in the file with
  the same provider and folder takes back that conversation instead of a fresh one. `spec` is the last checked
  file's, without the brief, so an invalid file or a worker restart keeps resuming
  as before. No prompt or brief text is stored.

Schedule state stays in `schedules/state.json`.

## Identity

A first start is the worker's `create_agent` (`manager: true` and `task: brief` for
a manager; otherwise the brief by `send_message` once the agent takes input, as a
schedule's prompt). The record takes the pane root's process key at once and the
conversation key (`provider:session_id`) when discovery names it, as `teams.json`
does. Later starts resume exactly that `session_id` through the launch journal's
`ResumeGuard`, with the file's current model and effort. Nothing is ever adopted
by name, cwd, or title. What can fail before the host is asked to launch is checked
first; any error after that, or a fresh agent that never shows, leaves the outcome
unknown, as does a `starting` left over from a worker that stopped: such a start is
never repeated, and the agent turns failed (`start_uncertain`, with what happened)
until the owner starts it. A resumed agent that never shows goes back on the backoff:
its next try runs through the resume journal, which refuses while anything runs that
conversation or the last launch's pane root has not exited. The start fence is set under the store's lock only while
the binding is as the pass saw it, so a pause, deletion, or failure since wins, and a
resume takes the conversation recorded now. A start stops waiting for its agent once the
owner pauses it or its fence is gone, and then only clears its fence: an agent stopped
before it was listed never holds the reconciler for the start's whole wait. While its file is invalid or missing, a
binding resumes from what it recorded (project, name, model, effort, team); a fresh
start needs a valid file for its brief. Its folder is checked again at every launch.

## Reconciler

A watched thread in the worker, like auto-delete, active while any trusted file
declares something.

- **Files**: an inotify watch on each trusted folder (via `file_wake`), counting only
  `vendetta.toml`; files are read again every 30 s regardless, and candidate roots
  found again once a minute. A file must be a regular file owned by the user.
- **Exits**: it takes the worker's agent listings (`Server::agent_watcher`) only
  while a trusted folder declares an agent, never scanning on its own. A declared agent has exited when no listed agent has its
  conversation (or process) key and its recorded process is confirmed gone (boot
  or start time differs), so a host restarting never reads as an exit.
- **Pacing**: restarts wait 5 s, 30 s, 2 min, then 10 min after each quick exit
  (a run under 5 minutes, or a launch that certainly failed); a
  run of 5 minutes resets it. The fifth quick exit in a row marks it `failed`
  (`crash_loop`) and tells the owner: an alert, as `vendetta alert` sounds (the app
  and web), and a HUD notification. At most
  one start in flight and four a minute across all files, so a login starts
  declared agents a few at a time. Counters live in memory.
- **Idle stop**: for an agent with `spec.idle_stop`, live and idle (`idle` or
  `input`, no question), the reconciler asks `idle_agent_status` every 30 s; once
  the same activity key has held for the timeout (and, for a manager, no live
  member's state is other than `idle`), it calls `Control::close_idle_declared`,
  `close_idle_agent`'s checks for a declared agent, which sets `idle_stopped`
  before the signal (cleared again if the signal is refused). `close_idle_agent`
  itself still refuses every declared agent. An idle-stopped binding is not
  started by a pass. It starts again through: `resume_agent`, which for a caller
  other than the owner claims the start fence only for an idle-stopped binding that
  is not paused or failed (`claim_wake`); a file schedule's run, which resumes it
  with `resume_agent` and sends once it takes input; and a team update the relay
  sends a manager that is not running, which clears `idle_stopped` and is held in
  memory (16 at most, 5 minutes) until the reconciler's start takes input, then
  sent once through `tell_team_update`. The owner's `resume_agent` and
  `start_declared` clear it too.
- **Pause**: `close_agent` from the owner and the chooser's confirmed close set
  `paused` before their signal (cleared again if the signal is refused). The owner's
  deletion of the conversation sets `paused` and drops `session_id` and both keys.
  `close_agent` and a `send_message` of `/exit` or `/quit` (and `/q`, `/bye`) from
  anyone but the owner and the apps, schedules included, `close_idle_agent`,
  a manager's `delete_agent`, and `rename_agent` refuse a declared agent. `resume_agent` of a
  declared conversation is the owner's alone: it clears the pause or failure and
  holds the start fence for that resume. A start writes back what it started only
  while its fence is its own, and an agent that exits before its provider names its
  conversation turns `start_uncertain` instead of starting a fresh one beside it.
- **Teams**: after each start it places members in their declared manager's team
  and mutes them on joining. It releases a pairing the file dropped, and never
  touches team links of undeclared agents. A sandbox project's are placed in its
  sandbox's teams through the worker's routing, as the worker's own calls, and read
  from the sandbox's reported teams; names likewise.

## File schedules

A file schedule's record carries `source: {kind: "file", folder, id, agent?}`. The record's id is
`file-` + the first 12 hex digits of SHA-256(folder) + `-` + the file's id.
`tmux_session` is the file's project; `cwd` the resolved folder. The worker syncs
them under the scheduler's `state.lock`, like plugins' schedules: new ones are
added enabled, changed ones replace configuration only (claims, pause, recovery,
history, and a reusing schedule's conversation stay, as `update` keeps them), and
ones no longer in a trusted, valid file are removed. `add` refuses the `file-`
prefix; `update` and `remove` refuse file schedules; `enable`, `disable`, and
`run_schedule` accept them. A run with `source.agent` resolves the declared agent's
conversation at dispatch and only prompts it live (`declared_not_running`
otherwise); it never launches.
