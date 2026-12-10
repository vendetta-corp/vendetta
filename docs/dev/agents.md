# Agents and launches

Rules for discovering, launching, and controlling agents (`agents`, the worker's methods in `src/control/methods*`, `integrations/`), auto-delete, project files (`projects`), schedules (`crates/scheduler`; its `Agents` and dispatch: `crates/projects/src/scheduling*`), and webhooks. Teams, mutes, and the manager relay: `teams.md`; usage limits: `usage-limits.md`; deleting conversations: `deletion.md`.

## Files

- `agents::launch`: the core's launch rules over any terminal: provider commands and profiles, the durable resume journal, and the Master's single-launch fence.
- `agents::discovery`: discovery from `/proc`, placement into panes, logical projects, live ranking; `live.rs` asks harnesses off the scan. Its process table persists across scans (`process::Table`); authorization reads it whole.
- `agents::terminal`: `[launch] window` launches outside tmux.
- `agents::harness`: what the worker reads through the registry (`base::harnesses`), by harness id: `info` and `sessions.rs` ask the harness for usage and transcripts, and `sessions.rs` finds its executable; `detect` tells harness processes apart by the rules each declares; `models` reads model pickers. Every harness is `plugins/harness-*`. Tests use the registry's `fixture.rs`, a harness that launches, keeps omp-shaped transcripts (`crates/omp-records`), and has native reports and profiles, and its `bridged` and `strict`. Code asks `harness::capabilities(id)`, never naming a harness.
- `agents::declared` and `agents::logos`: the harnesses as the worker serves them (`harnesses`, `harness_logo`, docs/protocol.md "Harnesses"), in registry order, then those plugins declared (`harness_plugins.rs`) in their plugins' order (`SHIPPED`, then the config's), with whether each is running; a logo taken only as a square, static SVG of at most 32 KiB and drawn once as a 96×96 PNG; a refused logo leaves the harness with none. Generic: neither names a harness.
- `agents::harness_plugins`: what plugins declare (`set_harness`), checked against every other harness, kept in `$STATE/harnesses/ID.json` for enabled harness plugins, starting or down with the plugin. The worker configures it, never the supervisor, so unit tests keep off real state. Tests: unit; `tests/plugin_supervision.py`.
- `agents::hooks`: status records (`vendetta_harness::status`), each new hook record journaled to history by the worker, an exited agent's last ones by the cwd and terminal variables its hook recorded; `vendetta install ID` runs plugin `harness-ID`'s (`plugins::install_harness`).
- `agents::harness_link`: each harness as the worker calls it, a plugin's over its socket; in tests, the fixtures over loopback sockets of the test process. Scan and notification loops call none; `later`/`within` use the `harness-calls` thread. Launches wait 10 s for a starting plugin (`held`).
- `src/control/methods.rs` and `agents::transcripts`: exact agent control and completed replies, via `harness_link`. Each worker method's handler sits in `src/control/methods/<area>.rs` (agents, conversation, launch, deletions, overview, projects, schedules, teams), listed in that file's `METHODS` table; its arguments, and replies clients read, are types in `crates/protocol/src/rpc/<area>.rs`, which clients call with `Client::request`.
- `agents::prompts`: what became of each prompt `send_message` accepted (waiting, read, dropped) in memory, and who sent the newest 1024 prompts others sent, saved by hash and origin in `prompt-origins.json`.
- `agents::agent_cli`: `vendetta agent` and `vendetta service`, the CLI an agent (the Master too) controls other agents
  with: a client of the worker's control socket, naming agents by process or conversation key.
- `agents::teams` and `workflows/default/manager.md`: managers and their teams, kept by conversation key, and a
  new manager's brief; `src/control/methods.rs` serves them as `teams`, `team`, `assign_agents`, `release_agents`, and `set_managers`.
  `agents::mutes` keeps muted agents the same way (`mute_agents`); `agents::relay` tells a manager of its muted
  members' events. `agents::kept` keeps the owner's kept conversations the same way (`keep_agents`).
- `agents::auto_delete`: `[auto_delete]`, which stopped conversations a pass deletes and why the rest stay
  (`auto_delete_plan`), and the worker's watched pass, through `agents::deletion`'s confirmed-deletion path.
- `agents::interactive` and `crates/harness/integrations/interactive.ts`: exact-process native question/image IPC.
- `agents::dialogs`: dialog answers and panel closes, typed into the tmux pane; rules in `plugins/harness-claude/AGENTS.md`.
- `agents::plans`: plans agents set themselves (`vendetta agent plan`).
- `agents::annotations`: plugins' annotations on conversations (`annotate_agents`, merged into `list_agents`/`list_history`, gone with the connection) and the 64-note ring `agent_notes` reads (`agent_note`, the shared tools' reloads); memory only.
- `plugins/webhooks`: the `vendetta-webhooks` plugin: an HTTP server on a loopback address whose hooks (`[plugins.webhooks.hooks.NAME]`, at `/hooks/NAME`) each run one schedule through the worker's `trigger_schedule`, proven by a bearer secret or an HMAC-SHA256 body signature (`auth.rs`), one bounded request per connection (`http.rs`). `docs/webhooks.md` is its guide.

## Providers

