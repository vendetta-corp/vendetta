# Project files

The worker's side of `vendetta.toml` (`projects::file`, `projects::reconcile`). User docs: docs/project-file.md; wire: docs/protocol.md "Project files".

## Teams

All team calls go through `project_reconcile::place_in_team`, the worker's own `assign_agents` and `mute_agents`; a refused placement shows as the agent's `reason`. Members are created in their team (`Control::create_for`), muted from the start. Agents cannot reach it. The reconciler releases pairings the file dropped and never touches undeclared agents' teams. A sandbox project's go through the worker's routing and are read from the sandbox's reported teams.

## State

- `project-trust.json` and `project-agents.json`: 0600, locked, atomic, bounded. Trust is by [project id](projects.md#what-makes-one-project); with a coordinator it is the coordinator's copy.
- A valid file that drops an id drops its approval.
- A superseded binding (provider or cwd changed, or id left the file) stays until its conversation is deleted, so an id back with the same provider and folder takes back that conversation.
- `spec` keeps the last checked file's, so an invalid file or a restart resumes as before. No prompt or brief text is stored.

## Identity

- A binding takes the pane root's process key at once and the conversation key when discovery names it. Later starts resume exactly that `session_id` through the launch journal's `ResumeGuard`, with the file's current model and effort.
- Check what can fail before the host is asked to launch, and read another worker's history before the start fence is set: a worker that stops while it waits for that answer has started nothing. Any error after that, a fresh agent that never shows, or a fresh `starting` left by a stopped worker leaves the outcome unknown: never repeat it; the agent turns failed (`start_uncertain`) until the owner starts it. An agent that exits before its provider names its conversation turns `start_uncertain` too, never a fresh one beside it.
- A resumed agent that never shows, or whose worker stopped while resuming it here, goes back on the backoff; the resume journal refuses while anything runs that conversation or the last pane root lives.
- The start fence is set under the store's lock only while the binding is as the pass saw it, so a pause, deletion, or failure since wins. A start writes back only while its fence is its own, and stops waiting once paused or its fence is gone.
- While the file is invalid or missing, a binding resumes from what it recorded; a fresh start needs a valid file. The folder is checked again at every launch.

## Reconciler

A watched worker thread, active while any trusted file declares something.

- Files: inotify on trusted folders plus a reread every 30 s. A file must be a regular file owned by the user.
- Exits: it uses the worker's agent listings, never its own scan. An agent has exited only when no listed agent has its key and its recorded process is confirmed gone (boot or start time differs), so a host restart never reads as an exit.
- Pacing: restarts back off after each quick exit or certain launch failure, until `crash_loop` marks the agent `failed` and alerts the owner. At most one start in flight across all files. Counters are in memory.

### Stopping while idle

- With `spec.idle_stop`, once the same activity key held for the timeout while idle with no question (a manager also needs every live member `idle`), `Control::close_idle_declared` sets `idle_stopped` before the signal, cleared if the signal is refused. `close_idle_agent` itself still refuses every declared agent.
- A pass never starts an idle-stopped binding. It wakes through: `resume_agent` (the worker's own may only claim the fence for an idle-stopped binding not paused or failed, `claim_wake`); a file schedule's run; a team update for a stopped manager, held in memory until the start takes input, then sent once. Anyone else's `resume_agent` and `start_declared` clear it too.

### Pause and refusals

- `close_agent` and the chooser's confirmed close set `paused` before the signal (cleared if refused). One placed elsewhere is, once `launch` finds it `closed` in the history there (`stopping::set_closed`). A later run ends the pause. `start_declared` notes the closed run (`bindings::over`, in memory): a listing that still shows it is waited out, never taken for the started one. The owner's deletion sets `paused` and drops `session_id` and both keys.
- Refused for one, on every worker (shared bindings): `close_idle_agent`, a manager's `delete_agent`, and `rename_agent`.
- Any agent, on any worker, may close, quit (`/exit`, a picture's caption too), resume, and restart one. `resume_agent` clears pause or failure and holds the fence for that resume.

## File schedules

- Synced under the scheduler's `state.lock`: new ones added enabled; a change replaces configuration only (claims, pause, recovery, history, and a reusing schedule's conversation stay); ones no longer in a trusted, valid file are removed.
- `add` refuses the `file-` prefix; `update` and `remove` refuse file schedules; `enable`, `disable`, and `run_schedule` accept them.
- A run with `source.agent` only prompts that declared agent while live (`declared_not_running` otherwise); it never launches.
