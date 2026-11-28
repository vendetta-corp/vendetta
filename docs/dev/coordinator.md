# Coordinator

Rules for the coordinator (Forgejo #39) and a worker's side of it:
`crates/protocol/src/rpc/coordinator.rs` (the wire types), `worker_key` in
`crates/protocol/src/keys.rs`, and `src/control/methods/coordinator.rs` (what a worker
answers). The contract is docs/protocol.md, "Coordinator". Read with `worker.md`,
`agents.md`, `projects.md`, and, for machines and people, `people.md`. Two more files
hold the rest: `coordinator-apps.md` (the coordinator's own app and ntfy, their relay
through a worker, devices, pushes, and the apps' fallback) and `coordinator-updates.md`
(releases, updates, and rollouts).

## Behavior to preserve

These rules are the owner's (2026-11-28): change them only when asked.

- A worker with no `[coordinator]` table works exactly as one did before coordinators:
  no link, no lease, no merged view. `coordinator_status` reads `off`, and a
  coordinator's methods are refused `not_coordinator:`.
- One binary: `vendetta coordinator run` is a mode, self-hostable, with its own config
  and state. A coordinator holds metadata and routes; prompts, answers, and messages are
  never stored there. Live traffic through it is TLS and not end-to-end encrypted this
  round (a hosted coordinator is a trusted provider; self-hosting is the private
  option); routing never depends on reading a payload a later E2E round would seal.
- A worker joins with a single-use code and keeps an Ed25519 identity key and an X25519
  sealing key from join; the coordinator keeps public keys and token digests only.
- When the coordinator is down, agents keep running on their workers, and changes that
  need it (teams, mutes, project settings) are refused `coordinator_unreachable`. Apps,
  the relay, and pushes: `coordinator-apps.md`.
- The Master runs on one chosen worker; the coordinator only routes to it. Which one is
  decided only in `src/coordinator/master.rs`; a joined worker keeps the word, so it
  starts none of its own while the coordinator is down, and a Master left by a move is
  never stopped for the owner.
- A job that must run once (chat polling, forges, Personal Hub, a synced credential's
  refresh) runs only under its lease; every write a lease guards carries its epoch.
- Projects (owner, 2026-11-28): the coordinator holds records, trust, and bindings; a
  worker's `projects.json` caches them, and what it finds while the coordinator is down
  merges on relink. Only a first sync's trust counts. One worker runs a project file
  (the Master's if it has a checkout, else the first by name), and bindings move with
  the project, so a declared agent never starts twice (`docs/dev/projects.md`).
- A joined worker's schedule runs on its one target only: a project place's worker
  (`places.rs`), a plugin's lease holder, the
  worker with the project file, a folder schedule's maker, else (a project schedule
  with no place) the Master's. A claim is told at the target's epoch before the run; a
  stale one never runs. Coordinator down: runs from the cache, claims told on relink,
  changes refused `coordinator_unreachable`.
- People and shares stay on the admin's worker.
- Teams and mutes are the coordinator's while a worker is joined: one copy, keys wrapped
  as their worker's, changes refused while it is down, reads from the worker's copy. A
  worker's own housekeeping (renames, ended processes) touches only its own keys.
- Synced credentials (later) are sealed per worker; the coordinator never holds a
  plaintext credential or a key that opens one.

## Routing rules

- Fleet routing is the outermost route (`Control::call` at depth 0, `worker/fleet.rs`):
  a call the worker makes while serving another stays its own.
- The coordinator's channels into a worker are served by `Server::fleet_hooks`: owner
  rights, `coordinator_link` (no fleet route, no people), so a worker answers with its
  own entries and machines only and never passes on what the coordinator gave it.
  The fleet's events reach only its subscribers (`Hub::deliver_event`), never the tap
  that sends its own up.
- A call is routed by its method and the keys and handles it names (`route.rs`
  `unwrap_keys`, `KEY_ARGS`); a listing's entries pass through as written, keys
  wrapped by `WRAPPING`.
- Each worker checks its caller first as for its machines' agents (`OWNER_ONLY`,
  `origin_for_machine` for prompts), since the other runs the call as its owner's.

## The link's one thread

`link::drive` owns the WebSocket, and nothing it does may wait long: a link that stops
reading for the other side's write deadline is dropped, and every call in flight on it
turns uncertain (the worker then closes that control connection). So its socket gets
short read and write timeouts once the link runs (`serve::prepare`,
`worker::coordinator::prepare`); a write the peer has not read yet stays in the socket's
buffer while the loop reads on, no more lines are queued until it drains, and the link
ends only after the peer read nothing for `WRITE_DEADLINE`. Its writes to a channel's
local stream time out after `LOCAL_WRITE`, which ends that channel, never the link.
`both_ends_sending_more_than_the_socket_holds_keep_the_link` covers both ends sending
more at once than the sockets hold.

## Files

- `src/coordinator/mod.rs`: the `vendetta coordinator` commands, `coordinator.toml`
  (`[coordinator]` and `[plugins.app|ntfy]` only), its state and socket paths,
  and the link's own lines (`Own`: hello, join, leave, welcome, joined, left, refused,
  ping, pong) on `crates/link`'s envelope.
