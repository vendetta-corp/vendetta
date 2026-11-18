# Agents, launches, and teams

Rules for discovering, launching, and controlling agents (`src/agents/`, the worker's methods in `src/control/methods.rs` and `src/control/methods/`, `integrations/`), teams and mutes, auto-delete, project files (`src/projects/`), schedules (`src/scheduling.rs`, `src/scheduling/`), and webhooks.

## Files

- `src/agents/launch.rs`: the core's launch rules over any host: provider commands and profiles, the durable resume journal, and the Master's single-launch fence.
- `src/agents/discovery.rs`: agent discovery from `/proc`, placement into panes, logical projects, transcript fallback, and shared live ranking.
- `src/agents/terminal.rs`: `[launch] terminal` launches outside tmux.
- `src/agents/providers/`: per-provider modules (`codex`, `omp`, `claude`, `opencode`) for session roots and headers, resume arguments, transcript records, and progress; `detect` identifies provider processes; `sessions.rs` finds a conversation's session file and its executable; `models` reads providers' model pickers; `mod.rs` dispatches by `Provider`. What a provider can do (exact transcripts, the Claude Mod, native interaction, reports, images, resets) is a capability method on `Provider` in `crates/protocol/src/provider.rs`; code outside `src/agents/providers/` asks it rather than naming providers.
- `src/agents/hooks.rs` and `integrations/omp.ts`: observer integrations and status records.
- `src/control/methods.rs` and `src/agents/transcripts.rs`: exact agent control and completed transcript replies. Each worker method's handler sits in `src/control/methods/<area>.rs` (agents, conversation, launch, deletions, overview, schedules, teams), listed in that file's `METHODS` table; its arguments, and replies clients read, are types in `crates/protocol/src/rpc/<area>.rs`, which clients call with `Client::request`.
- `src/agents/prompts.rs`: what became of each prompt `send_message` accepted (waiting, read, dropped) in memory, and who sent the newest 1024 prompts others sent, saved by hash and origin in `prompt-origins.json`.
- `src/agents/agent_cli.rs`: `vendetta agent` and `vendetta service`, the CLI an agent (the Master too) controls other agents
  with: a client of the worker's control socket, naming agents by process or conversation key.
- `src/agents/teams.rs` and `integrations/manager-prompt.md`: managers and their teams, kept by conversation key, and a
  new manager's brief; `src/control/methods.rs` serves them as `teams`, `team`, `assign_agents`, `release_agents`, and `set_managers`.
  `src/agents/mutes.rs` keeps muted agents the same way (`mute_agents`); `src/agents/relay.rs` tells a manager of its muted
  members' events. `src/agents/kept.rs` keeps the owner's kept conversations the same way (`keep_agents`).
- `src/agents/auto_delete.rs`: `[auto_delete]`, which stopped conversations a pass deletes and why the rest stay
  (`auto_delete_plan`), and the worker's watched pass, through `src/agents/deletion.rs`'s confirmed-deletion path.
- `src/agents/interactive.rs` and `integrations/.vendetta/interactive.ts`: exact-process native question/image IPC.
- `src/agents/plans.rs`: plans agents set themselves (`vendetta agent plan`).
- `plugins/webhooks`: the `vendetta-webhooks` plugin: an HTTP server on a loopback address whose hooks (`[plugins.webhooks.hooks.NAME]`, at `/hooks/NAME`) each run one schedule through the worker's `trigger_schedule`, proven by a bearer secret or an HMAC-SHA256 body signature (`auth.rs`), one bounded request per connection (`http.rs`). `docs/webhooks.md` is its guide.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- Gemini hooks preserve enable/trust settings. `integrations/vendetta-aider` is an
  opt-in, version-gated in-process observer; keep provider answers unchanged, nested
  prompts in approval, unsupported versions unknown, and session IDs empty.
- A manager is an agent with a team; every client shows members beneath it, wherever
  they run, and the apps collapse them under it. Its brief tells it to delete members it
  no longer needs. Agents it creates take its team's model and effort for their provider,
  else `[harnesses.PROVIDER] team`'s, unless it names them; the owner sets a team's in the
  chooser and apps, at the manager's creation or later, and a manager sets only its own,
  when the owner asks. The chooser and apps offer a model and effort at creation. An
  agent may have several managers, kept oldest first: `assign_agents` adds one, never
  moves a member; each manager hears its events and may prompt, answer, mute, and
  release it; every client shows it beneath each, marked with the others. Teams nest
  to any depth: a manager may be a member of others' teams, never in a cycle (no agent
  is its own manager at any depth), and the Master neither manages nor joins one. A
  manager a manager creates is a muted member of its team; a member's events reach its
  direct managers only. An agent releases only its own members; the owner may name any
  manager, or none (every team). `delete_agent` refuses a member another manager
  leads. Teams are kept by conversation key (process key until
  the provider names one) and follow resumes. A new manager is briefed once, as its
  first prompt, after it takes input; a manager that did not ask is told of team
  changes through `send_message`'s guards. A refused or failed notice never undoes the
  change and is never retried. Agents a manager creates start muted. A muted agent
  alerts the owner nowhere but through its own alerts and timers; a muted member's
  finished turns, questions, approvals, errors, and exit reach each of its managers, one
  notice per manager per 20 s, its text quoted as untrusted, through `send_message`'s
  guards. A muted member's approval also gives the owner its alert (owner, 2026-11-18:
  only the owner answers one). An event no manager took gives the owner its alert; none is retried. A manager turn a notice
  starts is quiet (`quiet` on `list_agents`): its reply alerts nobody unless the
  manager flags it during the turn (`vendetta agent notify`); a turn anyone else
  prompts is never quiet. A member's finished turn, question, or error a manager was
  told of and has not acted on since (no prompt, answer, interrupt, close, rename,
  release, or deletion of it from that manager, and no owner prompt) brings that
  manager one reminder team update `[teams] remind_after` later (default 15m, `off`
  never), a newer event replacing it; kept in memory only.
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
  refused. The dry run deletes nothing.
