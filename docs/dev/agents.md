# Agents and launches

Discovering, launching, and controlling agents (`agents`, `src/control/methods*`, `integrations/`), auto-delete, project files (`projects`), schedules (`crates/scheduler`, `crates/projects/src/scheduling*`), and webhooks. Also: `teams.md` (teams, mutes, relay), `usage-limits.md`, `deletion.md`, `restart.md`, `placement.md`, `chats.md` (Chats, the Master), `projects.md`.

## Where things live

- A worker method's handler is in `src/control/methods/<area>.rs`, listed in its `METHODS` table; its argument and reply types in `crates/protocol/src/rpc/<area>.rs`.
- Harnesses are `plugins/harness-*`, each implementing `Plugin` from `crates/harness`; `declaration()` is what it says of itself as data (a default means unsupported). Adding one is its crate and a line in `PLUGINS`.
- Code asks `harness::capabilities(id)`, never naming a harness. `agents::declared` and `agents::logos` name none either.
- A test writes a history journal with `write_journal` (`tests/owned_worker.py`, `vendetta_layers_testing`): one written in place is not seen while the folder's listing is reused (60 s).
- Tests use the registry's `fixture.rs` harness (omp-shaped transcripts, native reports, profiles; `bridged` and `strict` variants).
- `agents::harness_plugins`: the worker configures it, never the supervisor, so unit tests keep off real state.
- `agents::harness_link`: scan and notification loops call no harness; use the `harness-calls` thread (`later`/`within`).
- `agents::dialogs` rules: `plugins/harness-claude/AGENTS.md`. `agents::pictures` rules: `plugins/pictures/AGENTS.md`.

## Behavior to preserve

- Every Vendetta launch (`vendetta agent create`, the TUI, schedules, Telegram, Master startup) uses one launcher: a fresh native pane in the real project's owned `Agents` window, index zero, same tmux socket. No hidden backing servers or projection terminals. Only `placement: "headless"` has no pane (`terminals/headless.rs`): nothing that reads a screen or types may reach it.
- Keep physical session/window/pane IDs separate from managed ownership, which is tied to PID and start time.
- Selecting an agent zooms its native pane and keeps that selection across chooser closes; native scrollback and controls stay usable. Ordinary project windows and panes are preserved.
- Manual and existing live agents stay where started; never adopt one by name, cwd, or title.
- Confirmed closes revalidate every member and spare unrelated linked windows and other projects.
- Launch approvals: host launches get no permission flags or environment by default, so each provider asks as usual and Codex keeps its sandbox; YOLO is the owner's opt-in via `[harnesses.PROVIDER] args`/`env`. A sandbox's own worker (`VENDETTA_SANDBOX` set), people's included, defaults to YOLO; the host's `[harnesses]`, its own or shared, never reach it. Shared `args`/`env` (and all other confirmed shared keys) apply only as the owner confirmed them on that worker (`worker::shared_confirmed`).
- What ends a provider's prompts is the owner's to set, as the provider's own flag or variable in `[harnesses.PROVIDER] args`/`env`, never a key of ours. Every launch takes them as configured then, a resume, a restart, and the Master's included; the saved launch keeps only what was that launch's own (`SavedLaunch::own`: model, effort, profile).
- Auto-delete is off unless `[auto_delete] enabled`. A pass deletes a conversation stopped longer than `after` in an included, unskipped project, through `Deletion::carry_out` as a confirmed manual deletion, re-judged from current state right before it goes, at most 16 a pass, never replayed. The dry run deletes nothing.
- Auto-delete never takes a kept, live, schedule-remembered (`reuse` or exact session), Master, or member-holding manager conversation, nor a member while any of its managers runs; it deletes nothing while kept, team, or schedule state cannot be read.
- Only the owner keeps, no agent. Of plugins, `approves_secrets` ones keep or delete.
- An ephemeral conversation goes once idle for `[auto_delete] ephemeral_after`, whether auto-delete is enabled or not and whatever the project filters say. A live one goes only when idle (state `idle`, no question, not starting, no prompt waiting or sent within that time): one SIGTERM through `close_agent`'s idle guard, deleted once seen exited. Auto-delete's exclusions hold, live aside. At most 4 deletions per one-minute check.
- Keeping and ephemeral exclude each other: setting one clears the other.
- `create_agent {ephemeral}` may come from anyone; `ephemeral_agents` is the owner's alone; the Master may do neither.
- An agent sets only its own plan; the newer of it and the harness's list shows, in memory while its process runs that conversation.
- Where a conversation lives: `harness::sessions::locate`, never a transcript's header read elsewhere. The header names where it began; `agents::folders` keeps the one it was given since. The transcript itself is never rewritten.
- A conversation is started again only once nothing of its last start can run. A start whose outcome is unknown (`launch::Claim`) is over after a reboot, or after the time a launch may take once no process carries its mark (`VENDETTA_START`) or may do so unseen; what outlives an agent, a terminal's server or a harness's shared one, does not count. Until then a resume is refused, naming the process to end.
- A reusing schedule (`reuse`) prompts the conversation its first run started: in place while live, resumed once exited, replaced only after the owner deleted it or its provider lost it.
- A schedule's failed or uncertain run holds back that schedule alone, never another for the same conversation.
- Webhooks listen only on loopback, answer before the run, run a schedule only while enabled, pass a body only as fenced untrusted data for that run, never store or log it, never retry.
- A message queued for after the turn is a row of the same log for every harness, on the computer the ordinary way starts from (`conversation::queue`). A harness without `saves_messages` has it handed on once, marked given first: a crash between the two leaves it `may_have_arrived` for its owner, never given again by itself. Two never go into one turn, none into a running one.
- A message sent with a `request` is on the disk before its sender hears it was accepted (`control::methods::conversation::inbox`). So is the first of a new Claude, before the launch: its row is under the chat's id, which the launch gives Claude as its conversation's (`launch::Named`), and `Kept::starts_by` says until when a chat may still start its agent. A new manager's brief is such a first message; a sandbox's is on the host. No row may wait for a launch nobody makes. One sent after its agent ended, or while it stops, by anyone who may resume it (`may_start`), starts it (`Kept::starts`: for which run, and how often, noted before each try); nothing else that waits does, a team update neither, so what is closed stays closed (`next`). Its row alone says where it stands: note a give before it, the outcome after. What may have arrived keeps its id.
- A group's turn is a row of that log too, but not of the owner's queue: behind all else that waits for the chat, given only at rest, and held up by no paused queue. It goes to its member's conversation alone (`Message::is_its_members`, the one check): after `/clear` it is neither given nor starts anything.
- A worker keeps groups itself (`agents::group_keeper`, with `[features] groups`) only while it is joined to no coordinator; joined, `agents::group_link` passes the owner's calls on, and its own groups go over to the coordinator (`group-host`'s `moving.rs`), one by one at each link; from the moment a group's file is noted as handed over nothing of it runs here, whatever comes. A group with nothing open asks nothing and starts no timer. What was said in one goes to no file, log line, error or alert: they name who, never what. Its chat in the log is of harness `group`, and whatever goes through all chats for their transcripts leaves it out.

- Moving an agent between machines is for apps and the CLI, and needs no machine off: `move_agent {stop?: "when_done" | "now"}` works for a running agent as for one that ended. An idle one is stopped by its worker and moved in one step; one in a turn, asking, awaiting approval, or running background work is `waiting` until that ends (`stop: "now"` / `--now` stops it at once), across worker and coordinator restarts, cancellable via `Stay on NAME`.

## Validation

"Real OMP" tests use an isolated model configuration and synthetic loopback model traffic.