- `src/coordinator/setup.rs`: `coordinator setup`: a minimal `coordinator.toml`, never
  over one without `--force`, then the service enabled and restarted, its file
  (`integrations/vendetta-coordinator.service`, `dev.vendetta.coordinator.plist`)
  placed when install.sh has not (`coordinator-updates.md`).
- `src/coordinator/status.rs`: `coordinator status`, the worker's `coordinator_status` as text
  or JSON; its `master` is `coordinator/master.json` while enrolled.
- `src/coordinator/serve.rs`: `coordinator run`: its control socket (`hello`,
  `subscribe`, `list_workers`, `coordinator_invite`, `coordinator_remove`) and the
  `/v1/worker` WebSocket on loopback `listen`. Owner methods take rule 1 of
  `control/owner.rs` (no agent runs the caller); a coordinator has no viewports.
- `src/coordinator/registry.rs`: `workers.json` (0600, token digests only) and which
  workers are linked; a newer link of one worker replaces the older.
- `src/coordinator/enroll.rs`: invites (one pending, 10 minutes, 5 tries, as the app's
  pairing) and the owner's commands through the control socket.
- `src/coordinator/leases.rs`: grants and `leases.json` (each job's last epoch kept, so
  epochs only rise), the restart quiet TTL, the holder's link gone a TTL before a job
  moves, the Master's worker first, `fence` for any link call carrying `lease: {job,
  epoch}`, and `serve`, the `lease_*` calls on a worker-opened channel. `serve.rs`
  pushes `leases` to each link when the grants' version rises.
- `src/worker/leases.rs`: what this worker holds and wants. The supervisor's gate
  (`src/plugins.rs`) asks it per job; asking marks the job wanted, and a job not asked
  about for 3 s is released. Held jobs run while held; strict ones until a TTL after the
  last renewal was sent, by this worker's clock. `enrolled` closes every gate before any
  plugin starts on a joined worker. Leases are in memory: a worker restarted while the
  coordinator is down holds nothing. `fence` answers a plugin's `lease_fence` (the Personal
  Hub's reminder acks) before a write elsewhere that its lease guards.
- `crates/plugins`: `Manifest::lease` and a table's `lease`, `Plugin::lease_job`, and the
  supervisor's `standby` while the gate is shut.
- `src/coordinator/link.rs`: one link as either end runs it: leases on channels this end
  opens, channels the other opens served by a local stream, events on channel 0, and
  `drive`, the one thread that owns the WebSocket. Everything on a live link goes
  through it: fleet calls, lease calls, `leases` grants, and `update` and `rollback`.
- `src/coordinator/route.rs`: the coordinator's sessions, `fleet_list` (the others'
  listings, wrapped), `fleet_call` (one worker's agent, its handle that worker's own
  again: `people::remote::inner_handle`), `fleet_create`, and events passed on.
- `src/coordinator/shared.rs`: teams and mutes (`teams.json`, `mutes.json`, each with
  its version), `shared_set` against a base version and `shared_merge`; `serve.rs` sends
  each store whole to a link whenever its version differs from what that link heard.
- `src/worker/shared.rs`: a joined worker's teams and mutes: the coordinator's copy kept
  in its own files, keys wrapped on the way up and its own unwrapped on the way down,
  `teams::update` and `mutes::update` made on the copy and sent with its version (made
  again on a newer copy), refused `coordinator_unreachable` while unlinked, and the
  first link's merge (`coordinator/shared-merged`).
- `src/coordinator/places.rs`: the one reading of a place across workers (`host` and
  `MACHINE` a worker's own, `WORKER[/MACHINE]` another's; a worker's name wins over a
  machine's), for projects, `create_agent`, bindings, and schedules.
- `src/coordinator/schedules.rs`: `schedules.json`, every schedule with its target
  (worker, epoch, its place there; epochs kept past removal), `commit` (all or none,
  each against the record it was made from), fenced `claim` (run fields only), and
  `retarget` each pass of `serve.rs`'s main loop; links get `schedules` on each version.
- `crates/scheduler` with a coordinator: `state.json` caches it; changes go through
  `store` (`Agents::commit`), runs `fires_here` only and claim through `Agents::claim`;
  `cache` (an `unsynced` claim keeps its run fields; first time, records this worker's
  own), `sync_claims` on relink, `left` on leave. `src/scheduling.rs` gives it the link, from a scheduler or CLI through
  `schedule_sync`; `run_schedule` of another worker's goes `fleet_schedule`.
- `src/coordinator/master.rs`: the Master's worker (`master_worker`, else the first
  enrolled), reread from `coordinator.toml`; `serve.rs` tells each link at its welcome
  and on change, and answers `fleet_master` by sending the call to it.
- `src/coordinator/projects.rs`: the records, trust, and declared agents' bindings by
  project id (`projects_*`), answered as each caller names places.
- `src/worker/fleet.rs`: a worker's fleet route: merged listings with this connection's
  handles, calls forwarded through the coordinator, and the link it holds.
- `src/worker/coordinator.rs`: the worker's `[coordinator] url`, `join` and `leave`,
  `enrollment.json`, and the link thread `notifications.rs` starts: it rereads the
  table and enrollment every `COORDINATOR_POLL`, so a join or leave needs no restart.
  It uploads and fetches releases and runs updates (`coordinator-updates.md`).
  It keeps the coordinator's word on the Master's worker in `master.json`;
  `master_place` reads it (again whenever it or the enrollment changes), and
  `master_start::project` holds no Master on a worker that does not run it.
- `src/worker/identity.rs`: the worker's keys, `coordinator/identity.pk8` (Ed25519) and
  `seal.key` (X25519), 0600, made on first use: the one identity that join registers
  and releases are signed with.
## Follow-ups

- Schedules: run history stays on each worker; every change (a claim too) sends each
  link the whole list, where deltas would do.

## Validation

`python3 tests/coordinator.py` (owned coordinator and workers; `VENDETTA_TEST_COORDINATOR_POLL_MS`).
`python3 tests/coordinator_setup.py`: `coordinator setup` on owned config with a stand-in
`systemctl`: the config it writes runs a coordinator, the refusal without `--force`.
`python3 tests/coordinator_leases.py` (scripted leased plugins; `VENDETTA_TEST_LEASE_TTL_MS`).
`python3 tests/coordinator_master.py`: an owned coordinator and two owned workers with tmux
servers and the fixture Master: only the master worker starts one, start_master from the
other reaches it, the other's command feed reaches it as `master_feed` (refused from any
caller but the coordinator's link), the coordinator down leaves the other with none, and
`master_worker` moves it.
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
