# Coordinator: projects, schedules, teams, mutes, and shared settings

What the coordinator holds for every worker, and how a joined worker keeps its copy: the
project records and their bindings, the schedules and their targets, and the one copy of
teams and mutes. The coordinator itself, its link, and its routing: `coordinator.md`,
read first. Projects on one worker: `projects.md`; teams: `teams.md`; schedules:
`agents.md`.

## Behavior to preserve

These rules are the owner's (2026-11-28): change them only when asked.

- Projects: the coordinator holds records, trust, and bindings; a
  worker's `projects.json` caches them, and what it finds while the coordinator is down
  merges on relink. Only a first sync's trust counts. One worker runs a project file
  (the Master's if it has a checkout, else the first by name), and bindings move with
  the project, so a declared agent never starts twice (`docs/dev/projects.md`).
- A joined worker's schedule runs on its one target only: a project place's worker
  (`places.rs`), a plugin's lease holder, the worker with the project file, a folder
  schedule's maker, else (a project schedule with no place) the Master's. A claim is told at the target's epoch before the run; a
  stale one never runs. Coordinator down: runs from the cache, claims told on relink,
  changes refused `coordinator_unreachable`.
- Teams and mutes are the coordinator's while a worker is joined: one copy, keys wrapped
  as their worker's, changes refused while it is down, reads from the worker's copy. A
  worker's own housekeeping (renames, ended processes) touches only its own keys.

## Files

- `coordinator::shared`: teams and mutes (`teams.json`, `mutes.json`, each with
  its version), `shared_set` against a base version (refused when it drops a team managed
  on another worker, or that team's members there; every drop logged) and `shared_merge`;
  `serve.rs` sends
  each store whole to a link whenever its version differs from what that link heard.
- `agents::shared`: a joined worker's teams and mutes: the coordinator's copy kept
  in its own files, keys wrapped on the way up and its own unwrapped on the way down,
  `teams::update` and `mutes::update` made on the copy last heard, held in memory with
  its version (never the file, which a failed write leaves behind), and sent with it (made
  again on a newer copy), refused `coordinator_unreachable` while unlinked, and the
  first link's merge (`coordinator/shared-merged`).
- `projects::places`: the one reading of a place across workers (`host` and
  `SANDBOX` a worker's own, `WORKER[/SANDBOX]` another's; a worker's name wins over a
  sandbox's), for projects, `create_agent`, bindings, and schedules. A worker's own name
  (`NAME[/SANDBOX]`, as the apps relayed through it send) is its own place: `create_agent`
  starts there, and a `fleet_create` naming its caller goes back to it, its keys unwrapped.
- `coordinator::schedules`: `schedules.json`, every schedule with its target
  (worker, epoch, its place there; epochs kept past removal), `commit` (all or none,
  each against the record it was made from), fenced `claim` (run fields only), and
  `retarget` each pass of `serve.rs`'s main loop; links get `schedules` on each version.
- `crates/scheduler` with a coordinator: `state.json` caches it; changes go through
  `store` (`Agents::commit`), runs `fires_here` only and claim through `Agents::claim`;
  `cache` (an `unsynced` claim keeps its run fields; first time, records this worker's
  own), `sync_claims` on relink, `left` on leave. `scheduling` gives it the
  link, from a scheduler or CLI through `schedule_sync`; `run_schedule` of another worker's goes `fleet_schedule`.
- `coordinator::projects`: the records, trust, and declared agents' bindings by
  project id (`projects_*`), answered as each caller names places. A sync drops the
  `local:` records no worker has a checkout of (`registry::unused`) that no trust, binding,
  or schedule names, and a record a sandbox of its own took over (`registry::taken_over`)
  unless trust, a schedule, or a declared agent the sandbox's project lacks names it.

- `coordinator::installs`: `installs.json` (docs/coordinator.md, "Installing plugins on
  every worker"): per `(plugin, source, commit)` and its asks, whether the owner confirmed it,
  and each target's state, from the workers' `plugins_state` (hello, then each change);
  a worker that could not read a commit, or keeps its own copy, stands in each entry of its
  plugin and source; Vendetta's own (`shipped`) have one entry per plugin. An
  unconfirmed entry goes once every target has it or keeps its own; a confirmed one stays for later workers
  until a newer confirmed one replaces it and none waits on it. Links get `installs` on each
  version; `src/plugins/install/auto.rs` is the worker's side.
- Shared settings (`docs/coordinator.md`, "Shared settings"): `coordinator::settings`
  holds `[[shared]]` and `[[placement]]` with a version, reread each main-loop pass
  (an invalid file keeps the last); links get `shared_settings` on each version.
  `worker::shared_settings` resolves `on` and writes `shared.toml` whole, only when it
  changed; leaving deletes it. Every load checks the layer against `config.toml` as it
  is then (`config::layered_text`, `config::fitting`): a setting it no longer loads with is
  left out and logged. The sync never writes `config.toml`. Layers and the
  registry of shareable keys: `vendetta_protocol::config` (merge) and
  `settings::shared`; `settings::edit` changes one key in place (worker rows' Override
  here / Reset to shared, `[[shared]]`). A plugin's own keys (`shared_keys::Registry`):
  the shipped table (`plugin_shared_keys.rs`, generated from `x-shared`), else the
  installed manifest's `shared` (a worker reads `install.json`; the coordinator, which
  installs none, takes any key but the never-list's), else host-only. A plugin table only
  the shared layer gives, without `enabled`, is off (`config::layered`).

## Follow-ups

- Schedules: run history stays on each worker; every change (a claim too) sends each
  link the whole list, where deltas would do.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

`python3 tests/coordinator_schedules.py`: two owned workers with schedulers and a stand-in
`omp`: a placed schedule fires once on its worker, the coordinator bounced too; a
non-target's claim is refused; a project schedule with no place runs on the Master's
worker, one by folder or for an exact conversation where it was made.
`python3 tests/coordinator_teams.py`: an owned coordinator and two owned workers with fixture
agents: the first link's merge, a manager on A starting a member on B, its turn reaching the
manager as a team update, a mute on B showing on A, and changes refused while the
coordinator is down.
`python3 tests/coordinator_projects.py`: one record's checkouts on two workers, a launch and
a declared agent's placement on the other, and the coordinator down.