- An ephemeral conversation (`src/agents/kept.rs`'s `EPHEMERAL`, `ephemeral.json`) goes once
  idle for `[auto_delete] ephemeral_after`, auto-delete enabled or not and whatever its
  project filters say: a live one only when idle (state `idle`, no question, not
  starting, no prompt waiting or sent within that time), stopped with one SIGTERM through
  `close_agent`'s idle guard, then deleted once seen exited, as `delete_agent` does. The
  same exclusions as auto-delete hold, Live aside. Keeping and ephemeral exclude each
  other: setting one clears the other. A check runs every minute while any is ephemeral,
  at most 4 deletions a check. `create_agent {ephemeral}` may come from any caller;
  `ephemeral_agents` is the owner's alone; the Master refuses both.
- An agent sets only its own plan; it or the harness's list, whichever is newer, shows,
  kept in memory while its process runs that conversation.
- A reusing schedule (`reuse`) prompts the conversation its first run started: in place
  while live, resumed once exited, and replaced only after the owner deleted it or its
  provider no longer has it. Webhooks listen only on loopback, answer before the run,
  run a schedule only while it is enabled, pass a body on only as fenced untrusted data
  for that run, and never store or log it, or retry a run.

## Validation

Aider launcher changes use `python3 tests/aider_launcher.py` and an owned real
`aider-chat==0.86.2` smoke run; keep model traffic on a synthetic loopback fixture.

Agent prompt submission changes also run `python3 tests/tmux_omp_submit.py`, using
real OMP with an isolated model configuration and synthetic loopback model traffic.

Agent discovery or control changes also run `python3 tests/hostless_control.py`, which
controls an owned agent in a plain terminal outside every tmux server, and
`python3 tests/tmux_control.py`, which controls harmless fixture agents on an owned
tmux server through an owned worker.
Auto-delete or keep changes also run `python3 tests/auto_delete.py`, which has an owned
worker judge fixture conversations with backdated activity on an owned tmux server: the
dry run, a pass deleting the due ones with their topic and chat requests, every exclusion
staying, an agent refused keeping, and the chooser's keep key and "deletes in".
Ephemeral changes also run `python3 tests/ephemeral.py`, which has an owned worker, with
auto-delete off, delete a stopped ephemeral fixture conversation and stop then delete an idle
live one it created, leaving a busy one, and checks the refusals and that keeping and ephemeral
clear each other.
Team changes also run `python3 tests/teams.py`, which launches, briefs, assigns, and
releases fixture agents through an owned worker on an owned tmux server, and
`python3 tests/tmux_teams.py`, which checks the chooser nests, absorbs, and releases them.
Mute and manager relay changes also run `python3 tests/team_relay.py`, which has fixture
members finish, ask, wait on approval, and exit, and checks their managers' notices and the
owner's HUD notifications.
Project file changes also run `python3 tests/project_file.py`, and chooser changes to
them `python3 tests/tmux_project_file.py`, which trusts a file through the chooser on an
owned worker and server and sees the declared team start (`--screens` prints the views).
`vendetta agent` changes also run `python3 tests/agent_cli.py`, which drives real OMP
with the CLI, answering its native questions, using an isolated model configuration and
synthetic loopback model traffic.

Plan changes (Progress: `docs/dev/plans/progress.md`) also run `python3 tests/agent_plan.py`.

Scheduling changes also run `python3 tests/tmux_schedule.py`, `python3 tests/tmux_schedule_control.py`,
and `python3 tests/tmux_schedule_ui.py`; the first drives real OMP on synthetic loopback model
traffic through new, reused, and exact-conversation runs.

Webhook changes also run `python3 tests/webhooks.py`, which has an owned worker supervise the real
plugin, refuses wrong secrets and signatures and a body over its bound, and runs on-demand
schedules, new and reused, with real OMP on synthetic loopback model traffic on an owned tmux server.