Each harness implements `Plugin` from `crates/harness` (`vendetta-harness`): session roots and layout, transcript records, usage (`usage()`, a `UsageRecords` reader `served/usage.rs` feeds each new record), launch, resume, name, profile, and unattended arguments, checks, live model commands, a workspace readied, models, titles, hooks, and slash commands. `declaration()` is what it says of itself, as data: its name, glyph, fallback, and colour, its logo (the crate's `logo/*.svg`), capabilities (including facts core branches on, such as how titles are kept), how its processes are told apart (`Detect`: executable names, scripts a runtime family runs, `python -m` modules, and its executable's services), efforts, the tools a session profile may name, and what it refuses. A default means unsupported. `agents::harness::registry` reads each declaration once, checked, keyed by id: `registry::get(id)` gives its plugin, declaration, and `Capabilities`. `known` adds plugin-declared harnesses, running or kept, rebuilt on each declaration change, with the contract's defaults. Adding a harness is its crate and one line in `PLUGINS`.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- All Vendetta-managed launches use fresh native panes in the real project's
  explicitly owned `Agents` window, pinned at index zero on the same tmux socket.
  Keep physical session/window/pane IDs separate from validated managed ownership
  tied to PID/start time. `vendetta agent create`, TUI creation, schedules, Telegram,
  and Master startup share this launcher. Do not create hidden backing servers or projection
  terminals. Selecting an agent zooms its native pane and retains that selection
  across chooser closes; native scrollback and terminal controls remain available.
  Preserve ordinary project windows and panes. Manual and existing live agents
  stay where started; never adopt them by name, cwd, or title. Provider approvals
  remain the owner's. Project headers open ordinary project sessions, not agents.
  Confirmed close scopes revalidate every logical member and preserve unrelated
  linked-window memberships and other projects.
- Chats and the Master: `chats.md`. Projects as records across places: `projects.md`.
- Launch approvals (owner, 2026-11-18): agents Vendetta starts on the host get no
  permission flags or environment by default (`agents::harnesses`), so each
  provider asks as it normally does and Codex keeps its own sandbox; YOLO is the owner's
  opt-in through `[harnesses.PROVIDER] args`/`env`. A sandbox's own worker
  (`VENDETTA_SANDBOX` set) defaults to YOLO, and the host's `[harnesses]` never reach
  it: a sandbox launch forwards no host arguments, and people's sandboxes are the same.
- Auto-delete is off unless `[auto_delete] enabled`. A pass deletes a conversation
  stopped longer than `after` (its last recorded activity, under the history's seven
  days) in an included, unskipped project, through `Deletion::carry_out` as a confirmed
  manual deletion, judging it afresh from current state right before it goes, at most
  16 a pass, never replayed. Never a kept, live, schedule-remembered (`reuse` or exact
  session), Master, or member-holding manager conversation, nor a member while any of
  its managers runs, and nothing while the kept,
  team, or schedule state cannot be read. Keeping is the owner's alone; agents are
  refused. Of plugins, only `approves_secrets` ones delete a kept one by hand. The dry run deletes nothing.
- An ephemeral conversation (`agents::kept`'s `EPHEMERAL`, `ephemeral.json`) goes once
  idle for `[auto_delete] ephemeral_after`, auto-delete enabled or not and whatever its
  project filters say: a live one only when idle (state `idle`, no question, not
  starting, no prompt waiting or sent within that time), stopped with one SIGTERM through
  `close_agent`'s idle guard, then deleted once seen exited, as `delete_agent` does. The
  same exclusions as auto-delete hold, Live aside. Keeping and ephemeral exclude each
  other: setting one clears the other. A check runs every minute while any is ephemeral,
  at most 4 deletions a check. `create_agent {ephemeral}` may come from any caller;
  `ephemeral_agents` is the owner's alone; the Master refuses both.
- Restart: `docs/dev/restart.md`.
- An agent sets only its own plan; it or the harness's list, whichever is newer, shows,
  kept in memory while its process runs that conversation.
- A reusing schedule (`reuse`) prompts the conversation its first run started: in place
  while live, resumed once exited, and replaced only after the owner deleted it or its
  provider no longer has it. Webhooks listen only on loopback, answer before the run,
  run a schedule only while it is enabled, pass a body on only as fenced untrusted data
  for that run, and never store or log it, or retry a run.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

Agent prompt submission changes also run `python3 tests/tmux_omp_submit.py`, using
real OMP with an isolated model configuration and synthetic loopback model traffic.

Agent discovery and control: `world::control` and `world::plain_terminal` (waits, guarded input,
Stop and Force stop, stale handles, agents outside tmux) in process; nightly,
`tests/plain_terminal_control.py` drives the chooser with no tmux server and `tests/tmux_control.py`
controls harmless fixture agents on an owned tmux server through an owned worker.
A harness plugin down, starting, or late: `harness_plugins::tests`, `harness_link::tests`, and the
supervisor's backoff in `vendetta-plugins`; `tests/harness_down.py` and `tests/harness_race.py`
(nightly) kill and delay the real plugin on an owned worker.
Deletion, auto-delete, keep, and ephemeral checks: `deletion.md`.
Project file changes also run `python3 tests/project_file.py`, idle-stop and wake changes
`python3 tests/project_file_idle.py`, and chooser changes to
them `python3 tests/tmux_project_file.py`, which trusts a file through the chooser on an
owned worker and server and sees the declared team start (`--screens` prints the views).
`vendetta agent` changes also run `python3 tests/agent_cli.py`: real OMP driven by the CLI,
answering its native questions, on synthetic loopback model traffic.
`world::owner_agents` checks `[owner] agents_may`; `tests/owner_agents.py` (nightly) its CLI.

Plan changes (Progress: `docs/dev/plans/progress.md`) also run `python3 tests/agent_plan.py`.
Annotation or note changes also run `python3 tests/annotations.py`: a scripted plugin
annotates a fixture conversation, writes a note, and leaves.

Scheduling changes also run `python3 tests/tmux_schedule.py`, `python3 tests/tmux_schedule_control.py`,
and `python3 tests/tmux_schedule_ui.py`; the first drives real OMP on synthetic loopback model
traffic through new, reused, and exact-conversation runs.

Webhook changes also run `python3 tests/webhooks.py` (the real plugin; real OMP on synthetic
loopback model traffic).
