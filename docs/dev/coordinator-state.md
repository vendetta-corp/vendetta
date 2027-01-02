# Coordinator: projects, schedules, teams, mutes, and shared settings

Read `coordinator.md` first. One worker's side: `projects.md`, `teams.md`, `agents.md`.

## Behavior to preserve

- Projects: the coordinator holds records, trust, and bindings; a worker's `projects.json`
  caches them, and what it finds while the coordinator is down merges on relink. Only a first
  sync's trust counts. One worker runs a project file (the Master's if it has a checkout, else
  the first by name), and bindings move with the project, so a declared agent never starts twice.
- A joined worker's schedule runs on its one target only: a project place's worker, a plugin's
  lease holder, the worker with the project file, a folder schedule's maker, else the Master's.
  A claim is told at the target's epoch before the run; a stale one never runs. Coordinator down:
  runs from the cache, claims told on relink.
- Teams and mutes are the coordinator's while a worker is joined: one copy, keys wrapped as their
  worker's, reads from the worker's copy. A worker's own
  housekeeping (renames, ended processes) touches only its own keys.
- The teams copy also holds the Manager updates settings; a link's first merge ORs the global one.
- `shared_set` is refused when it drops a team managed on another worker of the owner's or that team's members there; a contained worker's, when it changes more than its own agents' (`hosts.md`).
- Where a chat lives that moved: `coordinator/homes.rs` alone changes the record and its term; `agents::homes` is a worker's
  copy, told before anything else on a link. Whatever gives a message to a conversation or starts one asks `homes::ensure_here`.
- What comes to a worker is `worker/moves.rs`, all of it before `home_settle`. Until then the chat
  is whole at the worker it leaves, which changes nothing; `fleet_tests/chat_moves.rs` breaks off
  after each step (`reached`), and a new step gets a name there. Anything that keeps agents by key
  follows the record: on the coordinator by `homes::follow`, in a call by `homes::redirect`, in a
  list by `arrange`.
- A harness that goes on from another file than the transcript says so (`Plugin::session_state`): a
  copy without it can't be gone on from.
- The other worker is asked before anything stops (`chat_takes`), for every harness: whatever makes a move fail for good and can be known
  ahead is refused there, since a chat that left and can't go on runs nowhere. What fails later is told to the owner once
  (`Troubles` in `worker/moves.rs`).
- An agent that stayed where its chat comes back to would write on in what is replaced: `end_outdated` (`control/methods/moves.rs`)
  asks in `chat_takes` and right before placing, and never ends one at work or opened by hand.
- A joined worker's team and mute changes are made on the copy last heard, held in memory with its
  version (never the file, which a failed write leaves behind).
- Places: `projects::places` is the one reading of a place across workers (`WORKER[/SANDBOX]`;
  a worker's name wins over a sandbox's). A worker's own name is its own place.
- A sync drops `local:` records no worker has a checkout of, unless trust, a binding, or a schedule names them.
- Shared settings: the sync writes `shared.toml` whole, only when it changed, and never writes
  `config.toml`. Every load checks the layer against `config.toml` as it is then; a setting that no
  longer loads is left out and logged. A plugin's own rules are checked by the plugin alone, on
  every load, through the same loader that starts it (`protocol_rt::config::read_plugin`): the
  worker holds no copy of them. The worker's own mistake is never logged as a shared setting's,
  and a shared key gives way to the worker's own on the same combination. An invalid `coordinator.toml` keeps the last settings.
- Every key of `config.toml` is `AtOnce`, `Confirmed`, or `Local` (`[coordinator]`, `[updates]`,
  `[worker]`, `[person]`, plus enforced `[[placement]]`). A plugin's at-once keys are the shipped
  table (`plugin_shared_keys.rs`, generated from `x-shared`), else the installed manifest's
  `shared`; every other key waits for the owner's confirmation on that worker (`worker::shared_confirmed`)
  before it enters `shared.toml`. A plugin table only the shared layer gives, without `enabled`, is off.
- Fleet installs (`coordinator::installs`): an unconfirmed entry goes once every target has it or
  keeps its own; a confirmed one stays for later workers until a newer confirmed one replaces it
  and none waits on it. The worker's side is `src/plugins/install/auto.rs`.

- A run-once plugin's state (`coordinator::plugin_state`, `worker::plugin_state`): plugins save their
  files as ever, and the worker mirrors them. Which files a job has is the plugin's manifest alone:
  `vendetta_plugins::Keeps` for a shipped one, `state` in its table for any other, of which the
  coordinator has no table and takes any plain name, 16 at most. A secret file is a shipped
  plugin's. No file holds prompts, answers, or messages. The plugin starts only once the
  files are its grant's (the marker in the worker's `plugin-state.json`), and nothing local is
  replaced on an empty or failed answer. The last put comes before `plugin_running(job, false)`, which
  waits until it went through or was refused stale, so no grant is given up ahead of it. A new id kind that names no key (a prompt's or a secret
  request's) goes in `protocol::moving`.

## Where things live

- `coordinator::shared`: teams, mutes, the manual order and pins; `agents::shared`: a joined worker's copy.
- `coordinator::schedules`; the scheduler's side: `crates/scheduler` (`fires_here`, `Agents::claim`).
- Groups: `group-log` (what a worker brought of one it still has is a chat of harness
  `group-joining`, dropped when that worker leaves), a `groups/ID.json` each, and
  `group-files.json`.
- Shared settings: `coordinator::settings`, `worker::shared_settings`.
