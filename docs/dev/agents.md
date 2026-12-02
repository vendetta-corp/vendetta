# Agents and launches

Rules for discovering, launching, and controlling agents (`src/agents/`, the worker's methods in `src/control/methods*`, `integrations/`), auto-delete, project files (`src/projects/`), schedules (`crates/scheduler`; its `Agents` and dispatch: `src/scheduling*`), and webhooks. Teams, mutes, and the manager relay: `teams.md`; usage limits: `usage-limits.md`; deleting conversations: `deletion.md`.

## Files

- `src/agents/launch.rs`: the core's launch rules over any host: provider commands and profiles, the durable resume journal, and the Master's single-launch fence.
- `src/agents/discovery.rs`: discovery from `/proc`, placement into panes, logical projects, live ranking; `live.rs` asks harnesses off the scan. Its process table persists across scans (`process::Table`); authorization reads it whole.
- `src/agents/terminal.rs`: `[launch] terminal` launches outside tmux.
- `src/agents/harness/`: the registry and what the worker reads through it, by harness id: `info` and `sessions.rs` ask the harness for usage and transcripts, and `sessions.rs` finds its executable; `detect` tells harness processes apart by the rules each declares; `models` reads model pickers. Every harness is `plugins/harness-*`. The worker's tests use `fixture.rs`, a harness that launches, keeps transcripts, and has native reports and profiles, and `registry.rs`'s `bridged` and `strict`. Code asks `harness::capabilities(id)`, never naming a harness.
- `src/agents/declared.rs` and `src/agents/logos.rs`: the harnesses as the worker serves them (`harnesses`, `harness_logo`, docs/protocol.md "Harnesses"), in registry order, then those plugins declared (`harness_plugins.rs`) in their plugins' order (`SHIPPED`, then the config's), with whether each is running; a logo taken only as a square, static SVG of at most 32 KiB and drawn once as a 96×96 PNG; a refused logo leaves the harness with none. Generic: neither names a harness.
- `src/agents/harness_plugins.rs`: what plugins declare (`set_harness`), checked against every other harness, kept in `$STATE/harnesses/ID.json` for enabled harness plugins, starting or down with the plugin. The worker configures it, never the supervisor, so unit tests keep off real state. Tests: unit; `tests/plugin_supervision.py`.
- `src/agents/hooks.rs`: status records (`vendetta_harness::status`), each new hook record journaled to history by the worker, an exited agent's last ones by the cwd and terminal variables its hook recorded; `vendetta install ID` runs plugin `harness-ID`'s (`plugins::install_harness`).
- `src/agents/harness_link.rs`: each harness as the worker calls it, a plugin's over its socket; in tests, the fixtures over loopback sockets of the test process. Scan and notification loops call none; `later`/`within` use the `harness-calls` thread. Launches wait 10 s for a starting plugin (`held`).
- `src/control/methods.rs` and `src/agents/transcripts.rs`: exact agent control and completed replies, via `harness_link`. Each worker method's handler sits in `src/control/methods/<area>.rs` (agents, conversation, launch, deletions, overview, projects, schedules, teams), listed in that file's `METHODS` table; its arguments, and replies clients read, are types in `crates/protocol/src/rpc/<area>.rs`, which clients call with `Client::request`.
- `src/agents/prompts.rs`: what became of each prompt `send_message` accepted (waiting, read, dropped) in memory, and who sent the newest 1024 prompts others sent, saved by hash and origin in `prompt-origins.json`.
- `src/agents/agent_cli.rs`: `vendetta agent` and `vendetta service`, the CLI an agent (the Master too) controls other agents
  with: a client of the worker's control socket, naming agents by process or conversation key.
- `src/agents/teams.rs` and `integrations/manager-prompt.md`: managers and their teams, kept by conversation key, and a
  new manager's brief; `src/control/methods.rs` serves them as `teams`, `team`, `assign_agents`, `release_agents`, and `set_managers`.
  `src/agents/mutes.rs` keeps muted agents the same way (`mute_agents`); `src/agents/relay.rs` tells a manager of its muted
  members' events. `src/agents/kept.rs` keeps the owner's kept conversations the same way (`keep_agents`).
- `src/agents/auto_delete.rs`: `[auto_delete]`, which stopped conversations a pass deletes and why the rest stay
  (`auto_delete_plan`), and the worker's watched pass, through `src/agents/deletion.rs`'s confirmed-deletion path.
- `src/agents/interactive.rs` and `crates/harness/integrations/interactive.ts`: exact-process native question/image IPC.
- `src/agents/dialogs.rs`: `answer_agent_dialog`, typed into the tmux pane (keys: `Dialog::keys`); rules in `plugins/harness-claude/AGENTS.md`.
- `src/agents/plans.rs`: plans agents set themselves (`vendetta agent plan`).
- `src/agents/annotations.rs`: plugins' annotations on conversations (`annotate_agents`, merged into `list_agents`/`list_history`, gone with the connection) and the 64-note ring `agent_notes` reads (`agent_note`, the shared tools' reloads); memory only.
- `plugins/webhooks`: the `vendetta-webhooks` plugin: an HTTP server on a loopback address whose hooks (`[plugins.webhooks.hooks.NAME]`, at `/hooks/NAME`) each run one schedule through the worker's `trigger_schedule`, proven by a bearer secret or an HMAC-SHA256 body signature (`auth.rs`), one bounded request per connection (`http.rs`). `docs/webhooks.md` is its guide.

## Providers

