# Teams and the manager relay

Rules for managers, their teams, mutes, and the relay of muted members' events
(`agents::teams`, `agents::mutes`, `agents::joining`, `agents::relay`, the relay's routing in
`src/worker/notifications.rs`, `workflows/default/manager.md`). Launches and the rest of
the agents area: `docs/dev/agents.md`.

`agents::command_feed` holds the devices in command mode (`set_command_mode`) and prompts
the Master with the command feed, which the same router hands it beside the relay.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here.

- A manager is an agent with a team; every client shows members beneath it, wherever
  they run, and the apps collapse them under it. A member none of whose managers share
  its project (owner, 2026-11-24) also heads its own project's list, its team beneath
  it, marked "Managed by" its oldest manager in another project, which opens that
  manager's chat; beneath a manager elsewhere it shows its own project's name. The kit
  marks both (`Row.managed_by`, `Row.elsewhere` in `crates/kit/src/tree.rs`). Its brief tells it to delete members it
  no longer needs. Agents it creates take its team's model and effort for their provider,
  else its workflows' `[team]` (`[workflows.default.team]` for the owner's own), unless it names them; the owner sets a team's in the
  chooser and apps, at the manager's creation or later, and a manager sets only its own,
  when the owner asks. The chooser and apps offer a model and effort at creation. An
  agent may have several managers, kept oldest first: `assign_agents` adds one, never
  moves a member; each manager hears its events and may prompt, answer, mute, and
  release it; every client shows it beneath each, marked with the others. A member in
  none of its managers' projects also shows in its own project, as a top-level agent
  with its team beneath it, marked with its oldest such manager, and beneath a manager
  it is marked with its project; the chooser's `other_place` key moves between the two. The chooser
  folds a manager's team on Space, remembered in `chooser.json` (`folded_teams`), its
  row counting what it hides and the most urgent need among them. Teams nest
  to any depth: a manager may be a member of others' teams, never in a cycle (no agent
  is its own manager at any depth), and the Master neither manages nor joins one. An
  agent another agent (never the Master) creates is a muted member of its team, the
  caller becoming a manager if it was not one: a manager it creates is a sub-manager; a member's events reach its
  direct managers only. An agent releases only its own members; the owner may name any
  manager, or none (every team). `delete_agent` refuses a member another manager
  leads. A member that never took a prompt has no transcript, so no history entry:
  deleting it drops it from its team once stopped, and `delete` and `release` take a
  key only a team holds. Teams are kept by conversation key (process key until
  the provider names one) and follow resumes; a team started under a process key joins
  the one its conversation already leads, never replaces it. A new manager is briefed once, as its
  first prompt, after it takes input; a manager that did not ask is told of team
  changes through `send_message`'s guards. A refused or failed notice never undoes the
  change and is never retried. Agents an agent creates start muted. A muted agent
  alerts the owner nowhere but through its own alerts and timers; a muted member's
  finished turns, questions, approvals, errors, and exit reach each of its managers, one
  notice per manager per 20 s, its text quoted as untrusted, each reply whole within the
  notice's bounds, with each event's age and the members idle with news that manager
  has not acted on, through `send_message`'s
  guards. A muted member's approval also gives the owner its alert (owner, 2026-11-18:
  only the owner answers one), and sounds in its chat: the chat router sends a member's
  approval notice and card with the transport alerting (`set_alerting`), which each
  transport lets through its muted chat's silence, never a quiet turn's. Nothing else
  from a muted chat sounds or counts unread anywhere (#365: the app transport sends it
  `quiet`, which the apps and the chooser never count), nor an approval of an agent the owner muted alone. An event no manager took gives the owner its alert; none is retried. A manager turn a notice
  starts is quiet (`quiet` on `list_agents`, until the next turn starts or a minute past its end): its reply alerts nobody unless the
  manager flags it during the turn (`vendetta agent notify`); a turn anyone else
  prompts is never quiet. A member's finished turn, question, or error a manager was
  told of and has not acted on since (no prompt, answer, interrupt, close, rename,
  release, or deletion of it from that manager, and no owner prompt) brings that
  manager one reminder team update `[teams] remind_after` later (default 15m, `off`
  never), a newer event replacing it; kept in memory only.
- An agent created in a team is in it from its start (owner, 2026-12-08, #322): no
  listing, event, alert, or relay ever sees it without its manager or unmuted. The
  worker holds the manager and mute in memory from just before the launch until both
  are saved (`joining.rs`, read through `teams::current` and `mutes::current`); readers on
  other threads wait for a local launch's key, at most 5 s. Another worker puts it in
  the team itself (`managed_by` forwarded through the coordinator); a sandbox's host
  takes an agent new there since the launch began as the one joining until the sandbox
  answers. This holds for a manager's create, `managed_by` (`create --in-team`, the
  owner's or an agent's), declared agents, sub-managers, and every `place`.