Each harness implements `Plugin` from `crates/harness` (`vendetta-harness`): session roots and layout, transcript records, usage (`usage()`, a `UsageRecords` reader `served/usage.rs` feeds each new record), launch, resume, name, profile, and unattended arguments, checks, live model commands, a workspace readied, models, titles, hooks, and slash commands. `declaration()` is what it says of itself, as data: its name, glyph, fallback, and colour, its logo (the crate's `logo/*.svg`), capabilities (including facts core branches on, such as how titles are kept), how its processes are told apart (`Detect`: executable names, scripts a runtime family runs, `python -m` modules, and its executable's services), efforts, the tools a session profile may name, and what it refuses. A default means unsupported. `src/agents/harness/registry.rs` reads each declaration once, checked, keyed by id: `registry::get(id)` gives its plugin, declaration, and `Capabilities`. `known` adds plugin-declared harnesses, running or kept, rebuilt on each declaration change, with the contract's defaults. Adding a harness is its crate and one line in `PLUGINS`.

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
  permission flags or environment by default (`src/agents/harnesses.rs`), so each
  provider asks as it normally does and Codex keeps its sandbox; YOLO is the owner's
  opt-in through `[harnesses.PROVIDER] args`/`env`. A machine's own worker
  (`VENDETTA_MACHINE` set) defaults to YOLO, and the host's `[harnesses]` never reach
  it: a machine launch forwards no host arguments, and people's machines are the same.
- Auto-delete is off unless `[auto_delete] enabled`. A pass deletes a conversation
  stopped longer than `after` (its last recorded activity, under the history's seven
  days) in an included, unskipped project, through `Deletion::carry_out` as a confirmed
  manual deletion, judging it afresh from current state right before it goes, at most
  16 a pass, never replayed. Never a kept, live, schedule-remembered (`reuse` or exact
  session), Master, or member-holding manager conversation, nor a member while any of
  its managers runs, and nothing while the kept,
  team, or schedule state cannot be read. Keeping is the owner's alone; agents are
  refused. Of plugins, only `approves_secrets` ones delete a kept one by hand. The dry run deletes nothing.
- An ephemeral conversation (`src/agents/kept.rs`'s `EPHEMERAL`, `ephemeral.json`) goes once
  idle for `[auto_delete] ephemeral_after`, auto-delete enabled or not and whatever its
  project filters say: a live one only when idle (state `idle`, no question, not
  starting, no prompt waiting or sent within that time), stopped with one SIGTERM through
  `close_agent`'s idle guard, then deleted once seen exited, as `delete_agent` does. The
  same exclusions as auto-delete hold, Live aside. Keeping and ephemeral exclude each
  other: setting one clears the other. A check runs every minute while any is ephemeral,
  at most 4 deletions a check. `create_agent {ephemeral}` may come from any caller;
  `ephemeral_agents` is the owner's alone; the Master refuses both.
- Restart (`restart_agent`, `src/control/methods/restart.rs`; issue 55, owner 2026-12-01)
  is the owner's and the worker's: the exact process stops and its conversation resumes
  through the same restore a resume uses, declared ones paused while they stop and resumed
  as the owner's. Refused mid-turn or with a question or approval open unless forced.
  Prompts the bridge held are withdrawn first and sent again exactly once, never on
  failure; their text and the newest read prompt's stay in memory only. The worker
  restarts on its own (`src/agents/restarts.rs`) only an agent whose turn ended on a
  refused login renewed since it started, once per 30 minutes, sending again only the
  prompt it read within ten minutes before; and, with `[harnesses]
  restart_stale_when_idle`, one idle ten minutes on an older build, once per build. Each
  is noted in its chat and told to its managers. `src/agents/builds.rs` judges builds
  from executables alone.
- An agent sets only its own plan; it or the harness's list, whichever is newer, shows,
  kept in memory while its process runs that conversation.
- A reusing schedule (`reuse`) prompts the conversation its first run started: in place
  while live, resumed once exited, and replaced only after the owner deleted it or its
  provider no longer has it. Webhooks listen only on loopback, answer before the run,
  run a schedule only while it is enabled, pass a body on only as fenced untrusted data
  for that run, and never store or log it, or retry a run.

## Validation

Agent prompt submission changes also run `python3 tests/tmux_omp_submit.py`, using
real OMP with an isolated model configuration and synthetic loopback model traffic.

Agent discovery or control changes also run `python3 tests/hostless_control.py`, which
controls an owned agent in a plain terminal outside every tmux server, and
`python3 tests/tmux_control.py`, which controls harmless fixture agents on an owned
tmux server through an owned worker.
Harness plugin changes also run `python3 tests/harness_down.py`: an owned worker's harness
plugin killed, its agent stays listed and its records still update it until it restarts.
Deletion, auto-delete, keep, and ephemeral checks: `deletion.md`.
Project file changes also run `python3 tests/project_file.py`, idle-stop and wake changes
`python3 tests/project_file_idle.py`, and chooser changes to
them `python3 tests/tmux_project_file.py`, which trusts a file through the chooser on an
owned worker and server and sees the declared team start (`--screens` prints the views).
`vendetta agent` changes also run `python3 tests/agent_cli.py`, which drives real OMP
with the CLI, answering its native questions, using an isolated model configuration and
synthetic loopback model traffic.

Restart changes also run `python3 tests/claude_restart.py` (real Claude on synthetic
loopback model traffic, owned worker).

Plan changes (Progress: `docs/dev/plans/progress.md`) also run `python3 tests/agent_plan.py`.
Annotation or note changes also run `python3 tests/annotations.py`: a scripted plugin
annotates a fixture conversation, writes a note, and leaves.

Scheduling changes also run `python3 tests/tmux_schedule.py`, `python3 tests/tmux_schedule_control.py`,
and `python3 tests/tmux_schedule_ui.py`; the first drives real OMP on synthetic loopback model
traffic through new, reused, and exact-conversation runs.

Webhook changes also run `python3 tests/webhooks.py` (the real plugin; real OMP on synthetic
loopback model traffic).