- A host agent's agents in a sandbox are its muted members, as on the host (owner,
  2026-12-06, #259): the host keeps that team and its mutes, under the wrapped keys,
  following a process key to its conversation in the merged listing
  (`sandboxes/route.rs` `in_host_teams`); calls about it are answered on the host, and
  their finished turns, questions, errors, and exits reach its managers, and the owner,
  from the sandbox's own activity feed alone, never the host's listing (#379), which the
  link reads (`link::take_activity`) and the host routes as hook records, the reply read
  through the link (`route::last_reply`).
  Its replies a host manager reads through the link count as read, as on the host
  (`route::note_read`, #261). An owner's mute of a sandbox agent in no host team is the
  sandbox's: the host's alerts take it from the activity entry's route and its listing
  (`notifications.rs` `muted_there`, #262). A sandbox's own managers lead only agents there.
- A member's turn that ends while its background work runs reads running; the worker
  sees it in the listing's `background` (`Transitions`) or, for omp, in its journal. Its
  managers hear it only once that work ends, or `[teams] hold_background` (default 30m)
  later, the update naming the jobs still running; the member's next event replaces it
  untold, and the next finished turn says how many it replaced (owner, 2026-12-08, #311:
  69% of team updates came with background work running, most of them status-only;
  `off` tells at once, as before). A finished turn is relayed once: when that work ends,
  the same reply is not told again (`relay::first_telling`); the owner hears of it only
  then (owner, 2026-12-02).
- No forgotten members (owner, 2026-12-08, #311): a member idle with nothing to do
  (idle, no team at work, nothing asked, not kept) past `[teams] idle_after` (default 2h)
  is marked `idle_member_ms` in `list_agents`, shown on the Overview as "Idle member,
  nothing to do", and listed to each of its managers in one team update per idle
  stretch (`agents::idle_members`, polled by the relay each minute); a manager's
  act on it, or `vendetta agent ack` (`acknowledge_members`), counts as told. A manager
  in no team that exits with members left alerts the owner; a muted one's exit tells its
  managers how many it left. Deleting a manager with members stays refused.
- A manager that is idle while any agent beneath it, at any depth, runs, asks, needs
  approval, or starts is "Team working" (owner, 2026-11-22): the worker derives it once,
  in `list_agents` (`team_working`, docs/protocol.md), and every surface that shows an
  agent's status shows it as its own state: the Overview (in Working), the apps' chat lists
  and headers, the chooser, Telegram and Discord topic names, Live Activities, and
  notifications that word a state. Its own `state` stays `idle` for delivery, idle checks,
  and turn ends. A manager is done only when it and its whole tree are idle.
  Its mark is the team glyph in the running tone (iOS `person.3.fill`, the web and chooser
  their team icon); Telegram and Discord topic names lead with `▷`.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

Teams are checked in process, on the gate, by `world::teams` (`cargo nextest run -p vendetta
world::`): an owned worker and tmux server launch, brief, assign, release, mute, and delete
fixture agents, nested teams too. `python3 tests/teams.py` (nightly) drives the same through
the `vendetta agent` CLI, and `python3 tests/tmux_teams.py` which checks the chooser nests, absorbs, and releases them.
`world::team_create` watches `agents` and `teams` events and listings from each create to the
agent's first idle, with the team change held back (`VENDETTA_TEST_JOIN_HOLD_MS`), and fails if
the agent ever lists without its manager or unmuted.
The manager relay is checked in process by `world::team_relay`: fixture agents of a worker's
real loop (`world::worker_agents`) finish, ask, wait on approval, and exit; their managers'
notices, quiet and flagged turns, nesting, two managers, reminders, held background turns, and
idle members, and the owner's notifications. `python3 tests/team_relay.py` (nightly) adds the
CLI's links and `vendetta open`.
A host team with sandbox members also runs `python3 tests/sandbox_logic.py`, where a host
agent's agent in an owned sandbox is its member, its turn relayed to it, then released.
`world::command_feed` checks the command feed on a worker's real loop: a scripted plugin puts a
device in command mode, and a fixture Master in tmux gets a top-level agent's question within the
short window and its finished turn after the batch window, a member's approval but not its turn,
and nothing out of command mode or once the plugin's connection ends.
